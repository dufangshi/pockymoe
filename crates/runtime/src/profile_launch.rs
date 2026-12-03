//! The environment a harness runs with in a person's profile
//! (docs/device-profiles.md#launch-environment).
//!
//! A profile launch does not inherit the Supervisor's environment. It starts
//! from an allowlist of plain settings (`INHERITED`: PATH, locale, proxies,
//! CA bundles, toolchain homes, ...), adds the profile's own variables and
//! what Pockymoe passes on purpose, and drops everything else. The fixed list
//! of the owner's credentials (`OWNER_CREDENTIALS`) is removed as well, as a
//! second guard against a caller that added one back.
//!
//! The profile's pseudo-HOME is the *source* of every harness and tool home:
//! HOME itself (so shells never read the owner's rc files), the XDG
//! directories and per-tool pointer variables (`CODEX_HOME`,
//! `CLAUDE_CONFIG_DIR`, `GH_CONFIG_DIR`, `GIT_CONFIG_GLOBAL`, ...). Toolchain
//! variables stay pinned to the owner's real locations. The OS keyring is
//! unreachable (no D-Bus session bus, a private runtime directory), and
//! `ssh`, `scp` and `sftp` on PATH are shims that use only the profile's keys.
//!
//! This keeps the owner's billing and identity out of a profile's runs by
//! accident. It is not a security boundary: every profile runs as the same
//! operating-system user.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The profile a thread's harness runs in: its holder and pseudo-HOME.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchProfile {
    pub user_id: String,
    /// `<database>.profiles/<pid>/home`.
    pub home: PathBuf,
}

impl LaunchProfile {
    /// Stands in for a thread whose profile could not be read: it has no
    /// sign-ins of anyone, and nothing launches in it (`check`).
    pub fn unavailable() -> Self {
        Self {
            user_id: String::new(),
            home: PathBuf::from("/nonexistent/pockymoe-profile/home"),
        }
    }

    /// Refuses to launch for a profile that could not be read.
    pub fn check(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.user_id.is_empty(),
            "profile_unavailable: this conversation's profile could not be read; it does not start, so it never uses the owner's sign-ins"
        );
        Ok(())
    }

    /// `<pid>`, which holds `home/`, the `ssh` shims and the runtime directory.
    fn dir(&self) -> PathBuf {
        self.home
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.home.clone())
    }
}

/// What a profile launch keeps of the Supervisor's environment, adds and
/// takes away. `set` never names a key in `remove`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileEnv {
    pub set: Vec<(&'static str, String)>,
    pub remove: Vec<&'static str>,
    /// Put first on PATH: the profile's `ssh`, `scp` and `sftp`.
    pub path_prefix: Option<PathBuf>,
}

/// The Supervisor's variables a profile launch inherits; everything else is
/// dropped. Plain settings only: no credential, no owner configuration
/// directory.
pub const INHERITED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "TERM",
    "COLORTERM",
    "TZ",
    "TMPDIR",
    "TMP",
    "TEMP",
    "LD_LIBRARY_PATH",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "npm_config_prefix",
    "NPM_CONFIG_PREFIX",
    "GOPATH",
    "GOMODCACHE",
    "GOROOT",
    "PNPM_HOME",
    "NVM_DIR",
    "VOLTA_HOME",
    "BUN_INSTALL",
    "JAVA_HOME",
    "PYENV_ROOT",
    "RBENV_ROOT",
];

/// Whether a variable of the Supervisor's environment reaches a profile
/// launch: `INHERITED` and the locale (`LC_*`).
pub fn inherited(key: &str) -> bool {
    INHERITED.contains(&key) || key.starts_with("LC_")
}

/// The owner's ambient billing and identity: removed from every process a
/// profile launch starts (the harness, its ACP terminals, and what they run).
/// One fixed list, best effort.
pub const OWNER_CREDENTIALS: &[&str] = &[
    // SSH agent and askpass helpers.
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "SSH_ASKPASS",
    "GIT_ASKPASS",
    // GitHub CLI and git hosts (`GH_ENVIRONMENT` without `GH_CONFIG_DIR`,
    // which a profile sets to its own).
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_ENTERPRISE_TOKEN",
    "GITHUB_ENTERPRISE_TOKEN",
    "GH_HOST",
    "GITLAB_TOKEN",
    // The owner's git identity and injected configuration, which would win
    // over the profile's `.gitconfig`.
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    // Model providers.
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "CODEX_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_GEMINI_BASE_URL",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "AGY_ADC_AUTH",
    "XAI_API_KEY",
    "DEEPSEEK_API_KEY",
    "OPENROUTER_API_KEY",
];

/// Harnesses that keep their sign-in in the OS keyring, which every profile
/// shares: they cannot run in a person's profile.
pub const UNSUPPORTED_HARNESSES: &[&str] = &["cursor", "copilot"];

/// May this harness (an agent id or key, `acp:codex` included) run in a
/// person's profile?
pub fn harness_supported(agent: &str) -> bool {
    let (agent, _) = pockymoe_protocol::split_agent_key(agent);
    !UNSUPPORTED_HARNESSES.contains(&agent)
}

/// The profile's `BROWSER` and `GH_BROWSER` (in `<pid>/bin`): prints the
/// address it is given and exits, so no tool opens a browser on the device
/// or waits for one.
pub const BROWSER_SHIM: &str = "pm-print-url";

/// The SSH keys a profile launch offers, by preference, relative to HOME.
const KEYS: &[&str] = &["id_ed25519", "id_ecdsa", "id_rsa"];

/// Toolchains a profile launch keeps at the owner's real locations, because it
/// moves HOME: (variable, default under the owner's HOME). A variable the
/// owner set keeps its value; otherwise the default is used when that
/// directory exists. Only toolchains, never configuration or credentials.
const TOOLCHAIN: &[(&str, Option<&str>)] = &[
    ("CARGO_HOME", Some(".cargo")),
    ("RUSTUP_HOME", Some(".rustup")),
    ("GOPATH", Some("go")),
    ("GOMODCACHE", Some("go/pkg/mod")),
    ("NVM_DIR", Some(".nvm")),
    ("PYENV_ROOT", Some(".pyenv")),
    ("RBENV_ROOT", Some(".rbenv")),
    ("BUN_INSTALL", Some(".bun")),
    ("VOLTA_HOME", Some(".volta")),
    ("PNPM_HOME", Some(".local/share/pnpm")),
    ("NPM_CONFIG_PREFIX", None),
    ("npm_config_prefix", None),
];

/// The launch environment of `harness` (a catalog id; `None` for a process
/// that is not a harness, such as a helper the runtime starts) in `profile`.
pub fn launch(profile: &LaunchProfile, harness: Option<&str>) -> ProfileEnv {
    launch_with(&profile.home, &crate::config::home_dir(), harness, |key| {
        std::env::var(key).ok().filter(|value| !value.is_empty())
    })
}

/// `launch` with the owner's HOME and environment given, for tests.
pub(crate) fn launch_with(
    home: &Path,
    owner_home: &Path,
    harness: Option<&str>,
    owner_env: impl Fn(&str) -> Option<String>,
) -> ProfileEnv {
    let path = |relative: &str| home.join(relative).to_string_lossy().into_owned();
    let dir = home.parent().unwrap_or(home);
    let mut set: Vec<(&'static str, String)> = vec![
        // HOME is the profile's, so shells (`$SHELL -lc`), rc files, and
        // every tool that reads `~` (`.netrc`, `.aws`, `.npmrc`, ...) find
        // the profile's files, never the owner's. Nothing is copied in.
        ("HOME", home.to_string_lossy().into_owned()),
        ("ZDOTDIR", home.to_string_lossy().into_owned()),
        ("XDG_CONFIG_HOME", path(".config")),
        ("XDG_DATA_HOME", path(".local/share")),
        ("XDG_STATE_HOME", path(".local/state")),
        ("XDG_CACHE_HOME", path(".cache")),
        ("GNUPGHOME", path(".gnupg")),
        ("CODEX_HOME", path(".codex")),
        ("CLAUDE_CONFIG_DIR", path(".claude")),
        // The Gemini CLI appends `.gemini` itself.
        ("GEMINI_CLI_HOME", home.to_string_lossy().into_owned()),
        ("GROK_HOME", path(".grok")),
        ("DSH_HOME", path(".dsh")),
        ("OPENCODE_HOME", path(".local/share/opencode")),
        ("GH_CONFIG_DIR", path(".config/gh")),
        // git reads this instead of `~/.gitconfig` and the XDG file, so the
        // owner's identity and credential helper are not used.
        ("GIT_CONFIG_GLOBAL", path(".gitconfig")),
        // Nor the system file, which may carry a credential helper.
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
        ("GIT_SSH_COMMAND", git_ssh_command(home, owner_home)),
        ("GIT_TERMINAL_PROMPT", "0".into()),
        ("GH_PROMPT_DISABLED", "1".into()),
        // The OS keyring is the owner's: no session bus, and no runtime
        // directory where `$XDG_RUNTIME_DIR/bus` would find it.
        ("DBUS_SESSION_BUS_ADDRESS", "disabled:".into()),
        (
            "XDG_RUNTIME_DIR",
            dir.join("run").to_string_lossy().into_owned(),
        ),
        // No browser on the device: a login prints its address instead
        // (`BROWSER_SHIM`), for the reader to open on their own machine.
        (
            "BROWSER",
            dir.join("bin")
                .join(BROWSER_SHIM)
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "GH_BROWSER",
            dir.join("bin")
                .join(BROWSER_SHIM)
                .to_string_lossy()
                .into_owned(),
        ),
    ];
    for (key, default) in TOOLCHAIN {
        let value = owner_env(key).or_else(|| {
            let default = owner_home.join((*default)?);
            default
                .is_dir()
                .then(|| default.to_string_lossy().into_owned())
        });
        if let Some(value) = value {
            set.push((key, value));
        }
    }
    // Antigravity keeps its token in a file of the profile
    // (`~/.gemini/antigravity-cli`), not the shared keyring.
    if harness == Some("antigravity") {
        set.push((
            crate::antigravity_auth::FORCE_FILE_STORAGE_ENV,
            "true".into(),
        ));
    }
    ProfileEnv {
        set,
        remove: OWNER_CREDENTIALS.to_vec(),
        path_prefix: Some(dir.join("bin")),
    }
}

/// `ssh` for git in a profile: only the profile's keys, never the owner's
/// `~/.ssh/config`, default identities or agent. OpenSSH finds `~/.ssh`
/// through the passwd entry, not `$HOME`, so the options are explicit. The
/// owner's known_hosts is trusted read-only; new hosts go to the profile's.
pub fn git_ssh_command(home: &Path, owner_home: &Path) -> String {
    let mut command = "ssh -F none".to_string();
    for option in ssh_options(home, owner_home) {
        command.push(' ');
        command.push_str(&quote(&option));
    }
    command.push_str(" -o BatchMode=yes");
    command
}

/// `-o IdentitiesOnly=yes`, `-o IdentityAgent=none`, `-i` for each profile
/// key, and the known_hosts files: the options of every ssh in a profile.
fn ssh_options(home: &Path, owner_home: &Path) -> Vec<String> {
    let owner_ssh = std::fs::canonicalize(owner_home.join(".ssh")).ok();
    let mut options = vec![
        "-o".to_string(),
        "IdentitiesOnly=yes".into(),
        "-o".into(),
        "IdentityAgent=none".into(),
    ];
    for key in profile_keys(home, owner_ssh.as_deref()) {
        options.push("-i".into());
        options.push(key.to_string_lossy().into_owned());
    }
    let known_hosts = [
        home.join(".ssh/known_hosts"),
        owner_home.join(".ssh/known_hosts"),
    ]
    .iter()
    .map(|path| {
        let path = path.to_string_lossy();
        // ssh splits the list on whitespace; a quoted path stays whole.
        if path.chars().any(char::is_whitespace) {
            format!("\"{path}\"")
        } else {
            path.into_owned()
        }
    })
    .collect::<Vec<_>>()
    .join(" ");
    options.push("-o".into());
    options.push(format!("UserKnownHostsFile={known_hosts}"));
    options.push("-o".into());
    options.push("StrictHostKeyChecking=accept-new".into());
    options
}

/// Shell-quotes a word only when it needs it.
fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@,+".contains(c))
    {
        word.to_string()
    } else {
        shell_words::quote(word).into_owned()
    }
}

/// Prepares the profile's files a launch relies on, before it starts: the
/// private runtime directory, the `ssh`, `scp` and `sftp` shims (written
/// again each time, so they name the keys present now), and for Codex the
/// file credential stores in its `config.toml`.
pub fn prepare(profile: &LaunchProfile, harness: Option<&str>) -> anyhow::Result<()> {
    profile.check()?;
    let dir = profile.dir();
    private_dir(&dir.join("run"))?;
    private_dir(&profile.home.join(".gnupg"))?;
    write_shims(profile, &crate::config::home_dir())?;
    if harness == Some("codex") {
        seed_codex_config(&profile.home.join(".codex"))?;
    }
    Ok(())
}

fn private_dir(path: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The real program `name` on the Supervisor's PATH, never a profile shim.
fn real_program(name: &str, shims: &Path, search: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(search)
        .filter(|dir| !dir.starts_with(shims))
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// `<pid>/bin/{ssh,scp,sftp}`: plain ssh and what runs it use only the
/// profile's keys, no ssh config file (`-F none`), no agent, and the
/// profile's known_hosts beside the owner's. A program the device does not
/// have gets no shim.
fn write_shims(profile: &LaunchProfile, owner_home: &Path) -> anyhow::Result<()> {
    write_shims_from(
        profile,
        owner_home,
        &std::env::var_os("PATH").unwrap_or_default(),
    )
}

fn write_shims_from(
    profile: &LaunchProfile,
    owner_home: &Path,
    search: &std::ffi::OsStr,
) -> anyhow::Result<()> {
    let bin = profile.dir().join("bin");
    private_dir(&bin)?;
    write_script(
        &bin.join(BROWSER_SHIM),
        "printf 'Open this address in your browser: %s\\n' \"$*\"",
    )?;
    let Some(ssh) = real_program("ssh", &bin, search) else {
        return Ok(());
    };
    // Never a config file: the owner's `~/.ssh/config` may name the owner's
    // keys, and a profile's own is not supported.
    let config = "none";
    let mut line = format!(
        "exec {} -F {}",
        quote(&ssh.to_string_lossy()),
        quote(config)
    );
    for option in ssh_options(&profile.home, owner_home) {
        line.push(' ');
        line.push_str(&quote(&option));
    }
    let shim_ssh = bin.join("ssh");
    write_script(&shim_ssh, &format!("{line} \"$@\""))?;
    for name in ["scp", "sftp"] {
        if let Some(real) = real_program(name, &bin, search) {
            write_script(
                &bin.join(name),
                &format!(
                    "exec {} -S {} \"$@\"",
                    quote(&real.to_string_lossy()),
                    quote(&shim_ssh.to_string_lossy())
                ),
            )?;
        }
    }
    Ok(())
}

fn write_script(path: &Path, body: &str) -> anyhow::Result<()> {
    let staged = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(
        &staged,
        format!("#!/bin/sh\n# A personal profile's shim (docs/device-profiles.md); rewritten at each launch.\n{body}\n"),
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o700))?;
    }
    std::fs::rename(&staged, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })?;
    Ok(())
}

/// Codex keeps its sign-in and MCP OAuth tokens in files of the profile's
/// `CODEX_HOME`, never the shared keyring. Set at every launch; the rest of
/// the file is kept. A file that is not valid TOML refuses the launch.
fn seed_codex_config(codex_home: &Path) -> anyhow::Result<()> {
    // A link could point the rewrite at the owner's Codex configuration.
    for path in [codex_home.to_path_buf(), codex_home.join("config.toml")] {
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            anyhow::bail!(
                "profile_codex_config_link: {} is a symbolic link; replace it with a directory or file of the profile's own",
                path.display()
            );
        }
    }
    private_dir(codex_home)?;
    let path = codex_home.join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|_| {
        anyhow::anyhow!(
            "profile_codex_config_invalid: the profile's Codex config.toml is not valid TOML"
        )
    })?;
    let mut changed = false;
    for key in ["cli_auth_credentials_store", "mcp_oauth_credentials_store"] {
        if doc.get(key).and_then(|v| v.as_str()) != Some("file") {
            doc[key] = toml_edit::value("file");
            changed = true;
        }
    }
    if changed {
        crate::upstreams::private_write(&path, doc.to_string().as_bytes())?;
    }
    Ok(())
}

/// The profile's standard keys: `id_ed25519` always (ssh fails to
/// authenticate without it, and never falls back to anything else), the
/// others when they exist. A key that resolves into the owner's `~/.ssh`
/// (a link planted in the profile) is refused.
fn profile_keys(home: &Path, owner_ssh: Option<&Path>) -> Vec<PathBuf> {
    let dir = home.join(".ssh");
    KEYS.iter()
        .map(|name| dir.join(name))
        .filter(|key| key.ends_with(KEYS[0]) || key.exists())
        .filter(|key| {
            let resolved = std::fs::canonicalize(key)
                .ok()
                .or_else(|| std::fs::canonicalize(&dir).ok());
            match (owner_ssh, resolved) {
                (Some(owner), Some(resolved)) if resolved.starts_with(owner) => {
                    tracing::warn!(
                        key = %key.display(),
                        "a profile's SSH key resolves into the owner's ~/.ssh; not offering it"
                    );
                    false
                }
                _ => true,
            }
        })
        .collect()
}

impl ProfileEnv {
    /// Replaces a command's environment with the profile's: the allowlisted
    /// part of the Supervisor's, the profile's own variables, and none of
    /// the owner's credentials. Callers add what Pockymoe passes on purpose
    /// afterwards, then `remove_credentials` and `path`.
    pub fn apply(&self, command: &mut tokio::process::Command) {
        command.env_clear();
        command.envs(self.base());
        self.remove_credentials(command);
    }

    /// `apply` for a blocking command.
    pub fn apply_std(&self, command: &mut std::process::Command) {
        command.env_clear();
        command.envs(self.base());
        for key in &self.remove {
            command.env_remove(key);
        }
    }

    /// The allowlisted part of the Supervisor's environment, without the
    /// hub's own Treer identity or a proxy equal to its workload proxy, and
    /// the profile's variables after it.
    fn base(&self) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        self.base_from(
            std::env::vars_os().filter_map(|(key, value)| Some((key.into_string().ok()?, value))),
            &crate::child_process::inherited_host_identity(),
        )
    }

    fn base_from(
        &self,
        vars: impl Iterator<Item = (String, std::ffi::OsString)>,
        hub: &[String],
    ) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        let mut env: Vec<_> = vars
            .filter(|(key, _)| inherited(key) && !hub.contains(key))
            .map(|(key, value)| (key.into(), value))
            .collect();
        env.extend(
            self.set
                .iter()
                .map(|(key, value)| ((*key).into(), value.into())),
        );
        env
    }

    /// The whole environment of a child that is not a `Command` (a PTY):
    /// `base` (the allowlist, without the hub's own identity, and the
    /// profile's variables), then `added`, without the owner's credentials,
    /// and PATH with the profile's shims first.
    pub fn env_map(
        &self,
        added: impl IntoIterator<Item = (String, String)>,
    ) -> BTreeMap<String, String> {
        let mut env: BTreeMap<String, String> = self
            .base()
            .into_iter()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        env.extend(added);
        for key in &self.remove {
            env.remove(*key);
        }
        if let Some(path) = env.get("PATH").cloned() {
            let path = self.path(std::ffi::OsStr::new(&path));
            env.insert("PATH".into(), path.to_string_lossy().into_owned());
        }
        env
    }

    /// The second guard: the owner's credentials, after anything a caller added.
    pub fn remove_credentials(&self, command: &mut tokio::process::Command) {
        for key in &self.remove {
            command.env_remove(key);
        }
    }

    /// PATH with the profile's shims first.
    pub fn path(&self, base: &std::ffi::OsStr) -> std::ffi::OsString {
        let Some(prefix) = &self.path_prefix else {
            return base.to_owned();
        };
        let rest = std::env::split_paths(base).filter(|dir| dir != prefix);
        std::env::join_paths(std::iter::once(prefix.clone()).chain(rest))
            .unwrap_or_else(|_| base.to_owned())
    }

    /// The environment a child would see, given the Supervisor's and what
    /// Pockymoe adds on purpose (`added`, applied after the profile).
    pub fn applied_to(
        &self,
        supervisor: impl IntoIterator<Item = (String, String)>,
        added: impl IntoIterator<Item = (String, String)>,
    ) -> BTreeMap<String, String> {
        let mut env: BTreeMap<String, String> = supervisor
            .into_iter()
            .filter(|(key, _)| inherited(key))
            .collect();
        for (key, value) in &self.set {
            env.insert((*key).to_string(), value.clone());
        }
        env.extend(added);
        for key in &self.remove {
            env.remove(*key);
        }
        if let Some(path) = env.get("PATH").cloned() {
            let path = self.path(std::ffi::OsStr::new(&path));
            env.insert("PATH".into(), path.to_string_lossy().into_owned());
        }
        env
    }
}

#[cfg(test)]
#[path = "profile_launch_tests.rs"]
mod tests;
