//! `pockymoe container-run`: the main process of a sandbox container
//! (docs/sandboxes.md, "Sandbox image"). It binds the device on the first
//! boot of a fresh state volume, then keeps `device-run` running. A management
//! Update installs a release on the state volume; the keeper starts that
//! release from then on, so the container is never redeployed for an update.
//!
//! The update worker stops the Supervisor by PID and asks for a start through
//! [`service::container_start_request`]. While the update lock exists the
//! keeper does not restart a stopped Supervisor on its own.
use super::{
    releases::{self, Installed},
    service, setup, update, *,
};
use anyhow::{bail, ensure};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// The port the Supervisor listens on inside the container (loopback only).
const PORT: u16 = 8787;
const WORKSPACE: &str = "/pockymoe/workspace";
/// The longest a stopped Supervisor waits for an update worker's start
/// request. A worker stops it only after installing, so the start follows
/// within seconds; past this the worker is assumed gone.
const UPDATE_HOLD: Duration = Duration::from_secs(180);
/// A Supervisor that ran this long resets the restart backoff.
const HEALTHY_RUN: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(500);
/// How long a stopping container gives the Supervisor before killing it.
/// Below Docker's default 10 s stop timeout, so the keeper still exits cleanly.
const STOP_GRACE: Duration = Duration::from_secs(8);

/// What the provisioner passes in the container environment (design §4.1).
#[derive(Debug, PartialEq)]
struct Bootstrap {
    relay_origin: String,
    token: String,
    account_key: String,
    enroll: String,
    web_origin: Option<String>,
    workspace_root: PathBuf,
    /// `POCKYMOE_SANDBOX_RECORD`, base64url JSON of the admin-signed record.
    sandbox_record: Option<Value>,
}

fn non_empty<'a>(env: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    env.get(key).map(|v| v.trim()).filter(|v| !v.is_empty())
}

/// The relay as an origin. The tunnel URL form (`wss:`) is accepted too.
fn relay_origin(raw: &str) -> Result<String> {
    let mut url = url::Url::parse(raw).context("Invalid POCKYMOE_RELAY_SERVER_URL")?;
    let scheme = match url.scheme() {
        "wss" => "https",
        "ws" => "http",
        other => other,
    }
    .to_string();
    url.set_scheme(&scheme)
        .map_err(|_| anyhow::anyhow!("Invalid POCKYMOE_RELAY_SERVER_URL"))?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && matches!(url.path(), "" | "/"),
        "POCKYMOE_RELAY_SERVER_URL must be a relay origin"
    );
    ensure!(
        scheme == "https"
            || (scheme == "http" && matches!(url.host_str(), Some("localhost" | "127.0.0.1"))),
        "Relay must use HTTPS"
    );
    Ok(url.origin().ascii_serialization())
}

fn bootstrap(env: &BTreeMap<String, String>, enroll: Option<String>) -> Result<Bootstrap> {
    let required = |key: &str| {
        non_empty(env, key)
            .map(str::to_owned)
            .with_context(|| format!("{key} is required on the first boot of a sandbox"))
    };
    let relay_origin = relay_origin(&required("POCKYMOE_RELAY_SERVER_URL")?)?;
    let token = required("POCKYMOE_RELAY_AGENT_TOKEN")?;
    // Strict mode from the first connection: the device never trusts the relay
    // for its owner, so the assignee key and enrolment secret are mandatory.
    let account_key = required("POCKYMOE_ACCOUNT_KEY")?;
    let enroll = enroll
        .filter(|secret| !secret.trim().is_empty())
        .context("POCKYMOE_ENROLL_SECRET is required on the first boot of a sandbox")?;
    crate::owner_trust::validate_binding(&account_key, &enroll)?;
    let web_origin = non_empty(env, "POCKYMOE_WEB_ORIGIN")
        .map(crate::owner_trust::validate_web_origin)
        .transpose()?;
    let workspace_root =
        PathBuf::from(non_empty(env, "POCKYMOE_WORKSPACE_ROOT").unwrap_or(WORKSPACE));
    ensure!(
        workspace_root.is_absolute(),
        "POCKYMOE_WORKSPACE_ROOT must be absolute"
    );
    let sandbox_record = non_empty(env, "POCKYMOE_SANDBOX_RECORD")
        .map(decode_record)
        .transpose()?;
    Ok(Bootstrap {
        relay_origin,
        token,
        account_key,
        enroll,
        web_origin,
        workspace_root,
        sandbox_record,
    })
}

fn decode_record(raw: &str) -> Result<Value> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw.trim_end_matches('='))
        .context("POCKYMOE_SANDBOX_RECORD must be base64url JSON")?;
    let record: Value =
        serde_json::from_slice(&bytes).context("POCKYMOE_SANDBOX_RECORD must be base64url JSON")?;
    ensure!(
        record.is_object(),
        "POCKYMOE_SANDBOX_RECORD must be a JSON object"
    );
    Ok(record)
}

/// Where the first boot keeps the sandbox record it was given.
///
/// Seam for the Supervisor's sandbox mode (#194 PR 5): that change verifies
/// this record and installs it into the device table `sandbox_identity`.
/// Until then the record is only kept, private to the state volume, and has
/// no effect on what the device accepts.
pub fn pending_sandbox_record(config: &Path) -> PathBuf {
    config.with_file_name("sandbox-record.pending.json")
}

/// Bind the fresh state to the assignee and write the device configuration.
/// The configuration is written last: it marks the first boot as done, so an
/// interrupted first boot runs again (binding the same key again is a no-op).
fn first_boot(config: &Path, boot: &Bootstrap) -> Result<()> {
    let mut saved = json!({});
    setup::new_registration(
        &mut saved,
        &boot.relay_origin,
        &boot.token,
        PORT,
        boot.web_origin.as_deref(),
    );
    saved["POCKYMOE_WORKSPACE_ROOT"] = json!(boot.workspace_root);
    // Beside the configuration, as setup puts it (HOME/.remote-codex).
    let database = config.with_file_name("relay-supervisor.sqlite");
    saved["POCKYMOE_DATABASE_PATH"] = json!(database);
    private_dir(config.parent().context("Missing configuration directory")?)?;
    std::fs::create_dir_all(&boot.workspace_root)
        .with_context(|| format!("Create {}", boot.workspace_root.display()))?;
    crate::owner_trust::bind_account(
        &database,
        &boot.account_key,
        &boot.enroll,
        boot.web_origin.as_deref(),
    )?;
    if let Some(record) = &boot.sandbox_record {
        write(
            &pending_sandbox_record(config),
            &json!({"record": record, "receivedAt": crate::owner_trust::now()}),
        )?;
    }
    write_device_config(config, &saved)?;
    Ok(())
}

/// Later boots: the provisioner may have changed the relay address or rotated
/// the token in the container environment; the bound account never changes
/// here (a reassignment gets a fresh state volume, design §4.4).
fn refresh_registration(config: &Path, env: &BTreeMap<String, String>) -> Result<()> {
    let mut saved = read_device_config(config)?;
    let mut changed = false;
    if let Some(raw) = non_empty(env, "POCKYMOE_RELAY_SERVER_URL") {
        let url = setup::relay_socket_url(&relay_origin(raw)?);
        if saved["POCKYMOE_RELAY_SERVER_URL"].as_str() != Some(url.as_str()) {
            saved["POCKYMOE_RELAY_SERVER_URL"] = json!(url);
            changed = true;
        }
    }
    if let Some(token) = non_empty(env, "POCKYMOE_RELAY_AGENT_TOKEN") {
        if saved["POCKYMOE_RELAY_AGENT_TOKEN"].as_str() != Some(token) {
            saved["POCKYMOE_RELAY_AGENT_TOKEN"] = json!(token);
            changed = true;
        }
    }
    if changed {
        write_device_config(config, &saved)?;
        eprintln!("container-run: updated the relay registration from the container environment");
    }
    if let (Some(key), Some(database)) = (
        non_empty(env, "POCKYMOE_ACCOUNT_KEY"),
        saved["POCKYMOE_DATABASE_PATH"].as_str(),
    ) {
        let bound = crate::owner_trust::binding_status(Path::new(database))?;
        let wanted = crate::owner_trust::account_key_id(key).ok();
        if bound["accountKeyId"].as_str() != wanted.as_deref() {
            eprintln!("container-run: POCKYMOE_ACCOUNT_KEY differs from the account this state is bound to; the bound account stays. A new assignee needs a new state volume.");
        }
    }
    Ok(())
}

/// The executable the keeper starts and the Web bundle that belongs to it.
#[derive(Debug, PartialEq)]
struct Choice {
    executable: PathBuf,
    web_dist: PathBuf,
    version: String,
}

fn parts(version: &str) -> Option<(u32, u32, u32)> {
    let version = releases::stable_version(version).ok()?;
    let mut parts = version.split('.').map(|part| part.parse().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

/// `native/current.json` when it names a complete release that is not older
/// than the image's own executable; otherwise the baked one. An image rebuild
/// with a newer runtime therefore wins over an older update, and an older
/// image never downgrades a state volume that a newer release has migrated.
fn choose(baked: Choice, current: Option<Installed>) -> Choice {
    let Some(installed) = current else {
        return baked;
    };
    let usable = installed.executable.is_file()
        && installed.web_dist.join("index.html").is_file()
        && parts(&installed.version)
            .zip(parts(&baked.version))
            .is_some_and(|(installed, baked)| installed >= baked);
    if usable {
        Choice {
            executable: installed.executable,
            web_dist: installed.web_dist,
            version: installed.version,
        }
    } else {
        baked
    }
}

/// What the keeper does while the Supervisor is not running.
#[derive(Debug, PartialEq)]
enum Next {
    Start,
    /// Restart once this long has passed since the exit.
    StartAfter(Duration),
    Wait,
}

fn after_exit(locked: bool, requested: bool, stopped_for: Duration, backoff: Duration) -> Next {
    if requested {
        Next::Start
    } else if locked && stopped_for < UPDATE_HOLD {
        Next::Wait
    } else {
        Next::StartAfter(backoff)
    }
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.min(5)).min(MAX_BACKOFF)
}

fn baked() -> Result<Choice> {
    let executable = std::env::current_exe()?;
    // /opt/pockymoe/bin/pockymoe ships with /opt/pockymoe/web.
    let web_dist = executable
        .parent()
        .and_then(Path::parent)
        .context("Baked executable has no install directory")?
        .join("web");
    Ok(Choice {
        executable,
        web_dist,
        version: env!("CARGO_PKG_VERSION").into(),
    })
}

/// The container's main process. `enroll` is `POCKYMOE_ENROLL_SECRET`, which
/// `main` already removed from this process's environment.
pub async fn container_run(enroll: Option<String>) -> Result<()> {
    if !cfg!(target_os = "linux") {
        bail!("container-run runs only in a Linux container");
    }
    if std::process::id() == 1 {
        eprintln!("container-run: running as PID 1; start the container with an init (compose `init: true`, `docker run --init`) so exited processes are reaped");
    }
    let env: BTreeMap<String, String> = std::env::vars().collect();
    let config = config_path();
    if config.exists() {
        refresh_registration(&config, &env)?;
    } else {
        first_boot(&config, &bootstrap(&env, enroll)?)?;
        eprintln!("container-run: first boot bound this device to its assignee's account key; strict mode is on");
    }
    let database = PathBuf::from(
        read_device_config(&config)?["POCKYMOE_DATABASE_PATH"]
            .as_str()
            .context("Device database path is missing")?,
    );
    keep(&config, &update::update_lock(&database)).await
}

async fn keep(config: &Path, lock: &Path) -> Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let request = service::container_start_request(config);
    let baked = baked()?;
    let mut failures = 0u32;
    loop {
        let choice = choose(
            Choice {
                executable: baked.executable.clone(),
                web_dist: baked.web_dist.clone(),
                version: baked.version.clone(),
            },
            releases::current().ok(),
        );
        // Any start answers an outstanding request.
        let _ = std::fs::remove_file(&request);
        eprintln!(
            "container-run: starting Pockymoe {} ({})",
            choice.version,
            choice.executable.display()
        );
        let mut child = tokio::process::Command::new(&choice.executable)
            .arg("device-run")
            .arg("--config")
            .arg(config)
            .env("POCKYMOE_MANAGED_SERVICE", service::CONTAINER)
            .env("POCKYMOE_WEB_DIST_DIR", &choice.web_dist)
            .env_remove("POCKYMOE_ENROLL_SECRET")
            .env_remove("POCKYMOE_ENROLL")
            .stdin(std::process::Stdio::null())
            .spawn()
            .with_context(|| format!("Start {}", choice.executable.display()))?;
        let pid = child.id().unwrap_or_default();
        let started = Instant::now();
        let status = tokio::select! {
            status = child.wait() => status?,
            _ = terminate.recv() => return stop(child, pid).await,
            _ = interrupt.recv() => return stop(child, pid).await,
        };
        let ran = started.elapsed();
        failures = if ran >= HEALTHY_RUN { 0 } else { failures + 1 };
        eprintln!(
            "container-run: Supervisor {pid} exited ({status}) after {}s",
            ran.as_secs()
        );
        let exited = Instant::now();
        let mut announced = false;
        loop {
            match after_exit(
                lock.exists(),
                request.exists(),
                exited.elapsed(),
                backoff(failures),
            ) {
                Next::Start => break,
                Next::StartAfter(delay) if exited.elapsed() >= delay => break,
                Next::Wait if !announced => {
                    eprintln!("container-run: an update holds the Supervisor; waiting for its start request");
                    announced = true;
                }
                _ => {}
            }
            tokio::select! {
                _ = tokio::time::sleep(POLL) => {}
                _ = terminate.recv() => return Ok(()),
                _ = interrupt.recv() => return Ok(()),
            }
        }
    }
}

/// The container is stopping: stop the Supervisor and exit.
async fn stop(mut child: tokio::process::Child, pid: u32) -> Result<()> {
    if pid != 0 {
        let _ = service::stop(pid);
    }
    if tokio::time::timeout(STOP_GRACE, child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    const ACCOUNT: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEH78G13mrG1ZahtpNKK8z3WQ7gtw2JYkytDwCKEgqtdhnAs-0vQ2aADhPlzdqv_YJA5H6Lp3f_NkwWn9C85rwRg";

    fn secret() -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7u8; 32])
    }
    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
    fn required() -> BTreeMap<String, String> {
        env(&[
            ("POCKYMOE_RELAY_SERVER_URL", "wss://relay.example.test"),
            ("POCKYMOE_RELAY_AGENT_TOKEN", "rcd_synthetic"),
            ("POCKYMOE_ACCOUNT_KEY", ACCOUNT),
        ])
    }

    #[test]
    fn first_boot_requires_the_relay_token_account_key_and_secret() {
        let boot = bootstrap(&required(), Some(secret())).unwrap();
        assert_eq!(boot.relay_origin, "https://relay.example.test");
        assert_eq!(boot.workspace_root, Path::new(WORKSPACE));
        assert_eq!(boot.sandbox_record, None);
        for missing in [
            "POCKYMOE_RELAY_SERVER_URL",
            "POCKYMOE_RELAY_AGENT_TOKEN",
            "POCKYMOE_ACCOUNT_KEY",
        ] {
            let mut env = required();
            env.remove(missing);
            let error = bootstrap(&env, Some(secret())).unwrap_err().to_string();
            assert!(error.contains(missing), "{error}");
        }
        assert!(bootstrap(&required(), None).is_err());
        assert!(bootstrap(&required(), Some("short".into())).is_err());
    }

    #[test]
    fn relay_must_be_an_https_origin_except_on_loopback() {
        assert_eq!(
            relay_origin("https://relay.example.test/").unwrap(),
            "https://relay.example.test"
        );
        assert_eq!(
            relay_origin("ws://127.0.0.1:9000").unwrap(),
            "http://127.0.0.1:9000"
        );
        for invalid in [
            "http://relay.example.test",
            "ws://relay.example.test",
            "https://relay.example.test/path",
            "https://user:pw@relay.example.test",
            "ftp://relay.example.test",
        ] {
            assert!(relay_origin(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn the_sandbox_record_must_be_base64url_json() {
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"sandboxId":"sbx_1","revision":1}"#);
        let mut env = required();
        env.insert("POCKYMOE_SANDBOX_RECORD".into(), encoded);
        let boot = bootstrap(&env, Some(secret())).unwrap();
        assert_eq!(boot.sandbox_record.unwrap()["sandboxId"], "sbx_1");
        env.insert("POCKYMOE_SANDBOX_RECORD".into(), "not json".into());
        assert!(bootstrap(&env, Some(secret())).is_err());
    }

    fn release(root: &Path, version: &str, complete: bool) -> Installed {
        let dir = root.join(version);
        std::fs::create_dir_all(dir.join("web")).unwrap();
        std::fs::write(dir.join("remote-codex"), "binary").unwrap();
        if complete {
            std::fs::write(dir.join("web/index.html"), "<html></html>").unwrap();
        }
        Installed {
            version: version.into(),
            executable: dir.join("remote-codex"),
            web_dist: dir.join("web"),
        }
    }

    #[test]
    fn the_keeper_starts_an_installed_release_unless_it_is_older_or_incomplete() {
        let root = tempfile::tempdir().unwrap();
        let baked = || Choice {
            executable: "/opt/pockymoe/bin/pockymoe".into(),
            web_dist: "/opt/pockymoe/web".into(),
            version: "1.2.3".into(),
        };
        assert_eq!(choose(baked(), None), baked());
        for (version, complete, wins) in [
            ("1.2.4", true, true),
            ("1.10.0", true, true),
            ("1.2.3", true, true),
            ("1.2.2", true, false),
            ("1.3.0", false, false),
        ] {
            let installed = release(root.path(), version, complete);
            let chosen = choose(baked(), Some(installed.clone()));
            if wins {
                assert_eq!(chosen.executable, installed.executable, "{version}");
                assert_eq!(chosen.web_dist, installed.web_dist);
            } else {
                assert_eq!(chosen, baked(), "{version}");
            }
        }
        let mut missing = release(root.path(), "2.0.0", true);
        missing.executable = root.path().join("gone");
        assert_eq!(choose(baked(), Some(missing)), baked());
    }

    #[test]
    fn an_update_holds_the_restart_until_its_worker_asks_for_a_start() {
        let soon = Duration::from_secs(2);
        assert_eq!(after_exit(true, false, soon, backoff(0)), Next::Wait);
        assert_eq!(after_exit(true, true, soon, backoff(0)), Next::Start);
        assert_eq!(after_exit(false, true, soon, backoff(3)), Next::Start);
        // A worker that never asks does not keep the device down for good.
        assert_eq!(
            after_exit(true, false, UPDATE_HOLD, backoff(0)),
            Next::StartAfter(Duration::from_secs(1))
        );
        assert_eq!(
            after_exit(false, false, soon, backoff(2)),
            Next::StartAfter(Duration::from_secs(4))
        );
        assert_eq!(backoff(9), MAX_BACKOFF);
    }

    #[test]
    fn first_boot_binds_before_it_writes_the_configuration_and_keeps_the_record() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".remote-codex/relay-supervisor.json");
        let encoded =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"sandboxId":"sbx_1"}"#);
        let mut values = required();
        values.insert("POCKYMOE_SANDBOX_RECORD".into(), encoded);
        values.insert(
            "POCKYMOE_WORKSPACE_ROOT".into(),
            home.path().join("work").to_string_lossy().into_owned(),
        );
        first_boot(&config, &bootstrap(&values, Some(secret())).unwrap()).unwrap();
        let saved = read_device_config(&config).unwrap();
        assert_eq!(
            saved["POCKYMOE_RELAY_SERVER_URL"],
            "wss://relay.example.test"
        );
        assert_eq!(saved["POCKYMOE_RELAY_SUPERVISOR_PORT"], "8787");
        assert!(home.path().join("work").is_dir());
        let database = PathBuf::from(saved["POCKYMOE_DATABASE_PATH"].as_str().unwrap());
        assert!(database.starts_with(home.path()));
        let status = crate::owner_trust::binding_status(&database).unwrap();
        assert_eq!(status["bound"], true);
        assert_eq!(status["strict"], true);
        let kept: Value = read(&pending_sandbox_record(&config)).unwrap();
        assert_eq!(kept["record"]["sandboxId"], "sbx_1");

        // A rotated token in the environment reaches the saved configuration.
        let mut later = required();
        later.insert("POCKYMOE_RELAY_AGENT_TOKEN".into(), "rcd_rotated".into());
        refresh_registration(&config, &later).unwrap();
        assert_eq!(
            read_device_config(&config).unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
            "rcd_rotated"
        );
    }
}
