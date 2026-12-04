use super::{
    releases::{self, version_parts},
    service, setup, *,
};
use anyhow::{bail, ensure};
use pockymoe_runtime::{RestartStrategy, Supervisor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

mod host_managed;
mod lock;
pub(crate) use host_managed::{complete_host_managed_startup, host_managed_pending};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContextData {
    #[serde(default)]
    restart_strategy: RestartStrategy,
    #[serde(default)]
    launch_executable: PathBuf,
    #[serde(default)]
    process_started_at: String,
    running_version: String,
    pid: u32,
    executable: PathBuf,
    database: PathBuf,
    port: u16,
    host: String,
    relay: bool,
    /// Started from a device configuration (`device-run --config`): a relay
    /// device or a local-mode install with its own service.
    #[serde(default)]
    device: bool,
    config: PathBuf,
    manager: Option<String>,
    environment: BTreeMap<String, String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    context: ContextData,
    version: String,
    restart: bool,
    directory: PathBuf,
    status_file: PathBuf,
    lock: PathBuf,
    /// Matches the lock's owner record and every status this job writes.
    #[serde(default)]
    job_id: String,
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn active(job: &Value) -> bool {
    matches!(
        job["phase"].as_str(),
        Some("scheduled" | "preparing" | "installing" | "restarting" | "verifying")
    )
}
fn status_path(context: &ContextData) -> PathBuf {
    status_path_for(&context.database)
}
fn status_path_for(database: &Path) -> PathBuf {
    database
        .parent()
        .unwrap_or(Path::new("."))
        .join("updates/supervisor-update.json")
}
fn lock_path(context: &ContextData) -> PathBuf {
    update_lock(&context.database)
}
/// The lock an update job holds from scheduling until its worker exits.
pub(super) fn update_lock(database: &Path) -> PathBuf {
    status_path_for(database).with_file_name("supervisor-update.lock")
}
fn job(context: &ContextData) -> Value {
    let file = status_path(context);
    let mut job = read::<Value>(&file).unwrap_or(Value::Null);
    let scheduled_stale = job["phase"] == "scheduled"
        && now().saturating_sub(job["updatedAt"].as_u64().unwrap_or(0)) > 30_000;
    let stopped = job["workerPid"]
        .as_u64()
        .is_some_and(|p| !service::alive(p as u32));
    if active(&job) && job["restartStrategy"] != "host-managed" && (scheduled_stale || stopped) {
        job["phase"] = json!("failed");
        job["error"] = json!("The independent native update worker stopped unexpectedly. Check its log before retrying.");
        let _ = write(&file, &job);
        lock::release(
            &lock_path(context),
            job["jobId"].as_str().unwrap_or_default(),
        );
    }
    job
}
/// The last update job when no update is running, paused or awaiting its
/// host-managed verification; `None` means disk cleanup must wait.
pub(super) fn idle_job(state: &Supervisor) -> Option<Value> {
    let context = context(state).ok()?;
    let job = job(&context);
    let busy = active(&job) || job["recoveryDeferred"] == true || lock_path(&context).exists();
    (!busy).then_some(job)
}
/// This Supervisor's update journal directory, beside its database.
pub(super) fn updates_dir(state: &Supervisor) -> Option<PathBuf> {
    let context = context(state).ok()?;
    context
        .database
        .is_absolute()
        .then(|| status_path(&context).parent().map(Path::to_path_buf))
        .flatten()
}
fn context(state: &Supervisor) -> Result<ContextData> {
    Ok(ContextData {
        restart_strategy: state.config.supervisor_restart_strategy,
        launch_executable: std::env::args_os().next().unwrap_or_default().into(),
        process_started_at: state.started_at.clone(),
        running_version: env!("CARGO_PKG_VERSION").into(),
        pid: std::process::id(),
        executable: std::env::current_exe()?,
        database: state.config.database_url.clone(),
        port: state.config.port,
        host: state.config.host.clone(),
        relay: state.config.mode == pockymoe_protocol::Mode::Relay,
        device: std::env::var_os("POCKYMOE_RELAY_SUPERVISOR_CONFIG").is_some(),
        config: config_path(),
        manager: std::env::var("POCKYMOE_MANAGED_SERVICE").ok(),
        environment: std::env::vars().collect(),
    })
}
fn compatible_context() -> Result<ContextData> {
    let value = |key: &str| {
        std::env::var(key).with_context(|| format!("Missing maintenance context {key}"))
    };
    Ok(ContextData {
        restart_strategy: std::env::var("POCKYMOE_SUPERVISOR_RESTART_STRATEGY")
            .unwrap_or_default()
            .parse()?,
        launch_executable: std::env::args_os().next().unwrap_or_default().into(),
        process_started_at: String::new(),
        running_version: value("POCKYMOE_UPDATE_RUNNING_VERSION")?,
        pid: value("POCKYMOE_UPDATE_PID")?.parse()?,
        executable: value("POCKYMOE_UPDATE_EXECUTABLE")?.into(),
        database: value("POCKYMOE_UPDATE_DATABASE")?.into(),
        port: value("POCKYMOE_UPDATE_PORT")?.parse()?,
        host: value("POCKYMOE_UPDATE_HOST")?,
        relay: value("POCKYMOE_UPDATE_MODE")? == "relay",
        device: std::env::var_os("POCKYMOE_RELAY_SUPERVISOR_CONFIG").is_some(),
        config: config_path(),
        manager: std::env::var("POCKYMOE_MANAGED_SERVICE").ok(),
        environment: std::env::vars().collect(),
    })
}
async fn action(context: ContextData, action: &str) -> Result<Value> {
    let current = releases::current().ok();
    let installed = current
        .as_ref()
        .map(|i| i.version.as_str())
        .unwrap_or(&context.running_version);
    // A container keeper runs its image's baked executable until an update
    // installs a release on the state volume; both are managed runtimes.
    let container = context.manager.as_deref() == Some(service::CONTAINER);
    let release_binary = container
        || current
            .as_ref()
            .is_some_and(|i| i.executable == context.executable)
        || std::env::current_exe()?.starts_with(install_root());
    // The last npm release runs this binary from the retired npm launcher.
    // Its Update moves the device to the native GitHub runtime; Device
    // Manager devices keep their bootstrap and migrate through setup.ps1.
    let npm_launcher = !release_binary && npm_launched(&context.environment);
    let device_manager = context
        .environment
        .contains_key("POCKYMOE_WINDOWS_DEVICE_MANAGER");
    let migrate = npm_launcher && !device_manager;
    let allowed = (release_binary || migrate) && context.database.is_absolute();
    let mut base = json!({"runningVersion":context.running_version,"installedVersion":installed,"canUpdate":allowed,"canRestart":allowed && !migrate,"manager":if migrate {"npm"} else {"github-release"},"nativeMigration":migrate,"path":context.executable,"job":job(&context),"releaseUrl":releases::REPO});
    host_managed::add_restart_status(&context, &mut base);
    if migrate && context.restart_strategy == RestartStrategy::HostManaged {
        base["canUpdate"] = json!(false);
        base["reason"] = json!("Host-managed updates require a native installation and a stable native launch command. Run the GitHub setup command first.");
        return Ok(base);
    }
    if !allowed {
        base["reason"] = json!(if npm_launcher && device_manager {
            "This Windows Device Manager device runs the retired npm package. Run the Windows setup command from the Devices page to move it to the native GitHub runtime."
        } else {
            "This is a source or unmanaged executable. Run the GitHub setup command to install a managed native runtime."
        });
        return Ok(base);
    }
    if migrate {
        base["reason"] = json!("This device still runs from the retired npm package. Update installs the native GitHub runtime and moves its service to it.");
        ensure!(
            action != "restart",
            "Update this device to the native runtime before restarting it"
        );
    }
    if container && action != "restart" && force_image_runtime() {
        base["canUpdate"] = json!(false);
        base["reason"] = json!("The sandbox's administrator pinned it to its image's runtime (POCKYMOE_SANDBOX_FORCE_IMAGE_RUNTIME). Rebuild it with a newer image instead.");
        if action == "launch" {
            bail!("Updates are off while the sandbox runs its image's runtime");
        }
        return Ok(base);
    }
    if action == "status" {
        return Ok(base);
    }
    let version = if action == "restart" {
        context.running_version.clone()
    } else {
        // GitHub latest may have no build for this platform (Windows is built
        // only on request); `latestVersion` is then the newest release that
        // has one, or the running version when none is newer.
        let available = releases::available().await?;
        let (version, note) = releases::offer(
            &available,
            &context.running_version,
            releases::platform_label(),
        )?;
        base["githubLatestVersion"] = json!(available.latest);
        if let Some(note) = note.filter(|_| base["reason"].is_null()) {
            base["reason"] = json!(note);
        }
        version
    };
    base["latestVersion"] = json!(version);
    if action != "restart" && version_parts(&version)? < version_parts(&context.running_version)? {
        base["canUpdate"] = json!(false);
        base["reason"] = json!(
            "The installed runtime is newer than GitHub latest; automatic downgrade is disabled."
        );
        return Ok(base);
    }
    if action == "check" {
        return Ok(base);
    }
    ensure!(
        matches!(action, "launch" | "restart"),
        "Unknown native maintenance action"
    );
    if action != "restart" && !migrate && version == context.running_version && version == installed
    {
        return Ok(base);
    }
    ensure!(!active(&base["job"]), "A native update is already running");
    let status_file = status_path(&context);
    private_dir(status_file.parent().unwrap())?;
    let lock = lock_path(&context);
    let job_id = lock::acquire(&lock, &status_file)?;
    let failed_status = status_file.clone();
    let result = async {
        let directory = status_file
            .parent()
            .unwrap()
            .join(format!("supervisor-{}", uuid::Uuid::new_v4()));
        private_dir(&directory)?;
        let plan = Plan {
            context,
            version: version.clone(),
            restart: action == "restart",
            directory: directory.clone(),
            status_file,
            lock: lock.clone(),
            job_id: job_id.clone(),
        };
        if plan.context.restart_strategy == RestartStrategy::HostManaged {
            base["job"] = host_managed::prepare_handoff(&plan).await?;
            return Ok(base);
        }
        let worker = directory.join(binary_name());
        std::fs::copy(std::env::current_exe()?, &worker)?;
        executable(&worker)?;
        let plan_file = directory.join("plan.json");
        write(&plan_file, &plan)?;
        let scheduled = json!({"phase":"scheduled","action":if plan.restart {"restart"} else {"update"},"targetVersion":version,"jobId":plan.job_id,"updatedAt":now(),"logPath":directory.join("update.log")});
        write(&plan.status_file, &scheduled)?;
        service::independent(
            &worker,
            &[
                "internal-update".into(),
                "--plan".into(),
                plan_file.to_string_lossy().into_owned(),
            ],
            &BTreeMap::new(),
            &directory.join("update.log"),
        )?;
        base["job"] = scheduled;
        Ok(base)
    }.await;
    if let Err(error) = &result {
        let _ = write(
            &failed_status,
            &json!({"phase":"failed","error":format!("{error:#}"),"jobId":job_id,"updatedAt":now()}),
        );
        lock::release(&lock, &job_id);
    }
    result
}
/// Set by the sandbox's administrator to run the image's executable even
/// when an update installed a release on the state volume (docs/sandboxes.md).
pub(super) fn force_image_runtime() -> bool {
    std::env::var("POCKYMOE_SANDBOX_FORCE_IMAGE_RUNTIME").as_deref() == Ok("1")
}
fn npm_launched(environment: &BTreeMap<String, String>) -> bool {
    environment
        .get("POCKYMOE_LAUNCHER_PATH")
        .and_then(|path| Path::new(path).file_name()?.to_str())
        == Some("remote-codex.mjs")
}
pub async fn updater(state: &Supervisor, action_name: &str) -> Result<Value> {
    action(context(state)?, action_name).await
}
pub async fn maintenance_cli(action_name: &str) -> Result<Value> {
    action(compatible_context()?, action_name).await
}
fn set_status(plan: &Plan, phase: &str, extra: Value) -> Result<()> {
    let mut status = json!({"phase":phase,"action":if plan.restart {"restart"} else {"update"},"targetVersion":plan.version,"jobId":plan.job_id,"runningVersion":plan.context.running_version,"workerPid":std::process::id(),"updatedAt":now(),"logPath":plan.directory.join("update.log")});
    status["restartStrategy"] = json!(plan.context.restart_strategy);
    if plan.context.restart_strategy == RestartStrategy::HostManaged {
        status.as_object_mut().unwrap().remove("workerPid");
        status.as_object_mut().unwrap().remove("logPath");
        status["previousProcessId"] = json!(plan.context.pid);
        status["previousProcessStartedAt"] = json!(plan.context.process_started_at);
    }
    for (key, value) in extra.as_object().unwrap() {
        status[key] = value.clone();
    }
    write(&plan.status_file, &status)
}
async fn verify(plan: &Plan) -> Result<Value> {
    for _ in 0..90 {
        if let Some(health) = setup::health(plan.context.port, &plan.context.host).await {
            if health["status"] == "ok"
                && health["runningVersion"] == plan.version
                && health["processId"].as_u64() != Some(plan.context.pid as u64)
                && (!plan.context.relay || health["relayConnected"] == true)
            {
                return Ok(health);
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("Updated Supervisor did not become healthy and reconnect. Check the service log.")
}
struct WorkerCleanup {
    plan: PathBuf,
    lock: PathBuf,
    job_id: String,
}
impl Drop for WorkerCleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.plan);
        lock::release(&self.lock, &self.job_id);
    }
}
pub async fn run_worker(path: PathBuf) -> Result<()> {
    let plan: Plan = read(&path)?;
    ensure!(
        plan.context.restart_strategy == RestartStrategy::ExternalUpdater,
        "Host-managed restarts must not launch an independent worker"
    );
    ensure!(
        path.parent() == Some(plan.directory.as_path()) && plan.context.database.is_absolute(),
        "Invalid update plan"
    );
    let _cleanup = WorkerCleanup {
        plan: path.clone(),
        lock: plan.lock.clone(),
        job_id: plan.job_id.clone(),
    };
    let previous = releases::current().ok();
    let mut stopped = false;
    let mut activated = false;
    let mut started = false;
    let result = async {
        set_status(&plan, "preparing", json!({}))?;
        let original = setup::health(plan.context.port, &plan.context.host)
            .await
            .context("Original Supervisor is unavailable")?;
        ensure!(
            original["processId"].as_u64() == Some(plan.context.pid as u64),
            "The running Supervisor changed"
        );
        let tmux = service::capture_tmux(plan.context.pid, &plan.context.environment)?;
        let container = plan.context.manager.as_deref() == Some(service::CONTAINER);
        // A container keeper restarts whatever it runs (possibly the image's
        // own executable, outside `native/`); nothing is activated.
        let candidate = if plan.restart && container {
            None
        } else if plan.restart {
            Some(
                previous
                    .clone()
                    .filter(|i| i.version == plan.version)
                    .context("Native installation is not available for restart")?,
            )
        } else {
            set_status(&plan, "installing", json!({}))?;
            Some(releases::install(&plan.version, None).await?)
        };
        set_status(&plan, "restarting", json!({}))?;
        let original = setup::health(plan.context.port, &plan.context.host)
            .await
            .context("Original Supervisor is unavailable")?;
        ensure!(
            original["processId"].as_u64() == Some(plan.context.pid as u64)
                && original["activeTurnCount"].as_u64().unwrap_or(1) == 0,
            "Supervisor changed or a turn started during update preparation"
        );
        // A container keeper holds a stopped Supervisor while this job's lock
        // exists, so stopping it by PID does not race with a keeper restart.
        match plan.context.manager.as_deref() {
            Some(manager) if manager != service::CONTAINER => {
                service::manage(manager, "stop", &plan.context.config)?
            }
            _ => service::stop(plan.context.pid)?,
        }
        stopped = true;
        for _ in 0..60 {
            if !service::alive(plan.context.pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if plan.context.manager.is_some() && service::alive(plan.context.pid) {
            // An older update may have started it outside its service.
            service::stop(plan.context.pid)?;
            for _ in 0..30 {
                if !service::alive(plan.context.pid) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        ensure!(
            !service::alive(plan.context.pid),
            "Original Supervisor did not stop; refusing to replace a running process"
        );
        service::retire_tmux(&tmux)?;
        let Some(candidate) = candidate else {
            started = true;
            service::manage(service::CONTAINER, "start", &plan.context.config)?;
            set_status(&plan, "verifying", json!({"runningVersion":plan.version}))?;
            let health = verify(&plan).await?;
            set_status(
                &plan,
                "completed",
                json!({"runningVersion":plan.version,"processId":health["processId"]}),
            )?;
            return Ok(());
        };
        releases::activate(&candidate)?;
        activated = true;
        started = true;
        if plan.context.relay || plan.context.device {
            // A legacy npm/tmux device has no native manager marker yet. Adopt
            // the available persistent manager instead of leaving migration
            // in a transient worker that cannot start the device after reboot.
            // Local-mode installs run from their device configuration too.
            let manager = plan.context.manager.clone().or_else(service::detect);
            service::start(&candidate, &plan.context.config, manager.as_deref())?;
        } else {
            let mut env = plan.context.environment.clone();
            env.retain(|key, _| {
                !key.starts_with("POCKYMOE_UPDATE_")
                    && !matches!(
                        key.as_str(),
                        "POCKYMOE_NATIVE_BINARY"
                            | "POCKYMOE_LAUNCHER_PATH"
                            | "POCKYMOE_LAUNCHER_NODE"
                            | "TMUX"
                            | "TMUX_PANE"
                    )
            });
            env.insert(
                "POCKYMOE_WEB_DIST_DIR".into(),
                candidate.web_dist.to_string_lossy().into_owned(),
            );
            service::independent(
                &candidate.executable,
                &["supervisor".into()],
                &env,
                &service::log_path(&plan.context.config),
            )?;
        }
        set_status(&plan, "verifying", json!({"runningVersion":plan.version}))?;
        let health = verify(&plan).await?;
        set_status(
            &plan,
            "completed",
            json!({"runningVersion":plan.version,"processId":health["processId"]}),
        )?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    if let Err(error) = result {
        eprintln!("Native update failed: {error:#}");
        if started {
            // The new executable may already have migrated SQLite. Never start
            // an older binary or restore the old database after this point.
            set_status(
                &plan,
                "failed",
                json!({"keptInstalledVersion":true,"error":format!("{error:#}. Kept the current installation to avoid a database downgrade; check the service log.")}),
            )?;
        } else {
            let rollback = (|| {
                if activated {
                    if let Some(previous) = &previous {
                        releases::activate(previous)?;
                    }
                }
                if stopped && !service::alive(plan.context.pid) {
                    if let Some(manager) = &plan.context.manager {
                        service::manage(manager, "start", &plan.context.config)?;
                    } else if let Some(previous) = &previous {
                        service::start(previous, &plan.context.config, None)?;
                    } else {
                        let mut env = plan.context.environment.clone();
                        env.remove("TMUX");
                        env.remove("TMUX_PANE");
                        service::independent(
                            &plan.context.executable,
                            &[if plan.context.relay {
                                "relay-supervisor"
                            } else {
                                "supervisor"
                            }
                            .into()],
                            &env,
                            &service::log_path(&plan.context.config),
                        )?;
                    }
                }
                Ok::<_, anyhow::Error>(())
            })();
            set_status(
                &plan,
                if rollback.is_err() {
                    "rollback-failed"
                } else if stopped {
                    "rolled-back"
                } else {
                    "failed"
                },
                json!({"error":format!("{error:#}{}", rollback.err().map(|e| format!("; rollback: {e:#}")).unwrap_or_default())}),
            )?;
        }
    }
    let _ = std::fs::remove_file(path);
    lock::release(&plan.lock, &plan.job_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_retired_npm_launcher_counts_as_an_npm_install() {
        let env =
            |path: &str| BTreeMap::from([("POCKYMOE_LAUNCHER_PATH".to_string(), path.to_string())]);
        assert!(npm_launched(&env(
            "/usr/lib/node_modules/remote-codex/bin/remote-codex.mjs"
        )));
        assert!(!npm_launched(&env(
            "/home/u/.local/share/remote-codex/native/current/remote-codex"
        )));
        assert!(!npm_launched(&BTreeMap::new()));
    }
    #[test]
    fn native_update_recovers_stale_worker_and_releases_private_lock() {
        let root = tempfile::tempdir().unwrap();
        let context = ContextData {
            restart_strategy: RestartStrategy::ExternalUpdater,
            launch_executable: PathBuf::new(),
            process_started_at: String::new(),
            running_version: "1.0.0".into(),
            pid: std::process::id(),
            executable: root.path().join(binary_name()),
            database: root.path().join("device.sqlite"),
            port: 1,
            host: "127.0.0.1".into(),
            relay: true,
            device: true,
            config: root.path().join("device.json"),
            manager: None,
            environment: BTreeMap::new(),
        };
        let file = status_path(&context);
        private_dir(file.parent().unwrap()).unwrap();
        std::fs::create_dir(lock_path(&context)).unwrap();
        write(&file, &json!({"phase":"scheduled","updatedAt":0})).unwrap();
        let recovered = job(&context);
        assert_eq!(recovered["phase"], "failed");
        assert!(!lock_path(&context).exists());
        write(
            &file,
            &json!({"phase":"verifying","workerPid":std::process::id(),"updatedAt":now()}),
        )
        .unwrap();
        assert_eq!(job(&context)["phase"], "verifying");
    }
    #[tokio::test]
    async fn native_update_fails_before_stopping_an_unavailable_original_supervisor() {
        let root = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let context = ContextData {
            restart_strategy: RestartStrategy::ExternalUpdater,
            launch_executable: PathBuf::new(),
            process_started_at: String::new(),
            running_version: "1.0.0".into(),
            pid: std::process::id(),
            executable: root.path().join(binary_name()),
            database: root.path().join("device.sqlite"),
            port,
            host: "127.0.0.1".into(),
            relay: true,
            device: true,
            config: root.path().join("device.json"),
            manager: None,
            environment: BTreeMap::new(),
        };
        let directory = root.path().join("worker");
        private_dir(&directory).unwrap();
        private_dir(status_path(&context).parent().unwrap()).unwrap();
        let plan = Plan {
            version: "9.1.0".into(),
            restart: false,
            status_file: status_path(&context),
            lock: lock_path(&context),
            job_id: lock::acquire(&lock_path(&context), &status_path(&context)).unwrap(),
            context,
            directory: directory.clone(),
        };
        let file = directory.join("plan.json");
        write(&file, &plan).unwrap();
        run_worker(file.clone()).await.unwrap();
        let status = read::<Value>(&plan.status_file).unwrap();
        assert_eq!(status["phase"], "failed");
        assert_eq!(status["jobId"], plan.job_id.as_str());
        assert!(!file.exists());
        assert!(!plan.lock.exists());
        assert!(service::alive(std::process::id()));
    }
}
