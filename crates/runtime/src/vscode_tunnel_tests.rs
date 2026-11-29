use super::*;

fn supervisor(dir: &Path) -> Arc<Supervisor> {
    let config = crate::RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.into(),
        database_url: dir.join("db.sqlite"),
        app_name: "test".into(),
        app_version: "test".into(),
        environment: "test".into(),
        auth_required: false,
        admin_username: None,
        admin_password: None,
        session_secret: None,
        relay_server_url: None,
        web_origin: None,
        relay_agent_token: None,
        enabled_providers: vec![],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    };
    let db = crate::db::Database::open(&config.database_url).unwrap();
    Arc::new(Supervisor::new(config, db, vec![]))
}

#[test]
fn each_platform_downloads_microsofts_cli_build_for_it() {
    for (os, arch, build) in [
        ("linux", "x86_64", "cli-alpine-x64"),
        ("linux", "aarch64", "cli-alpine-arm64"),
        ("linux", "arm", "cli-linux-armhf"),
        ("macos", "x86_64", "cli-darwin-x64"),
        ("macos", "aarch64", "cli-darwin-arm64"),
        ("windows", "x86_64", "cli-win32-x64"),
        ("windows", "aarch64", "cli-win32-arm64"),
    ] {
        assert_eq!(platform(os, arch), Some(build), "{os} {arch}");
    }
    assert_eq!(platform("freebsd", "x86_64"), None);
    assert_eq!(
        release_url("cli-alpine-x64"),
        "https://update.code.visualstudio.com/api/update/cli-alpine-x64/stable/latest"
    );
    assert!(zipped("cli-darwin-arm64") && zipped("cli-win32-x64"));
    assert!(!zipped("cli-alpine-x64") && !zipped("cli-linux-armhf"));
    assert_eq!(executable_name("cli-win32-arm64"), "code.exe");
    assert_eq!(executable_name("cli-darwin-x64"), "code");
}

#[test]
fn the_tunnel_and_its_sign_in_run_with_the_terms_accepted_and_their_own_data_dir() {
    let dir = Path::new("/data/vscode-tunnel/cli-data");
    assert_eq!(
        tunnel_args("mac-1a2b3c", dir),
        [
            "tunnel",
            "--accept-server-license-terms",
            "--name",
            "mac-1a2b3c",
            "--cli-data-dir",
            "/data/vscode-tunnel/cli-data"
        ]
    );
    assert_eq!(
        login_args("github", dir),
        [
            "tunnel",
            "user",
            "login",
            "--provider",
            "github",
            "--cli-data-dir",
            "/data/vscode-tunnel/cli-data"
        ]
    );
    assert_eq!(provider("github"), Some("github"));
    assert_eq!(provider("microsoft"), Some("microsoft"));
    assert_eq!(provider("github --access-token x"), None);
    assert_eq!(
        tunnel_url("mac-1a2b3c"),
        "https://vscode.dev/tunnel/mac-1a2b3c"
    );
}

#[test]
fn only_a_checked_https_download_from_microsoft_is_accepted() {
    let release = |url: &str, sha: &str| Release {
        url: url.into(),
        product_version: "1.148.0".into(),
        sha256hash: sha.into(),
    };
    let sha = "2B31F4889230C5A70EEBA92FF94C90A448C6C20F831C6AA542C89423B25496AE";
    let ok = checked_release(release(
        "https://vscode.download.prss.microsoft.com/dbazure/download/stable/661626d0/vscode_cli_alpine_x64_cli.tar.gz",
        sha,
    ))
    .unwrap();
    assert_eq!(ok.sha256hash, sha.to_ascii_lowercase());
    for url in [
        "http://vscode.download.prss.microsoft.com/x.tar.gz",
        "https://example.com/x.tar.gz",
        "https://microsoft.com.example.com/x.tar.gz",
        "not a url",
    ] {
        assert!(checked_release(release(url, sha)).is_err(), "{url}");
    }
    assert!(checked_release(release("https://update.code.visualstudio.com/x", "abc")).is_err());
}

#[test]
fn the_machine_name_is_stable_short_and_valid() {
    let name = tunnel_name(
        "Alwyn's MacBook Pro.local",
        "/home/a/.remote-codex/vscode-tunnel",
    );
    assert_eq!(
        name,
        tunnel_name(
            "Alwyn's MacBook Pro.local",
            "/home/a/.remote-codex/vscode-tunnel"
        )
    );
    assert!(name.len() <= 20, "{name}");
    assert!(name.starts_with("alwyn-s-macbo-"), "{name}");
    assert!(
        name.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
        "{name}"
    );
    assert_ne!(name, tunnel_name("Alwyn's MacBook Pro.local", "/other"));
    let empty = tunnel_name("—", "x");
    assert!(
        empty.starts_with("pockymoe-") && empty.len() == 15,
        "{empty}"
    );
}

#[test]
fn the_tunnel_output_says_when_it_runs_and_when_it_wants_a_sign_in() {
    assert_eq!(
        classify("Open this link in your browser https://vscode.dev/tunnel/mac-1a2b3c/home/alwyn"),
        Some(LineEvent::Running("mac-1a2b3c".into()))
    );
    assert_eq!(
        classify("To grant access to the server, please log into https://github.com/login/device and use code 1EF3-7B23"),
        Some(LineEvent::NeedsSignIn)
    );
    assert_eq!(classify("* Visual Studio Code Server"), None);
    assert_eq!(
        classify("[2026-11-29 20:51:09] info Using GitHub for authentication"),
        None
    );
}

#[cfg(unix)]
const FAKE_CLI: &str = r#"#!/bin/sh
root="$(cd "$(dirname "$0")/.." && pwd)"
echo "$*" >> "$root/calls"
case "$1 $2 $3" in
  "--version  ") echo "code 1.148.0 (commit 661626d0)"; exit 0 ;;
  "tunnel user show") if [ -f "$root/signed-in" ]; then echo "Logged in with provider github"; exit 0; else echo "not logged in"; exit 1; fi ;;
  "tunnel user logout") rm -f "$root/signed-in"; exit 0 ;;
  "tunnel kill --cli-data-dir") exit 0 ;;
  "tunnel unregister --cli-data-dir") exit 0 ;;
esac
if [ "$1" = "tunnel" ] && [ "$2" = "--accept-server-license-terms" ]; then
  echo "* By using the software, you agree to the Visual Studio Code Server License Terms"
  case "$(cat "$root/mode" 2>/dev/null)" in
    login) echo "To grant access to the server, please log into https://github.com/login/device and use code 1EF3-7B23"; exec sleep 300 ;;
    exit) echo "boom"; exit 3 ;;
    hang) exec sleep 300 ;;
  esac
  echo "Open this link in your browser https://vscode.dev/tunnel/$4/home"
  exec sleep 300
fi
echo "unexpected: $*" >&2
exit 9
"#;

#[cfg(unix)]
fn install_fake(state: &Supervisor) -> Paths {
    use std::os::unix::fs::PermissionsExt;
    let paths = Paths::for_supervisor(state);
    std::fs::create_dir_all(paths.executable().parent().unwrap()).unwrap();
    std::fs::write(paths.executable(), FAKE_CLI).unwrap();
    std::fs::set_permissions(paths.executable(), std::fs::Permissions::from_mode(0o755)).unwrap();
    update_stored(&paths, |stored| {
        stored.license_accepted_at = Some("2026-11-29T00:00:00Z".into());
        stored.installed = Some(Installed {
            version: "1.148.0".into(),
            sha256: "0".repeat(64),
            platform: "cli-alpine-x64".into(),
            source_url: "https://vscode.download.prss.microsoft.com/x".into(),
            installed_at: "2026-11-29T00:00:00Z".into(),
        });
    })
    .unwrap();
    paths
}

async fn wait_for(state: &Supervisor, label: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let value = status(state).await;
        if value["state"] == label {
            return value;
        }
        assert!(Instant::now() < deadline, "never reached {label}: {value}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_tunnel_moves_from_not_installed_to_running_and_back_to_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let state = supervisor(dir.path());
    let value = status(&state).await;
    assert_eq!(value["state"], "notInstalled", "{value}");
    assert_eq!(value["licenseUrl"], LICENSE_URL);
    assert!(start(state.clone()).await.is_err(), "nothing to start");
    assert!(sign_in_program(&state, "github").is_err());

    let paths = install_fake(&state);
    let value = status(&state).await;
    assert_eq!(value["state"], "signedOut", "{value}");
    assert_eq!(value["installed"]["version"], "1.148.0");
    let error = start(state.clone()).await.unwrap_err().to_string();
    assert!(error.contains("Sign in"), "{error}");
    let (program, args) = sign_in_program(&state, "microsoft").unwrap();
    assert_eq!(program, paths.executable().to_string_lossy());
    assert_eq!(
        args[..5],
        ["tunnel", "user", "login", "--provider", "microsoft"]
    );

    std::fs::write(paths.root.join("signed-in"), "").unwrap();
    after_sign_in(state.clone()).await;
    assert_eq!(state.management_jobs.lock().unwrap()[JOB]["signedIn"], true);
    let value = status(&state).await;
    assert_eq!(value["state"], "stopped", "{value}");
    assert_eq!(value["account"], "github");
    assert_eq!(value["enabled"], false);

    start(state.clone()).await.unwrap();
    let value = wait_for(&state, "running").await;
    let name = value["name"].as_str().unwrap().to_string();
    assert_eq!(value["url"], format!("https://vscode.dev/tunnel/{name}"));
    assert_eq!(value["enabled"], true);
    assert_eq!(load(&paths).name.as_deref(), Some(name.as_str()));
    let calls = std::fs::read_to_string(paths.root.join("calls")).unwrap();
    assert!(
        calls.contains(&format!(
            "tunnel --accept-server-license-terms --name {name} --cli-data-dir {}",
            paths.cli_data().display()
        )),
        "{calls}"
    );
    assert!(
        calls.contains("tunnel kill --cli-data-dir"),
        "a stale tunnel is ended first: {calls}"
    );

    stop(&state).await.unwrap();
    let value = status(&state).await;
    assert_eq!(value["state"], "stopped", "{value}");
    assert_eq!(value["enabled"], false);
    assert_eq!(value["url"], Value::Null);
    // The same name comes back.
    start(state.clone()).await.unwrap();
    assert_eq!(wait_for(&state, "running").await["name"], name.as_str());
    stop(&state).await.unwrap();

    sign_out(&state).await.unwrap();
    assert_eq!(status(&state).await["state"], "signedOut");
    uninstall(&state).await.unwrap();
    assert!(!paths.root.exists());
    assert_eq!(status(&state).await["state"], "notInstalled");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_tunnel_that_asks_for_a_sign_in_or_exits_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let state = supervisor(dir.path());
    let paths = install_fake(&state);
    std::fs::write(paths.root.join("signed-in"), "").unwrap();

    // A sign-in that ended: the CLI prints a device code nobody would read.
    std::fs::write(paths.root.join("mode"), "login").unwrap();
    start(state.clone()).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while state.vscode_tunnel.phase() != Phase::SignedOut {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            state.vscode_tunnel.phase()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    std::fs::write(paths.root.join("mode"), "exit").unwrap();
    start(state.clone()).await.unwrap();
    let value = wait_for(&state, "error").await;
    assert!(value["error"].as_str().unwrap().contains("boom"), "{value}");
    // Still on: it was not stopped by the owner.
    assert_eq!(value["enabled"], true);

    std::fs::write(paths.root.join("mode"), "hang").unwrap();
    start(state.clone()).await.unwrap();
    let value = wait_for(&state, "error").await;
    assert!(
        value["error"].as_str().unwrap().contains("did not connect"),
        "{value}"
    );
    stop(&state).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_supervisor_starts_a_tunnel_the_owner_left_on() {
    let dir = tempfile::tempdir().unwrap();
    let state = supervisor(dir.path());
    let paths = install_fake(&state);
    std::fs::write(paths.root.join("signed-in"), "").unwrap();
    spawn_autostart(state.clone());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        status(&state).await["state"],
        "stopped",
        "not enabled: not started"
    );
    update_stored(&paths, |stored| stored.enabled = true).unwrap();
    spawn_autostart(state.clone());
    wait_for(&state, "running").await;
    stop(&state).await.unwrap();
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_checked_archive_installs_its_executable_and_records_version_and_checksum() {
    let dir = tempfile::tempdir().unwrap();
    let state = supervisor(dir.path());
    let source = dir.path().join("source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("code"), FAKE_CLI).unwrap();
    std::fs::write(source.join("extra"), "not taken").unwrap();
    let archive = dir.path().join("cli.tar.gz");
    let out = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&source)
        .args(["code", "extra"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let release = Release {
        url: "https://vscode.download.prss.microsoft.com/x/vscode_cli_alpine_x64_cli.tar.gz".into(),
        product_version: "1.148.0".into(),
        sha256hash: hex::encode(Sha256::digest(std::fs::read(&archive).unwrap())),
    };
    let stage = tempfile::tempdir().unwrap();
    update_stored(&Paths::for_supervisor(&state), |stored| {
        stored.license_accepted_at = Some("2026-11-29T00:00:00Z".into());
    })
    .unwrap();
    let found = install_archive(&state, "cli-alpine-x64", &release, &archive, stage.path())
        .await
        .unwrap();
    assert_eq!(found.version, "1.148.0");
    assert_eq!(found.sha256, release.sha256hash);
    let paths = Paths::for_supervisor(&state);
    assert!(paths.executable().is_file());
    assert!(!paths.root.join("bin/extra").exists());
    let value = status(&state).await;
    assert_eq!(
        value["installed"]["sha256"],
        release.sha256hash.as_str(),
        "{value}"
    );
    assert_eq!(value["installed"]["sourceUrl"], release.url.as_str());

    // A build that reports another version is refused.
    let wrong = Release {
        product_version: "1.149.0".into(),
        ..release
    };
    let stage = tempfile::tempdir().unwrap();
    assert!(
        install_archive(&state, "cli-alpine-x64", &wrong, &archive, stage.path())
            .await
            .is_err()
    );
}

#[test]
fn a_zip_build_gives_up_only_its_executable() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("cli.zip");
    {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("../evil", options).unwrap();
        zip.write_all(b"no").unwrap();
        zip.start_file("code.exe", options).unwrap();
        zip.write_all(b"MZ").unwrap();
        zip.finish().unwrap();
    }
    let into = dir.path().join("out");
    std::fs::create_dir_all(&into).unwrap();
    let path = extract("cli-win32-x64", &archive, &into).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"MZ");
    assert!(
        extract("cli-darwin-arm64", &archive, &into).is_err(),
        "no `code` in it"
    );
    assert!(!dir.path().join("evil").exists());
}

#[tokio::test]
async fn installing_needs_the_owner_to_accept_microsofts_terms() {
    let dir = tempfile::tempdir().unwrap();
    let state = supervisor(dir.path());
    if this_platform().is_none() {
        return;
    }
    let error = begin_install(state.clone(), false).unwrap_err().to_string();
    assert!(error.contains("License Terms"), "{error}");
    assert!(load(&Paths::for_supervisor(&state))
        .license_accepted_at
        .is_none());
    assert!(!state.management_jobs.lock().unwrap().contains_key(JOB));
}

/// Against Microsoft's real CLI, without any account: install it from
/// Microsoft, check its SHA-256, and start `code tunnel` far enough to ask for
/// a sign-in. Run on request only (network, Microsoft and GitHub):
/// `cargo test -p pockymoe-runtime --lib vscode_tunnel::tests::real_cli -- --ignored`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn real_cli_installs_and_asks_for_a_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let state = supervisor(dir.path());
    begin_install(state.clone(), true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(300);
    let job = loop {
        let job = state.management_jobs.lock().unwrap()[JOB].clone();
        if job["state"] != "running" {
            break job;
        }
        assert!(Instant::now() < deadline, "install timed out");
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(job["state"], "completed", "{job}");
    let release: Release = reqwest::get(release_url(this_platform().unwrap()))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        job["sha256"],
        release.sha256hash.to_ascii_lowercase(),
        "{job}"
    );
    let value = status(&state).await;
    eprintln!("status after install: {value:#}");
    assert_eq!(value["state"], "signedOut", "{value}");
    assert!(load(&Paths::for_supervisor(&state))
        .license_accepted_at
        .is_some());
    assert!(start(state.clone()).await.is_err(), "not signed in");

    // The sign-in command prints GitHub's device-code page.
    let paths = Paths::for_supervisor(&state);
    let (program, args) = sign_in_program(&state, "github").unwrap();
    let mut login = command(Path::new(&program), &args);
    login
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = login.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = tokio::time::timeout(Duration::from_secs(60), async {
        while let Ok(Some(line)) = lines.next_line().await {
            eprintln!("login: {line}");
            if line.contains("https://github.com/login/device") {
                return line;
            }
        }
        String::new()
    })
    .await
    .unwrap();
    assert!(line.contains("use code"), "{line:?}");
    child.kill().await.unwrap();

    // The tunnel itself, unsigned: it asks for a sign-in, and is stopped.
    let name = tunnel_name(&hostname_text(), &paths.root.to_string_lossy());
    spawn_child(&state, &paths, &name).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while state.vscode_tunnel.phase() != Phase::SignedOut {
        assert!(
            Instant::now() < deadline,
            "{:?}",
            state.vscode_tunnel.phase()
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let log = state
        .vscode_tunnel
        .inner
        .lock()
        .unwrap()
        .log
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    eprintln!("tunnel output: {log:#?}");
    assert!(
        log.iter()
            .any(|line| line.contains("aka.ms/vscode-server-license")),
        "{log:?}"
    );
    assert_eq!(status(&state).await["state"], "signedOut");
}
