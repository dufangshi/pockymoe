//! Resolve the installation actually selected by the harness, never a second PATH copy.
use crate::{acp::builtin_agents, Supervisor};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

const VERSION_FAILURE_TTL: Duration = Duration::from_secs(60);
const MAX_VERSION_CACHE_ENTRIES: usize = 128;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct VersionCacheKey {
    real_path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
}

#[derive(Clone, Debug)]
enum CachedVersion {
    Version(String),
    Failed(Instant),
}

fn version_cache() -> &'static Mutex<HashMap<VersionCacheKey, CachedVersion>> {
    static CACHE: OnceLock<Mutex<HashMap<VersionCacheKey, CachedVersion>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn version_cache_key(real_path: &Path) -> Option<VersionCacheKey> {
    let meta = std::fs::metadata(real_path).ok()?;
    Some(VersionCacheKey {
        real_path: real_path.to_path_buf(),
        modified: meta.modified().ok(),
        size: meta.len(),
    })
}

async fn probe_version_cached(
    path: &Path,
    real_path: &Path,
    failure_ttl: Duration,
) -> Option<String> {
    let key = version_cache_key(real_path);
    if let Some(ref key) = key {
        let cache = version_cache().lock().unwrap();
        match cache.get(key) {
            Some(CachedVersion::Version(version)) => return Some(version.clone()),
            Some(CachedVersion::Failed(at)) if at.elapsed() < failure_ttl => return None,
            _ => {}
        }
    }
    let parsed = match output(path, &["--version".into()], 5).await {
        Ok(version) => {
            let line = version.lines().next().unwrap_or_default();
            line.chars()
                .any(|c| c.is_ascii_digit())
                .then(|| line.chars().take(100).collect::<String>())
        }
        Err(_) => None,
    };
    if let Some(key) = key {
        let mut cache = version_cache().lock().unwrap();
        // Drop any previous mtime/size entry for the same binary after an update.
        cache.retain(|existing, _| existing.real_path != key.real_path);
        if cache.len() >= MAX_VERSION_CACHE_ENTRIES {
            cache.retain(|_, value| {
                !matches!(value, CachedVersion::Failed(at) if at.elapsed() >= failure_ttl)
            });
            if cache.len() >= MAX_VERSION_CACHE_ENTRIES {
                cache.clear();
            }
        }
        let entry = match &parsed {
            Some(version) => CachedVersion::Version(version.clone()),
            None => CachedVersion::Failed(Instant::now()),
        };
        cache.insert(key, entry);
    }
    parsed
}

pub fn harness_prefix() -> PathBuf {
    crate::config::home_dir().join(".local/share/remote-codex/harnesses")
}
pub fn harness_bin() -> PathBuf {
    if cfg!(windows) {
        harness_prefix()
    } else {
        harness_prefix().join("bin")
    }
}
fn npm_package(id: &str) -> Option<&'static str> {
    match id {
        "codex" => Some("@openai/codex"),
        "claude" => Some("@anthropic-ai/claude-code"),
        "gemini" => Some("@google/gemini-cli"),
        "copilot" => Some("@github/copilot"),
        "opencode" => Some("opencode-ai"),
        // DSH ships ACP and its Web console bundle in one package; `latest`
        // is its current release candidate while it publishes no stable line.
        "deepseek" => Some("@deepseek-ai/dsh"),
        _ => None,
    }
}
pub fn can_install(id: &str) -> bool {
    npm_package(id).is_some() || (!cfg!(windows) && official_installer(id).is_some())
}
/// The official install script of a harness that ships its own installer
/// (Unix only). Templates can never supply a URL or command.
fn official_installer(id: &str) -> Option<&'static str> {
    match id {
        "grok" => Some("https://x.ai/cli/install.sh"),
        "cursor" => Some("https://cursor.com/install"),
        // Installs `agy` into ~/.local/bin; `agy` then updates itself.
        "antigravity" => Some("https://antigravity.google/cli/install.sh"),
        _ => None,
    }
}
/// Why a harness has no Install action.
fn no_installer(id: &str) -> &'static str {
    if official_installer(id).is_some() {
        "This harness has no managed installer on Windows. Install it with its own installer."
    } else {
        "This harness has no managed installer. Install it with its own installer."
    }
}
pub async fn ensure_adapter(def: &crate::acp::catalog::AcpAgentDef) -> Result<()> {
    crate::acp::dependencies::ensure(def, false).await
}
pub async fn install_harness(state: &Supervisor, id: &str) -> Result<()> {
    let _install = state.harness_install_gate.lock().await;
    let def = builtin_agents(state.config.acp_command.as_deref())
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| anyhow!("Unknown harness"))?;
    if let Ok(found) = inspect(&def.base_command, id).await {
        if !found.path.starts_with(harness_bin()) {
            bail!(
                "A harness is already installed. Use Update to preserve the selected installation."
            );
        }
    }
    if let Some(package) = npm_package(id) {
        crate::node_runtime::ensure().await?;
        let command = shell_words::join([
            "npm",
            "install",
            "--global",
            "--prefix",
            &harness_prefix().to_string_lossy(),
            &format!("{package}@latest"),
            "--no-audit",
            "--no-fund",
        ]);
        let parsed = crate::acp::rpc::parse_spawn_command(&command)?;
        output(Path::new(&parsed.program), &parsed.args, 600).await?;
    } else if let Some(url) = official_installer(id).filter(|_| !cfg!(windows)) {
        let response = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?
            .get(url)
            .send()
            .await?
            .error_for_status()?;
        let script = crate::http_body::limited(response, 1024 * 1024).await?;
        let tmp = tempfile::tempdir()?;
        let file = tmp.path().join("install.sh");
        std::fs::write(&file, script)?;
        // Official installers only; templates can never supply a URL or command.
        output(
            &resolve("bash")?,
            &[file.to_string_lossy().into_owned()],
            600,
        )
        .await?;
    } else {
        bail!(no_installer(id));
    }
    let installed = inspect(&def.base_command, id)
        .await
        .context("Installer finished, but harness could not be found")?;
    verify_executable(&installed).await?;
    crate::acp::dependencies::ensure(&def, false).await?;
    state.restart_harness(id).await?;
    Ok(())
}

async fn verify_executable(installation: &Installation) -> Result<()> {
    let version = output(&installation.path, &["--version".into()], 30)
        .await
        .context("Installed executable could not run --version")?;
    if !version.chars().any(|c| c.is_ascii_digit()) {
        bail!("Installed executable did not report a version");
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Installation {
    pub path: PathBuf,
    pub real_path: PathBuf,
    pub manager: String,
    pub version: Option<String>,
    pub update: Vec<String>,
    pub reason: Option<String>,
}

pub async fn output(program: &Path, args: &[String], timeout: u64) -> Result<String> {
    let mut command = tokio::process::Command::new(program);
    crate::child_process::hide_tokio(&mut command);
    for key in crate::child_process::supervisor_secret_env() {
        command.env_remove(key);
    }
    command
        .env("PATH", crate::acp::child_path())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let result = tokio::time::timeout(Duration::from_secs(timeout), command.output()).await??;
    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        let detail: String = stderr
            .chars()
            .rev()
            .take(4000)
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        bail!("Command failed ({}): {}", result.status, detail.trim());
    }
    Ok(String::from_utf8_lossy(&result.stdout).trim().to_string())
}

pub fn resolve(command: &str) -> Result<PathBuf> {
    crate::acp::resolve_executable(command)
        .ok_or_else(|| anyhow!("Executable not found: {command}"))
}

fn text_path(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn npm_shim_target(path: &Path) -> Option<PathBuf> {
    if !matches!(
        path.extension().and_then(|v| v.to_str()),
        Some("cmd" | "ps1")
    ) {
        return None;
    }
    let source = std::fs::read_to_string(path).ok()?.replace('\\', "/");
    for quoted in source.split('"') {
        let Some(start) = quoted.find("node_modules/") else {
            continue;
        };
        let relative = &quoted[start..];
        if ![".js", ".mjs", ".cjs"]
            .iter()
            .any(|suffix| relative.ends_with(suffix))
            || relative.split('/').any(|part| part == "..")
        {
            continue;
        }
        let target = path.parent()?.join(relative);
        if target.is_file() {
            return target.canonicalize().ok();
        }
    }
    None
}

pub fn installation(path: PathBuf, agent: &str) -> Installation {
    let real = npm_shim_target(&path)
        .unwrap_or_else(|| path.canonicalize().unwrap_or_else(|_| path.clone()));
    let mut found = Installation {
        path,
        real_path: real.clone(),
        manager: "manual".into(),
        version: None,
        update: vec![],
        reason: Some("Update using the installer that owns this executable.".into()),
    };
    // App bundles are owned by the desktop application's updater, not npm.
    if real
        .components()
        .any(|c| c.as_os_str().to_string_lossy().ends_with(".app"))
    {
        found.manager = "app".into();
        found.reason =
            Some("Bundled with a desktop app. Update that app to update this harness.".into());
        return found;
    }
    for ancestor in real.ancestors().skip(1) {
        if let Some(parent) = ancestor.parent() {
            if matches!(
                parent.file_name().and_then(|v| v.to_str()),
                Some("Cellar" | "Caskroom")
            ) {
                if let (Some(prefix), Some(name)) = (parent.parent(), ancestor.file_name()) {
                    let brew = prefix.join("bin/brew");
                    if brew.is_file() {
                        found.manager = "homebrew".into();
                        found.reason = None;
                        found.update = vec![
                            text_path(&brew),
                            "upgrade".into(),
                            if parent.ends_with("Caskroom") {
                                "--cask"
                            } else {
                                "--formula"
                            }
                            .into(),
                            name.to_string_lossy().into_owned(),
                        ];
                        return found;
                    }
                }
            }
        }
        let Ok(raw) = std::fs::read(ancestor.join("package.json")) else {
            continue;
        };
        let Ok(package) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        let Some(name) = package["name"].as_str() else {
            continue;
        };
        // Only global npm layouts; workspace, pnpm stores, and arbitrary package names
        // must not be reinterpreted as a global npm install.
        let allowed = matches!(
            name,
            "@openai/codex"
                | "@anthropic-ai/claude-code"
                | "@google/gemini-cli"
                | "@github/copilot"
                | "opencode-ai"
                | "@deepseek-ai/dsh"
                | "@agentclientprotocol/codex-acp"
                | "@agentclientprotocol/claude-agent-acp"
                | "pockymoe"
                // Global npm installs from before the native runtime and the rename.
                | "remote-codex"
        );
        if !allowed {
            continue;
        }
        let Some(modules) = ancestor
            .ancestors()
            .find(|p| p.file_name().is_some_and(|v| v == "node_modules"))
        else {
            continue;
        };
        let Some(parent) = modules.parent() else {
            continue;
        };
        let prefix = if parent.ends_with("lib") {
            parent.parent().unwrap_or(parent)
        } else {
            parent
        };
        found.version = package["version"].as_str().map(str::to_owned);
        let mut npm = modules.join("npm/bin/npm-cli.js");
        let node = if cfg!(windows) {
            let local = prefix.join("node.exe");
            if local.is_file() {
                local
            } else {
                which::which("node").unwrap_or(local)
            }
        } else {
            prefix.join("bin/node")
        };
        // Windows npm often stores global packages in AppData, while npm itself
        // lives next to node.exe. --prefix still pins the installation being updated.
        if cfg!(windows) && !npm.is_file() {
            if let Some(parent) = node.parent() {
                npm = parent.join("node_modules/npm/bin/npm-cli.js");
            }
        }
        if npm.is_file() && node.is_file() {
            found.manager = "npm".into();
            found.version = package["version"].as_str().map(str::to_owned);
            found.reason = None;
            found.update = vec![
                text_path(&node),
                text_path(&npm),
                "install".into(),
                "--global".into(),
                "--prefix".into(),
                text_path(prefix),
                format!("{name}@latest"),
                "--no-audit".into(),
                "--no-fund".into(),
            ];
            return found;
        }
    }
    if agent == "claude"
        && real
            .to_string_lossy()
            .replace('\\', "/")
            .contains("/.local/share/claude/versions/")
    {
        found.manager = "native".into();
        found.update = vec![text_path(&found.path), "update".into()];
        found.reason = None;
    }
    found
}

/// An official-installer harness in its installer's location, which `<exe> update` updates.
fn updates_itself(agent: &str, real_path: &Path, home: &Path) -> bool {
    match agent {
        "grok" => real_path.starts_with(home.join(".grok")),
        "cursor" | "antigravity" => real_path.starts_with(home.join(".local")),
        _ => false,
    }
}

pub async fn inspect(command: &str, agent: &str) -> Result<Installation> {
    let mut found = installation(resolve(command)?, agent);
    if found.path.starts_with(harness_bin()) && npm_package(agent).is_some() {
        let parsed = crate::acp::rpc::parse_spawn_command(&shell_words::join([
            "npm",
            "install",
            "--global",
            "--prefix",
            &harness_prefix().to_string_lossy(),
            &format!("{}@latest", npm_package(agent).unwrap()),
            "--no-audit",
            "--no-fund",
        ]))?;
        found.manager = "pockymoe".into();
        found.reason = None;
        found.update = vec![parsed.program];
        found.update.extend(parsed.args);
    } else if updates_itself(agent, &found.real_path, &crate::config::home_dir()) {
        found.manager = "native".into();
        found.reason = None;
        found.update = vec![text_path(&found.path), "update".into()];
    }
    if found.version.is_some() {
        return Ok(found);
    }
    found.version = probe_version_cached(&found.path, &found.real_path, VERSION_FAILURE_TTL).await;
    Ok(found)
}

fn dto(found: Installation) -> Value {
    json!({"path":found.path,"resolvedPath":found.real_path,"version":found.version,"manager":found.manager,"canUpdate":!found.update.is_empty(),"updateCommand":shell_words::join(&found.update),"reason":found.reason})
}

pub async fn inventory(state: &Supervisor) -> Value {
    let native = crate::upstreams::native::inventory_at(
        &crate::upstreams::directory(&state.config.database_url),
        &builtin_agents(state.config.acp_command.as_deref())
            .iter()
            .map(|def| (def.id.clone(), state.upstream_home(&def.id)))
            .collect::<BTreeMap<_, _>>(),
    )
    .unwrap_or_default();
    let rows = futures_util::future::join_all(builtin_agents(state.config.acp_command.as_deref()).into_iter().map(|def| {
        let native = native.clone();
        async move {
        let (base, adapter) = tokio::join!(inspect(&def.base_command, &def.id), async {
            if def.transport == "adapter" { Some(adapter_inventory(&def).await) } else { None }
        });
        let job = state.management_jobs.lock().unwrap().get(&def.id).cloned();
        let base=base.map(dto).unwrap_or_else(|_|json!({"installed":false,"canInstall":can_install(&def.id),"canUpdate":false,"path":"","resolvedPath":"","manager":"pockymoe","reason":if can_install(&def.id){""}else{no_installer(&def.id)}}));
        let adapter_command = (def.transport == "adapter").then_some(&def.server_command);
        let sign_in_required = state.harness_sign_in_error(&def.id);
        let native_status = native.get(&def.id).cloned().unwrap_or_else(|| json!({"available":false,"active":false,"kind":"config"}));
        let account_status = match native_status["available"].as_bool() {
            Some(true) => "signedIn",
            Some(false) => "notSignedIn",
            None => "unknown",
        };
        let mut entry = json!({"id":def.id,"name":def.display_name,"transport":def.transport,"baseCommand":def.base_command,"adapterCommand":adapter_command,"signInCommand":def.sign_in_command,"signInRequired":sign_in_required,"accountStatus":account_status,"account":native_status["account"],"base":base,"adapter":adapter,"job":job});
        if def.id == "antigravity" {
            entry["fileTokenStorage"] = json!(state.antigravity_file_storage_status().await);
        }
        entry
        }
    })).await;
    json!(rows)
}

/// Program, arguments and added environment of a sign-in terminal.
pub type SignInProgram = (String, Vec<String>, Vec<(String, String)>);

/// What a sign-in terminal runs for a harness: its catalog sign-in command,
/// with the program resolved the way its ACP launch resolves it, and the
/// variables that launch would add (`sign_in_environment`). `None` when the
/// catalog has no sign-in command for it.
pub fn sign_in_program(def: &crate::acp::catalog::AcpAgentDef) -> Result<Option<SignInProgram>> {
    let Some(command) = def.sign_in_command.as_deref() else {
        return Ok(None);
    };
    // Resolution must find the program: a PTY would only print "not found".
    resolve(&def.base_command)?;
    let parsed = crate::acp::rpc::parse_spawn_command(command)?;
    let env = crate::acp::catalog::sign_in_environment(def, |key| std::env::var(key).ok());
    Ok(Some((parsed.program, parsed.args, env)))
}

/// Like `sign_in_program`, adding device-level settings (such as Antigravity's
/// file token storage switch) so the sign-in command writes to the same store
/// that ACP sessions and usage probes read.
pub fn sign_in_program_for(
    state: &Supervisor,
    def: &crate::acp::catalog::AcpAgentDef,
) -> Result<Option<SignInProgram>> {
    let Some((program, args, mut env)) = sign_in_program(def)? else {
        return Ok(None);
    };
    if def.id == "antigravity" {
        env.extend(state.antigravity_auth.sign_in_env_vars());
    }
    Ok(Some((program, args, env)))
}

/// The runtime a harness's ACP check runs in: the ACP runtime when it is
/// enabled, otherwise the harness's own provider.
fn harness_provider(state: &Supervisor, id: &str) -> Result<pockymoe_protocol::Provider> {
    Ok(
        if state
            .config
            .enabled_providers
            .contains(&pockymoe_protocol::Provider::Acp)
        {
            pockymoe_protocol::Provider::Acp
        } else {
            serde_json::from_value(json!(id))?
        },
    )
}

/// Harnesses whose sign-in a person may run in their own profile
/// (docs/device-profiles.md#sign-in-terminal): catalog login commands that
/// exit when the login is done. Gemini's sign-in is its full interactive CLI,
/// an agent with shell tools, so it is not offered; Cursor and Copilot keep
/// their sign-in in the shared keyring. The GitHub CLI (`github-cli`) signs
/// in through its own path.
pub const PROFILE_SIGN_INS: &[&str] = &["codex", "claude", "grok", "opencode", "antigravity"];

/// The `management_jobs` key of a sign-in: the harness id for the owner,
/// `<harness>@<pid>` for a person's profile, so one person's result never
/// shows as another's.
pub fn sign_in_job_key(id: &str, profile: Option<&crate::profile_launch::LaunchProfile>) -> String {
    match profile {
        Some(profile) => format!("{id}@{}", crate::profiles::profile_id(&profile.user_id)),
        None => id.to_string(),
    }
}

/// A person's sign-in terminal for `def`: the catalog command and only the
/// switches that keep it from opening a browser on the device. The homes come
/// from the profile launch environment, never the Supervisor's
/// (`sign_in_environment` would forward the owner's `CODEX_HOME`), and none
/// of the owner's sign-in settings (Antigravity's) are added. `None` for a
/// harness a profile cannot sign in here (`PROFILE_SIGN_INS`).
pub fn profile_sign_in_program(
    def: &crate::acp::catalog::AcpAgentDef,
) -> Result<Option<SignInProgram>> {
    if !PROFILE_SIGN_INS.contains(&def.id.as_str()) {
        return Ok(None);
    }
    let Some(command) = def.sign_in_command.as_deref() else {
        return Ok(None);
    };
    resolve(&def.base_command)?;
    let parsed = crate::acp::rpc::parse_spawn_command(command)?;
    let env = crate::acp::catalog::sign_in_environment(def, |_| None);
    Ok(Some((parsed.program, parsed.args, env)))
}

/// `check_sign_in` for a person's profile: the same prompt-free ACP check,
/// launched in the profile (its homes and environment), recorded under the
/// profile's job key. The owner's Antigravity sign-in state is not touched.
pub async fn check_profile_sign_in(
    state: &Supervisor,
    id: &str,
    profile: crate::profile_launch::LaunchProfile,
) {
    let key = sign_in_job_key(id, Some(&profile));
    state
        .management_jobs
        .lock()
        .unwrap()
        .insert(key.clone(), json!({"state":"running","action":"signIn"}));
    // `invalidate_models` is not called: it clears the owner's upstream
    // catalogs, which a profile never uses.
    let value = crate::interaction::with_launch_profile(Some(profile), async {
        let checked = state
            .list_models(
                pockymoe_protocol::Provider::Acp,
                Some(id),
                Some(&state.config.workspace_root.to_string_lossy()),
            )
            .await
            .map(|_| ());
        match (checked, state.harness_sign_in_error(id)) {
            (_, Some(message)) => {
                json!({"state":"completed","action":"signIn","signedIn":false,"message":message})
            }
            (Ok(()), None) => json!({"state":"completed","action":"signIn","signedIn":true}),
            (Err(error), None) => {
                json!({"state":"failed","action":"signIn","error":format!("{error:#}")})
            }
        }
    })
    .await;
    state.management_jobs.lock().unwrap().insert(key, value);
}

/// Mark the harness's sign-in check as running (`check_sign_in` does it too).
pub fn begin_sign_in_check(state: &Supervisor, id: &str) {
    state
        .management_jobs
        .lock()
        .unwrap()
        .insert(id.into(), json!({"state":"running","action":"signIn"}));
}

fn sign_in_result(
    exit_code: Option<u32>,
    checked: Result<(), String>,
    auth_error: Option<String>,
) -> Value {
    if exit_code != Some(0) {
        return json!({
            "state":"completed",
            "action":"signIn",
            "signedIn":false,
            "exitCode":exit_code,
            "message": format!("The sign-in command exited unsuccessfully{}.", exit_code.map(|code| format!(" (code {code})")).unwrap_or_default()),
        });
    }
    match (checked, auth_error) {
        (_, Some(message)) => {
            json!({"state":"completed","action":"signIn","signedIn":false,"message":message})
        }
        (Ok(()), None) => json!({"state":"completed","action":"signIn","signedIn":true}),
        (Err(error), None) => {
            json!({"state":"failed","action":"signIn","signedIn":false,"error":error})
        }
    }
}

/// After a sign-in terminal ends: check the harness again the way a new
/// thread would (a prompt-free ACP session), and record the result as the
/// harness's `signIn` job, which Settings polls like Install and Update.
pub async fn check_sign_in(state: &Supervisor, id: &str, exit_code: Option<u32>) {
    begin_sign_in_check(state, id);
    if id == "antigravity" {
        state.antigravity_auth.invalidate_cache();
        state.subscription_usage.invalidate("antigravity").await;
    }
    state.invalidate_models(id).await;
    let checked = match harness_provider(state, id) {
        Ok(provider) => state
            .list_models(
                provider,
                Some(id),
                Some(&state.config.workspace_root.to_string_lossy()),
            )
            .await
            .map(|_| ()),
        Err(error) => Err(error),
    };
    let checked = checked.map_err(|error| format!("{error:#}"));
    let value = match (exit_code, checked, state.harness_sign_in_error(id)) {
        (Some(code), checked, auth_error) if code != 0 => {
            sign_in_result(Some(code), checked, auth_error)
        }
        (_, checked, auth_error) => match sign_in_result(Some(0), checked, auth_error) {
            value if value["signedIn"] != true => value,
            _ => {
                let mut result = json!({"state":"completed","action":"signIn","signedIn":true});
                if id == "antigravity" && state.antigravity_auth.enabled() {
                    if state.antigravity_auth.token_file_present() {
                        state
                            .antigravity_auth
                            .record_env_var_ignored(Some(&state.db), false);
                    } else if !crate::antigravity_auth::AntigravityAuthState::ambient_non_oauth_auth(
                    ) {
                        // `agy` signed in without creating the file even though
                        // AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true was set. Surface
                        // this explicitly instead of failing silently later.
                        state
                            .antigravity_auth
                            .record_env_var_ignored(Some(&state.db), true);
                        result["fileStorageIgnored"] = json!(true);
                    }
                }
                result
            }
        },
    };
    state
        .management_jobs
        .lock()
        .unwrap()
        .insert(id.into(), value);
}

#[cfg(test)]
mod sign_in_result_tests {
    use super::sign_in_result;

    #[test]
    fn failed_login_command_cannot_be_reported_as_signed_in() {
        let result = sign_in_result(Some(23), Ok(()), None);
        assert_eq!(result["signedIn"], false);
        assert_eq!(result["exitCode"], 23);
        assert_eq!(result["state"], "completed");
    }

    #[test]
    fn successful_login_requires_a_successful_harness_check() {
        let result = sign_in_result(Some(0), Err("Authentication required".into()), None);
        assert_eq!(result["signedIn"], false);
        assert_eq!(result["state"], "failed");
    }
}

pub async fn update_harness(state: &Supervisor, id: &str, component: &str) -> Result<()> {
    let _install = state.harness_install_gate.lock().await;
    let def = builtin_agents(state.config.acp_command.as_deref())
        .into_iter()
        .find(|d| d.id == id)
        .ok_or_else(|| anyhow!("Unknown harness"))?;
    let command = match component {
        "base" => &def.base_command,
        "adapter" if def.transport == "adapter" => &def.server_command,
        _ => bail!("Unknown component"),
    };
    if component == "adapter" {
        // Windows cannot replace an executable still owned by a live harness.
        // restart_harness rejects active turns and retires idle processes; the
        // next use resumes their persisted sessions after installation.
        state.restart_harness(id).await?;
        crate::acp::dependencies::ensure(&def, true).await?;
        state.restart_harness(id).await?;
        let provider = harness_provider(state, id)?;
        state
            .list_models(
                provider,
                Some(id),
                Some(&state.config.workspace_root.to_string_lossy()),
            )
            .await
            .map_err(|error| {
                anyhow!("Adapter installed, but ACP verification failed: {error:#}")
            })?;
        return Ok(());
    }
    let found = inspect(command, id).await?;
    let Some((program, args)) = found.update.split_first() else {
        bail!("{}", found.reason.unwrap_or_default());
    };
    state.restart_harness(id).await?;
    output(Path::new(program), args, 300).await?;
    let updated = inspect(command, id).await?;
    verify_executable(&updated).await?;
    state.restart_harness(id).await?;
    Ok(())
}

async fn adapter_inventory(def: &crate::acp::catalog::AcpAgentDef) -> Value {
    let mut value = match inspect(&def.server_command, "adapter").await {
        Ok(found) => {
            let found_managed = found.path.starts_with(crate::acp::dependencies::prefix());
            let mut value = dto(found);
            value["installed"] = json!(true);
            value["reason"] = Value::Null;
            if found_managed {
                value["manager"] = json!("pockymoe");
            }
            value
        }
        Err(error) => {
            json!({"installed":false,"version":null,"path":null,"reason":error.to_string()})
        }
    };
    value["canInstall"] = json!(crate::acp::dependencies::package(&def.id).is_some());
    value["canUpdate"] = value["installed"].clone();
    value["updateCommand"] = json!(crate::acp::dependencies::install_command(&def.id));
    value
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_profile_signs_in_only_with_login_commands_that_exit_and_its_own_job() {
        let defs = crate::acp::builtin_agents(None);
        for def in &defs {
            let allowed = super::PROFILE_SIGN_INS.contains(&def.id.as_str());
            match super::profile_sign_in_program(def) {
                // Not installed here: only an allowed harness gets that far.
                Err(_) => assert!(allowed, "{}", def.id),
                Ok(Some((_, _, env))) => {
                    assert!(allowed, "{}", def.id);
                    // No home of the owner's: the profile launch sets them.
                    assert!(env
                        .iter()
                        .all(|(key, _)| !key.ends_with("HOME") && key != "CLAUDE_CONFIG_DIR"));
                }
                Ok(None) => assert!(!allowed || def.sign_in_command.is_none(), "{}", def.id),
            }
        }
        // Gemini's sign-in is its interactive agent; Cursor and Copilot keep
        // their sign-in in the shared keyring.
        for id in ["gemini", "cursor", "copilot", "vscode-tunnel", "github-cli"] {
            assert!(!super::PROFILE_SIGN_INS.contains(&id), "{id}");
        }
        let profile = crate::profile_launch::LaunchProfile {
            user_id: "bob".into(),
            home: "/p/home".into(),
        };
        assert_eq!(super::sign_in_job_key("codex", None), "codex");
        assert_eq!(
            super::sign_in_job_key("codex", Some(&profile)),
            format!("codex@{}", crate::profiles::profile_id("bob"))
        );
    }

    #[test]
    fn antigravity_installs_with_its_official_script_and_updates_itself() {
        assert_eq!(
            super::official_installer("antigravity"),
            Some("https://antigravity.google/cli/install.sh")
        );
        assert_eq!(super::can_install("antigravity"), !cfg!(windows));
        assert_eq!(super::official_installer("gemini"), None);
        let home = std::path::Path::new("/home/u");
        let agy = home.join(".local/bin/agy");
        assert!(super::updates_itself("antigravity", &agy, home));
        assert!(!super::updates_itself(
            "antigravity",
            std::path::Path::new("/usr/bin/agy"),
            home
        ));
        assert!(!super::updates_itself("gemini", &agy, home));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn inspect_caches_version_by_real_path_mtime_and_size() {
        use std::{
            os::unix::fs::PermissionsExt,
            time::{Duration, SystemTime},
        };

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake-harness");
        let counter = dir.path().join("runs.log");
        let write_script = |version_line: &str| {
            let body = format!(
                "#!/bin/sh\necho run >> '{}'\necho '{}'\n",
                counter.display(),
                version_line
            );
            std::fs::write(&script, body).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let runs = || {
            std::fs::read_to_string(&counter)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        write_script("fake-cli 1.0.0");
        let cmd = script.to_string_lossy().into_owned();
        let first = super::inspect(&cmd, "custom").await.unwrap();
        assert_eq!(first.version.as_deref(), Some("fake-cli 1.0.0"));
        assert_eq!(runs(), 1);

        // Second inspect with identical file metadata hits the cache.
        let second = super::inspect(&cmd, "custom").await.unwrap();
        assert_eq!(second.version.as_deref(), Some("fake-cli 1.0.0"));
        assert_eq!(runs(), 1);

        // Touching mtime invalidates the cache key and runs --version again.
        let later = SystemTime::now() + Duration::from_secs(5);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&script)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let third = super::inspect(&cmd, "custom").await.unwrap();
        assert_eq!(third.version.as_deref(), Some("fake-cli 1.0.0"));
        assert_eq!(runs(), 2);

        // Replacing the file with a new size/content runs --version again.
        write_script("fake-cli 2.3.4-beta");
        let fourth = super::inspect(&cmd, "custom").await.unwrap();
        assert_eq!(fourth.version.as_deref(), Some("fake-cli 2.3.4-beta"));
        assert_eq!(runs(), 3);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_version_probe_is_not_cached_as_version_and_throttles_retries() {
        use std::{os::unix::fs::PermissionsExt, time::Duration};

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("failing-harness");
        let counter = dir.path().join("fail-runs.log");
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho run >> '{}'\nexit 1\n", counter.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let runs = || {
            std::fs::read_to_string(&counter)
                .map(|s| s.lines().count())
                .unwrap_or(0)
        };

        let real = script.canonicalize().unwrap();
        assert_eq!(
            super::probe_version_cached(&script, &real, Duration::from_millis(60)).await,
            None
        );
        assert_eq!(runs(), 1);

        // Immediate retry within TTL does not re-execute the failing binary.
        assert_eq!(
            super::probe_version_cached(&script, &real, Duration::from_millis(60)).await,
            None
        );
        assert_eq!(runs(), 1);

        // Once the short failure TTL expires, it retries again.
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            super::probe_version_cached(&script, &real, Duration::from_millis(60)).await,
            None
        );
        assert_eq!(runs(), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn antigravity_sign_in_program_and_ignored_env_check() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let fake_agy = dir.path().join("fake-agy");
        std::fs::write(&fake_agy, "#!/bin/sh\necho '1.5.21'\n").unwrap();
        std::fs::set_permissions(&fake_agy, std::fs::Permissions::from_mode(0o755)).unwrap();

        let fake_home = dir.path().join("isolated-home");
        std::fs::create_dir_all(&fake_home).unwrap();

        let mut config = crate::config::RuntimeConfig::from_env().unwrap();
        config.database_url = dir.path().join("state.sqlite");
        config.workspace_root = dir.path().to_path_buf();
        config.enabled_providers = vec![pockymoe_protocol::Provider::Acp];
        config.fake_runtime = true;
        let db = crate::db::Database::open(&config.database_url).unwrap();
        let fake_runtime: crate::actor::SharedRuntime = std::sync::Arc::new(
            crate::fake::FakeRuntime::new(pockymoe_protocol::Provider::Acp),
        );
        let mut state = crate::Supervisor::new(config, db, vec![fake_runtime]);
        state.antigravity_auth = std::sync::Arc::new(
            crate::antigravity_auth::AntigravityAuthState::new(&state.db)
                .with_home_override(fake_home.clone()),
        );

        let def = crate::acp::catalog::AcpAgentDef {
            id: "antigravity".into(),
            display_name: "Google Antigravity".into(),
            description: String::new(),
            transport: "native".into(),
            base_command: fake_agy.to_string_lossy().into_owned(),
            server_command: fake_agy.to_string_lossy().into_owned(),
            install_command: None,
            model_list_command: None,
            sign_in_command: Some(format!("{} acp --login", fake_agy.display())),
        };

        // Disabled by default: AGY_CLI_FORCE_FILE_TOKEN_STORAGE is absent.
        let (_, _, env_off) = super::sign_in_program_for(&state, &def).unwrap().unwrap();
        assert!(!env_off
            .iter()
            .any(|(k, _)| k == crate::antigravity_auth::FORCE_FILE_STORAGE_ENV));

        // Enabled: sign_in_program_for passes AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true.
        state.antigravity_auth.set_enabled(&state.db, true).unwrap();
        let (_, _, env_on) = super::sign_in_program_for(&state, &def).unwrap().unwrap();
        assert!(env_on
            .iter()
            .any(|(k, v)| { k == crate::antigravity_auth::FORCE_FILE_STORAGE_ENV && v == "true" }));

        // Sign-in check succeeds without creating the token file -> warns with fileStorageIgnored.
        super::check_sign_in(&state, "antigravity", Some(0)).await;
        let job = state.management_jobs.lock().unwrap()["antigravity"].clone();
        assert_eq!(job["state"], "completed", "{job}");
        assert_eq!(job["signedIn"], true, "{job}");
        assert_eq!(job["fileStorageIgnored"], true, "{job}");
        assert!(state.antigravity_auth.env_var_ignored());

        // Once the file appears, re-checking clears env_var_ignored and omits fileStorageIgnored.
        let token = state.antigravity_auth.token_file_path();
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, r#"{"refresh_token":"placeholder"}"#).unwrap();
        super::check_sign_in(&state, "antigravity", Some(0)).await;
        let job2 = state.management_jobs.lock().unwrap()["antigravity"].clone();
        assert_eq!(job2["signedIn"], true, "{job2}");
        assert!(job2.get("fileStorageIgnored").is_none(), "{job2}");
        assert!(!state.antigravity_auth.env_var_ignored());
    }
}
