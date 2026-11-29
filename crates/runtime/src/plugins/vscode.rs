//! `pockymoe.vscode`: openvscode-server (MIT, extensions from Open VSX) in a
//! thread's dock, as a web panel (docs/vscode.md). The server is downloaded at
//! a pinned version on the device and checked against a pinned SHA-256; one
//! instance per device runs on demand as the Supervisor's user, bound to
//! 127.0.0.1 behind a connection token that only the device and the owner's
//! signed-in browser hold.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use async_trait::async_trait;
use pockymoe_protocol::PluginDto;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{BuiltinPlugin, WebPanel, WebPanelService};
use crate::Supervisor;

pub const VSCODE_PLUGIN_ID: &str = "pockymoe.vscode";
pub const OPENVSCODE_VERSION: &str = "1.109.5";
pub const PANEL_ID: &str = "editor";
/// The cookie openvscode-server reads its connection token from.
pub const TOKEN_COOKIE: &str = "vscode-tkn";
/// Overrides where the archive is downloaded from (a mirror, or a test server).
/// The pinned checksum still has to match.
pub const DOWNLOAD_URL_ENV: &str = "POCKYMOE_OPENVSCODE_SERVER_URL";
const DEFAULT_IDLE_MINUTES: u64 = 15;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Release {
    pub asset: &'static str,
    pub sha256: &'static str,
}

/// openvscode-server publishes Linux builds only (x64, arm64, armhf); there is
/// no macOS or Windows release to pin.
pub fn release_for(os: &str, arch: &str) -> Option<Release> {
    match (os, arch) {
        ("linux", "x86_64") => Some(Release {
            asset: "openvscode-server-v1.109.5-linux-x64.tar.gz",
            sha256: "b433bf4f0227321a7014d8460d10a8f958adc0f45aa79bd889e84e65e8f88363",
        }),
        ("linux", "aarch64") => Some(Release {
            asset: "openvscode-server-v1.109.5-linux-arm64.tar.gz",
            sha256: "36d9c14036489b63de84ebace837fcacf7e60e669a0dc715802c5443684ea4dc",
        }),
        _ => None,
    }
}

fn release() -> Option<Release> {
    release_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn unavailable_reason(os: &str) -> &'static str {
    match os {
        "macos" => "openvscode-server has no macOS release; VS Code in the dock needs a Linux device.",
        "windows" => "openvscode-server has no Windows release; VS Code in the dock needs a Linux device (WSL counts).",
        _ => "openvscode-server has no release for this device's processor.",
    }
}

fn download_url(release: Release) -> String {
    std::env::var(DOWNLOAD_URL_ENV)
        .ok()
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| {
            format!(
                "https://github.com/gitpod-io/openvscode-server/releases/download/openvscode-server-v{OPENVSCODE_VERSION}/{}",
                release.asset
            )
        })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Settings {
    #[serde(default = "default_idle")]
    idle_minutes: u64,
}
fn default_idle() -> u64 {
    DEFAULT_IDLE_MINUTES
}

fn settings(values: &Value) -> Result<Settings> {
    let settings: Settings = serde_json::from_value(values.clone())
        .context("VS Code settings accept only idleMinutes")?;
    ensure!(
        (1..=1440).contains(&settings.idle_minutes),
        "idleMinutes must be 1..1440"
    );
    Ok(settings)
}

struct Server {
    child: tokio::process::Child,
    port: u16,
    token: String,
}
impl Server {
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}
impl Drop for Server {
    // Its terminals and extension hosts are in the server's process group.
    fn drop(&mut self) {
        if let Some(pid) = self.child.id() {
            crate::child_process::kill_process_group(pid);
        }
    }
}

#[derive(Default)]
struct State {
    installing: bool,
    error: Option<String>,
    server: Option<Server>,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    /// Serializes starts, stops, installs and removals.
    lifecycle: tokio::sync::Mutex<()>,
}

#[derive(Default)]
pub struct VsCodePlugin {
    inner: Arc<Inner>,
}

pub fn data_dir(supervisor: &Supervisor) -> PathBuf {
    super::external::data_dir(&supervisor.config.database_url, VSCODE_PLUGIN_ID)
}
fn install_dir(data: &Path) -> PathBuf {
    data.join(format!("openvscode-server-v{OPENVSCODE_VERSION}"))
}
fn server_binary(install: &Path) -> PathBuf {
    install.join("bin/openvscode-server")
}
pub fn installed(data: &Path) -> bool {
    server_binary(&install_dir(data)).is_file()
}

/// Download `url` to `dest`, refusing anything whose SHA-256 is not `sha256`.
/// Nothing is left at `dest` unless it matched.
pub async fn download_verified(url: &str, sha256: &str, dest: &Path) -> Result<()> {
    let partial = dest.with_extension("partial");
    let result = async {
        let mut response = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()?
            .get(url)
            .send()
            .await?
            .error_for_status()?;
        use tokio::io::AsyncWriteExt;
        let mut file = tokio::fs::File::create(&partial).await?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            ensure!(
                size <= MAX_ARCHIVE_BYTES,
                "download is larger than expected"
            );
            hash.update(&chunk);
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        let actual = hex::encode(hash.finalize());
        ensure!(
            actual.eq_ignore_ascii_case(sha256),
            "checksum mismatch: expected sha256 {sha256}, the download has {actual}"
        );
        tokio::fs::rename(&partial, dest).await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&partial).await;
    }
    result
}

/// Unpack a verified archive (one top-level directory) into `install`.
pub fn extract(archive: &Path, install: &Path) -> Result<()> {
    let staging = install.with_extension("unpacking");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&staging)
        .args(["--strip-components=1", "--no-same-owner"])
        .stdin(std::process::Stdio::null())
        .status()
        .context("tar is needed to unpack openvscode-server")?;
    let result = (|| {
        ensure!(status.success(), "unpacking openvscode-server failed");
        ensure!(
            server_binary(&staging).is_file(),
            "the archive has no bin/openvscode-server"
        );
        let _ = std::fs::remove_dir_all(install);
        std::fs::rename(&staging, install)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result
}

async fn install_into(data: &Path, release: Release, url: &str) -> Result<()> {
    tokio::fs::create_dir_all(data).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(data, std::fs::Permissions::from_mode(0o700)).await?;
    }
    let archive = data.join(release.asset);
    download_verified(url, release.sha256, &archive).await?;
    let install = install_dir(data);
    let result = tokio::task::spawn_blocking({
        let archive = archive.clone();
        move || extract(&archive, &install)
    })
    .await?;
    let _ = tokio::fs::remove_file(&archive).await;
    result
}

/// The server's command line. The token is read from a 0600 file, never argv.
pub fn server_args(port: u16, data: &Path, token_file: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = [
        "--host",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--telemetry-level",
        "off",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    for (flag, path) in [
        ("--connection-token-file", token_file.to_path_buf()),
        ("--server-data-dir", data.join("server")),
        ("--user-data-dir", data.join("user")),
        ("--extensions-dir", data.join("extensions")),
    ] {
        args.push(flag.into());
        args.push(path.into());
    }
    args
}

/// A server a previous Supervisor process left running (it was killed before
/// it could stop it): its process group, if the pid still runs this server.
fn stop_orphan(data: &Path) {
    let file = data.join("server.pid");
    let Some(pid) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return;
    };
    let _ = std::fs::remove_file(&file);
    let command = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let command = String::from_utf8_lossy(&command);
    if command.contains("openvscode-server") && command.contains(&*data.to_string_lossy()) {
        crate::child_process::kill_process_group(pid);
    }
}

fn free_port() -> Result<u16> {
    Ok(
        std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?
            .local_addr()?
            .port(),
    )
}

fn log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let tail: String = text
        .chars()
        .rev()
        .take(600)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    tail.trim().to_string()
}

impl Inner {
    fn state(&self, data: &Path) -> (&'static str, Option<String>) {
        let mut state = self.state.lock().unwrap();
        if state.installing {
            ("installing", None)
        } else if state.server.as_mut().is_some_and(Server::alive) {
            ("running", None)
        } else if let Some(error) = &state.error {
            ("error", Some(error.clone()))
        } else if installed(data) {
            ("stopped", None)
        } else {
            ("notInstalled", None)
        }
    }

    /// Start a download unless one is running or the server is installed.
    fn begin_install(self: &Arc<Self>, data: PathBuf) -> Result<()> {
        let release = release().context(unavailable_reason(std::env::consts::OS))?;
        {
            let mut state = self.state.lock().unwrap();
            if state.installing || installed(&data) {
                return Ok(());
            }
            state.installing = true;
            state.error = None;
        }
        let inner = self.clone();
        tokio::spawn(async move {
            let _lifecycle = inner.lifecycle.lock().await;
            let result = install_into(&data, release, &download_url(release)).await;
            let mut state = inner.state.lock().unwrap();
            state.installing = false;
            if let Err(error) = result {
                tracing::warn!(%error, "installing openvscode-server failed");
                state.error = Some(format!("Installing openvscode-server failed: {error:#}"));
            }
        });
        Ok(())
    }

    async fn stop(&self) {
        let _lifecycle = self.lifecycle.lock().await;
        let server = self.state.lock().unwrap().server.take();
        if let Some(mut server) = server {
            if let Some(pid) = server.child.id() {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGTERM);
                }
                let _ = pid;
            }
            if tokio::time::timeout(Duration::from_secs(5), server.child.wait())
                .await
                .is_err()
            {
                let _ = server.child.kill().await;
            }
        }
    }

    async fn start(&self, data: &Path) -> Result<WebPanelService> {
        ensure!(
            !self.state.lock().unwrap().installing,
            "not_ready: VS Code is still being installed on this device."
        );
        let _lifecycle = self.lifecycle.lock().await;
        {
            let mut state = self.state.lock().unwrap();
            if let Some(server) = state.server.as_mut() {
                if server.alive() {
                    return Ok(WebPanelService {
                        port: server.port,
                        upstream_cookie: Some((TOKEN_COOKIE.into(), server.token.clone())),
                    });
                }
            }
            state.server = None;
            ensure!(
                !state.installing,
                "not_ready: VS Code is still being installed on this device."
            );
        }
        ensure!(
            installed(data),
            "not_installed: VS Code is not installed on this device. Install it in Settings → Plugins."
        );
        let token = hex::encode(rand::random::<[u8; 32]>());
        let token_file = data.join("connection-token");
        {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&token_file)?.write_all(token.as_bytes())?;
        }
        stop_orphan(data);
        let port = free_port()?;
        let log = data.join("server.log");
        let mut command = tokio::process::Command::new(server_binary(&install_dir(data)));
        command
            .args(server_args(port, data, &token_file))
            .current_dir(data)
            .stdin(std::process::Stdio::null())
            .stdout(std::fs::File::create(&log)?)
            .stderr(std::fs::File::create(&log)?.try_clone()?)
            .env("PATH", crate::acp::child_path())
            .kill_on_drop(true);
        // The owner's editor and its terminals, without the Supervisor's own credentials.
        for key in crate::supervisor_secret_env() {
            command.env_remove(key);
        }
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn().context("starting openvscode-server")?;
        if let Some(pid) = child.id() {
            let _ = std::fs::write(data.join("server.pid"), pid.to_string());
        }
        let mut server = Server {
            child,
            port,
            token: token.clone(),
        };
        let ready = async {
            let client = reqwest::Client::new();
            loop {
                if let Ok(Some(status)) = server.child.try_wait() {
                    bail!("openvscode-server exited ({status}): {}", log_tail(&log));
                }
                // `/version` answers without the connection token.
                if client
                    .get(format!("http://127.0.0.1:{port}/version"))
                    .timeout(Duration::from_secs(2))
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
                {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        let result = match tokio::time::timeout(Duration::from_secs(60), ready).await {
            Ok(result) => result,
            Err(_) => Err(anyhow::anyhow!(
                "openvscode-server did not start within 60 s: {}",
                log_tail(&log)
            )),
        };
        let mut state = self.state.lock().unwrap();
        match result {
            Ok(()) => {
                state.error = None;
                state.server = Some(server);
                Ok(WebPanelService {
                    port,
                    upstream_cookie: Some((TOKEN_COOKIE.into(), token)),
                })
            }
            Err(error) => {
                state.error = Some(format!("{error:#}"));
                Err(error)
            }
        }
    }
}

impl VsCodePlugin {
    fn status(&self, data: &Path) -> Value {
        let (state, error) = self.inner.state(data);
        json!({
            "state": state,
            "error": error,
            "version": OPENVSCODE_VERSION,
            "installed": installed(data),
        })
    }
}

#[async_trait]
impl BuiltinPlugin for VsCodePlugin {
    fn id(&self) -> &'static str {
        VSCODE_PLUGIN_ID
    }
    fn enabled_by_default(&self) -> bool {
        // Enabling downloads about 75 MB; the owner opts in.
        false
    }
    fn descriptor(&self, s: &Supervisor) -> PluginDto {
        let available = release().is_some();
        PluginDto {
            id: VSCODE_PLUGIN_ID.into(),
            name: "VS Code".into(),
            version: s.config.app_version.clone(),
            description: "openvscode-server in the thread's dock, opened at its working directory."
                .into(),
            remote_codex: format!(">={}", s.config.app_version),
            capabilities: json!({
                "artifactTypes": [],
                "timelineRenderers": [],
                "threadPanels": [],
                "service": self.status(&data_dir(s)),
            }),
            enabled: false,
            source: Some("builtin".into()),
            available: Some(available),
            default_enabled: None,
            unavailable_reason_code: (!available).then(|| "unsupported_platform".into()),
            unavailable_reason: (!available)
                .then(|| unavailable_reason(std::env::consts::OS).into()),
        }
    }
    fn default_settings(&self) -> Value {
        json!({ "idleMinutes": DEFAULT_IDLE_MINUTES })
    }
    fn validate_settings(&self, values: &Value) -> Result<()> {
        settings(values).map(|_| ())
    }
    fn web_panels(&self) -> &'static [WebPanel] {
        &[WebPanel {
            id: PANEL_ID,
            label: "VS Code",
            icon: "code",
        }]
    }
    async fn start_web_panel(
        &self,
        supervisor: &Arc<Supervisor>,
        panel: &str,
        _settings: &Value,
    ) -> Result<WebPanelService> {
        ensure!(panel == PANEL_ID, "panel not found");
        self.inner.start(&data_dir(supervisor)).await
    }
    async fn stop_web_panel(&self, _panel: &str) {
        self.inner.stop().await;
    }
    fn web_panel_path(&self, _panel: &str, folder: Option<&str>) -> String {
        match folder {
            Some(folder) => format!(
                "/?folder={}",
                percent_encoding::utf8_percent_encode(folder, QUERY)
            ),
            None => "/".into(),
        }
    }
    fn web_panel_idle(&self, values: &Value) -> Duration {
        let minutes = settings(values).map_or(DEFAULT_IDLE_MINUTES, |s| s.idle_minutes);
        Duration::from_secs(minutes * 60)
    }
    fn device_actions(&self) -> &'static [&'static str] {
        &["status", "install", "remove"]
    }
    async fn device_action(
        &self,
        supervisor: &Arc<Supervisor>,
        action: &str,
        _input: Value,
    ) -> Result<Value> {
        let data = data_dir(supervisor);
        match action {
            "status" => {}
            "install" => self.inner.begin_install(data.clone())?,
            "remove" => {
                ensure!(
                    !self.inner.state.lock().unwrap().installing,
                    "VS Code is being installed; remove it when that finishes."
                );
                self.inner.stop().await;
                let _lifecycle = self.inner.lifecycle.lock().await;
                if data.exists() {
                    tokio::fs::remove_dir_all(&data).await?;
                }
                self.inner.state.lock().unwrap().error = None;
            }
            _ => bail!("plugin action not found"),
        }
        Ok(self.status(&data))
    }
    async fn enabled_changed(&self, supervisor: &Arc<Supervisor>, enabled: bool) {
        if enabled {
            if let Err(error) = self.inner.begin_install(data_dir(supervisor)) {
                tracing::warn!(%error, "VS Code cannot be installed");
            }
        } else {
            self.inner.stop().await;
        }
    }
}

/// Query-value escaping that keeps `/`, so the folder stays readable.
const QUERY: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_are_pinned_for_linux_only() {
        let x64 = release_for("linux", "x86_64").unwrap();
        assert_eq!(x64.asset, "openvscode-server-v1.109.5-linux-x64.tar.gz");
        assert_eq!(
            x64.sha256,
            "b433bf4f0227321a7014d8460d10a8f958adc0f45aa79bd889e84e65e8f88363"
        );
        assert!(release_for("linux", "aarch64").is_some());
        for (os, arch) in [
            ("macos", "aarch64"),
            ("windows", "x86_64"),
            ("linux", "riscv64"),
        ] {
            assert_eq!(release_for(os, arch), None, "{os} {arch}");
        }
        assert!(unavailable_reason("macos").contains("macOS"));
        assert!(unavailable_reason("windows").contains("Windows"));
    }

    #[test]
    fn settings_take_only_an_idle_period() {
        assert!(settings(&json!({"idleMinutes": 15})).is_ok());
        assert!(settings(&json!({})).is_ok());
        assert!(settings(&json!({"idleMinutes": 0})).is_err());
        assert!(settings(&json!({"idleMinutes": 1441})).is_err());
        assert!(settings(&json!({"idleMinutes": 5, "token": "x"})).is_err());
        let plugin = VsCodePlugin::default();
        assert_eq!(
            plugin.web_panel_idle(&json!({"idleMinutes": 3})),
            Duration::from_secs(180)
        );
    }

    #[test]
    fn the_token_stays_out_of_the_command_line_and_telemetry_is_off() {
        let args = server_args(
            4100,
            Path::new("/data"),
            Path::new("/data/connection-token"),
        );
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let joined = args.join(" ");
        assert!(joined.contains("--host 127.0.0.1 --port 4100"));
        assert!(joined.contains("--telemetry-level off"));
        assert!(joined.contains("--connection-token-file /data/connection-token"));
        assert!(!args.iter().any(|a| a == "--connection-token"));
        assert!(!args.iter().any(|a| a == "--without-connection-token"));
    }

    #[test]
    fn the_panel_opens_the_threads_folder() {
        let plugin = VsCodePlugin::default();
        assert_eq!(
            plugin.web_panel_path(PANEL_ID, Some("/home/me/my repo#1")),
            "/?folder=/home/me/my%20repo%231"
        );
        assert_eq!(plugin.web_panel_path(PANEL_ID, None), "/");
    }

    /// Serve `body` once per connection on a loopback port.
    async fn serve(body: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let body = body.clone();
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let mut request = [0u8; 2048];
                    let _ = socket.read(&mut request).await;
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(&body).await;
                });
            }
        });
        format!("http://{address}/server.tar.gz")
    }

    /// A tarball shaped like the release: one top-level directory with the launcher.
    fn archive(root: &Path) -> Vec<u8> {
        let top = root.join("src/openvscode-server-test");
        std::fs::create_dir_all(top.join("bin")).unwrap();
        std::fs::write(top.join("bin/openvscode-server"), "#!/bin/sh\n").unwrap();
        let out = root.join("server.tar.gz");
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&out)
            .arg("-C")
            .arg(root.join("src"))
            .arg("openvscode-server-test")
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::read(out).unwrap()
    }

    #[tokio::test]
    async fn install_verifies_the_checksum_before_unpacking() {
        let root = tempfile::tempdir().unwrap();
        let bytes = archive(root.path());
        let url = serve(bytes.clone()).await;
        let data = root.path().join("data");

        // A different archive than the pinned one is refused and leaves nothing.
        let wrong = Release {
            asset: "server.tar.gz",
            sha256: "0000000000000000000000000000000000000000000000000000000000000000",
        };
        let error = install_into(&data, wrong, &url).await.unwrap_err();
        assert!(error.to_string().contains("checksum mismatch"), "{error}");
        assert!(!installed(&data));
        assert!(std::fs::read_dir(&data).unwrap().next().is_none());

        let right = Release {
            asset: "server.tar.gz",
            sha256: Box::leak(hex::encode(Sha256::digest(&bytes)).into_boxed_str()),
        };
        install_into(&data, right, &url).await.unwrap();
        assert!(installed(&data));
        // The archive itself is not kept.
        assert!(!data.join("server.tar.gz").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&data).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
    }

    #[tokio::test]
    async fn opening_before_install_says_what_to_do() {
        let root = tempfile::tempdir().unwrap();
        let inner = Inner::default();
        let error = inner.start(root.path()).await.unwrap_err();
        assert!(error.to_string().starts_with("not_installed:"), "{error}");
        assert_eq!(inner.state(root.path()).0, "notInstalled");
    }
}
