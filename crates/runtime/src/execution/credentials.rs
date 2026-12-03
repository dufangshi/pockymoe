//! Runs inside the worker, after owner-approved binds exist. It returns only
//! generic errors, never a credential body or a native CLI's auth diagnostics.
use super::RunRequest;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::{
    fs::File,
    path::{Path, PathBuf},
};

pub(super) fn pointer_variable(name: &str) -> bool {
    matches!(
        name,
        "CODEX_HOME"
            | "CLAUDE_CONFIG_DIR"
            | "GH_CONFIG_DIR"
            | "GEMINI_CLI_HOME"
            | "GROK_HOME"
            | "OPENCODE_HOME"
            | "DSH_HOME"
            | "AWS_SHARED_CREDENTIALS_FILE"
            | "AWS_CONFIG_FILE"
            | "GOOGLE_APPLICATION_CREDENTIALS"
            | "AZURE_CONFIG_DIR"
            | "KUBECONFIG"
            | "NPM_CONFIG_USERCONFIG"
            | "DOCKER_CONFIG"
            | "SSL_CERT_FILE"
            | "NODE_EXTRA_CA_CERTS"
            | "CURL_CA_BUNDLE"
    )
}

fn read_json(path: &Path, message: &str) -> Result<Value> {
    let bytes = std::fs::read(path).map_err(|_| anyhow::anyhow!("{message}"))?;
    ensure!(
        bytes.len() <= 1024 * 1024,
        "credential file exceeds supported size"
    );
    serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("{message}"))
}
fn text(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty())
}

fn read_only_filesystem(path: &Path) -> Result<bool> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        ensure!(
            unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } == 0,
            "cannot inspect approved gh directory permissions"
        );
        Ok(unsafe { stat.assume_init() }.f_flag & libc::ST_RDONLY != 0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        anyhow::bail!("approved gh mounts require Linux")
    }
}

fn codex_config(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|_| anyhow::anyhow!("native Codex config is unreadable"))?;
    ensure!(
        raw.len() <= 2 * 1024 * 1024,
        "native Codex config exceeds supported size"
    );
    let value: toml::Value =
        toml::from_str(&raw).map_err(|_| anyhow::anyhow!("native Codex config is invalid"))?;
    let conflict = [
        "model_providers",
        "profiles",
        "profile",
        "openai_base_url",
        "chatgpt_base_url",
        "experimental_bearer_token",
        "http_headers",
        "env_http_headers",
    ]
    .iter()
    .any(|k| value.get(k).is_some());
    ensure!(!conflict && value.get("model_provider").is_none_or(|v|v.as_str()==Some("openai")),"unsupported_native_codex_config: custom providers, profiles, routes or headers conflict with subscription authentication; choose the read-only auth.json slot or review the original configuration");
    ensure!(value.get("cli_auth_credentials_store").is_none_or(|v|matches!(v.as_str(),Some("file"|"auto"))),"unsupported_native_codex_store: OS keyring/ephemeral credentials are not projected; approve an existing file store");
    ensure!(
        value
            .get("forced_login_method")
            .is_none_or(|v| v.as_str() == Some("chatgpt")),
        "unsupported_native_codex_login: the mapped config requires another billing/login mode"
    );
    Ok(())
}

fn native_lock(tool: &str, state: &Path) -> Result<File> {
    #[cfg(unix)]
    {
        use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(state.join(format!("{tool}-native-session.lock")))?;
        ensure!(unsafe{libc::flock(file.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}==0,"native_credential_session_in_use: one native session per tool/config directory is supported in this environment; close the existing session before starting another (native in-process subagents remain supported)");
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let _ = tool;
        anyhow::bail!("native credential locks require Linux");
    }
}

/// Where the SSH sign-in mount and the OpenSSH client live. Tests point it at
/// temporary files; the worker uses [`SshLayout::container`].
pub(super) struct SshLayout<'a> {
    /// Directory holding the mounted `id` and optional `known_hosts`.
    pub mount: &'a Path,
    pub ssh: &'a Path,
    pub keygen: &'a Path,
}

impl SshLayout<'static> {
    pub(super) fn container() -> Self {
        Self {
            mount: Path::new("/credentials/ssh"),
            ssh: Path::new("/usr/bin/ssh"),
            keygen: Path::new("/usr/bin/ssh-keygen"),
        }
    }
}

impl SshLayout<'_> {
    fn key(&self) -> PathBuf {
        self.mount.join("id")
    }
    fn mounted(&self) -> bool {
        self.key().symlink_metadata().is_ok()
    }
}

fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

/// The `GIT_SSH_COMMAND` for an environment with the SSH sign-in mount: only
/// the mounted key, never an agent or a config file, and new hosts accepted
/// once into the environment's own writable `known_hosts`.
fn ssh_command(state: &Path, layout: &SshLayout) -> Result<String> {
    let directory = state.join("ssh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)
            .context("cannot prepare the environment's SSH state")?;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(&directory)?;
    let mut known_hosts = directory.join("known_hosts").to_string_lossy().into_owned();
    let mounted_hosts = layout.mount.join("known_hosts");
    if mounted_hosts.symlink_metadata().is_ok_and(|m| m.is_file()) {
        known_hosts.push(' ');
        known_hosts.push_str(&mounted_hosts.to_string_lossy());
    }
    Ok(format!(
        "{} -F none -i {} -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes -o {} -o StrictHostKeyChecking=accept-new",
        shell_quote(layout.ssh),
        shell_quote(&layout.key()),
        shell_quote(Path::new(&format!("UserKnownHostsFile={known_hosts}"))),
    ))
}

/// The SSH command for worker Git operations: the mounted key when there is
/// one, otherwise plain non-interactive SSH.
pub(super) fn git_ssh_command() -> String {
    let layout = SshLayout::container();
    if layout.mounted() && layout.ssh.exists() {
        if let Ok(command) = ssh_command(Path::new("/pockymoe/state"), &layout) {
            return command;
        }
    }
    "ssh -o BatchMode=yes".into()
}

/// Check the mounted key inside the environment, where reading it is part of
/// the grant, and point Git at it. Errors are generic and never quote the key.
fn prepare_ssh(request: &mut RunRequest, state: &Path, layout: &SshLayout) -> Result<bool> {
    // An agent socket is never forwarded, with or without the mount.
    request.env.retain(|(k, _)| k != "SSH_AUTH_SOCK");
    if !layout.mounted() {
        return Ok(false);
    }
    ensure!(
        layout.ssh.is_file() && layout.keygen.is_file(),
        "ssh_client_missing: this environment's image predates the OpenSSH client needed by the SSH key sign-in. On the device run `docker build --platform linux/amd64 -t pockymoe-environment-api:2026-11-07 containers/environment` from the Pockymoe source (or rebuild the image the connection names), then Rebuild this environment"
    );
    let key = layout.key();
    let mut head = [0u8; 64];
    let read = {
        use std::io::Read;
        let mut file = File::open(&key).map_err(|_| {
            anyhow::anyhow!("unsupported_ssh_key: the mounted SSH key is unreadable")
        })?;
        file.read(&mut head).unwrap_or(0)
    };
    let first = String::from_utf8_lossy(&head[..read]);
    ensure!(
        first.starts_with("-----BEGIN ") && first.contains("PRIVATE KEY-----"),
        "unsupported_ssh_key: the mounted file is not an SSH private key"
    );
    let unlocked = std::process::Command::new(layout.keygen)
        .args(["-y", "-P", "", "-f"])
        .arg(&key)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    ensure!(
        unlocked,
        "unsupported_ssh_key_passphrase: keys with a passphrase cannot be used by agents"
    );
    let command = ssh_command(state, layout)?;
    request.env.retain(|(k, _)| {
        !matches!(
            k.as_str(),
            "GIT_SSH_COMMAND" | "GIT_SSH" | "GIT_SSH_VARIANT"
        )
    });
    request.env.push(("GIT_SSH_COMMAND".into(), command));
    Ok(true)
}

pub(super) fn prepare(request: &mut RunRequest) -> Result<Vec<File>> {
    prepare_in(request, Path::new("/pockymoe/state"))
}
fn prepare_in(request: &mut RunRequest, state: &Path) -> Result<Vec<File>> {
    prepare_with(request, state, &SshLayout::container())
}
fn prepare_with(request: &mut RunRequest, state: &Path, ssh: &SshLayout) -> Result<Vec<File>> {
    let mut locks = Vec::new();
    let ssh_mounted = prepare_ssh(request, state, ssh)?;
    let get = |name: &str| {
        request
            .env
            .iter()
            .rev()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
    };
    let codex = get("POCKYMOE_ENV_CODEX_NATIVE").as_deref() == Some("1");
    let claude = get("POCKYMOE_ENV_CLAUDE_NATIVE").as_deref() == Some("1");
    let antigravity = get("POCKYMOE_ENV_ANTIGRAVITY_NATIVE").as_deref() == Some("1");
    let codex_directory = get("CODEX_HOME");
    let claude_directory = get("CLAUDE_CONFIG_DIR");
    let github_directory = get("GH_CONFIG_DIR");
    if codex {
        locks.push(native_lock("codex", state)?);
        let directory =
            PathBuf::from(codex_directory.context("native Codex config directory is missing")?);
        let auth=read_json(&directory.join("auth.json"),"unsupported_native_codex_store: a readable file-backed ChatGPT login is required; OS keyring credentials are not mounted")?;
        ensure!(text(&auth["tokens"]["access_token"]) && text(&auth["tokens"]["refresh_token"]) && !text(&auth["OPENAI_API_KEY"]),"unsupported_native_codex_auth: require a native ChatGPT file login, not an API-key profile");
        codex_config(&directory.join("config.toml"))?;
        let mut cwd = Some(Path::new(&request.cwd));
        for _ in 0..32 {
            let Some(path) = cwd else { break };
            codex_config(&path.join(".codex/config.toml"))?;
            if path.join(".git").exists() {
                break;
            }
            cwd = path.parent();
        }
        request.env.retain(|(k, _)| {
            !matches!(
                k.as_str(),
                "OPENAI_API_KEY"
                    | "OPENAI_BASE_URL"
                    | "OPENAI_ORG_ID"
                    | "OPENAI_PROJECT_ID"
                    | "CODEX_API_KEY"
                    | "DEFAULT_AUTH_REQUEST"
                    | "CODEX_AUTH_REFRESH_URL_OVERRIDE"
                    | "CODEX_CHATGPT_BASE_URL"
            )
        });
    }
    if claude {
        locks.push(native_lock("claude", state)?);
        let directory =
            PathBuf::from(claude_directory.context("native Claude config directory is missing")?);
        let auth=read_json(&directory.join(".credentials.json"),"unsupported_native_claude_store: Linux .credentials.json is required; macOS Keychain is not projected")?;
        ensure!(
            text(&auth["claudeAiOauth"]["accessToken"]),
            "unsupported_native_claude_auth: require a native subscription file login"
        );
        request.env.retain(|(k, _)| {
            !matches!(
                k.as_str(),
                "ANTHROPIC_API_KEY"
                    | "ANTHROPIC_AUTH_TOKEN"
                    | "CLAUDE_CODE_OAUTH_TOKEN"
                    | "CLAUDE_CODE_OAUTH_TOKEN_FILE"
                    | "CLAUDE_CODE_OAUTH_REFRESH_TOKEN"
                    | "ANTHROPIC_CUSTOM_HEADERS"
                    | "ANTHROPIC_BASE_URL"
            )
        });
    }
    if antigravity {
        locks.push(native_lock("antigravity", state)?);
        let auth = read_json(
            &state.join(crate::antigravity_auth::TOKEN_FILE_RELATIVE),
            "unsupported_native_antigravity_store: readable antigravity-oauth-token file is required; OS keyring credentials are not projected",
        )?;
        let has_oauth = text(&auth["token"]["refresh_token"])
            || text(&auth["refresh_token"])
            || text(&auth["token"]["access_token"])
            || text(&auth["access_token"]);
        ensure!(
            has_oauth,
            "unsupported_native_antigravity_auth: require a native Antigravity OAuth file login"
        );
        request.env.retain(|(k, _)| {
            !matches!(
                k.as_str(),
                "GEMINI_API_KEY"
                    | "GOOGLE_API_KEY"
                    | "AGY_ADC_AUTH"
                    | "GOOGLE_APPLICATION_CREDENTIALS"
                    | "ANTIGRAVITY_APP_DATA_DIR"
            )
        });
    }
    if let Some(directory) = github_directory {
        if read_only_filesystem(Path::new(&directory))? {
            let config = std::fs::read(Path::new(&directory).join("config.yml"))
                .ok()
                .and_then(|bytes| serde_yaml::from_slice::<serde_yaml::Value>(&bytes).ok());
            let migrated = config
                .as_ref()
                .and_then(|c| c.get("version"))
                .is_some_and(|v| v.as_str() == Some("1") || v.as_i64() == Some(1));
            ensure!(migrated, "unsupported_gh_read_only_schema: the pinned gh requires config.yml version 1; migrate the original configuration with gh on Host or request its whole directory read-write. Credentials are never copied to work around read-only permissions");
        }
        let bytes=std::fs::read(Path::new(&directory).join("hosts.yml")).map_err(|_|anyhow::anyhow!("unsupported_gh_store: readable hosts.yml file authentication is required; system credential stores are not projected"))?;
        ensure!(
            bytes.len() <= 1024 * 1024,
            "gh config exceeds supported size"
        );
        let hosts: serde_yaml::Value = serde_yaml::from_slice(&bytes)
            .map_err(|_| anyhow::anyhow!("gh hosts.yml is invalid"))?;
        let hosts = hosts
            .as_mapping()
            .context("gh hosts.yml must name a file-backed host")?;
        ensure!(!hosts.is_empty(), "gh hosts.yml has no file-backed login");
        let mut config = String::from("[credential]\n\thelper =\n");
        for (host, record) in hosts {
            let host = host
                .as_str()
                .filter(|h| super::super::environment::requests::valid_hostname(h))
                .context("unsupported gh host name")?;
            let token = record
                .get("oauth_token")
                .and_then(|v| v.as_str())
                .is_some_and(|v| !v.is_empty())
                || record
                    .get("users")
                    .and_then(|v| v.as_mapping())
                    .is_some_and(|users| {
                        users.values().any(|u| {
                            u.get("oauth_token")
                                .and_then(|v| v.as_str())
                                .is_some_and(|v| !v.is_empty())
                        })
                    });
            ensure!(token,"unsupported_gh_store: this hosts.yml refers to a system credential store; a configuration file alone is not authentication");
            // With the SSH sign-in mount, gh's SSH remotes use that key; the
            // HTTPS helper below still serves HTTPS remotes.
            ensure!(record.get("git_protocol").and_then(|v|v.as_str()).is_none_or(|v|v=="https" || (v=="ssh" && ssh_mounted)),"unsupported_gh_git_protocol: gh uses SSH; add the SSH key sign-in to this environment or switch gh to HTTPS");
            config.push_str(&format!(
                "[credential \"https://{host}\"]\n\thelper = !/usr/bin/gh auth git-credential\n"
            ));
        }
        let path = state.join("git-credential-config");
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(state)?;
        file.write_all(config.as_bytes())?;
        file.persist(&path)
            .map_err(|_| anyhow::anyhow!("cannot prepare the isolated gh HTTPS helper"))?;
        request.env.retain(|(k, _)| {
            !matches!(
                k.as_str(),
                "GH_TOKEN"
                    | "GITHUB_TOKEN"
                    | "GH_ENTERPRISE_TOKEN"
                    | "GITHUB_ENTERPRISE_TOKEN"
                    | "GIT_CONFIG_GLOBAL"
                    | "GIT_CONFIG_NOSYSTEM"
            )
        });
        request.env.extend([
            (
                "GIT_CONFIG_GLOBAL".into(),
                path.to_string_lossy().into_owned(),
            ),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            ("GH_PROMPT_DISABLED".into(), "1".into()),
        ]);
    }
    Ok(locks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Native locks are `flock`s on close-on-exec files. A child forked by a
    /// parallel test holds a copy of such a descriptor until it execs, which
    /// can make a just-released lock look busy. Tests here run one at a time.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn command(directory: &Path, tool: &str) -> RunRequest {
        RunRequest {
            id: uuid::Uuid::new_v4().to_string(),
            argv: vec!["unused".into()],
            stdin_closed: false,
            cwd: directory.to_string_lossy().into(),
            env: vec![
                (
                    format!("POCKYMOE_ENV_{}_NATIVE", tool.to_ascii_uppercase()),
                    "1".into(),
                ),
                (
                    if tool == "codex" {
                        "CODEX_HOME"
                    } else {
                        "CLAUDE_CONFIG_DIR"
                    }
                    .into(),
                    directory.to_string_lossy().into(),
                ),
            ],
        }
    }
    #[test]
    fn native_file_modes_clear_api_precedence_and_keep_refresh_owned_by_the_native_cli() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let private = uuid::Uuid::new_v4().to_string();
        std::fs::write(dir.path().join("auth.json"),json!({"tokens":{"access_token":private,"refresh_token":private},"OPENAI_API_KEY":null}).to_string()).unwrap();
        let mut codex = command(dir.path(), "codex");
        codex.env.extend([
            ("OPENAI_API_KEY".into(), private.clone()),
            ("OPENAI_BASE_URL".into(), "https://old-api.invalid".into()),
        ]);
        let locks = prepare_in(&mut codex, state.path()).unwrap();
        assert!(!codex
            .env
            .iter()
            .any(|(k, _)| k == "OPENAI_API_KEY" || k == "OPENAI_BASE_URL"));
        assert!(prepare_in(&mut command(dir.path(), "codex"), state.path()).is_err());
        drop(locks);
        let replacement = dir.path().join("replacement");
        std::fs::write(
            &replacement,
            json!({"tokens":{"access_token":private,"refresh_token":private}}).to_string(),
        )
        .unwrap();
        std::fs::rename(replacement, dir.path().join("auth.json")).unwrap();
        assert!(prepare_in(&mut codex, state.path()).is_ok());
        std::fs::write(
            dir.path().join(".credentials.json"),
            json!({"claudeAiOauth":{"accessToken":private}}).to_string(),
        )
        .unwrap();
        let mut claude = command(dir.path(), "claude");
        claude.env.extend([
            ("ANTHROPIC_API_KEY".into(), private.clone()),
            ("ANTHROPIC_AUTH_TOKEN".into(), private.clone()),
            ("CLAUDE_CODE_OAUTH_TOKEN".into(), private.clone()),
        ]);
        assert!(prepare_in(&mut claude, state.path()).is_ok());
        assert!(!claude.env.iter().any(|(_, v)| v == &private));
    }
    #[test]
    fn native_config_never_silently_substitutes_api_or_system_keyring_authentication() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let private = uuid::Uuid::new_v4().to_string();
        let mut codex = command(dir.path(), "codex");
        let error = prepare_in(&mut codex, state.path())
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("file-backed"));
        std::fs::write(
            dir.path().join("auth.json"),
            json!({"OPENAI_API_KEY":private}).to_string(),
        )
        .unwrap();
        let error = prepare_in(&mut codex, state.path())
            .err()
            .unwrap()
            .to_string();
        assert!(!error.contains(&private));
        assert!(error.contains("native ChatGPT"));
        std::fs::write(
            dir.path().join("auth.json"),
            json!({"tokens":{"access_token":private,"refresh_token":private}}).to_string(),
        )
        .unwrap();
        for config in [
            "cli_auth_credentials_store = \"keyring\"",
            "model_provider = \"old-api\"",
            "[model_providers.old]\nbase_url = \"https://api.invalid\"",
            "[profiles.old]\nmodel_provider = \"old-api\"",
        ] {
            std::fs::write(dir.path().join("config.toml"), config).unwrap();
            assert!(prepare_in(&mut codex, state.path()).is_err());
        }
        let mut claude = command(dir.path(), "claude");
        assert!(prepare_in(&mut claude, state.path())
            .err()
            .unwrap()
            .to_string()
            .contains("Keychain"));
    }
    #[test]
    fn gh_requires_file_auth_and_installs_a_secret_free_https_helper_instead_of_forwarding_token_env(
    ) {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let private = uuid::Uuid::new_v4().to_string();
        let mut request = RunRequest {
            id: uuid::Uuid::new_v4().to_string(),
            argv: vec!["unused".into()],
            stdin_closed: false,
            cwd: dir.path().to_string_lossy().into(),
            env: vec![
                ("GH_CONFIG_DIR".into(), dir.path().to_string_lossy().into()),
                ("GH_TOKEN".into(), private.clone()),
            ],
        };
        std::fs::write(
            dir.path().join("hosts.yml"),
            "github.com:\n  user: fixture\n  git_protocol: https\n",
        )
        .unwrap();
        assert!(prepare_in(&mut request, state.path()).is_err());
        std::fs::write(
            dir.path().join("hosts.yml"),
            format!(
                "github.com:\n  user: fixture\n  oauth_token: {private}\n  git_protocol: https\n"
            ),
        )
        .unwrap();
        assert!(prepare_in(&mut request, state.path()).is_ok());
        let helper = std::fs::read_to_string(state.path().join("git-credential-config")).unwrap();
        assert!(!helper.contains(&private));
        assert!(helper.contains("!/usr/bin/gh auth git-credential"));
        assert!(!request.env.iter().any(|(k, _)| k == "GH_TOKEN"));
        std::fs::write(
            dir.path().join("hosts.yml"),
            format!("github.com:\n  oauth_token: {private}\n  git_protocol: ssh\n"),
        )
        .unwrap();
        assert!(prepare_in(&mut request, state.path()).is_err());
    }

    #[test]
    fn antigravity_native_file_validates_oauth_json_and_strips_conflicting_google_env() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let private = uuid::Uuid::new_v4().to_string();
        let token_path = state
            .path()
            .join(crate::antigravity_auth::TOKEN_FILE_RELATIVE);

        let make_request = || RunRequest {
            id: uuid::Uuid::new_v4().to_string(),
            argv: vec!["unused".into()],
            stdin_closed: false,
            cwd: dir.path().to_string_lossy().into(),
            env: vec![
                ("POCKYMOE_ENV_ANTIGRAVITY_NATIVE".into(), "1".into()),
                (
                    crate::antigravity_auth::FORCE_FILE_STORAGE_ENV.into(),
                    "true".into(),
                ),
                ("GOOGLE_API_KEY".into(), private.clone()),
                ("GEMINI_API_KEY".into(), private.clone()),
                (
                    "GOOGLE_APPLICATION_CREDENTIALS".into(),
                    "/tmp/adc.json".into(),
                ),
            ],
        };

        // Missing file fails with clear native-store message.
        let err = prepare_in(&mut make_request(), state.path())
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("antigravity-oauth-token"), "unexpected: {err}");

        // Invalid token JSON fails without leaking secrets.
        std::fs::create_dir_all(token_path.parent().unwrap()).unwrap();
        std::fs::write(&token_path, json!({"api_key": private}).to_string()).unwrap();
        let err = prepare_in(&mut make_request(), state.path())
            .err()
            .unwrap()
            .to_string();
        assert!(!err.contains(&private));
        assert!(
            err.contains("unsupported_native_antigravity_auth"),
            "unexpected: {err}"
        );

        // Valid OAuth token JSON succeeds, locks antigravity, and strips API-key/ADC vars.
        std::fs::write(
            &token_path,
            json!({"access_token": private, "refresh_token": private}).to_string(),
        )
        .unwrap();
        let mut req = make_request();
        let locks = prepare_in(&mut req, state.path()).unwrap();
        assert!(!req.env.iter().any(|(k, _)| {
            matches!(
                k.as_str(),
                "GOOGLE_API_KEY" | "GEMINI_API_KEY" | "GOOGLE_APPLICATION_CREDENTIALS"
            )
        }));
        assert!(req
            .env
            .iter()
            .any(|(k, v)| { k == crate::antigravity_auth::FORCE_FILE_STORAGE_ENV && v == "true" }));
        // Exclusive native lock prevents a concurrent second prepare on the same state.
        assert!(prepare_in(&mut make_request(), state.path()).is_err());
        drop(locks);
        assert!(prepare_in(&mut make_request(), state.path()).is_ok());
    }

    fn plain_request(cwd: &Path, env: Vec<(String, String)>) -> RunRequest {
        RunRequest {
            id: uuid::Uuid::new_v4().to_string(),
            argv: vec!["unused".into()],
            stdin_closed: false,
            cwd: cwd.to_string_lossy().into(),
            env,
        }
    }

    /// Generates a real key with the test host's ssh-keygen; skipped where the
    /// OpenSSH client is not installed.
    #[cfg(unix)]
    fn keygen_key(dir: &Path, passphrase: &str) -> Option<PathBuf> {
        let keygen = Path::new("/usr/bin/ssh-keygen");
        if !keygen.is_file() {
            eprintln!("skipped: /usr/bin/ssh-keygen is not installed");
            return None;
        }
        std::fs::create_dir_all(dir).unwrap();
        let key = dir.join("id");
        let status = std::process::Command::new(keygen)
            .args(["-q", "-t", "ed25519", "-N", passphrase, "-C", "", "-f"])
            .arg(&key)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::remove_file(dir.join("id.pub")).unwrap();
        Some(key)
    }

    #[cfg(unix)]
    #[test]
    fn ssh_mount_sets_a_key_only_git_ssh_command_and_never_forwards_an_agent() {
        let _serial = serial();
        let work = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mount = work.path().join("credentials-ssh");
        let layout = SshLayout {
            mount: &mount,
            ssh: Path::new("/usr/bin/ssh"),
            keygen: Path::new("/usr/bin/ssh-keygen"),
        };
        let env = || {
            vec![
                ("SSH_AUTH_SOCK".into(), "/run/user/1000/agent.sock".into()),
                ("GIT_SSH_COMMAND".into(), "ssh -A".into()),
            ]
        };
        // Without the mount: the agent socket is still dropped, nothing else set.
        let mut request = plain_request(work.path(), env());
        prepare_with(&mut request, state.path(), &layout).unwrap();
        assert!(!request.env.iter().any(|(k, _)| k == "SSH_AUTH_SOCK"));
        assert!(!state.path().join("ssh").exists());

        let Some(key) = keygen_key(&mount, "") else {
            return;
        };
        let mut request = plain_request(work.path(), env());
        prepare_with(&mut request, state.path(), &layout).unwrap();
        assert!(!request.env.iter().any(|(k, _)| k == "SSH_AUTH_SOCK"));
        let commands: Vec<_> = request
            .env
            .iter()
            .filter(|(k, _)| k == "GIT_SSH_COMMAND")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(commands.len(), 1);
        let command = commands[0];
        for part in [
            "-F none",
            &format!("-i '{}'", key.display()),
            "-o IdentitiesOnly=yes",
            "-o IdentityAgent=none",
            "-o BatchMode=yes",
            "-o StrictHostKeyChecking=accept-new",
            &format!(
                "-o 'UserKnownHostsFile={}'",
                state.path().join("ssh/known_hosts").display()
            ),
        ] {
            assert!(command.contains(part), "{part} missing in {command}");
        }
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(state.path().join("ssh"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        // The mounted known_hosts is consulted after the writable one.
        std::fs::write(mount.join("known_hosts"), "github.com ssh-ed25519 AAAA\n").unwrap();
        let mut request = plain_request(work.path(), env());
        prepare_with(&mut request, state.path(), &layout).unwrap();
        let command = &request
            .env
            .iter()
            .find(|(k, _)| k == "GIT_SSH_COMMAND")
            .unwrap()
            .1;
        assert!(command.contains(&format!(
            "UserKnownHostsFile={} {}'",
            state.path().join("ssh/known_hosts").display(),
            mount.join("known_hosts").display()
        )));
        // The command must parse in a shell the way Git runs it.
        let words = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("set -- {command}; echo $#")])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&words.stdout).trim(), "15");
    }

    #[cfg(unix)]
    #[test]
    fn ssh_mount_refuses_passphrase_keys_non_keys_and_images_without_openssh() {
        let _serial = serial();
        let work = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mount = work.path().join("credentials-ssh");
        let layout = SshLayout {
            mount: &mount,
            ssh: Path::new("/usr/bin/ssh"),
            keygen: Path::new("/usr/bin/ssh-keygen"),
        };
        let passphrase = uuid::Uuid::new_v4().to_string();
        let Some(key) = keygen_key(&mount, &passphrase) else {
            return;
        };
        let mut request = plain_request(work.path(), vec![]);
        let error = prepare_with(&mut request, state.path(), &layout)
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("unsupported_ssh_key_passphrase"),
            "{error}"
        );
        let body = std::fs::read_to_string(&key).unwrap();
        assert!(!error.contains(&passphrase) && !error.contains(body.lines().nth(1).unwrap()));

        std::fs::write(&key, "ssh-ed25519 AAAA public key, not private\n").unwrap();
        let error = prepare_with(&mut request, state.path(), &layout)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("unsupported_ssh_key:"), "{error}");

        let missing = SshLayout {
            mount: &mount,
            ssh: &work.path().join("no-ssh"),
            keygen: Path::new("/usr/bin/ssh-keygen"),
        };
        let error = prepare_with(&mut request, state.path(), &missing)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("ssh_client_missing"), "{error}");
        assert!(!request.env.iter().any(|(k, _)| k == "GIT_SSH_COMMAND"));
    }

    #[cfg(unix)]
    #[test]
    fn gh_ssh_protocol_is_accepted_only_with_the_ssh_mount() {
        let _serial = serial();
        let gh = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mount = work.path().join("credentials-ssh");
        let layout = SshLayout {
            mount: &mount,
            ssh: Path::new("/usr/bin/ssh"),
            keygen: Path::new("/usr/bin/ssh-keygen"),
        };
        let private = uuid::Uuid::new_v4().to_string();
        std::fs::write(
            gh.path().join("hosts.yml"),
            format!("github.com:\n  oauth_token: {private}\n  git_protocol: ssh\n"),
        )
        .unwrap();
        let request = || {
            plain_request(
                work.path(),
                vec![("GH_CONFIG_DIR".into(), gh.path().to_string_lossy().into())],
            )
        };
        let error = prepare_with(&mut request(), state.path(), &layout)
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("unsupported_gh_git_protocol"), "{error}");
        if keygen_key(&mount, "").is_none() {
            return;
        }
        let mut accepted = request();
        prepare_with(&mut accepted, state.path(), &layout).unwrap();
        assert!(accepted.env.iter().any(|(k, _)| k == "GIT_SSH_COMMAND"));
        // HTTPS remotes still get the helper.
        let helper = std::fs::read_to_string(state.path().join("git-credential-config")).unwrap();
        assert!(helper.contains("https://github.com") && !helper.contains(&private));
    }
}
