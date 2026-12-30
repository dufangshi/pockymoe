use super::{releases::Installed, *};
use anyhow::{bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    process::{Command, Stdio},
};

pub fn command(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}
fn uid() -> Result<String> {
    let out = Command::new("id").arg("-u").output()?;
    ensure!(out.status.success(), "Cannot determine service user");
    Ok(String::from_utf8(out.stdout)?.trim().into())
}
fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
/// Environment= values expand specifiers (%) but not variables ($).
fn environment_value(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('\n', "\\n")
    )
}
fn unit(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
            .replace('$', "$$")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    )
}
/// The device configuration of a local-mode install, next to the relay device's.
pub const LOCAL_CONFIG_FILE: &str = "local-supervisor.json";
/// `POCKYMOE_MANAGED_SERVICE` of a Supervisor that `pockymoe container-run`
/// keeps running as the container's main process (docs/sandboxes.md).
pub const CONTAINER: &str = "container";

/// The file through which a container's update worker asks the keeper to
/// start the Supervisor again, beside the device configuration. The keeper
/// owns the process; the worker only stops it by PID and asks for a start.
pub fn container_start_request(config: &Path) -> PathBuf {
    config.with_file_name("container-supervisor.start")
}

/// Names of one installed Supervisor service. A relay device keeps the names it
/// always had; a local-mode install has its own, so both can run side by side.
struct ServiceId {
    systemd: &'static str,
    launchd: &'static str,
    log: &'static str,
}

fn service_id(config: &Path) -> ServiceId {
    if config.file_name().and_then(|name| name.to_str()) == Some(LOCAL_CONFIG_FILE) {
        ServiceId {
            systemd: "pockymoe-local.service",
            launchd: "com.pockymoe.local",
            log: "local-supervisor.log",
        }
    } else {
        ServiceId {
            systemd: "remote-codex-supervisor.service",
            launchd: "com.remote-codex.supervisor",
            log: "relay-supervisor.log",
        }
    }
}

pub fn definition(manager: &str, installed: &Installed, config: &Path) -> String {
    let id = service_id(config);
    let args = [
        installed.executable.to_string_lossy().into_owned(),
        "device-run".into(),
        "--config".into(),
        config.to_string_lossy().into_owned(),
    ];
    // The PATH the Supervisor runs with, already merged with the user's shell
    // PATH, so agent CLIs stay discoverable under the service manager.
    let path = std::env::var("PATH").unwrap_or_default();
    if manager == "launchd" {
        format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>{}</string><key>ProgramArguments</key><array>{}</array><key>EnvironmentVariables</key><dict><key>PATH</key><string>{}</string><key>POCKYMOE_MANAGED_SERVICE</key><string>launchd</string></dict><key>WorkingDirectory</key><string>{}</string><key>RunAtLoad</key><true/><key>KeepAlive</key><true/><key>StandardOutPath</key><string>{}</string><key>StandardErrorPath</key><string>{}</string></dict></plist>", xml(id.launchd), args.iter().map(|a| format!("<string>{}</string>", xml(a))).collect::<String>(), xml(&path), xml(&home().to_string_lossy()), xml(&log_path(config).to_string_lossy()), xml(&log_path(config).to_string_lossy()))
    } else {
        // Interactive shells from Web terminals ignore SIGTERM; without a short
        // stop timeout systemd waits 90s before killing them, and the device
        // stays offline for the whole update restart.
        format!("[Unit]\nDescription=Pockymoe Supervisor\nAfter=network-online.target\n[Service]\nType=simple\nExecStart={}\nWorkingDirectory=%h\nEnvironment={}\nEnvironment=POCKYMOE_MANAGED_SERVICE=systemd-user\nOOMPolicy=continue\nDelegate=memory\nRestart=always\nRestartSec=5\nTimeoutStopSec=15\nUnsetEnvironment=POCKYMOE_ENROLL_SECRET POCKYMOE_ENROLL\n[Install]\nWantedBy=default.target\n", args.iter().map(|a| unit(a)).collect::<Vec<_>>().join(" "), environment_value(&format!("PATH={path}")))
    }
}
pub fn log_path(config: &Path) -> PathBuf {
    home()
        .join(".remote-codex/logs")
        .join(service_id(config).log)
}
pub fn detect() -> Option<String> {
    if cfg!(target_os = "macos") {
        Some("launchd".into())
    } else if cfg!(target_os = "linux") && command("systemctl", &["--user", "show-environment"]) {
        Some("systemd-user".into())
    } else {
        None
    }
}
fn service_path(manager: &str, config: &Path) -> PathBuf {
    let id = service_id(config);
    if manager == "launchd" {
        home().join(format!("Library/LaunchAgents/{}.plist", id.launchd))
    } else {
        home().join(".config/systemd/user").join(id.systemd)
    }
}
/// Every service definition setup can write (relay and local, systemd and
/// launchd), whether or not it exists.
pub fn definition_files() -> Vec<PathBuf> {
    let configs = [
        Path::new("relay-supervisor.json"),
        Path::new(LOCAL_CONFIG_FILE),
    ];
    ["systemd-user", "launchd"]
        .iter()
        .flat_map(|manager| configs.iter().map(|config| service_path(manager, config)))
        .collect()
}
pub fn install(manager: &str, installed: &Installed, config: &Path) -> Result<()> {
    let file = service_path(manager, config);
    private_dir(file.parent().unwrap())?;
    std::fs::write(&file, definition(manager, installed, config))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
    }
    private_dir(log_path(config).parent().unwrap())?;
    if manager == "systemd-user" {
        ensure!(
            command("systemctl", &["--user", "daemon-reload"]),
            "Unable to reload systemd user service"
        );
    }
    Ok(())
}
/// Updates are run by the previous runtime's worker, which writes its own unit
/// definition. Bring a systemd user unit up to this runtime's definition at
/// startup so changes such as the stop timeout apply from the next stop
/// instead of one update later.
pub fn refresh(manager: &str, installed: &Installed, config: &Path) -> Result<bool> {
    if manager != "systemd-user" {
        return Ok(false);
    }
    rewrite(manager, installed, config)
}
/// Rewrite an existing service definition that differs; it applies at the next start.
pub fn rewrite(manager: &str, installed: &Installed, config: &Path) -> Result<bool> {
    let changed = rewrite_if_changed(
        &service_path(manager, config),
        &definition(manager, installed, config),
    )?;
    if changed && manager == "systemd-user" {
        ensure!(
            command("systemctl", &["--user", "daemon-reload"]),
            "Unable to reload systemd user service"
        );
    }
    Ok(changed)
}
fn rewrite_if_changed(file: &Path, wanted: &str) -> Result<bool> {
    if !file.is_file() || std::fs::read_to_string(file)? == wanted {
        return Ok(false);
    }
    write_bytes(file, wanted.as_bytes())?;
    Ok(true)
}
pub fn manage(manager: &str, action: &str, config: &Path) -> Result<()> {
    if manager == CONTAINER {
        // The keeper starts the release `native/current.json` names (or its
        // baked one) as soon as it sees the request; stopping is by PID.
        ensure!(
            action == "start",
            "A container Supervisor is stopped by its process ID"
        );
        return write_bytes(&container_start_request(config), b"start\n");
    }
    let id = service_id(config);
    if action == "restart" {
        // Pick up a new release or configuration of a running service.
        let ok = match manager {
            "systemd-user" => command("systemctl", &["--user", "restart", id.systemd]),
            "launchd" => {
                let domain = format!("gui/{}", uid()?);
                command(
                    "/bin/launchctl",
                    &["bootout", &format!("{domain}/{}", id.launchd)],
                );
                command(
                    "/bin/launchctl",
                    &[
                        "bootstrap",
                        &domain,
                        &service_path(manager, config).to_string_lossy(),
                    ],
                )
            }
            _ => bail!("Unknown service manager"),
        };
        ensure!(ok, "Unable to restart the Supervisor service");
        return Ok(());
    }
    let ok = match manager {
        "systemd-user" => {
            if action == "start" {
                command("systemctl", &["--user", "enable", "--now", id.systemd])
            } else {
                command("systemctl", &["--user", "stop", "--no-block", id.systemd])
            }
        }
        "launchd" => {
            let domain = format!("gui/{}", uid()?);
            if action == "stop" {
                command(
                    "/bin/launchctl",
                    &["bootout", &format!("{domain}/{}", id.launchd)],
                )
            } else {
                command(
                    "/bin/launchctl",
                    &[
                        "bootstrap",
                        &domain,
                        &service_path(manager, config).to_string_lossy(),
                    ],
                )
            }
        }
        _ => bail!("Unknown service manager"),
    };
    ensure!(ok, "Unable to {action} managed Supervisor service");
    Ok(())
}
pub fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        Command::new("tasklist.exe")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&format!("\"{pid}\"")))
    } else {
        // An init that does not reap children (a container's `sleep`) leaves a
        // stopped Supervisor as a zombie, which `kill -0` still reports.
        if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            return stat
                .rsplit_once(')')
                .is_none_or(|(_, rest)| !rest.trim_start().starts_with('Z'));
        }
        signal(pid, 0)
    }
}
/// Send a signal directly rather than through a `kill` found on PATH, which
/// a sandbox's user can shadow.
#[cfg(unix)]
fn signal(pid: u32, signal: i32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    pid > 0 && unsafe { libc::kill(pid, signal) } == 0
}
#[cfg(not(unix))]
fn signal(_pid: u32, _signal: i32) -> bool {
    false
}
pub fn stop(pid: u32) -> Result<()> {
    let ok = if cfg!(windows) {
        command("taskkill.exe", &["/PID", &pid.to_string(), "/F"])
    } else {
        #[cfg(unix)]
        {
            signal(pid, libc::SIGTERM)
        }
        #[cfg(not(unix))]
        {
            false
        }
    };
    ensure!(ok || !alive(pid), "Unable to stop the original Supervisor");
    Ok(())
}
fn worker_environment(
    mut inherited: BTreeMap<String, String>,
    environment: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    inherited.extend(environment.iter().map(|(k, v)| (k.clone(), v.clone())));
    inherited.remove("POCKYMOE_ENROLL_SECRET");
    inherited.remove("POCKYMOE_ENROLL");
    inherited
}
// Share the production launcher with a dependency-free Windows smoke harness.
#[path = "windows_launcher.rs"]
mod windows_launcher;
use windows_launcher::source as windows_launcher_source;
/// Detach from the Supervisor's cgroup/job before it can be stopped.
pub fn independent(
    binary: &Path,
    args: &[String],
    environment: &BTreeMap<String, String>,
    log: &Path,
) -> Result<()> {
    private_dir(log.parent().unwrap())?;
    let inherited = worker_environment(std::env::vars().collect(), environment);
    let environment = &inherited;
    if cfg!(target_os = "linux") && command("systemctl", &["--user", "show-environment"]) {
        let mut command = Command::new("systemd-run");
        command.args([
            "--user",
            "--collect",
            "--property=Type=exec",
            "--property=KillMode=process",
            "--property=UnsetEnvironment=POCKYMOE_ENROLL_SECRET POCKYMOE_ENROLL",
        ]);
        // Pass secrets through a private file rather than exposing --setenv
        // values in process arguments. The user manager has a separate env.
        let env_file = log.with_extension(format!("{}.env", uuid::Uuid::new_v4()));
        let contents = environment
            .iter()
            .map(|(key, value)| {
                format!(
                    "{key}=\"{}\"\n",
                    value.replace('\\', "\\\\").replace('\"', "\\\"")
                )
            })
            .collect::<String>();
        write_bytes(&env_file, contents.as_bytes())?;
        command.arg(format!(
            "--property=EnvironmentFile={}",
            env_file.to_string_lossy().replace('%', "%%")
        ));
        command
            .arg(format!(
                "--property=StandardOutput={}",
                format!("append:{}", log.display()).replace('%', "%%")
            ))
            .arg("--property=StandardError=inherit");
        command
            .arg("--")
            .arg(binary)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let status = command.status();
        let _ = std::fs::remove_file(env_file);
        let status = status?;
        ensure!(
            status.success(),
            "Unable to start independent systemd worker"
        );
    } else if cfg!(target_os = "macos") {
        let label = format!("com.remotecodex.update.{}", uuid::Uuid::new_v4());
        let plist = log.with_extension("plist");
        let mut argv = vec![binary.to_string_lossy().into_owned()];
        argv.extend_from_slice(args);
        let data = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>{label}</string><key>ProgramArguments</key><array>{}</array><key>EnvironmentVariables</key><dict>{}</dict><key>RunAtLoad</key><true/><key>AbandonProcessGroup</key><true/><key>StandardOutPath</key><string>{}</string><key>StandardErrorPath</key><string>{}</string></dict></plist>", argv.iter().map(|s| format!("<string>{}</string>", xml(s))).collect::<String>(), environment.iter().map(|(k,v)| format!("<key>{}</key><string>{}</string>", xml(k), xml(v))).collect::<String>(), xml(&log.to_string_lossy()), xml(&log.to_string_lossy()));
        std::fs::write(&plist, data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&plist, std::fs::Permissions::from_mode(0o600))?;
        }
        ensure!(
            command(
                "/bin/launchctl",
                &[
                    "bootstrap",
                    &format!("gui/{}", uid()?),
                    &plist.to_string_lossy()
                ]
            ),
            "Unable to start independent launchd worker"
        );
    } else if cfg!(windows) {
        // WMI detaches the process from a Supervisor/Manager job. A protected
        // launcher carries the environment without putting credentials in argv.
        let id = uuid::Uuid::new_v4();
        let payload = log.with_extension(format!("{id}.launch.json"));
        let launcher = log.with_extension(format!("{id}.launch.ps1"));
        write(
            &payload,
            &serde_json::json!({"binary":binary,"args":args,"environment":environment,"log":log}),
        )?;
        let source = windows_launcher_source(&payload);
        write_bytes(&launcher, source.as_bytes())?;
        let line = format!("powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File \"{}\"", launcher.display());
        let script = format!("$r=Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{CommandLine='{}'}}; exit $r.ReturnValue", line.replace('\'', "''"));
        let started = command(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
        );
        if !started {
            let _ = std::fs::remove_file(payload);
            let _ = std::fs::remove_file(launcher);
        }
        ensure!(started, "Unable to start independent Windows worker");
    } else {
        let out = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)?;
        // The system's setsid, not one a sandbox user put earlier on PATH.
        let setsid = ["/usr/bin/setsid", "/bin/setsid"]
            .into_iter()
            .find(|path| Path::new(path).is_file())
            .unwrap_or("setsid");
        let status = Command::new(setsid)
            .arg("--fork")
            .arg(binary)
            .args(args)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(out)
            .status()?;
        ensure!(status.success(), "Unable to detach native worker");
    }
    Ok(())
}
pub fn start(installed: &Installed, config: &Path, manager: Option<&str>) -> Result<()> {
    if manager == Some(CONTAINER) {
        // No service definition: the keeper chooses the executable itself.
        return manage(CONTAINER, "start", config);
    }
    if let Some(manager) = manager {
        install(manager, installed, config)?;
        manage(manager, "start", config)
    } else {
        independent(
            &installed.executable,
            &[
                "device-run".into(),
                "--config".into(),
                config.to_string_lossy().into_owned(),
            ],
            &BTreeMap::new(),
            &log_path(config),
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct TmuxOwner {
    socket: String,
    session: String,
    pane: String,
    pane_pid: u32,
}
fn tmux(socket: &str, args: &[&str]) -> Result<String> {
    let out = Command::new("tmux")
        .args(["-S", socket])
        .args(args)
        .output()?;
    ensure!(out.status.success(), "Unable to verify owned tmux session");
    Ok(String::from_utf8(out.stdout)?.trim().into())
}
pub fn capture_tmux(pid: u32, env: &BTreeMap<String, String>) -> Result<Option<TmuxOwner>> {
    let (Some(raw), Some(pane)) = (env.get("TMUX"), env.get("TMUX_PANE")) else {
        return Ok(None);
    };
    let socket = raw.rsplitn(3, ',').last().context("Invalid tmux socket")?;
    let info = tmux(
        socket,
        &[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{session_id}\t#{session_name}\t#{pane_id}\t#{pane_pid}",
        ],
    )?;
    let values: Vec<_> = info.split('\t').collect();
    ensure!(values.len() == 4, "Invalid tmux ownership response");
    if values[1]
        != env
            .get("POCKYMOE_RELAY_SUPERVISOR_TMUX_SESSION")
            .map(String::as_str)
            .unwrap_or("remote-codex-relay-supervisor")
    {
        return Ok(None);
    }
    let pane_pid = values[3].parse::<u32>()?;
    let mut parent = pid;
    for _ in 0..64 {
        if parent == pane_pid || parent <= 1 {
            break;
        }
        let out = Command::new("ps")
            .args(["-p", &parent.to_string(), "-o", "ppid="])
            .output()?;
        parent = String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0);
    }
    ensure!(
        parent == pane_pid
            && tmux(
                socket,
                &["list-panes", "-s", "-t", values[0], "-F", "#{pane_id}"]
            )? == pane.as_str(),
        "Supervisor tmux session contains unrelated processes/panes"
    );
    Ok(Some(TmuxOwner {
        socket: socket.into(),
        session: values[0].into(),
        pane: pane.clone(),
        pane_pid,
    }))
}
pub fn retire_tmux(owner: &Option<TmuxOwner>) -> Result<()> {
    let Some(o) = owner else {
        return Ok(());
    };
    if !command("tmux", &["-S", &o.socket, "has-session", "-t", &o.session]) {
        return Ok(());
    }
    ensure!(
        tmux(
            &o.socket,
            &[
                "list-panes",
                "-s",
                "-t",
                &o.session,
                "-F",
                "#{pane_id}\t#{pane_pid}"
            ]
        )? == format!("{}\t{}", o.pane, o.pane_pid),
        "tmux session ownership changed during update"
    );
    ensure!(
        command("tmux", &["-S", &o.socket, "kill-session", "-t", &o.session]),
        "Unable to retire old tmux session"
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detached_worker_does_not_inherit_enrollment_from_parent_or_overrides() {
        let inherited = BTreeMap::from([
            ("POCKYMOE_ENROLL_SECRET".into(), "synthetic-secret".into()),
            ("SAFE".into(), "retained".into()),
        ]);
        let environment = worker_environment(
            inherited,
            &BTreeMap::from([(
                "POCKYMOE_ENROLL_SECRET".into(),
                "synthetic-other-secret".into(),
            )]),
        );
        assert!(!environment.contains_key("POCKYMOE_ENROLL_SECRET"));
        #[cfg(unix)]
        assert!(Command::new("/bin/sh")
            .args([
                "-c",
                "test -z \"$POCKYMOE_ENROLL_SECRET\" && test \"$SAFE\" = retained"
            ])
            .env_clear()
            .envs(environment)
            .status()
            .unwrap()
            .success());
    }
    #[test]
    fn windows_launch_uses_native_exit_code_after_stderr() {
        let source = windows_launcher_source(Path::new("C:/User's home/payload.json"));
        assert!(source.starts_with("$ErrorActionPreference='Stop'\n"));
        assert!(source.contains("User''s home"));
        assert!(source.contains(
            "$ErrorActionPreference='Continue'\n& $p.binary @a *> $p.log\nexit $LASTEXITCODE"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_stderr_survives() {
        use std::time::{Duration, Instant};
        const MARKER: &str = "POCKYMOE_WINDOWS_LAUNCH_TEST_MARKER";
        if let Ok(marker) = std::env::var(MARKER) {
            eprintln!("INFO ordinary native stderr must not terminate this worker");
            std::thread::sleep(Duration::from_millis(500));
            std::fs::write(marker, std::process::id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("space folder");
        std::fs::create_dir(&root).unwrap();
        let marker = root.join("started");
        independent(
            &std::env::current_exe().unwrap(),
            &[
                "--exact".into(),
                "distribution::service::tests::windows_native_stderr_survives".into(),
                "--nocapture".into(),
            ],
            &BTreeMap::from([(MARKER.into(), marker.to_string_lossy().into_owned())]),
            &root.join("worker.log"),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            marker.exists(),
            "normal native stderr terminated the detached worker"
        );
        let pid = std::fs::read_to_string(&marker).unwrap().parse().unwrap();
        stop(pid).unwrap();
        assert!(!alive(pid), "headless native worker was not terminated");
        std::thread::sleep(Duration::from_millis(500));
        let bytes = std::fs::read(root.join("worker.log")).unwrap();
        let output = if bytes.starts_with(&[0xff, 0xfe]) {
            String::from_utf16(
                &bytes[2..]
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        } else {
            String::from_utf8(bytes).unwrap()
        };
        assert!(output.contains("ordinary native stderr"));
    }
    #[test]
    fn a_container_start_is_a_request_to_the_keeper_and_writes_no_unit() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("relay-supervisor.json");
        let installed = Installed {
            version: "1.2.3".into(),
            executable: dir.path().join("remote-codex"),
            web_dist: dir.path().join("web"),
        };
        start(&installed, &config, Some(CONTAINER)).unwrap();
        assert!(container_start_request(&config).is_file());
        assert!(manage(CONTAINER, "stop", &config).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn unit_refresh_rewrites_only_a_changed_existing_unit() {
        let dir = tempfile::tempdir().unwrap();
        let unit = dir.path().join("remote-codex-supervisor.service");
        assert!(!rewrite_if_changed(&unit, "new").unwrap());
        assert!(!unit.exists());
        std::fs::write(&unit, "old").unwrap();
        assert!(rewrite_if_changed(&unit, "new").unwrap());
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), "new");
        assert!(!rewrite_if_changed(&unit, "new").unwrap());
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn an_exited_process_that_was_not_reaped_is_not_alive() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        assert!(alive(pid));
        stop(pid).unwrap();
        // Not waited for yet: the process stays a zombie, as under a container init.
        for _ in 0..50 {
            if !alive(pid) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!alive(pid));
        child.wait().unwrap();
    }
    #[test]
    fn native_service_quotes_paths_and_omits_device_credentials() {
        let installed = Installed {
            version: "1.2.3".into(),
            executable: "/User $Name/100%/a\"b".into(),
            web_dist: "/web".into(),
        };
        let linux = definition(
            "systemd-user",
            &installed,
            Path::new("/User $Name/cfg.json"),
        );
        assert!(linux.contains("\nOOMPolicy=continue\nDelegate=memory\n"));
        assert!(linux.contains("WorkingDirectory=%h\n"));
        assert!(linux.contains("$$Name/100%%"));
        assert!(!linux.contains("--token"));
        assert!(linux.contains("device-run"));
        assert!(linux.contains(
            "TimeoutStopSec=15\nUnsetEnvironment=POCKYMOE_ENROLL_SECRET POCKYMOE_ENROLL\n"
        ));
        assert!(linux.contains("\nEnvironment=\"PATH="));
        let mac = definition("launchd", &installed, Path::new("/cfg"));
        assert!(mac.contains("a&quot;b"));
        assert!(mac.contains("<key>PATH</key>"));
    }
}
