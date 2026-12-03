//! The environment a harness runs with in a person's profile
//! (docs/device-profiles.md#launch-environment).
//!
//! The profile's pseudo-HOME is the *source* of every harness and tool home:
//! per-tool pointer variables (`CODEX_HOME`, `CLAUDE_CONFIG_DIR`,
//! `GH_CONFIG_DIR`, `GIT_CONFIG_GLOBAL`, …), never the owner's values hidden
//! afterwards. HOME itself stays the owner's, so toolchains and caches are
//! shared; only Antigravity, which has no home variable, gets HOME set to the
//! profile's, with the toolchain variables pinned back to the owner's.
//!
//! The owner's ambient credentials (API keys, GitHub tokens, the SSH agent)
//! are removed from the launch. That keeps the owner's billing and identity
//! out of a profile's runs by accident. It is best effort and not a security
//! boundary: every profile runs as the same operating-system user.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The profile a thread's harness runs in: its holder and pseudo-HOME.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchProfile {
    pub user_id: String,
    /// `<database>.profiles/<pid>/home`.
    pub home: PathBuf,
}

/// What a profile launch adds to the Supervisor's environment, and what it
/// takes away. `set` never names a key in `remove`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileEnv {
    pub set: Vec<(&'static str, String)>,
    pub remove: Vec<&'static str>,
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

/// The SSH keys a profile launch offers, by preference, relative to HOME.
const KEYS: &[&str] = &["id_ed25519", "id_ecdsa", "id_rsa"];

/// Toolchain variables an Antigravity launch pins to the owner's, because it
/// moves HOME: (variable, path under the owner's HOME).
const TOOLCHAIN: &[(&str, &str)] = &[
    ("CARGO_HOME", ".cargo"),
    ("RUSTUP_HOME", ".rustup"),
    ("npm_config_cache", ".npm"),
    ("GOPATH", "go"),
    ("GOMODCACHE", "go/pkg/mod"),
    ("PNPM_HOME", ".local/share/pnpm"),
    ("XDG_CACHE_HOME", ".cache"),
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
    let mut set: Vec<(&'static str, String)> = vec![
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
        ("GIT_SSH_COMMAND", git_ssh_command(home, owner_home)),
        ("GIT_TERMINAL_PROMPT", "0".into()),
        ("GH_PROMPT_DISABLED", "1".into()),
    ];
    match harness {
        // OpenCode keeps its sign-ins under the XDG data directory.
        Some("opencode") => set.extend([
            ("XDG_DATA_HOME", path(".local/share")),
            ("XDG_CONFIG_HOME", path(".config")),
            ("XDG_STATE_HOME", path(".local/state")),
        ]),
        // Antigravity has no home variable: its token lives under
        // `~/.gemini/antigravity-cli`, so HOME moves, the token is kept in a
        // file rather than the shared keyring, and toolchains stay the owner's.
        Some("antigravity") => {
            set.push(("HOME", home.to_string_lossy().into_owned()));
            set.push((
                crate::antigravity_auth::FORCE_FILE_STORAGE_ENV,
                "true".into(),
            ));
            for (key, relative) in TOOLCHAIN {
                let value = owner_env(key)
                    .unwrap_or_else(|| owner_home.join(relative).to_string_lossy().into_owned());
                set.push((key, value));
            }
        }
        _ => {}
    }
    ProfileEnv {
        set,
        remove: OWNER_CREDENTIALS.to_vec(),
    }
}

/// `ssh` for git in a profile: only the profile's keys, never the owner's
/// `~/.ssh/config`, default identities or agent. OpenSSH finds `~/.ssh`
/// through the passwd entry, not `$HOME`, so the options are explicit. The
/// owner's known_hosts is trusted read-only; new hosts go to the profile's.
pub fn git_ssh_command(home: &Path, owner_home: &Path) -> String {
    let owner_ssh = std::fs::canonicalize(owner_home.join(".ssh")).ok();
    let mut command =
        "ssh -F none -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes".to_string();
    for key in profile_keys(home, owner_ssh.as_deref()) {
        command.push_str(" -i ");
        command.push_str(&shell_words::quote(&key.to_string_lossy()));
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
    command.push_str(" -o ");
    command.push_str(&shell_words::quote(&format!(
        "UserKnownHostsFile={known_hosts}"
    )));
    command.push_str(" -o StrictHostKeyChecking=accept-new");
    command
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
    /// Applies the profile to a command that inherits the Supervisor's
    /// environment: its homes first, then the owner's credentials removed.
    pub fn apply(&self, command: &mut tokio::process::Command) {
        for (key, value) in &self.set {
            command.env(key, value);
        }
        for key in &self.remove {
            command.env_remove(key);
        }
    }

    /// The environment a child would see, given the one it inherits.
    pub fn applied_to(
        &self,
        inherited: impl IntoIterator<Item = (String, String)>,
    ) -> BTreeMap<String, String> {
        let mut env: BTreeMap<String, String> = inherited.into_iter().collect();
        for (key, value) in &self.set {
            env.insert((*key).to_string(), value.clone());
        }
        for key in &self.remove {
            env.remove(*key);
        }
        env
    }
}

#[cfg(test)]
#[path = "profile_launch_tests.rs"]
mod tests;
