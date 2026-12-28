//! Microsoft's Remote Tunnels for the device owner (issue #179, docs/vscode.md).
//!
//! The official VS Code CLI may not ship with Pockymoe, so the device downloads
//! it from Microsoft once the owner has accepted Microsoft's licence terms, and
//! checks it against the SHA-256 Microsoft's update service publishes. The
//! tunnel then runs as a child of the Supervisor (`code tunnel`, never
//! `tunnel service install`, which would leave an OS service Pockymoe does not
//! manage), with its own CLI data directory so it never touches a tunnel the
//! owner runs by hand. Everything lives in `<data dir>/vscode-tunnel/`, beside
//! the Supervisor's database.
use crate::Supervisor;
use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    io::Write,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, BufReader};

/// The terms `code tunnel` prints and `--accept-server-license-terms` accepts.
pub const LICENSE_URL: &str = "https://aka.ms/vscode-server-license";
pub const PRIVACY_URL: &str = "https://privacy.microsoft.com/en-US/privacystatement";
/// The key of the tunnel's install and sign-in jobs in `management_jobs`, and
/// the `agentId` of its sign-in terminal.
pub const JOB: &str = "vscode-tunnel";
const UPDATE_API: &str = "https://update.code.visualstudio.com/api/update";
const ARCHIVE_LIMIT: u64 = 128 * 1024 * 1024;
/// `code tunnel` refuses longer machine names.
const NAME_LIMIT: usize = 20;
const LOG_LINES: usize = 30;
/// How long `code tunnel` may take to print its vscode.dev link.
#[cfg(not(test))]
const START_TIMEOUT: Duration = Duration::from_secs(120);
#[cfg(test)]
const START_TIMEOUT: Duration = Duration::from_secs(4);

/// Microsoft's build name of the standalone CLI for this OS and architecture.
/// Linux uses the Alpine builds: they are static and run on any distribution,
/// and are what Microsoft's tunnel documentation links for Linux.
pub fn platform(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "cli-alpine-x64",
        ("linux", "aarch64") => "cli-alpine-arm64",
        ("linux", "arm") => "cli-linux-armhf",
        ("macos", "x86_64") => "cli-darwin-x64",
        ("macos", "aarch64") => "cli-darwin-arm64",
        ("windows", "x86_64") => "cli-win32-x64",
        ("windows", "aarch64") => "cli-win32-arm64",
        _ => return None,
    })
}

pub fn this_platform() -> Option<&'static str> {
    platform(std::env::consts::OS, std::env::consts::ARCH)
}

/// Microsoft's update service: the latest stable build's URL, version and SHA-256.
pub fn release_url(platform: &str) -> String {
    format!("{UPDATE_API}/{platform}/stable/latest")
}

/// macOS and Windows builds are zip archives, Linux builds gzip tarballs.
fn zipped(platform: &str) -> bool {
    platform.starts_with("cli-darwin") || platform.starts_with("cli-win32")
}

fn executable_name(platform: &str) -> &'static str {
    if platform.starts_with("cli-win32") {
        "code.exe"
    } else {
        "code"
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub url: String,
    pub product_version: String,
    pub sha256hash: String,
}

/// Only an HTTPS download from Microsoft, with a well-formed checksum.
pub fn checked_release(release: Release) -> Result<Release> {
    let url = reqwest::Url::parse(&release.url)
        .context("Microsoft's update service sent an invalid URL")?;
    let host = url.host_str().unwrap_or_default();
    ensure!(
        url.scheme() == "https"
            && (host.ends_with(".microsoft.com") || host.ends_with(".visualstudio.com")),
        "Microsoft's update service sent a download outside Microsoft: {}",
        release.url
    );
    ensure!(
        release.sha256hash.len() == 64 && release.sha256hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Microsoft's update service sent no SHA-256 for this build"
    );
    ensure!(
        !release.product_version.is_empty()
            && release.product_version.len() <= 40
            && release
                .product_version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'),
        "Microsoft's update service sent an invalid version"
    );
    Ok(Release {
        sha256hash: release.sha256hash.to_ascii_lowercase(),
        ..release
    })
}

/// The arguments of the managed tunnel.
pub fn tunnel_args(name: &str, cli_data: &Path) -> Vec<String> {
    vec![
        "tunnel".into(),
        "--accept-server-license-terms".into(),
        "--name".into(),
        name.into(),
        "--cli-data-dir".into(),
        cli_data.to_string_lossy().into_owned(),
    ]
}

/// The sign-in terminal's arguments: a device-code login, which the owner
/// completes from any browser.
pub fn login_args(provider: &str, cli_data: &Path) -> Vec<String> {
    vec![
        "tunnel".into(),
        "user".into(),
        "login".into(),
        "--provider".into(),
        provider.into(),
        "--cli-data-dir".into(),
        cli_data.to_string_lossy().into_owned(),
    ]
}

pub fn provider(value: &str) -> Option<&'static str> {
    match value {
        "github" => Some("github"),
        "microsoft" => Some("microsoft"),
        _ => None,
    }
}

/// A machine name `code tunnel` accepts (letters, digits and `-`, at most 20),
/// stable for this device: its host name and a short hash of the data
/// directory, so two Supervisors on one host get different names.
pub fn tunnel_name(host: &str, seed: &str) -> String {
    let mut slug = String::new();
    for c in host.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let hash = hex::encode(Sha256::digest(format!("{host}\n{seed}")));
    let suffix = &hash[..6];
    let mut slug: String = slug.chars().take(NAME_LIMIT - suffix.len() - 1).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("pockymoe");
    }
    format!("{slug}-{suffix}")
}

/// `https://vscode.dev/tunnel/<name>`, the tunnel's address without a folder.
pub fn tunnel_url(name: &str) -> String {
    format!("https://vscode.dev/tunnel/{name}")
}

pub struct Paths {
    pub root: PathBuf,
}

impl Paths {
    pub fn for_supervisor(state: &Supervisor) -> Self {
        let data = state
            .config
            .database_url
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Self {
            root: data.join("vscode-tunnel"),
        }
    }
    pub fn executable(&self) -> PathBuf {
        self.root
            .join("bin")
            .join(this_platform().map(executable_name).unwrap_or("code"))
    }
    pub fn cli_data(&self) -> PathBuf {
        self.root.join("cli-data")
    }
    fn stored(&self) -> PathBuf {
        self.root.join("state.json")
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub version: String,
    pub sha256: String,
    pub platform: String,
    pub source_url: String,
    pub installed_at: String,
}

/// What the device keeps between runs.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    /// When the owner accepted Microsoft's licence terms, and which.
    pub license_accepted_at: Option<String>,
    pub license_terms: Option<String>,
    pub installed: Option<Installed>,
    /// Started by the owner and not stopped since: starts with the Supervisor.
    pub enabled: bool,
    pub name: Option<String>,
}

pub fn load(paths: &Paths) -> Stored {
    std::fs::read(paths.stored())
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

fn save(paths: &Paths, stored: &Stored) -> Result<()> {
    std::fs::create_dir_all(&paths.root)?;
    let tmp = paths.root.join("state.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(stored)?)?;
    std::fs::rename(tmp, paths.stored())?;
    Ok(())
}

fn update_stored(paths: &Paths, change: impl FnOnce(&mut Stored)) -> Result<Stored> {
    let mut stored = load(paths);
    change(&mut stored);
    save(paths, &stored)?;
    Ok(stored)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Stopped,
    Starting,
    Running {
        name: String,
    },
    /// The CLI asked for a sign-in: the account's sign-in ended or was revoked.
    SignedOut,
    Error {
        message: String,
    },
}

/// What a line of the tunnel's output says.
#[derive(Debug, PartialEq)]
pub enum LineEvent {
    Running(String),
    NeedsSignIn,
}

pub fn classify(line: &str) -> Option<LineEvent> {
    if let Some(start) = line.find("https://vscode.dev/tunnel/") {
        let rest = &line[start + "https://vscode.dev/tunnel/".len()..];
        let name: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !name.is_empty() {
            return Some(LineEvent::Running(name));
        }
    }
    if line.contains("To grant access to the server")
        || line.contains("/login/device")
        || line.contains("microsoft.com/devicelogin")
    {
        return Some(LineEvent::NeedsSignIn);
    }
    None
}

struct Inner {
    phase: Phase,
    /// Bumped by every start and stop: output and exits of an older child are ignored.
    generation: u64,
    /// Ends the child; the reply comes once it has gone.
    kill: Option<tokio::sync::oneshot::Sender<tokio::sync::oneshot::Sender<()>>>,
    log: VecDeque<String>,
    running_since: Option<Instant>,
    restarts: u32,
}

/// The tunnel child of one Supervisor.
pub struct Manager {
    inner: std::sync::Mutex<Inner>,
    /// Start, stop, install and removal one at a time.
    op: tokio::sync::Mutex<()>,
}

impl Default for Manager {
    fn default() -> Self {
        Self {
            inner: std::sync::Mutex::new(Inner {
                phase: Phase::Stopped,
                generation: 0,
                kill: None,
                log: VecDeque::new(),
                running_since: None,
                restarts: 0,
            }),
            op: tokio::sync::Mutex::new(()),
        }
    }
}

impl Manager {
    pub fn phase(&self) -> Phase {
        self.inner.lock().unwrap().phase.clone()
    }
}

fn command(program: &Path, args: &[String]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    crate::child_process::hide_tokio(&mut command);
    for key in crate::child_process::supervisor_secret_env() {
        command.env_remove(key);
    }
    command
        .env("PATH", crate::acp::child_path())
        .args(args)
        .current_dir(crate::config::home_dir())
        .stdin(Stdio::null());
    command
}

async fn run(program: &Path, args: &[String], timeout: u64) -> Result<(bool, String)> {
    let mut command = command(program, args);
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(timeout), command.output())
        .await
        .map_err(|_| anyhow!("The VS Code CLI did not answer within {timeout} seconds"))??;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok((
        output.status.success(),
        text.trim().chars().take(2000).collect(),
    ))
}

/// Who the CLI is signed in as: `Some(provider)` when signed in, the
/// provider being `None` when the CLI does not say which.
pub async fn signed_in(paths: &Paths) -> Result<Option<Option<String>>> {
    let args = vec![
        "tunnel".into(),
        "user".into(),
        "show".into(),
        "--cli-data-dir".into(),
        paths.cli_data().to_string_lossy().into_owned(),
    ];
    let (ok, text) = run(&paths.executable(), &args, 15).await?;
    if !ok {
        return Ok(None);
    }
    let lower = text.to_ascii_lowercase();
    Ok(Some(if lower.contains("github") {
        Some("github".into())
    } else if lower.contains("microsoft") {
        Some("microsoft".into())
    } else {
        None
    }))
}

fn installed(paths: &Paths, stored: &Stored) -> bool {
    stored.installed.is_some() && paths.executable().is_file()
}

/// The tunnel's state for Settings and the "Open in VS Code" action.
pub async fn status(state: &Supervisor) -> Value {
    let paths = Paths::for_supervisor(state);
    let stored = load(&paths);
    let (phase, log) = {
        let inner = state.vscode_tunnel.inner.lock().unwrap();
        (
            inner.phase.clone(),
            inner.log.iter().cloned().collect::<Vec<_>>(),
        )
    };
    let job = state.management_jobs.lock().unwrap().get(JOB).cloned();
    let is_installed = installed(&paths, &stored);
    let mut signed_in_now = Value::Null;
    let mut account = Value::Null;
    let mut error = Value::Null;
    let mut url = Value::Null;
    let mut name = json!(stored.name);
    let label = match (&phase, is_installed) {
        (_, false) => "notInstalled",
        (Phase::Running { name: running }, true) => {
            signed_in_now = json!(true);
            url = json!(tunnel_url(running));
            name = json!(running);
            "running"
        }
        (Phase::Starting, true) => "starting",
        (Phase::SignedOut, true) => {
            signed_in_now = json!(false);
            "signedOut"
        }
        (Phase::Error { .. } | Phase::Stopped, true) => {
            if let Phase::Error { message } = &phase {
                error = json!(message);
            }
            match signed_in(&paths).await {
                Ok(Some(provider)) => {
                    signed_in_now = json!(true);
                    account = json!(provider);
                    if matches!(phase, Phase::Error { .. }) {
                        "error"
                    } else {
                        "stopped"
                    }
                }
                Ok(None) => {
                    signed_in_now = json!(false);
                    "signedOut"
                }
                Err(e) => {
                    error = json!(format!("{e:#}"));
                    "error"
                }
            }
        }
    };
    json!({
        "supported": this_platform().is_some(),
        "platform": this_platform(),
        "licenseUrl": LICENSE_URL,
        "privacyUrl": PRIVACY_URL,
        "licenseAcceptedAt": stored.license_accepted_at,
        "installed": stored.installed.as_ref().filter(|_| is_installed).map(|found| json!({
            "version": found.version,
            "sha256": found.sha256,
            "platform": found.platform,
            "sourceUrl": found.source_url,
            "installedAt": found.installed_at,
            "path": paths.executable(),
        })),
        "enabled": stored.enabled,
        "state": label,
        "signedIn": signed_in_now,
        "account": account,
        "name": name,
        "url": url,
        "error": error,
        "log": log,
        "signInAvailable": cfg!(unix),
        "cliDataDir": paths.cli_data(),
        "job": job,
    })
}

fn job(state: &Supervisor, value: Value) {
    state
        .management_jobs
        .lock()
        .unwrap()
        .insert(JOB.into(), value);
}

fn running_job(state: &Supervisor) -> bool {
    state
        .management_jobs
        .lock()
        .unwrap()
        .get(JOB)
        .is_some_and(|job| job["state"] == "running")
}

/// Record the owner's acceptance of Microsoft's terms, then download, check and
/// install the latest CLI in the background (the `vscode-tunnel` job).
pub fn begin_install(state: Arc<Supervisor>, accept_license: bool) -> Result<()> {
    let paths = Paths::for_supervisor(&state);
    let platform = this_platform()
        .ok_or_else(|| anyhow!("Microsoft publishes no VS Code CLI for this device's platform"))?;
    if load(&paths).license_accepted_at.is_none() {
        ensure!(
            accept_license,
            "Accept the Visual Studio Code Server License Terms first"
        );
        update_stored(&paths, |stored| {
            stored.license_accepted_at = Some(chrono::Utc::now().to_rfc3339());
            stored.license_terms = Some(LICENSE_URL.into());
        })?;
    }
    ensure!(
        !running_job(&state),
        "The VS Code CLI is already being installed"
    );
    job(&state, json!({"state":"running","action":"install"}));
    tokio::spawn(async move {
        let result = install(&state, platform).await;
        job(
            &state,
            match result {
                Ok(found) => {
                    json!({"state":"completed","action":"install","version":found.version,"sha256":found.sha256})
                }
                Err(error) => {
                    json!({"state":"failed","action":"install","error":format!("{error:#}")})
                }
            },
        );
    });
    Ok(())
}

async fn install(state: &Arc<Supervisor>, platform: &str) -> Result<Installed> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .build()?;
    let release: Release = client
        .get(release_url(platform))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("Read Microsoft's VS Code CLI release")?;
    let release = checked_release(release)?;
    let paths = Paths::for_supervisor(state);
    std::fs::create_dir_all(&paths.root)?;
    let stage = tempfile::tempdir_in(&paths.root)?;
    let archive = stage.path().join("cli-archive");
    download(&client, &release.url, &archive, &release.sha256hash)
        .await
        .context("Download the VS Code CLI from Microsoft")?;
    install_archive(state, platform, &release, &archive, stage.path()).await
}

async fn download(
    client: &reqwest::Client,
    url: &str,
    target: &Path,
    expected: &str,
) -> Result<()> {
    let mut response = client.get(url).send().await?.error_for_status()?;
    ensure!(
        response.content_length().unwrap_or(0) <= ARCHIVE_LIMIT,
        "The VS Code CLI archive is too large"
    );
    let mut file = std::fs::File::create(target)?;
    let mut hash = Sha256::new();
    let mut count = 0u64;
    while let Some(bytes) = response.chunk().await? {
        count += bytes.len() as u64;
        ensure!(
            count <= ARCHIVE_LIMIT,
            "The VS Code CLI archive is too large"
        );
        hash.update(&bytes);
        file.write_all(&bytes)?;
    }
    file.sync_all()?;
    let actual = hex::encode(hash.finalize());
    ensure!(
        actual == expected,
        "The VS Code CLI does not match the SHA-256 Microsoft published ({actual} instead of {expected})"
    );
    Ok(())
}

/// Take the single executable out of a checked archive.
pub fn extract(platform: &str, archive: &Path, into: &Path) -> Result<PathBuf> {
    let name = executable_name(platform);
    let target = into.join(name);
    if zipped(platform) {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
        ensure!(zip.len() < 100, "Unexpected VS Code CLI archive");
        let index = (0..zip.len())
            .find(|&i| {
                zip.by_index(i).is_ok_and(|entry| {
                    entry.is_file()
                        && entry
                            .enclosed_name()
                            .is_some_and(|path| path == Path::new(name))
                })
            })
            .ok_or_else(|| anyhow!("The VS Code CLI archive has no {name}"))?;
        let mut entry = zip.by_index(index)?;
        ensure!(
            entry.size() <= 4 * ARCHIVE_LIMIT,
            "The VS Code CLI is too large"
        );
        std::io::copy(&mut entry, &mut std::fs::File::create(&target)?)?;
    } else {
        let out = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(into)
            .arg(name)
            .output()
            .context("Run tar")?;
        ensure!(
            out.status.success(),
            "Cannot extract the VS Code CLI: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
        let meta = std::fs::symlink_metadata(&target)?;
        ensure!(meta.is_file(), "The VS Code CLI archive has no {name} file");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(target)
}

/// Install a downloaded, checked archive: extract it, make sure the executable
/// reports the version Microsoft named, and replace the installed one (the
/// tunnel stops for the swap and starts again).
pub async fn install_archive(
    state: &Arc<Supervisor>,
    platform: &str,
    release: &Release,
    archive: &Path,
    stage: &Path,
) -> Result<Installed> {
    let unpacked = stage.join("unpacked");
    std::fs::create_dir_all(&unpacked)?;
    let staged = extract(platform, archive, &unpacked)?;
    let (ok, version) = run(&staged, &["--version".into()], 30).await?;
    ensure!(
        ok && version.contains(&release.product_version),
        "The downloaded VS Code CLI reports {version:?}, not {}",
        release.product_version
    );
    let sha256 = hex::encode(Sha256::digest(std::fs::read(archive)?));
    let _op = state.vscode_tunnel.op.lock().await;
    let was_running = !matches!(
        state.vscode_tunnel.phase(),
        Phase::Stopped | Phase::SignedOut | Phase::Error { .. }
    );
    if was_running {
        stop_child(state).await;
    }
    let paths = Paths::for_supervisor(state);
    let target = paths.executable();
    std::fs::create_dir_all(target.parent().unwrap())?;
    std::fs::rename(&staged, &target)?;
    let found = Installed {
        version: release.product_version.clone(),
        sha256,
        platform: platform.into(),
        source_url: release.url.clone(),
        installed_at: chrono::Utc::now().to_rfc3339(),
    };
    let stored = update_stored(&paths, |stored| stored.installed = Some(found.clone()))?;
    drop(_op);
    if was_running && stored.enabled {
        let _ = start(state.clone()).await;
    }
    Ok(found)
}

/// Start the tunnel and keep it running across Supervisor restarts. Refused
/// until the CLI is installed and signed in.
pub async fn start(state: Arc<Supervisor>) -> Result<Phase> {
    let _op = state.vscode_tunnel.op.lock().await;
    let paths = Paths::for_supervisor(&state);
    let stored = load(&paths);
    ensure!(installed(&paths, &stored), "Install the VS Code CLI first");
    ensure!(
        stored.license_accepted_at.is_some(),
        "Accept the Visual Studio Code Server License Terms first"
    );
    if matches!(
        state.vscode_tunnel.phase(),
        Phase::Starting | Phase::Running { .. }
    ) {
        update_stored(&paths, |stored| stored.enabled = true)?;
        return Ok(state.vscode_tunnel.phase());
    }
    if signed_in(&paths).await?.is_none() {
        state.vscode_tunnel.inner.lock().unwrap().phase = Phase::SignedOut;
        bail!("Sign in to GitHub or Microsoft first");
    }
    let name = stored
        .name
        .clone()
        .unwrap_or_else(|| tunnel_name(&hostname_text(), &paths.root.to_string_lossy()));
    update_stored(&paths, |stored| {
        stored.enabled = true;
        stored.name = Some(name.clone());
    })?;
    state.vscode_tunnel.inner.lock().unwrap().restarts = 0;
    spawn_child(&state, &paths, &name).await?;
    Ok(state.vscode_tunnel.phase())
}

fn hostname_text() -> String {
    hostname::get()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

async fn spawn_child(state: &Arc<Supervisor>, paths: &Paths, name: &str) -> Result<()> {
    std::fs::create_dir_all(paths.cli_data())?;
    // A tunnel left by an earlier Supervisor process (one that was killed)
    // still holds this data directory: the CLI's own `kill` ends it.
    let kill_args = vec![
        "tunnel".into(),
        "kill".into(),
        "--cli-data-dir".into(),
        paths.cli_data().to_string_lossy().into_owned(),
    ];
    let _ = run(&paths.executable(), &kill_args, 15).await;
    let mut command = command(&paths.executable(), &tunnel_args(name, &paths.cli_data()));
    command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().context("Start the VS Code tunnel")?;
    let pid = child.id();
    let (kill_tx, kill_rx) = tokio::sync::oneshot::channel::<tokio::sync::oneshot::Sender<()>>();
    let generation = {
        let mut inner = state.vscode_tunnel.inner.lock().unwrap();
        inner.generation += 1;
        inner.phase = Phase::Starting;
        inner.kill = Some(kill_tx);
        inner.log.clear();
        inner.running_since = None;
        inner.generation
    };
    let mut readers = Vec::new();
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
    ]
    .into_iter()
    .flatten()
    {
        let state = state.clone();
        readers.push(tokio::spawn(async move {
            let mut lines = BufReader::new(pipe).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let event = classify(&line);
                let mut inner = state.vscode_tunnel.inner.lock().unwrap();
                if inner.generation != generation {
                    return;
                }
                inner.log.push_back(line.chars().take(500).collect());
                while inner.log.len() > LOG_LINES {
                    inner.log.pop_front();
                }
                match event {
                    Some(LineEvent::Running(name)) => {
                        inner.phase = Phase::Running { name };
                        inner.running_since.get_or_insert_with(Instant::now);
                    }
                    Some(LineEvent::NeedsSignIn) => {
                        // A device-code prompt nobody reads: stop, and say so.
                        inner.phase = Phase::SignedOut;
                        inner.generation += 1;
                        if let Some(kill) = inner.kill.take() {
                            let _ = kill.send(tokio::sync::oneshot::channel().0);
                        }
                        return;
                    }
                    None => {}
                }
            }
        }));
    }
    let watchdog = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(START_TIMEOUT).await;
        let mut inner = watchdog.vscode_tunnel.inner.lock().unwrap();
        if inner.generation == generation && inner.phase == Phase::Starting {
            let tail: Vec<_> = inner.log.iter().rev().take(6).rev().cloned().collect();
            inner.phase = Phase::Error {
                message: format!(
                    "The VS Code tunnel did not connect within {} seconds: {}",
                    START_TIMEOUT.as_secs(),
                    tail.join("\n")
                ),
            };
            inner.generation += 1;
            if let Some(kill) = inner.kill.take() {
                let _ = kill.send(tokio::sync::oneshot::channel().0);
            }
        }
    });
    let state = state.clone();
    tokio::spawn(async move {
        let killed = tokio::select! {
            status = child.wait() => { let _ = status; None }
            reply = kill_rx => reply.ok(),
        };
        if let Some(reply) = killed {
            terminate(&mut child, pid).await;
            let _ = reply.send(());
        } else if let Some(pid) = pid {
            // The CLI exited; end the server processes it left in its group.
            #[cfg(unix)]
            crate::child_process::kill_process_group(pid);
            #[cfg(not(unix))]
            let _ = pid;
        }
        // The last lines say why it ended; they may still be in the pipes.
        let _ = tokio::time::timeout(
            Duration::from_secs(1),
            futures_util::future::join_all(readers),
        )
        .await;
        let restart = {
            let mut inner = state.vscode_tunnel.inner.lock().unwrap();
            if inner.generation != generation {
                return;
            }
            inner.kill = None;
            let ran = inner.running_since.take().map(|since| since.elapsed());
            if inner.restarts < 5 && ran.is_some_and(|ran| ran >= Duration::from_secs(60)) {
                // It ran, then lost its connection or crashed: try again.
                if ran.is_some_and(|ran| ran >= Duration::from_secs(600)) {
                    inner.restarts = 0;
                }
                inner.restarts += 1;
                inner.phase = Phase::Starting;
                true
            } else {
                let tail: Vec<_> = inner.log.iter().rev().take(6).rev().cloned().collect();
                inner.phase = Phase::Error {
                    message: if tail.is_empty() {
                        "The VS Code tunnel exited.".into()
                    } else {
                        format!("The VS Code tunnel exited: {}", tail.join("\n"))
                    },
                };
                false
            }
        };
        if restart {
            respawn(state, generation).await;
        }
    });
    Ok(())
}

/// Start the tunnel again after it exited on its own, unless the owner
/// stopped or restarted it meanwhile. Boxed: it closes the cycle through
/// `spawn_child`.
fn respawn(
    state: Arc<Supervisor>,
    generation: u64,
) -> futures_util::future::BoxFuture<'static, ()> {
    Box::pin(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let paths = Paths::for_supervisor(&state);
        let stored = load(&paths);
        let current = state.vscode_tunnel.inner.lock().unwrap().generation == generation;
        if !current || !stored.enabled {
            return;
        }
        if let Some(name) = stored.name {
            if let Err(error) = spawn_child(&state, &paths, &name).await {
                state.vscode_tunnel.inner.lock().unwrap().phase = Phase::Error {
                    message: format!("{error:#}"),
                };
            }
        }
    })
}

/// SIGTERM to the tunnel's process group, then SIGKILL after five seconds.
async fn terminate(child: &mut tokio::process::Child, pid: Option<u32>) {
    #[cfg(unix)]
    if let Some(pid) = pid {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGTERM);
        }
    }
    if tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .is_err()
    {
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    #[cfg(unix)]
    if let Some(pid) = pid {
        crate::child_process::kill_process_group(pid);
    }
    #[cfg(not(unix))]
    let _ = pid;
}

/// End the child, if any, and wait (bounded) until it has gone.
async fn stop_child(state: &Supervisor) {
    let kill = {
        let mut inner = state.vscode_tunnel.inner.lock().unwrap();
        inner.generation += 1;
        inner.phase = Phase::Stopped;
        inner.running_since = None;
        inner.kill.take()
    };
    if let Some(kill) = kill {
        let (reply, gone) = tokio::sync::oneshot::channel();
        if kill.send(reply).is_ok() {
            // `terminate` waits up to five seconds before SIGKILL.
            let _ = tokio::time::timeout(Duration::from_secs(10), gone).await;
        }
    }
}

/// Stop the tunnel; it no longer starts with the Supervisor.
pub async fn stop(state: &Supervisor) -> Result<()> {
    let _op = state.vscode_tunnel.op.lock().await;
    let paths = Paths::for_supervisor(state);
    if paths.stored().exists() {
        update_stored(&paths, |stored| stored.enabled = false)?;
    }
    stop_child(state).await;
    Ok(())
}

/// Stop the tunnel and sign the CLI out of its account.
pub async fn sign_out(state: &Supervisor) -> Result<()> {
    stop(state).await?;
    let paths = Paths::for_supervisor(state);
    ensure!(
        paths.executable().is_file(),
        "The VS Code CLI is not installed"
    );
    let args = vec![
        "tunnel".into(),
        "user".into(),
        "logout".into(),
        "--cli-data-dir".into(),
        paths.cli_data().to_string_lossy().into_owned(),
    ];
    let (ok, text) = run(&paths.executable(), &args, 30).await?;
    ensure!(
        ok || text.to_ascii_lowercase().contains("not logged in"),
        "Sign-out failed: {text}"
    );
    Ok(())
}

/// Stop the tunnel, remove its registration from the account (best effort),
/// and delete the CLI, its sign-in and the recorded acceptance.
pub async fn uninstall(state: &Supervisor) -> Result<()> {
    stop(state).await?;
    let _op = state.vscode_tunnel.op.lock().await;
    ensure!(!running_job(state), "The VS Code CLI is being installed");
    let paths = Paths::for_supervisor(state);
    if paths.executable().is_file() {
        let args = vec![
            "tunnel".into(),
            "unregister".into(),
            "--cli-data-dir".into(),
            paths.cli_data().to_string_lossy().into_owned(),
        ];
        let _ = run(&paths.executable(), &args, 30).await;
    }
    if paths.root.exists() {
        std::fs::remove_dir_all(&paths.root)?;
    }
    state.management_jobs.lock().unwrap().remove(JOB);
    Ok(())
}

/// The sign-in terminal's program and arguments.
pub fn sign_in_program(state: &Supervisor, provider: &str) -> Result<(String, Vec<String>)> {
    let paths = Paths::for_supervisor(state);
    let stored = load(&paths);
    ensure!(installed(&paths, &stored), "Install the VS Code CLI first");
    std::fs::create_dir_all(paths.cli_data())?;
    Ok((
        paths.executable().to_string_lossy().into_owned(),
        login_args(provider, &paths.cli_data()),
    ))
}

/// After the sign-in terminal ends: record whether the CLI is signed in now
/// (the `signIn` job the sign-in window polls), and start a tunnel the owner
/// had turned on.
pub async fn after_sign_in(state: Arc<Supervisor>) {
    job(&state, json!({"state":"running","action":"signIn"}));
    let paths = Paths::for_supervisor(&state);
    let value = match signed_in(&paths).await {
        Ok(Some(_)) => {
            if matches!(state.vscode_tunnel.phase(), Phase::SignedOut) {
                state.vscode_tunnel.inner.lock().unwrap().phase = Phase::Stopped;
            }
            if load(&paths).enabled {
                let _ = start(state.clone()).await;
            }
            json!({"state":"completed","action":"signIn","signedIn":true})
        }
        Ok(None) => json!({"state":"completed","action":"signIn","signedIn":false}),
        Err(error) => json!({"state":"failed","action":"signIn","error":format!("{error:#}")}),
    };
    job(&state, value);
}

/// Mark the sign-in check as running before the window hears of the exit.
pub fn begin_sign_in_check(state: &Supervisor) {
    job(state, json!({"state":"running","action":"signIn"}));
}

/// Start a tunnel the owner left on when the Supervisor stopped.
pub fn spawn_autostart(state: Arc<Supervisor>) {
    let paths = Paths::for_supervisor(&state);
    let stored = load(&paths);
    if !stored.enabled || !installed(&paths, &stored) {
        return;
    }
    tokio::spawn(async move {
        if let Err(error) = start(state).await {
            tracing::warn!(%error, "the VS Code tunnel did not start with the Supervisor");
        }
    });
}

#[cfg(test)]
#[path = "vscode_tunnel_tests.rs"]
mod tests;
