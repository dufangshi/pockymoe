//! The device's git state (docs/source-control.md, "Git identity, keys and
//! sign-in"): the global identity, GitHub CLI sign-in, credential helpers, SSH
//! keys and the repositories this device knows, plus the setters for them.
//! General device features, owner-only at the HTTP layer.
//!
//! What never leaves the device through here: private keys, tokens, and the
//! values of credential helpers (only their kind). A pasted GitHub token goes to
//! `gh auth login --with-token` on standard input and is not stored, logged or
//! returned by this module.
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
/// Bounds on what the aggregate reads.
const MAX_REPOSITORIES: usize = 100;
const MAX_SSH_KEYS: usize = 32;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(20);

/// Where git, ssh-keygen and gh run: the Supervisor's HOME and the `gh` on its
/// PATH. Tests and embedders point it elsewhere (`set_git_tools`); an override
/// also isolates `XDG_CONFIG_HOME` under that HOME.
#[derive(Clone, Debug)]
pub struct GitTools {
    pub home: PathBuf,
    pub gh: String,
    isolated: bool,
}

impl GitTools {
    pub fn new(home: PathBuf, gh: impl Into<String>) -> Self {
        Self {
            home,
            gh: gh.into(),
            isolated: true,
        }
    }
    fn system() -> Self {
        Self {
            home: crate::config::home_dir(),
            gh: "gh".into(),
            isolated: false,
        }
    }
    /// The `gh` executable, when it is installed.
    pub fn gh_program(&self) -> Option<PathBuf> {
        crate::acp::resolve_executable(&self.gh)
    }
    /// Extra environment for a child that should see this HOME (the sign-in
    /// terminal uses it too).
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
    /// 409 `ssh_key_exists`: the key exists and `replace` was not given.
    KeyExists,
    /// 409 `not_installed`
    NotInstalled(&'static str),
    /// 502 `command_failed`: the tool refused; the message holds no secret.
    Failed(String),
}

impl std::fmt::Display for GitStateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => f.write_str(message),
            Self::KeyExists => f.write_str(
                "An SSH key already exists at ~/.ssh/id_ed25519. Replace it explicitly to generate a new one.",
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
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes")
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
    ] {
        cmd.env_remove(key);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("{} is unavailable", program.display()))?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(input).await?;
        drop(stdin);
    }
    let output = tokio::time::timeout(COMMAND_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("{} timed out", program.display()))??;
    Ok(Run {
        ok: output.status.success(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

async fn git(tools: &GitTools, cwd: &Path, args: &[&str]) -> Result<Run> {
    let args = [
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=",
        "-c",
        "core.pager=cat",
    ]
    .iter()
    .chain(args)
    .copied()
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
    /// Point the git-state routes at another HOME and `gh` (tests, embedders).
    pub fn set_git_tools(&self, tools: GitTools) {
        *self.git_tools.write().unwrap() = Some(tools);
    }

    /// `GET /api/source-control/git-state`.
    pub async fn git_state(&self) -> Result<Value> {
        let tools = self.git_tools();
        let identity = json!({
            "name": global_config(&tools, "user.name").await,
            "email": global_config(&tools, "user.email").await,
        });
        let helpers = credential_helpers(&tools).await;
        let github = github_cli(&tools).await;
        let ssh = ssh_keys(&tools).await;
        let saved = load(self)?
            .hosts
            .iter()
            .filter(|(_, host)| !host.token.is_empty())
            .map(|(host, settings)| json!({"host": host, "kind": settings.kind}))
            .collect::<Vec<_>>();
        let (repositories, truncated) = self.known_repositories(&tools).await?;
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

    /// The coarse summary of `git_state` for org admins (§7.3).
    pub async fn git_state_summary(&self) -> Result<GitStateSummary> {
        Ok(summarize(&self.git_state().await?))
    }

    /// `PUT /api/source-control/identity {name, email}`: `git config --global`.
    /// An empty value unsets it; an absent one leaves it.
    pub async fn set_git_identity(&self, name: Option<&str>, email: Option<&str>) -> Result<Value> {
        let tools = self.git_tools();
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
    /// returned. An existing key stays unless `replace` is true; a failure
    /// leaves the old key in place (the new pair is made aside, then moved).
    pub async fn generate_ssh_key(&self, comment: Option<&str>, replace: bool) -> Result<Value> {
        let tools = self.git_tools();
        let comment = comment
            .map(|v| single_line("The comment", v, 200))
            .transpose()?
            .filter(|v| !v.is_empty());
        let private = tools.home.join(SSH_KEY);
        let public = private.with_extension("pub");
        if !replace && (private.exists() || public.exists()) {
            return Err(GitStateError::KeyExists.into());
        }
        let directory = private.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        }
        let staging = tempfile::Builder::new()
            .prefix(".pockymoe-keygen-")
            .tempdir_in(&directory)?;
        let staged = staging.path().join("id_ed25519");
        let staged_text = staged.to_string_lossy().into_owned();
        let mut args = vec!["-q", "-t", "ed25519", "-N", "", "-f", &staged_text];
        if let Some(comment) = comment.as_deref() {
            args.extend(["-C", comment]);
        }
        let Some(keygen) = crate::acp::resolve_executable("ssh-keygen") else {
            return Err(GitStateError::NotInstalled("ssh-keygen").into());
        };
        let out = run(&tools, &keygen, &args, &tools.home, None).await?;
        if !out.ok {
            return Err(GitStateError::Failed(format!(
                "ssh-keygen failed: {}",
                out.stderr.lines().next().unwrap_or("").trim()
            ))
            .into());
        }
        std::fs::rename(&staged, &private)?;
        std::fs::rename(staged.with_extension("pub"), &public)?;
        describe_key(&tools, &public)
            .await
            .ok_or_else(|| anyhow!("The new key could not be read"))
    }

    /// `POST /api/source-control/github-token {token, hostname?}`: `gh auth
    /// login --with-token` (the token on standard input, never an argument),
    /// then `gh auth setup-git` so git uses it over HTTPS. Returns the GitHub
    /// CLI state, never the token.
    pub async fn save_github_token(&self, token: &str, hostname: Option<&str>) -> Result<Value> {
        let tools = self.git_tools();
        let token = token.trim();
        if token.is_empty() || token.len() > 1024 || !token.chars().all(|c| c.is_ascii_graphic()) {
            return Err(GitStateError::Invalid("Paste the token as one line.".into()).into());
        }
        let hostname = hostname.unwrap_or("github.com");
        hosts::validate_host(hostname).map_err(|e| GitStateError::Invalid(e.to_string()))?;
        let gh = tools
            .gh_program()
            .ok_or(GitStateError::NotInstalled("The GitHub CLI (gh)"))?;
        let login = run(
            &tools,
            &gh,
            &[
                "auth",
                "login",
                "--with-token",
                "--hostname",
                hostname,
                "--git-protocol",
                "https",
            ],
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

    /// Registered workspaces and the git checkouts directly under the
    /// workspace root, each once (by top level).
    async fn known_repositories(&self, tools: &GitTools) -> Result<(Vec<Value>, bool)> {
        let mut candidates: Vec<(PathBuf, Option<(String, String)>)> = self
            .list_workspaces()?
            .into_iter()
            .map(|w| (PathBuf::from(&w.abs_path), Some((w.id, w.label))))
            .collect();
        if let Ok(entries) = std::fs::read_dir(&self.config.workspace_root) {
            let mut found = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.join(".git").exists())
                .collect::<Vec<_>>();
            found.sort();
            candidates.extend(found.into_iter().map(|p| (p, None)));
        }
        let mut seen = std::collections::HashSet::new();
        let mut repositories = Vec::new();
        let mut truncated = false;
        for (path, workspace) in candidates {
            if !path.is_dir() {
                continue;
            }
            if repositories.len() == MAX_REPOSITORIES {
                truncated = true;
                break;
            }
            let Ok(top) = git(tools, &path, &["rev-parse", "--show-toplevel"]).await else {
                continue;
            };
            let top = top.stdout.trim().to_string();
            if top.is_empty() || !seen.insert(top.clone()) {
                continue;
            }
            let mut repository = repository_status(tools, Path::new(&top)).await;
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
            "--untracked-files=normal",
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
            (kind != "reset")
                .then(|| json!({"url": (!scope.is_empty()).then_some(scope), "kind": kind}))
        })
        .collect()
}

/// `gh auth status --json hosts`, reduced to host, account, state and where
/// the token is kept (`keyring`, `file` or `environment`), never the token.
async fn github_cli(tools: &GitTools) -> Value {
    let Some(gh) = tools.gh_program() else {
        return json!({"installed": false, "signInAgentId": GITHUB_CLI, "accounts": []});
    };
    let out = run(
        tools,
        &gh,
        &["auth", "status", "--json", "hosts"],
        &tools.home,
        None,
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
    })
}

/// Whether the GitHub CLI has a working account (the sign-in job's result).
pub async fn github_cli_signed_in(tools: &GitTools) -> bool {
    github_cli(tools).await["accounts"]
        .as_array()
        .is_some_and(|a| a.iter().any(|a| a["state"] == "success"))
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
