//! The device's git state (docs/source-control.md, "Git identity, keys and
//! sign-in"): the global identity, GitHub CLI sign-in, credential helpers, SSH
//! keys and the repositories this device knows, plus the setters for them.
//! General device features, owner-only at the HTTP layer.
//!
//! What never leaves the device through here: private keys, tokens, and the
//! values of credential helpers (only their kind). A pasted GitHub token goes to
//! `gh auth login --with-token` on standard input and is not stored, logged or
//! returned by this module. An imported SSH private key is written only to
//! `~/.ssh` (`0600`) and never returned, logged or quoted in an error.
use super::{hosts, load};
use crate::Supervisor;
use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// The sign-in terminal's id for the GitHub CLI (`POST /api/shells/sign-in`).
pub const GITHUB_CLI: &str = "github-cli";
/// What that terminal runs, after the resolved `gh`.
pub const GITHUB_CLI_SIGN_IN_ARGS: [&str; 5] =
    ["auth", "login", "--web", "--git-protocol", "https"];
/// The key `POST /api/source-control/ssh-key` writes, relative to HOME.
const SSH_KEY: &str = ".ssh/id_ed25519";
/// The most an imported private key may be (an RSA 16384-bit key is ~13 KiB).
pub const MAX_IMPORTED_KEY_BYTES: usize = 16 * 1024;
/// Name prefixes of the staging directories generate and import make in
/// `~/.ssh`; one left by a crash is removed (`sweep_staging`).
const STAGING_PREFIXES: [&str; 2] = [".pockymoe-keygen-", ".pockymoe-import-"];
/// Suffix of the pair a replace keeps (`id_ed25519.pockymoe-old`,
/// `id_ed25519.pub.pockymoe-old`); the next replace overwrites it.
pub const BACKUP_SUFFIX: &str = ".pockymoe-old";
/// The smallest RSA key an import accepts.
const MIN_RSA_BITS: u32 = 2048;
/// Bounds on what the aggregate reads.
const MAX_REPOSITORIES: usize = 100;
const MAX_SSH_KEYS: usize = 32;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);
/// `gh auth status` validates over the network; it gets less.
const GH_STATUS_TIMEOUT: Duration = Duration::from_secs(8);
/// One repository's probes, all repositories, and how many run at once.
const REPOSITORY_TIMEOUT: Duration = Duration::from_secs(4);
const SCAN_DEADLINE: Duration = Duration::from_secs(15);
const REPOSITORY_PARALLELISM: usize = 8;
/// How long an aggregate answers repeated reads, and how old one the admin
/// summary still uses before it falls back to the cheap local summary.
const STATE_TTL: Duration = Duration::from_secs(10);
const SUMMARY_MAX_AGE: Duration = Duration::from_secs(600);
/// Environment that would make gh use another token, host or configuration
/// than the one it saved: removed from every tool run here and from the
/// sign-in terminal. `githubCli.environment` names the ones the Supervisor has.
pub const GH_ENVIRONMENT: [&str; 6] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GH_CONFIG_DIR",
];

/// Where git, ssh-keygen and gh run: the Supervisor's HOME and the `gh` on its
/// PATH. Tests and embedders point it elsewhere (`set_git_tools`); an override
/// also isolates `XDG_CONFIG_HOME` under that HOME. A person's profile
/// (`for_profile`) runs them in its pseudo-HOME with the environment of a
/// profile launch (docs/device-profiles.md).
#[derive(Clone, Debug)]
pub struct GitTools {
    pub home: PathBuf,
    pub gh: String,
    isolated: bool,
    /// A person's profile: every tool runs with the profile launch's
    /// environment (`crate::profile_launch::ProfileEnv`), never the
    /// Supervisor's, and gh keeps its token in the profile's files.
    profile: Option<crate::profile_launch::ProfileEnv>,
}

impl GitTools {
    pub fn new(home: PathBuf, gh: impl Into<String>) -> Self {
        Self {
            home,
            gh: gh.into(),
            isolated: true,
            profile: None,
        }
    }
    fn system() -> Self {
        Self {
            home: crate::config::home_dir(),
            gh: "gh".into(),
            isolated: false,
            profile: None,
        }
    }
    /// The tools of a person's profile: HOME is the profile's pseudo-HOME
    /// (so `git config --global`, gh's `hosts.yml` and `~/.ssh` are the
    /// profile's), and every run starts from the profile launch environment:
    /// the allowlist of plain settings, the profile's own `GIT_CONFIG_GLOBAL`,
    /// `GH_CONFIG_DIR`, `GIT_SSH_COMMAND` and no keyring, and none of the
    /// owner's credentials.
    pub fn for_profile(profile: &crate::profile_launch::LaunchProfile) -> Self {
        Self {
            home: profile.home.clone(),
            gh: "gh".into(),
            isolated: true,
            profile: Some(crate::profile_launch::launch(profile, None)),
        }
    }
    /// The same tools with another `gh` (tests point it at a fake one).
    pub fn with_gh(mut self, gh: impl Into<String>) -> Self {
        self.gh = gh.into();
        self
    }
    /// These tools act on a person's profile.
    pub fn is_profile(&self) -> bool {
        self.profile.is_some()
    }
    /// The `gh` executable, when it is installed.
    pub fn gh_program(&self) -> Option<PathBuf> {
        crate::acp::resolve_executable(&self.gh)
    }
    /// gh's `hosts.yml` (gh's own `GH_CONFIG_DIR` is removed, see
    /// `GH_ENVIRONMENT`).
    fn gh_hosts_file(&self) -> PathBuf {
        let config = if self.isolated {
            None
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        config
            .unwrap_or_else(|| self.home.join(".config"))
            .join("gh")
            .join("hosts.yml")
    }
    /// Extra environment for a child that should see this HOME (the sign-in
    /// terminal uses it too, and removes `GH_ENVIRONMENT`).
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env = vec![("HOME".into(), self.home.to_string_lossy().into_owned())];
        if self.isolated {
            env.push((
                "XDG_CONFIG_HOME".into(),
                self.home.join(".config").to_string_lossy().into_owned(),
            ));
        }
        env
    }
}

/// A refusal the HTTP layer maps to a status and a code.
#[derive(Debug)]
pub enum GitStateError {
    /// 400 `invalid_input`
    Invalid(String),
    /// 400 `ssh_key_passphrase`: an imported key is encrypted; agents cannot
    /// type its passphrase.
    KeyPassphrase,
    /// 409 `ssh_key_exists`: the key (its file name under `~/.ssh`) exists and
    /// `replace` was not given.
    KeyExists(String),
    /// 409 `not_installed`
    NotInstalled(&'static str),
    /// 502 `command_failed`: the tool refused; the message holds no secret.
    Failed(String),
}

impl std::fmt::Display for GitStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => f.write_str(message),
            Self::KeyPassphrase => f.write_str(
                "This key has a passphrase. Agents cannot type it; remove it with `ssh-keygen -p` or generate a dedicated key.",
            ),
            Self::KeyExists(name) => write!(
                f,
                "An SSH key already exists at ~/.ssh/{name}. Replace it explicitly to use a new one."
            ),
            Self::NotInstalled(tool) => write!(f, "{tool} is not installed on this device."),
        }
    }
}

impl std::error::Error for GitStateError {}

/// The coarse, non-secret summary an org admin may see (sandbox design §7.3):
/// no names, paths, accounts or branches. The sandbox heartbeat carries it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStateSummary {
    /// A global `user.name` and `user.email` are both set.
    pub identity: bool,
    /// Kinds present, in this order: `githubCli`, `ssh`, `credentialHelper`,
    /// `savedToken`.
    pub credentials: Vec<&'static str>,
    pub repositories: usize,
}

/// The state of each git home, the owner's (`""`) and each profile's (its
/// user ID), held by the Supervisor. Each home has its own locks, so a
/// person's scan or change never waits on another home's.
#[derive(Default)]
pub struct GitStateCell {
    homes: std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<HomeState>>>,
}

/// One home's last aggregates, by repository reach (single flight: one scan
/// of the home at a time), and the gate that serializes its changes
/// (identity, key, token).
#[derive(Default)]
struct HomeState {
    last: tokio::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, Value)>>,
    writes: tokio::sync::Mutex<()>,
}

impl GitStateCell {
    fn home(&self, key: &str) -> std::sync::Arc<HomeState> {
        self.homes
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default()
            .clone()
    }
}

/// The cache key of a repository reach: `*` for every repository.
fn reach_key(reach: Option<&[String]>) -> String {
    match reach {
        None => "*".into(),
        Some(reach) => {
            let mut ids = reach.to_vec();
            ids.sort();
            ids.dedup();
            ids.join("\n")
        }
    }
}

/// Whose git state an operation reads or changes: the device owner's (the
/// Supervisor's HOME, `set_git_tools`) or a person's profile.
#[derive(Clone, Copy, Debug)]
pub enum GitHome<'a> {
    Owner,
    Profile(&'a crate::profile_launch::LaunchProfile),
}

impl GitHome<'_> {
    /// The key of its cached aggregate.
    fn key(&self) -> String {
        match self {
            Self::Owner => String::new(),
            Self::Profile(profile) => profile.user_id.clone(),
        }
    }
}

/// The output of one tool run.
struct Run {
    ok: bool,
    stdout: String,
    stderr: String,
}

async fn run(
    tools: &GitTools,
    program: &Path,
    args: &[&str],
    cwd: &Path,
    input: Option<&[u8]>,
) -> Result<Run> {
    run_with(tools, program, args, cwd, input, COMMAND_TIMEOUT).await
}

async fn run_with(
    tools: &GitTools,
    program: &Path,
    args: &[&str],
    cwd: &Path,
    input: Option<&[u8]>,
    timeout: Duration,
) -> Result<Run> {
    let mut cmd = tokio::process::Command::new(program);
    // A profile's tools start from the profile launch environment (an
    // allowlist of the Supervisor's, the profile's own homes and SSH command).
    if let Some(profile) = &tools.profile {
        profile.apply(&mut cmd);
    } else {
        cmd.env(
            "GIT_SSH_COMMAND",
            crate::sandbox::ssh::supervisor_git_ssh_command(),
        );
    }
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in tools.env() {
        cmd.env(key, value);
    }
    for key in crate::child_process::inherited_host_identity() {
        cmd.env_remove(key);
    }
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_GLOBAL",
        "GIT_EXTERNAL_DIFF",
    ]
    .into_iter()
    .chain(GH_ENVIRONMENT)
    {
        // A profile points these at its own files on purpose.
        if tools.profile.is_some() && matches!(key, "GIT_CONFIG_GLOBAL" | "GH_CONFIG_DIR") {
            continue;
        }
        cmd.env_remove(key);
    }
    if let Some(profile) = &tools.profile {
        profile.remove_credentials(&mut cmd);
        cmd.env("GIT_ATTR_NOSYSTEM", "1");
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{} is unavailable", program.display()))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(input).await?;
        drop(stdin);
    }
    let output = tokio::time::timeout(timeout, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("{} timed out", program.display()))??;
    Ok(Run {
        ok: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// The configuration every git run here starts with: no hooks, pager,
/// external diff or filesystem monitor; for a profile also no attributes
/// file named by its own `.gitconfig` (a scan of the owner's repositories).
fn git_config_args(tools: &GitTools) -> Vec<&'static str> {
    let mut args = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=",
        "-c",
        "core.pager=cat",
        "-c",
        "diff.external=",
        "-c",
        "core.untrackedCache=false",
    ];
    if tools.is_profile() {
        args.extend(["-c", "core.attributesFile="]);
    }
    args
}

async fn git(tools: &GitTools, cwd: &Path, args: &[&str]) -> Result<Run> {
    let args = git_config_args(tools)
        .into_iter()
        .chain(args.iter().copied())
        .collect::<Vec<_>>();
    run(tools, Path::new("git"), &args, cwd, None).await
}

async fn global_config(tools: &GitTools, key: &str) -> Option<String> {
    let out = git(tools, &tools.home, &["config", "--global", "--get", key])
        .await
        .ok()?;
    let value = out.stdout.trim_end_matches(['\n', '\r']).to_string();
    (out.ok && !value.is_empty()).then_some(value)
}

/// The kind of a credential helper, never its text (an inline helper can hold
/// a token).
fn helper_kind(helper: &str) -> &'static str {
    let helper = helper.trim();
    if helper.is_empty() {
        "reset"
    } else if helper.contains("gh auth git-credential") || helper.contains("gh.exe auth") {
        "githubCli"
    } else if helper.contains("glab") {
        "gitlabCli"
    } else if helper.starts_with("store") {
        "store"
    } else if helper.starts_with("cache") {
        "cache"
    } else if helper.contains("osxkeychain") {
        "osxkeychain"
    } else if helper.contains("libsecret") {
        "libsecret"
    } else if helper.contains("manager") {
        "manager"
    } else {
        "other"
    }
}

/// A credential helper's URL scope without user information (`user:token@`):
/// scheme, host and path only.
fn scope_without_userinfo(scope: &str) -> String {
    let (scheme, rest) = match scope.split_once("://") {
        Some((scheme, rest)) => (Some(scheme), rest),
        None => (None, scope),
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    match scheme {
        Some(scheme) => format!("{scheme}://{host}{path}"),
        None => format!("{host}{path}"),
    }
}

/// A one-line text with no control characters and at most `max` bytes.
fn single_line(field: &str, value: &str, max: usize) -> Result<String, GitStateError> {
    let value = value.trim();
    if value.len() > max || value.chars().any(char::is_control) {
        return Err(GitStateError::Invalid(format!(
            "{field} must be one line of at most {max} characters."
        )));
    }
    Ok(value.to_string())
}

/// Where a path under HOME shows: `~/…`, else as is.
fn display(tools: &GitTools, path: &Path) -> String {
    path.strip_prefix(&tools.home)
        .map(|rest| format!("~/{}", rest.display()))
        .unwrap_or_else(|_| path.display().to_string())
}

impl Supervisor {
    /// The tools the git-state routes use (`GitTools`).
    pub fn git_tools(&self) -> GitTools {
        self.git_tools
            .read()
            .unwrap()
            .clone()
            .unwrap_or_else(GitTools::system)
    }
    /// At startup: remove staging directories a crash left in `~/.ssh`.
    pub async fn sweep_ssh_staging(&self) {
        let owner = self.git_state.home(&GitHome::Owner.key());
        let _write = owner.writes.lock().await;
        sweep_staging(&self.git_tools().home.join(".ssh"));
    }
    /// Point the git-state routes at another HOME and `gh` (tests, embedders).
    /// A profile's tools keep their own HOME and take this `gh`.
    pub fn set_git_tools(&self, tools: GitTools) {
        *self.git_tools.write().unwrap() = Some(tools);
        let homes = self.git_state.homes.lock().unwrap().clone();
        for home in homes.values() {
            if let Ok(mut last) = home.last.try_lock() {
                last.clear();
            }
        }
    }

    /// The tools of `home`: the owner's (`git_tools`), or a profile's
    /// (`GitTools::for_profile`) with the same `gh`.
    pub fn git_tools_for(&self, home: GitHome<'_>) -> GitTools {
        match home {
            GitHome::Owner => self.git_tools(),
            GitHome::Profile(profile) => {
                GitTools::for_profile(profile).with_gh(self.git_tools().gh)
            }
        }
    }

    /// `GET /api/source-control/git-state`. One scan at a time; a scan less
    /// than `STATE_TTL` old answers again, and a change clears it.
    pub async fn git_state(&self) -> Result<Value> {
        self.git_state_of(GitHome::Owner).await
    }

    /// `git_state` of the owner's home or a profile's
    /// (`GET /api/profile/git-state`).
    pub async fn git_state_of(&self, home: GitHome<'_>) -> Result<Value> {
        self.git_state_within(home, None).await
    }

    /// `git_state_of` listing only the repositories of the workspaces in
    /// `reach` (`None`: every repository the device knows). Only those are
    /// probed; checkouts outside any workspace are not in a limited reach.
    pub async fn git_state_within(
        &self,
        home: GitHome<'_>,
        reach: Option<&[String]>,
    ) -> Result<Value> {
        let state = self.git_state.home(&home.key());
        let mut last = state.last.lock().await;
        let key = reach_key(reach);
        if let Some((at, value)) = last.get(&key) {
            if at.elapsed() < STATE_TTL {
                return Ok(value.clone());
            }
        }
        let value = self.scan_git_state(home, reach).await?;
        last.insert(key, (std::time::Instant::now(), value.clone()));
        Ok(value)
    }

    async fn forget_git_state(&self, home: GitHome<'_>) {
        self.git_state.home(&home.key()).last.lock().await.clear();
    }

    async fn scan_git_state(&self, home: GitHome<'_>, reach: Option<&[String]>) -> Result<Value> {
        let tools = self.git_tools_for(home);
        // Saved host tokens are the device's host settings: the owner's.
        let saved = if tools.is_profile() {
            Vec::new()
        } else {
            saved_tokens(self)?
        };
        let (name, email, helpers, github, ssh, repositories) = tokio::join!(
            global_config(&tools, "user.name"),
            global_config(&tools, "user.email"),
            credential_helpers(&tools),
            github_cli(&tools),
            ssh_keys(&tools),
            self.known_repositories(&tools, reach),
        );
        let identity = json!({"name": name, "email": email});
        let (repositories, truncated) = repositories?;
        Ok(json!({
            "identity": identity,
            "githubCli": github,
            "credentialHelpers": helpers,
            "savedTokens": saved,
            "sshKeys": ssh,
            "repositories": repositories,
            "repositoriesTruncated": truncated,
        }))
    }

    /// The coarse summary for org admins (§7.3), cheap enough for every
    /// heartbeat: the last aggregate when it is under `SUMMARY_MAX_AGE` old,
    /// otherwise (or while a scan runs) local reads only: no network, no
    /// repository status.
    pub async fn git_state_summary(&self) -> Result<GitStateSummary> {
        self.git_state_summary_of(GitHome::Owner).await
    }

    /// `git_state_summary` of the owner's home or a profile's (the owner's
    /// list of profiles, `GET /api/transport/profiles`).
    pub async fn git_state_summary_of(&self, home: GitHome<'_>) -> Result<GitStateSummary> {
        if let Ok(last) = self.git_state.home(&home.key()).last.try_lock() {
            if let Some((at, value)) = last.get(&reach_key(None)) {
                if at.elapsed() < SUMMARY_MAX_AGE {
                    return Ok(summarize(value));
                }
            }
        }
        let tools = self.git_tools_for(home);
        let (name, email, helpers, ssh) = tokio::join!(
            global_config(&tools, "user.name"),
            global_config(&tools, "user.email"),
            credential_helpers(&tools),
            ssh_keys(&tools),
        );
        // gh keeps the account name in hosts.yml whether the token is in the
        // keyring or the file; this reads it without asking GitHub.
        let github = std::fs::read_to_string(tools.gh_hosts_file())
            .is_ok_and(|hosts| hosts.lines().any(|l| l.trim_start().starts_with("user:")));
        let repositories = self.repository_candidates(None).map_or(0, |c| c.len());
        let light = json!({
            "identity": {"name": name, "email": email},
            "githubCli": {"accounts": if github { json!([{"state": "success"}]) } else { json!([]) }},
            "credentialHelpers": helpers,
            "savedTokens": if tools.is_profile() { Vec::new() } else { saved_tokens(self)? },
            "sshKeys": ssh,
            "repositories": vec![Value::Null; repositories.min(MAX_REPOSITORIES)],
        });
        Ok(summarize(&light))
    }

    /// `PUT /api/source-control/identity {name, email}`: `git config --global`.
    /// An empty value unsets it; an absent one leaves it.
    pub async fn set_git_identity(&self, name: Option<&str>, email: Option<&str>) -> Result<Value> {
        self.set_git_identity_of(GitHome::Owner, name, email).await
    }

    /// `set_git_identity` in the owner's home or a profile's.
    pub async fn set_git_identity_of(
        &self,
        home: GitHome<'_>,
        name: Option<&str>,
        email: Option<&str>,
    ) -> Result<Value> {
        let state = self.git_state.home(&home.key());
        let _write = state.writes.lock().await;
        self.forget_git_state(home).await;
        let tools = self.git_tools_for(home);
        let name = name.map(|v| single_line("The name", v, 200)).transpose()?;
        let email = email
            .map(|v| single_line("The e-mail", v, 254))
            .transpose()?;
        for (key, value) in [("user.name", &name), ("user.email", &email)] {
            if value.as_deref().is_some_and(|v| v.contains(['<', '>'])) {
                return Err(GitStateError::Invalid(
                    "The name and e-mail cannot contain < or >.".into(),
                )
                .into());
            }
            let out = match value.as_deref() {
                None => continue,
                Some("") => {
                    let out =
                        git(&tools, &tools.home, &["config", "--global", "--unset", key]).await?;
                    // Exit 5: it was not set.
                    if out.ok || global_config(&tools, key).await.is_none() {
                        continue;
                    }
                    out
                }
                Some(value) => {
                    git(&tools, &tools.home, &["config", "--global", key, value]).await?
                }
            };
            if !out.ok {
                return Err(GitStateError::Failed(format!(
                    "git config could not set {key}: {}",
                    out.stderr.lines().next().unwrap_or("").trim()
                ))
                .into());
            }
        }
        Ok(json!({
            "name": global_config(&tools, "user.name").await,
            "email": global_config(&tools, "user.email").await,
        }))
    }

    /// `POST /api/source-control/ssh-key {comment?, replace?}`: an ed25519 key
    /// without a passphrase at `~/.ssh/id_ed25519`. Only the public half is
    /// returned. The pair is generated aside; without `replace` it is linked
    /// into place without overwriting (a key that appears meanwhile wins);
    /// with `replace` the old pair is kept as a backup until both new files
    /// are in place, and put back if a move fails.
    pub async fn generate_ssh_key(&self, comment: Option<&str>, replace: bool) -> Result<Value> {
        self.generate_ssh_key_of(GitHome::Owner, comment, replace)
            .await
    }

    /// `generate_ssh_key` in the owner's home or a profile's.
    pub async fn generate_ssh_key_of(
        &self,
        home: GitHome<'_>,
        comment: Option<&str>,
        replace: bool,
    ) -> Result<Value> {
        let state = self.git_state.home(&home.key());
        let _write = state.writes.lock().await;
        self.forget_git_state(home).await;
        let tools = self.git_tools_for(home);
        let comment = comment
            .map(|v| single_line("The comment", v, 200))
            .transpose()?
            .filter(|v| !v.is_empty());
        let private = tools.home.join(SSH_KEY);
        let public = private.with_extension("pub");
        if !replace && (private.exists() || public.exists()) {
            return Err(GitStateError::KeyExists("id_ed25519".into()).into());
        }
        let Some(keygen) = crate::acp::resolve_executable("ssh-keygen") else {
            return Err(GitStateError::NotInstalled("ssh-keygen").into());
        };
        let directory = ssh_directory(&private)?;
        let staging = tempfile::Builder::new()
            .prefix(STAGING_PREFIXES[0])
            .tempdir_in(&directory)?;
        let staged = staging.path().join("id_ed25519");
        let staged_public = staged.with_extension("pub");
        let staged_text = staged.to_string_lossy().into_owned();
        let mut args = vec!["-q", "-t", "ed25519", "-N", "", "-f", &staged_text];
        if let Some(comment) = comment.as_deref() {
            args.extend(["-C", comment]);
        }
        let out = run(&tools, &keygen, &args, &tools.home, None).await?;
        if !out.ok {
            return Err(GitStateError::Failed(format!(
                "ssh-keygen failed: {}",
                out.stderr.lines().next().unwrap_or("").trim()
            ))
            .into());
        }
        if replace {
            install_replacing(staging.path(), &staged, &private, &staged_public, &public)?;
        } else {
            install_new(&staged, &private, &staged_public, &public)?;
        }
        describe_key(&tools, &public)
            .await
            .ok_or_else(|| anyhow!("The new key could not be read"))
    }

    /// `POST /api/source-control/ssh-key/import {privateKey, replace?}`: an
    /// existing private key (OpenSSH, or PEM RSA or EC) without a passphrase,
    /// installed at the standard name for its type (`id_ed25519`, `id_ecdsa`,
    /// `id_rsa`) with the public half `ssh-keygen -y` derives from it. It is
    /// checked in a `0600` file in a staging directory inside `~/.ssh` and
    /// installed like a generated key (`install_new`, or `install_replacing`
    /// with `replace`). Only the public half is returned; no error, log line or
    /// answer carries the key's text.
    pub async fn import_ssh_key(&self, private_key: &str, replace: bool) -> Result<Value> {
        self.import_ssh_key_of(GitHome::Owner, private_key, replace)
            .await
    }

    /// `import_ssh_key` into the owner's home or a profile's.
    pub async fn import_ssh_key_of(
        &self,
        home: GitHome<'_>,
        private_key: &str,
        replace: bool,
    ) -> Result<Value> {
        let state = self.git_state.home(&home.key());
        let _write = state.writes.lock().await;
        self.forget_git_state(home).await;
        let tools = self.git_tools_for(home);
        let mut text = imported_key_text(private_key)?;
        let Some(keygen) = crate::acp::resolve_executable("ssh-keygen") else {
            wipe(&mut text);
            return Err(GitStateError::NotInstalled("ssh-keygen").into());
        };
        let probe = tools.home.join(".ssh/id_ed25519");
        let directory = ssh_directory(&probe).inspect_err(|_| wipe(&mut text))?;
        let staging = tempfile::Builder::new()
            .prefix(STAGING_PREFIXES[1])
            .tempdir_in(&directory)
            .inspect_err(|_| wipe(&mut text))?;
        let staged = staging.path().join("key");
        let written = write_private(&staged, &text);
        wipe(&mut text);
        written?;
        let staged_text = staged.to_string_lossy().into_owned();
        let derived = run(
            &tools,
            &keygen,
            &["-y", "-P", "", "-f", &staged_text],
            &tools.home,
            None,
        )
        .await?;
        if !derived.ok {
            return Err(keygen_refusal(&derived.stderr).into());
        }
        let public_line = derived
            .stdout
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        let kind = public_line.split(' ').next().unwrap_or("");
        let name = match kind {
            "ssh-ed25519" => "id_ed25519",
            "ssh-rsa" => "id_rsa",
            k if k.starts_with("ecdsa-sha2-") => "id_ecdsa",
            _ => {
                return Err(GitStateError::Invalid(
                    "Only ed25519, ECDSA and RSA keys can be imported.".into(),
                )
                .into())
            }
        };
        let staged_public = staged.with_extension("pub");
        std::fs::write(&staged_public, format!("{public_line}\n"))?;
        if name == "id_rsa" {
            let public_text = staged_public.to_string_lossy().into_owned();
            let listed = run(
                &tools,
                &keygen,
                &["-l", "-f", &public_text],
                &tools.home,
                None,
            )
            .await?;
            let bits = listed
                .stdout
                .split_whitespace()
                .next()
                .and_then(|b| b.parse::<u32>().ok());
            if !listed.ok || bits.is_none_or(|b| b < MIN_RSA_BITS) {
                return Err(GitStateError::Invalid(format!(
                    "An RSA key must have at least {MIN_RSA_BITS} bits."
                ))
                .into());
            }
        }
        let private = directory.join(name);
        let public = private.with_extension("pub");
        if replace {
            install_replacing(staging.path(), &staged, &private, &staged_public, &public)?;
        } else {
            if private.exists() || public.exists() {
                return Err(GitStateError::KeyExists(name.into()).into());
            }
            install_new(&staged, &private, &staged_public, &public)?;
        }
        describe_key(&tools, &public)
            .await
            .ok_or_else(|| anyhow!("The imported key could not be read"))
    }

    /// `POST /api/source-control/github-token {token, hostname?}`: `gh auth
    /// login --with-token` (the token on standard input, never an argument),
    /// then `gh auth setup-git` so git uses it over HTTPS. Returns the GitHub
    /// CLI state, never the token.
    pub async fn save_github_token(&self, token: &str, hostname: Option<&str>) -> Result<Value> {
        self.save_github_token_of(GitHome::Owner, token, hostname)
            .await
    }

    /// `save_github_token` in the owner's home or a profile's. A profile's gh
    /// keeps the token in its own `hosts.yml` (`--insecure-storage`), never
    /// the OS keyring, which every profile shares.
    pub async fn save_github_token_of(
        &self,
        home: GitHome<'_>,
        token: &str,
        hostname: Option<&str>,
    ) -> Result<Value> {
        let state = self.git_state.home(&home.key());
        let _write = state.writes.lock().await;
        self.forget_git_state(home).await;
        let tools = self.git_tools_for(home);
        let token = token.trim();
        if token.is_empty() || token.len() > 1024 || !token.chars().all(|c| c.is_ascii_graphic()) {
            return Err(GitStateError::Invalid("Paste the token as one line.".into()).into());
        }
        let hostname = hostname.unwrap_or("github.com");
        hosts::validate_host(hostname).map_err(|e| GitStateError::Invalid(e.to_string()))?;
        let gh = tools
            .gh_program()
            .ok_or(GitStateError::NotInstalled("The GitHub CLI (gh)"))?;
        let mut login_args = vec![
            "auth",
            "login",
            "--with-token",
            "--hostname",
            hostname,
            "--git-protocol",
            "https",
        ];
        if tools.is_profile() {
            login_args.push("--insecure-storage");
        }
        let login = run(
            &tools,
            &gh,
            &login_args,
            &tools.home,
            Some(format!("{token}\n").as_bytes()),
        )
        .await?;
        if !login.ok {
            // gh does not echo the token, but its message is scrubbed anyway.
            let reason = login
                .stderr
                .replace(token, "[token]")
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .chars()
                .take(300)
                .collect::<String>();
            return Err(GitStateError::Failed(format!("gh refused the token: {reason}")).into());
        }
        let setup = run(
            &tools,
            &gh,
            &["auth", "setup-git", "--hostname", hostname],
            &tools.home,
            None,
        )
        .await?;
        if !setup.ok {
            return Err(GitStateError::Failed(
                "Signed in, but gh auth setup-git could not configure git.".into(),
            )
            .into());
        }
        Ok(github_cli(&tools).await)
    }

    /// Registered workspaces first, then the git checkouts directly under the
    /// workspace root.
    /// Only the workspaces in `reach` when it is given, and then no checkout
    /// outside a workspace.
    fn repository_candidates(&self, reach: Option<&[String]>) -> Result<Vec<Candidate>> {
        let mut candidates: Vec<Candidate> = self
            .list_workspaces()?
            .into_iter()
            .filter(|w| reach.is_none_or(|reach| reach.contains(&w.id)))
            .map(|w| (PathBuf::from(&w.abs_path), Some((w.id, w.label))))
            .filter(|(path, _)| path.is_dir())
            .collect();
        if reach.is_some() {
            return Ok(candidates);
        }
        if let Ok(entries) = std::fs::read_dir(&self.config.workspace_root) {
            let mut found = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join(".git").exists())
                .collect::<Vec<_>>();
            found.sort();
            candidates.extend(found.into_iter().map(|p| (p, None)));
        }
        Ok(candidates)
    }

    /// The candidates' status, each repository once (by top level), at most
    /// `MAX_REPOSITORIES`, `REPOSITORY_PARALLELISM` at a time, each within
    /// `REPOSITORY_TIMEOUT` and all within `SCAN_DEADLINE`. One that runs out
    /// of time shows as `readable: false`; one not reached sets `truncated`.
    async fn known_repositories(
        &self,
        tools: &GitTools,
        reach: Option<&[String]>,
    ) -> Result<(Vec<Value>, bool)> {
        use futures_util::StreamExt;
        let candidates = self.repository_candidates(reach)?;
        let deadline = tokio::time::Instant::now() + SCAN_DEADLINE;
        let probes = futures_util::stream::iter(candidates)
            .map(|(path, workspace)| async move {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return (path, workspace, None);
                }
                let until = deadline.min(now + REPOSITORY_TIMEOUT);
                let probe = async {
                    let top = git(tools, &path, &["rev-parse", "--show-toplevel"])
                        .await
                        .ok()?;
                    let top = top.stdout.trim().to_string();
                    if top.is_empty() {
                        return None;
                    }
                    let status =
                        tokio::time::timeout_at(until, repository_status(tools, Path::new(&top)))
                            .await
                            .unwrap_or_else(|_| json!({"readable": false, "timedOut": true}));
                    Some((top, status))
                };
                // Dropping a probe kills its git (`kill_on_drop`).
                let probed = tokio::time::timeout_at(until, probe).await;
                (path, workspace, Some(probed.ok().flatten()))
            })
            .buffered(REPOSITORY_PARALLELISM)
            .collect::<Vec<_>>()
            .await;
        let mut seen = std::collections::HashSet::new();
        let mut repositories = Vec::new();
        let mut truncated = false;
        for (_, workspace, probed) in probes {
            let Some(probed) = probed else {
                truncated = true;
                continue;
            };
            let Some((top, mut repository)) = probed else {
                continue;
            };
            if !seen.insert(top.clone()) {
                continue;
            }
            if repositories.len() == MAX_REPOSITORIES {
                truncated = true;
                break;
            }
            repository["path"] = json!(top);
            if let Some((id, label)) = workspace {
                repository["workspaceId"] = json!(id);
                repository["label"] = json!(label);
            } else {
                repository["workspaceId"] = Value::Null;
                repository["label"] = json!(Path::new(&top)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default());
            }
            repositories.push(repository);
        }
        Ok((repositories, truncated))
    }
}

/// A repository to probe: its path and, for a workspace, its id and label.
type Candidate = (PathBuf, Option<(String, String)>);

/// Saved host tokens, by host and kind only.
fn saved_tokens(state: &Supervisor) -> Result<Vec<Value>> {
    Ok(load(state)?
        .hosts
        .iter()
        .filter(|(_, host)| !host.token.is_empty())
        .map(|(host, settings)| json!({"host": host, "kind": settings.kind}))
        .collect())
}

/// `~/.ssh` (the parent of `private`), created `0700`, without staging
/// directories left by an earlier run (callers hold the write gate, so no
/// other generate or import is staging meanwhile).
fn ssh_directory(private: &Path) -> Result<PathBuf> {
    let directory = private.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
    }
    sweep_staging(&directory);
    Ok(directory)
}

/// Remove the staging directories (`STAGING_PREFIXES`) directly in `ssh`:
/// only real directories (a symlink is left alone, and `remove_dir_all` does
/// not follow links inside) owned by this process's user. Best effort.
pub fn sweep_staging(ssh: &Path) {
    let Ok(entries) = std::fs::read_dir(ssh) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !STAGING_PREFIXES.iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_dir() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SAFETY: geteuid has no preconditions and cannot fail.
            if meta.uid() != unsafe { libc::geteuid() } {
                continue;
            }
        }
        if let Err(error) = std::fs::remove_dir_all(&path) {
            tracing::warn!(path = %path.display(), %error, "could not remove an SSH key staging directory");
        }
    }
}

const PRIVATE_KEY_HEADERS: [&str; 3] = [
    "-----BEGIN OPENSSH PRIVATE KEY-----",
    "-----BEGIN RSA PRIVATE KEY-----",
    "-----BEGIN EC PRIVATE KEY-----",
];

/// A pasted private key as ssh-keygen reads it: one OpenSSH or PEM (RSA, EC)
/// block of printable ASCII, LF line ends and a final newline. A PEM key whose
/// headers say it is encrypted is refused here (`KeyPassphrase`); an encrypted
/// OpenSSH key is refused when ssh-keygen cannot open it without one.
fn imported_key_text(pasted: &str) -> Result<String, GitStateError> {
    let invalid = || {
        GitStateError::Invalid(
            "Paste a private key in OpenSSH format (BEGIN OPENSSH PRIVATE KEY) or a PEM RSA or EC key.".into(),
        )
    };
    if pasted.len() > MAX_IMPORTED_KEY_BYTES {
        return Err(GitStateError::Invalid(format!(
            "A private key is at most {} KiB.",
            MAX_IMPORTED_KEY_BYTES / 1024
        )));
    }
    let lines = pasted.trim().lines().map(str::trim_end).collect::<Vec<_>>();
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
        return Err(invalid());
    };
    let Some(header) = PRIVATE_KEY_HEADERS.iter().find(|h| *first == **h) else {
        if *first == "-----BEGIN ENCRYPTED PRIVATE KEY-----" {
            return Err(GitStateError::KeyPassphrase);
        }
        return Err(invalid());
    };
    let footer = header.replace("BEGIN", "END");
    if lines.len() < 3
        || *last != footer
        || lines[1..lines.len() - 1]
            .iter()
            .any(|l| l.starts_with("-----") || !l.chars().all(|c| c.is_ascii_graphic() || c == ' '))
    {
        return Err(invalid());
    }
    if lines
        .iter()
        .any(|l| l.starts_with("Proc-Type:") && l.contains("ENCRYPTED"))
    {
        return Err(GitStateError::KeyPassphrase);
    }
    let mut text = lines.join("\n");
    text.push('\n');
    Ok(text)
}

/// Write a private key to a new `0600` file.
fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// Overwrite a secret before its buffer is freed (best effort: copies the
/// allocator or the request body made earlier are out of reach).
pub fn wipe(secret: &mut String) {
    let mut bytes = std::mem::take(secret).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

/// Why `ssh-keygen -y` could not read an imported key, without its output:
/// that names the staging path and could, in principle, quote input.
fn keygen_refusal(stderr: &str) -> GitStateError {
    if stderr.contains("passphrase") {
        GitStateError::KeyPassphrase
    } else {
        GitStateError::Invalid("ssh-keygen cannot read this private key.".into())
    }
}

/// Link a new pair into place without overwriting anything: a key that
/// appeared since the check wins, and the half linked so far is removed.
fn install_new(staged: &Path, private: &Path, staged_public: &Path, public: &Path) -> Result<()> {
    let exists = |error: std::io::Error| -> anyhow::Error {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            let name = private.file_name().unwrap_or_default().to_string_lossy();
            GitStateError::KeyExists(name.into_owned()).into()
        } else {
            error.into()
        }
    };
    std::fs::hard_link(staged, private).map_err(exists)?;
    if let Err(error) = std::fs::hard_link(staged_public, public) {
        let _ = std::fs::remove_file(private);
        return Err(exists(error));
    }
    Ok(())
}

/// Replace the pair, keeping the old one in `backup` until both new files are
/// in place; a failed move puts the old pair back. Afterwards the old pair
/// stays beside the new one as `<name>.pockymoe-old` and
/// `<name>.pub.pockymoe-old` (`0600`, replacing an older backup).
fn install_replacing(
    backup: &Path,
    staged: &Path,
    private: &Path,
    staged_public: &Path,
    public: &Path,
) -> Result<()> {
    let old_private = backup.join("old");
    let old_public = backup.join("old.pub");
    let had_private = private.exists();
    let had_public = public.exists();
    if had_private {
        std::fs::rename(private, &old_private)?;
    }
    if had_public {
        if let Err(error) = std::fs::rename(public, &old_public) {
            if had_private {
                let _ = std::fs::rename(&old_private, private);
            }
            return Err(error.into());
        }
    }
    let moved =
        std::fs::rename(staged_public, public).and_then(|()| std::fs::rename(staged, private));
    if let Err(error) = moved {
        let _ = std::fs::remove_file(public);
        let _ = std::fs::remove_file(private);
        if had_private {
            let _ = std::fs::rename(&old_private, private);
        }
        if had_public {
            let _ = std::fs::rename(&old_public, public);
        }
        return Err(error.into());
    }
    for (had, old, kept) in [
        (had_private, &old_private, private),
        (had_public, &old_public, public),
    ] {
        if !had {
            continue;
        }
        let mut name = kept.file_name().unwrap_or_default().to_os_string();
        name.push(BACKUP_SUFFIX);
        let kept = kept.with_file_name(name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(old, std::fs::Permissions::from_mode(0o600));
        }
        // The new key is in place; a backup that cannot be kept is only logged.
        if let Err(error) = std::fs::rename(old, &kept) {
            tracing::warn!(path = %kept.display(), %error, "could not keep the replaced SSH key");
        }
    }
    Ok(())
}

/// Branch, upstream, ahead/behind, changed entries and last commit time of one
/// checkout, from `git status --porcelain=v2 --branch`.
async fn repository_status(tools: &GitTools, root: &Path) -> Value {
    let status = git(
        tools,
        root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            // Tracked changes only: an untracked scan of a large tree is slow.
            "--untracked-files=no",
        ],
    )
    .await;
    let mut branch = None;
    let mut upstream = None;
    let (mut ahead, mut behind, mut dirty) = (0u64, 0u64, 0u64);
    let output = status.ok().filter(|run| run.ok).map(|run| run.stdout);
    let readable = output.is_some();
    if let Some(output) = output {
        for line in output.lines() {
            if let Some(head) = line.strip_prefix("# branch.head ") {
                branch = (head != "(detached)").then(|| head.to_string());
            } else if let Some(up) = line.strip_prefix("# branch.upstream ") {
                upstream = Some(up.to_string());
            } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
                let mut parts = ab.split_whitespace();
                ahead = parts
                    .next()
                    .and_then(|v| v.trim_start_matches('+').parse().ok())
                    .unwrap_or(0);
                behind = parts
                    .next()
                    .and_then(|v| v.trim_start_matches('-').parse().ok())
                    .unwrap_or(0);
            } else if !line.starts_with('#') && !line.is_empty() {
                dirty += 1;
            }
        }
    }
    let last = git(tools, root, &["log", "-1", "--format=%cI"])
        .await
        .ok()
        .filter(|r| r.ok)
        .map(|r| r.stdout.trim().to_string())
        .filter(|v| !v.is_empty());
    json!({
        "readable": readable,
        "branch": branch,
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
        "dirty": dirty,
        "lastCommitAt": last,
    })
}

async fn credential_helpers(tools: &GitTools) -> Vec<Value> {
    let Ok(out) = git(
        tools,
        &tools.home,
        &[
            "config",
            "--global",
            "--get-regexp",
            r"^credential\..*helper$",
        ],
    )
    .await
    else {
        return Vec::new();
    };
    out.stdout
        .lines()
        .filter_map(|line| {
            let (key, helper) = line.split_once(' ').unwrap_or((line, ""));
            let scope = key
                .strip_prefix("credential.")?
                .strip_suffix("helper")?
                .trim_end_matches('.');
            let kind = helper_kind(helper);
            (kind != "reset").then(|| {
                json!({
                    "url": (!scope.is_empty()).then(|| scope_without_userinfo(scope)),
                    "kind": kind,
                })
            })
        })
        .collect()
}

/// `gh auth status --json hosts`, reduced to host, account, state and where
/// the token is kept (`keyring`, `file` or `environment`), never the token.
async fn github_cli(tools: &GitTools) -> Value {
    // Removed from every gh run here; named so the owner knows other tools
    // of the Supervisor (such as `gh api` for host features) may use them.
    // A profile's tools never see them.
    let environment = GH_ENVIRONMENT
        .iter()
        .filter(|_| !tools.is_profile())
        .filter(|key| std::env::var_os(key).is_some_and(|v| !v.is_empty()))
        .collect::<Vec<_>>();
    let Some(gh) = tools.gh_program() else {
        return json!({"installed": false, "signInAgentId": GITHUB_CLI, "accounts": [],
            "environment": environment});
    };
    let out = run_with(
        tools,
        &gh,
        &["auth", "status", "--json", "hosts"],
        &tools.home,
        None,
        GH_STATUS_TIMEOUT,
    )
    .await;
    let parsed = out
        .ok()
        .filter(|r| r.ok)
        .and_then(|r| serde_json::from_str::<Value>(&r.stdout).ok());
    let mut accounts = Vec::new();
    if let Some(hosts) = parsed.as_ref().and_then(|v| v["hosts"].as_object()) {
        for (host, entries) in hosts {
            for entry in entries.as_array().into_iter().flatten() {
                let source = entry["tokenSource"].as_str().unwrap_or("");
                let source = if source == "keyring" {
                    "keyring"
                } else if source.starts_with("GH_") || source.starts_with("GITHUB_") {
                    "environment"
                } else if source.is_empty() {
                    "unknown"
                } else {
                    "file"
                };
                accounts.push(json!({
                    "host": host,
                    "login": entry["login"].as_str(),
                    "active": entry["active"].as_bool().unwrap_or(false),
                    "state": entry["state"].as_str().unwrap_or("unknown"),
                    "gitProtocol": entry["gitProtocol"].as_str(),
                    "tokenSource": source,
                }));
            }
        }
    }
    json!({
        "installed": true,
        "signInAgentId": GITHUB_CLI,
        "statusReadable": parsed.is_some(),
        "accounts": accounts,
        "environment": environment,
    })
}

/// The GitHub CLI's working accounts and when gh last wrote `hosts.yml`,
/// taken before the sign-in terminal opens.
#[derive(Clone, Debug, Default)]
pub struct GithubCliSnapshot {
    accounts: std::collections::BTreeSet<(String, String)>,
    written: Option<std::time::SystemTime>,
}

async fn working_accounts(tools: &GitTools) -> std::collections::BTreeSet<(String, String)> {
    github_cli(tools).await["accounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["state"] == "success")
        .map(|a| {
            (
                a["host"].as_str().unwrap_or("").to_string(),
                a["login"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn hosts_written(tools: &GitTools) -> Option<std::time::SystemTime> {
    std::fs::metadata(tools.gh_hosts_file())
        .and_then(|m| m.modified())
        .ok()
}

impl GithubCliSnapshot {
    /// The modification time now; the accounts when `accounts` finishes.
    pub fn written_now(tools: &GitTools) -> Self {
        Self {
            accounts: Default::default(),
            written: hosts_written(tools),
        }
    }
    pub async fn with_accounts(mut self, tools: &GitTools) -> Self {
        self.accounts = working_accounts(tools).await;
        self
    }
}

/// The `github-cli` sign-in job after the terminal ends: signed in only when
/// gh now has a working account that is new, or gh rewrote its hosts file (a
/// fresh login of the same account). An abandoned login is not a success,
/// even when an earlier account still works.
pub async fn github_cli_sign_in_result(tools: &GitTools, before: &GithubCliSnapshot) -> Value {
    let after = working_accounts(tools).await;
    let rewritten = hosts_written(tools).is_some_and(|now| Some(now) != before.written);
    let fresh =
        after.iter().any(|a| !before.accounts.contains(a)) || (rewritten && !after.is_empty());
    if fresh {
        json!({"state":"completed","action":"signIn","signedIn":true})
    } else if after.is_empty() {
        json!({"state":"completed","action":"signIn","signedIn":false,
            "message":"The GitHub CLI is not signed in."})
    } else {
        json!({"state":"completed","action":"signIn","signedIn":false,
            "message":"The sign-in did not finish; the GitHub CLI keeps its earlier account."})
    }
}

async fn ssh_keys(tools: &GitTools) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(tools.home.join(".ssh")) else {
        return Vec::new();
    };
    let mut paths = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "pub") && p.is_file())
        .collect::<Vec<_>>();
    paths.sort();
    let mut keys = Vec::new();
    for path in paths.into_iter().take(MAX_SSH_KEYS) {
        if let Some(key) = describe_key(tools, &path).await {
            keys.push(key);
        }
    }
    keys
}

/// A public key file: its text, fingerprint, type and comment, and whether its
/// private half is beside it. The private half is never read.
async fn describe_key(tools: &GitTools, public: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(public).ok()?;
    let text = text.lines().next()?.trim().to_string();
    // A public key is `type base64 [comment]`; anything else is not shown.
    let mut parts = text.splitn(3, ' ');
    let kind = parts.next()?.to_string();
    parts.next()?;
    let comment = parts.next().map(str::to_string);
    if !(kind.starts_with("ssh-") || kind.starts_with("ecdsa-") || kind.starts_with("sk-")) {
        return None;
    }
    let fingerprint = match crate::acp::resolve_executable("ssh-keygen") {
        Some(keygen) => {
            let public_text = public.to_string_lossy().into_owned();
            run(
                tools,
                &keygen,
                &["-l", "-f", &public_text],
                &tools.home,
                None,
            )
            .await
            .ok()
            .filter(|r| r.ok)
            .and_then(|r| r.stdout.split_whitespace().nth(1).map(str::to_string))
        }
        None => None,
    };
    Some(json!({
        "path": display(tools, public),
        "type": kind,
        "comment": comment,
        "fingerprint": fingerprint,
        "publicKey": text,
        "hasPrivateKey": public.with_extension("").is_file(),
    }))
}

/// Reduce a `git_state` answer to the admin summary.
pub fn summarize(state: &Value) -> GitStateSummary {
    let identity = state["identity"]["name"].is_string() && state["identity"]["email"].is_string();
    let mut credentials = Vec::new();
    if state["githubCli"]["accounts"]
        .as_array()
        .is_some_and(|a| a.iter().any(|a| a["state"] == "success"))
    {
        credentials.push("githubCli");
    }
    if state["sshKeys"]
        .as_array()
        .is_some_and(|k| k.iter().any(|k| k["hasPrivateKey"] == true))
    {
        credentials.push("ssh");
    }
    if state["credentialHelpers"]
        .as_array()
        .is_some_and(|h| !h.is_empty())
    {
        credentials.push("credentialHelper");
    }
    if state["savedTokens"]
        .as_array()
        .is_some_and(|t| !t.is_empty())
    {
        credentials.push("savedToken");
    }
    GitStateSummary {
        identity,
        credentials,
        repositories: state["repositories"].as_array().map_or(0, Vec::len),
    }
}

#[cfg(test)]
#[path = "git_state_tests.rs"]
mod tests;
