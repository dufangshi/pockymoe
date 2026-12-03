//! Harness sign-in mount discovery and expansion built on `CredentialMountProposal`.
//! Only inspects filesystem metadata (never reads secret file bodies).
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{bail, ensure, Context, Result};
use pockymoe_protocol::{
    CredentialMountProposal, CredentialMountPurpose, EnvironmentAuthMode,
    EnvironmentAuthentication, EnvironmentSignInMountDto, HarnessSignInOptionDto, SignInPickSpec,
};

use super::requests::inspect_credential_tree;

#[derive(Debug, Clone)]
pub struct ExpandedSignIns {
    pub authentication: EnvironmentAuthentication,
    pub credential_mounts: Vec<CredentialMountProposal>,
    pub summary: Vec<EnvironmentSignInMountDto>,
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn canonical_existing_dir(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    canonical.is_dir().then_some(canonical)
}

fn canonical_existing_file(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    let meta = canonical.symlink_metadata().ok()?;
    if meta.is_file() {
        Some(canonical)
    } else {
        None
    }
}

fn harness_dir(home: &Path, id: &str) -> Option<PathBuf> {
    match id {
        "codex" => Some(env_dir("CODEX_HOME").unwrap_or_else(|| home.join(".codex"))),
        "claude" => Some(env_dir("CLAUDE_CONFIG_DIR").unwrap_or_else(|| home.join(".claude"))),
        "antigravity" => Some(home.join(".gemini")),
        "gemini" => Some(
            env_dir("GEMINI_CLI_HOME")
                .unwrap_or_else(|| home.to_path_buf())
                .join(".gemini"),
        ),
        "grok" => Some(env_dir("GROK_HOME").unwrap_or_else(|| home.join(".grok"))),
        "deepseek" => Some(env_dir("DSH_HOME").unwrap_or_else(|| home.join(".dsh"))),
        "opencode" => Some(env_dir("OPENCODE_HOME").unwrap_or_else(|| {
            let data = home.join(".local/share/opencode");
            if data.exists() {
                data
            } else {
                home.join(".config/opencode")
            }
        })),
        "cursor" => Some(home.join(".cursor")),
        "copilot" => Some(home.join(".copilot")),
        "github" => Some(env_dir("GH_CONFIG_DIR").unwrap_or_else(|| home.join(".config/gh"))),
        _ => None,
    }
}

/// Inspect sign-in mount options for harnesses currently installed on this device.
pub fn discover_sign_in_options(
    acp_command: Option<&str>,
    antigravity_file_storage: bool,
) -> Vec<HarnessSignInOptionDto> {
    let home = crate::config::home_dir();
    let mut installed = Vec::new();
    for def in crate::acp::builtin_agents(acp_command) {
        if def.id == "custom" {
            continue;
        }
        if crate::acp::command_available(&def.base_command) {
            installed.push((def.id, def.display_name));
        }
    }
    if crate::acp::command_available("gh") {
        installed.push(("github".into(), "GitHub CLI (gh)".into()));
    }
    let mut options =
        discover_for_installed_with_options(&home, &installed, antigravity_file_storage);
    options.extend(discover_ssh_options(&home));
    options
}

pub fn discover_for_installed(
    home: &Path,
    installed: &[(String, String)],
) -> Vec<HarnessSignInOptionDto> {
    discover_for_installed_with_options(home, installed, false)
}

pub fn discover_for_installed_with_options(
    home: &Path,
    installed: &[(String, String)],
    antigravity_file_storage: bool,
) -> Vec<HarnessSignInOptionDto> {
    installed
        .iter()
        .map(|(id, name)| option_for_harness(home, id, name, antigravity_file_storage))
        .collect()
}

fn option_for_harness(
    home: &Path,
    id: &str,
    name: &str,
    antigravity_file_storage: bool,
) -> HarnessSignInOptionDto {
    let dir_candidate = harness_dir(home, id);
    let canonical_dir = dir_candidate.as_deref().and_then(canonical_existing_dir);
    let display_dir = canonical_dir
        .as_ref()
        .or(dir_candidate.as_ref())
        .map(|p| p.to_string_lossy().into_owned());

    match id {
        "codex" => native_harness_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "auth.json",
            "/credentials/codex",
            "/pockymoe/state/codex/auth.json",
            "CODEX_HOME",
            CredentialMountPurpose::Codex,
            "codexNative",
        ),
        "claude" => native_harness_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            ".credentials.json",
            "/credentials/claude",
            "/pockymoe/state/claude/.credentials.json",
            "CLAUDE_CONFIG_DIR",
            CredentialMountPurpose::Claude,
            "claudeNative",
        ),
        "antigravity" => antigravity_option(home, id, name, antigravity_file_storage),
        "cursor" => HarnessSignInOptionDto {
            id: id.into(),
            name: name.into(),
            installed: true,
            supported: false,
            available: false,
            source_path: display_dir,
            target_path: None,
            read_only_sufficient: false,
            read_only_mode: false,
            read_only_option_available: false,
            read_only_source_path: None,
            read_only_target_path: None,
            environment_variables: vec![],
            egress_hosts: vec![],
            in_default_image: false,
            note_key: "cursorKeyring".into(),
            detail: None,
            key_path: None,
            fingerprint: None,
        },
        "copilot" => HarnessSignInOptionDto {
            id: id.into(),
            name: name.into(),
            installed: true,
            supported: false,
            available: false,
            source_path: display_dir,
            target_path: None,
            read_only_sufficient: false,
            read_only_mode: false,
            read_only_option_available: false,
            read_only_source_path: None,
            read_only_target_path: None,
            environment_variables: vec![],
            egress_hosts: vec![],
            in_default_image: false,
            note_key: "copilotKeyring".into(),
            detail: None,
            key_path: None,
            fingerprint: None,
        },
        "github" => generic_dir_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "/credentials/gh",
            "GH_CONFIG_DIR",
            true,
            true,
            true,
            "githubFile",
            CredentialMountPurpose::Github,
        ),
        "gemini" => generic_dir_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "/credentials/gemini/.gemini",
            "GEMINI_CLI_HOME",
            false,
            false,
            false,
            "geminiFile",
            CredentialMountPurpose::Generic,
        ),
        "grok" => generic_dir_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "/credentials/grok",
            "GROK_HOME",
            false,
            false,
            false,
            "grokFile",
            CredentialMountPurpose::Generic,
        ),
        "deepseek" => generic_dir_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "/credentials/deepseek",
            "DSH_HOME",
            false,
            false,
            false,
            "deepseekFile",
            CredentialMountPurpose::Generic,
        ),
        "opencode" => generic_dir_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "/credentials/opencode",
            "OPENCODE_HOME",
            false,
            false,
            false,
            "opencodeFile",
            CredentialMountPurpose::Generic,
        ),
        _ => HarnessSignInOptionDto {
            id: id.into(),
            name: name.into(),
            installed: true,
            supported: false,
            available: false,
            source_path: display_dir,
            target_path: None,
            read_only_sufficient: false,
            read_only_mode: false,
            read_only_option_available: false,
            read_only_source_path: None,
            read_only_target_path: None,
            environment_variables: vec![],
            egress_hosts: vec![],
            in_default_image: false,
            note_key: "unsupportedHarnessSignIn".into(),
            detail: None,
            key_path: None,
            fingerprint: None,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn antigravity_option(
    home: &Path,
    id: &str,
    name: &str,
    file_mode_enabled: bool,
) -> HarnessSignInOptionDto {
    let expected_token = crate::antigravity_auth::token_file_path_for_home(home);
    let ro_file = canonical_existing_file(&expected_token)
        .filter(|path| path.symlink_metadata().is_ok_and(|meta| meta.len() > 0));
    if let Some(file) = ro_file {
        let source = file.to_string_lossy().into_owned();
        let target = crate::antigravity_auth::CONTAINER_TOKEN_TARGET.to_owned();
        // Single read-only file mount: agy's savingTokenSource keeps refreshed
        // access tokens in memory even if persisting back to disk fails, Google
        // refresh tokens do not rotate, and mounting only the token file avoids
        // exposing host conversations or the cli.log symlink inside
        // ~/.gemini/antigravity-cli.
        return HarnessSignInOptionDto {
            id: id.into(),
            name: name.into(),
            installed: true,
            supported: true,
            available: true,
            source_path: Some(source.clone()),
            target_path: Some(target.clone()),
            read_only_sufficient: true,
            read_only_mode: true,
            read_only_option_available: false,
            read_only_source_path: Some(source),
            read_only_target_path: Some(target),
            environment_variables: vec![crate::antigravity_auth::FORCE_FILE_STORAGE_ENV.into()],
            egress_hosts: vec![],
            in_default_image: false,
            note_key: "antigravityNative".into(),
            detail: None,
            key_path: None,
            fingerprint: None,
        };
    }
    if file_mode_enabled {
        return HarnessSignInOptionDto {
            id: id.into(),
            name: name.into(),
            installed: true,
            supported: true,
            available: false,
            source_path: Some(expected_token.to_string_lossy().into_owned()),
            target_path: Some(crate::antigravity_auth::CONTAINER_TOKEN_TARGET.into()),
            read_only_sufficient: true,
            read_only_mode: true,
            read_only_option_available: false,
            read_only_source_path: None,
            read_only_target_path: Some(crate::antigravity_auth::CONTAINER_TOKEN_TARGET.into()),
            environment_variables: vec![crate::antigravity_auth::FORCE_FILE_STORAGE_ENV.into()],
            egress_hosts: vec![],
            in_default_image: false,
            note_key: "missingOnHost".into(),
            detail: Some("missing".into()),
            key_path: None,
            fingerprint: None,
        };
    }
    HarnessSignInOptionDto {
        id: id.into(),
        name: name.into(),
        installed: true,
        supported: false,
        available: false,
        source_path: Some(expected_token.to_string_lossy().into_owned()),
        target_path: None,
        read_only_sufficient: false,
        read_only_mode: false,
        read_only_option_available: false,
        read_only_source_path: None,
        read_only_target_path: None,
        environment_variables: vec![],
        egress_hosts: vec![],
        in_default_image: false,
        note_key: "antigravityKeyring".into(),
        detail: None,
        key_path: None,
        fingerprint: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn native_harness_option(
    id: &str,
    name: &str,
    canonical_dir: Option<&Path>,
    display_dir: Option<String>,
    auth_filename: &str,
    dir_target: &str,
    file_target: &str,
    env_var: &str,
    purpose: CredentialMountPurpose,
    note_key: &str,
) -> HarnessSignInOptionDto {
    let ro_file = canonical_dir.and_then(|dir| canonical_existing_file(&dir.join(auth_filename)));
    let dir_tree_err = canonical_dir
        .map(|dir| inspect_credential_tree(dir, purpose).err())
        .unwrap_or(None);
    let dir_usable = canonical_dir.is_some() && dir_tree_err.is_none();
    let file_usable = ro_file.is_some();
    let available = dir_usable || file_usable;
    // Prefer the read-only single-file slot by default when available: session
    // files still go to writable `/pockymoe/state/<tool>`, multiple environments
    // can share the sign-in without an exclusive write lock, and host runtime
    // sockets inside `~/.codex` / `~/.claude` do not block creation.
    let default_ro = file_usable;
    let detail = if canonical_dir.is_none() {
        Some("missing".into())
    } else if !dir_usable && file_usable {
        Some("dirHasRuntimeEntriesUsingReadOnlyFile".into())
    } else {
        dir_tree_err.map(|e| e.to_string())
    };
    HarnessSignInOptionDto {
        id: id.into(),
        name: name.into(),
        installed: true,
        supported: true,
        available,
        source_path: if default_ro {
            ro_file.as_ref().map(|p| p.to_string_lossy().into_owned())
        } else {
            display_dir
        },
        target_path: Some(if default_ro { file_target } else { dir_target }.into()),
        read_only_sufficient: file_usable,
        read_only_mode: default_ro,
        read_only_option_available: file_usable && dir_usable,
        read_only_source_path: ro_file.map(|p| p.to_string_lossy().into_owned()),
        read_only_target_path: Some(file_target.into()),
        environment_variables: vec![env_var.into()],
        egress_hosts: vec![],
        in_default_image: true,
        note_key: if canonical_dir.is_none() {
            "missingOnHost".into()
        } else {
            note_key.into()
        },
        detail,
        key_path: None,
        fingerprint: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn generic_dir_option(
    id: &str,
    name: &str,
    canonical_dir: Option<&Path>,
    display_dir: Option<String>,
    target: &str,
    env_var: &str,
    read_only_sufficient: bool,
    read_only_default: bool,
    in_default_image: bool,
    note_key: &str,
    purpose: CredentialMountPurpose,
) -> HarnessSignInOptionDto {
    let tree_err = canonical_dir
        .map(|dir| inspect_credential_tree(dir, purpose).err())
        .unwrap_or(None);
    let available = canonical_dir.is_some() && tree_err.is_none();
    HarnessSignInOptionDto {
        id: id.into(),
        name: name.into(),
        installed: true,
        supported: true,
        available,
        source_path: display_dir,
        target_path: Some(target.into()),
        read_only_sufficient,
        read_only_mode: read_only_default,
        read_only_option_available: true,
        read_only_source_path: canonical_dir.map(|p| p.to_string_lossy().into_owned()),
        read_only_target_path: Some(target.into()),
        environment_variables: vec![env_var.into()],
        egress_hosts: vec![],
        in_default_image,
        note_key: if canonical_dir.is_none() {
            "missingOnHost".into()
        } else if tree_err.is_some() {
            "treeUnsupported".into()
        } else {
            note_key.into()
        },
        detail: tree_err.map(|e| e.to_string()),
        key_path: None,
        fingerprint: None,
    }
}

/// Fixed container targets of the SSH sign-in mount. `/credentials/ssh` is
/// reserved for it; the worker builds `GIT_SSH_COMMAND` from these paths.
pub const SSH_TARGET_ROOT: &str = "/credentials/ssh";
pub const SSH_KEY_TARGET: &str = "/credentials/ssh/id";
pub const SSH_KNOWN_HOSTS_TARGET: &str = "/credentials/ssh/known_hosts";
/// Keys offered by discovery, in the order `ssh` without a `keyPath` picks them.
const SSH_KEY_NAMES: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];
const SSH_KEY_MAX_BYTES: u64 = 16 * 1024;
const SSH_KNOWN_HOSTS_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Files in `~/.ssh` that are never a private key.
const SSH_NOT_KEYS: [&str; 7] = [
    "config",
    "authorized_keys",
    "authorized_keys2",
    "known_hosts",
    "known_hosts.old",
    "environment",
    "rc",
];

fn ssh_public_path(key: &Path) -> PathBuf {
    let mut name = key.file_name().unwrap_or_default().to_os_string();
    name.push(".pub");
    key.with_file_name(name)
}

/// The canonical `.ssh` directory of `home`, if it exists.
pub(crate) fn ssh_directory(home: &Path) -> Option<PathBuf> {
    canonical_existing_dir(&home.join(".ssh"))
}

/// Metadata checks for a private key. Never reads the key body: whether it has
/// a passphrase is checked inside the environment by the worker.
pub(crate) fn validate_ssh_key_file(path: &Path) -> Result<()> {
    let meta = path
        .symlink_metadata()
        .context("the SSH key does not exist on this device")?;
    ensure!(
        !meta.file_type().is_symlink(),
        "the SSH key must not be a symlink"
    );
    ensure!(
        meta.is_file(),
        "the SSH key must be a regular file; agent sockets, directories and devices are never mounted"
    );
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("the SSH key file name is not valid text")?;
    ensure!(
        !name.ends_with(".pub") && !SSH_NOT_KEYS.contains(&name),
        "{name} is not an SSH private key"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(meta.nlink() == 1, "hardlinked SSH keys cannot be mounted");
        ensure!(
            meta.uid() == unsafe { libc::geteuid() },
            "the SSH key must be owned by the user running Pockymoe"
        );
        ensure!(
            meta.mode() & 0o077 == 0,
            "the SSH key can be read by other users; run chmod 600 on it first"
        );
    }
    ensure!(
        meta.len() > 0 && meta.len() <= SSH_KEY_MAX_BYTES,
        "the SSH key is empty or larger than 16 KiB"
    );
    ensure!(
        ssh_public_path(path)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file()),
        "the SSH key needs its public key ({name}.pub) beside it"
    );
    Ok(())
}

/// `known_hosts` is mounted read-only beside the key. It is public data, but
/// it must still be a plain single-link file so the grant stays one file.
pub(crate) fn validate_ssh_known_hosts_file(path: &Path) -> Result<()> {
    ensure!(
        path.file_name().is_some_and(|n| n == "known_hosts"),
        "only ~/.ssh/known_hosts can be mounted as known hosts"
    );
    let meta = path
        .symlink_metadata()
        .context("known_hosts does not exist")?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink(),
        "known_hosts must be a regular file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.nlink() == 1,
            "a hardlinked known_hosts cannot be mounted"
        );
    }
    ensure!(
        meta.len() <= SSH_KNOWN_HOSTS_MAX_BYTES,
        "known_hosts is larger than 4 MiB"
    );
    Ok(())
}

/// `SHA256:…` of the key blob in a public key file, as `ssh-keygen -lf` prints it.
pub(crate) fn ssh_fingerprint(public: &Path) -> Option<String> {
    use base64::Engine;
    use sha2::Digest;
    let meta = public.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > SSH_KEY_MAX_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(public).ok()?;
    let blob = text.split_whitespace().nth(1)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(blob)
        .ok()?;
    Some(format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha2::Sha256::digest(bytes))
    ))
}

/// Resolve a requested key to its canonical path directly inside `home/.ssh`.
/// Other locations are not accepted in this phase.
pub(crate) fn resolve_ssh_key(home: &Path, key_path: &str) -> Result<PathBuf> {
    let directory = ssh_directory(home).context("there is no ~/.ssh directory on this device")?;
    let raw = match key_path.trim().strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(key_path.trim()),
    };
    ensure!(raw.is_absolute(), "the SSH key path must be absolute");
    let name = raw
        .file_name()
        .filter(|n| *n != "." && *n != "..")
        .context("the SSH key path names no file")?;
    // A ~/.ssh reached through a symlinked directory resolves to the same place;
    // the key file itself must not be a link.
    ensure!(
        raw.parent().and_then(canonical_existing_dir).as_deref() == Some(directory.as_path()),
        "SSH keys are accepted only from ~/.ssh on this device"
    );
    let path = directory.join(name);
    validate_ssh_key_file(&path)?;
    Ok(path)
}

fn default_ssh_key(home: &Path) -> Result<PathBuf> {
    let directory = ssh_directory(home).context("there is no ~/.ssh directory on this device")?;
    let mut first_error = None;
    for name in SSH_KEY_NAMES {
        let path = directory.join(name);
        if path.symlink_metadata().is_err() {
            continue;
        }
        match validate_ssh_key_file(&path) {
            Ok(()) => return Ok(path),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    Err(first_error.unwrap_or_else(|| {
        anyhow::anyhow!("no SSH key in ~/.ssh (id_ed25519, id_ecdsa or id_rsa)")
    }))
}

fn ssh_option(
    source: Option<String>,
    key_path: Option<String>,
    fingerprint: Option<String>,
    error: Option<anyhow::Error>,
    missing: bool,
) -> HarnessSignInOptionDto {
    let available = !missing && error.is_none();
    HarnessSignInOptionDto {
        id: "ssh".into(),
        name: "SSH key".into(),
        installed: true,
        supported: true,
        available,
        source_path: source.clone(),
        target_path: Some(SSH_KEY_TARGET.into()),
        read_only_sufficient: true,
        read_only_mode: true,
        read_only_option_available: false,
        read_only_source_path: if available { source } else { None },
        read_only_target_path: Some(SSH_KEY_TARGET.into()),
        environment_variables: vec![],
        egress_hosts: vec![],
        in_default_image: true,
        note_key: if missing {
            "sshKeyMissing"
        } else if error.is_some() {
            "sshKeyUnusable"
        } else {
            "sshKey"
        }
        .into(),
        detail: error.map(|e| e.to_string()),
        key_path,
        fingerprint,
    }
}

/// SSH key options in `home/.ssh`: one per standard key file that exists,
/// usable or not, or one unavailable option when there is none. Reads only
/// metadata and the public `.pub` file.
pub fn discover_ssh_options(home: &Path) -> Vec<HarnessSignInOptionDto> {
    let mut options = Vec::new();
    let directory = ssh_directory(home);
    if let Some(directory) = &directory {
        for name in SSH_KEY_NAMES {
            let path = directory.join(name);
            if path.symlink_metadata().is_err() {
                continue;
            }
            let text = path.to_string_lossy().into_owned();
            options.push(ssh_option(
                Some(text.clone()),
                Some(text),
                ssh_fingerprint(&ssh_public_path(&path)),
                validate_ssh_key_file(&path).err(),
                false,
            ));
        }
    }
    if options.is_empty() {
        let shown = directory.unwrap_or_else(|| home.join(".ssh"));
        options.push(ssh_option(
            Some(shown.to_string_lossy().into_owned()),
            None,
            None,
            None,
            true,
        ));
    }
    options
}

/// Expand simplified harness sign-in picks into exact `CredentialMountProposal`s
/// and `EnvironmentAuthentication`.
pub fn expand_sign_in_picks(home: &Path, picks: &[SignInPickSpec]) -> Result<ExpandedSignIns> {
    let mut authentication = EnvironmentAuthentication::default();
    let mut credential_mounts = Vec::new();
    let mut summary = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for pick in picks {
        let harness = pick.harness.trim().to_ascii_lowercase();
        ensure!(
            seen.insert(harness.clone()),
            "duplicate sign-in mount selection: {harness}"
        );
        ensure!(
            pick.key_path.is_none() || harness == "ssh",
            "keyPath is only valid for the ssh sign-in"
        );
        match harness.as_str() {
            "ssh" => {
                ensure!(
                    pick.read_only != Some(false),
                    "SSH keys are always mounted read-only"
                );
                let key = match pick.key_path.as_deref() {
                    Some(path) => resolve_ssh_key(home, path)?,
                    None => default_ssh_key(home)?,
                };
                let mut push = |source: PathBuf, target: &str| {
                    let source = source.to_string_lossy().into_owned();
                    credential_mounts.push(CredentialMountProposal {
                        source: source.clone(),
                        target: target.into(),
                        read_only: true,
                        purpose: CredentialMountPurpose::Ssh,
                        environment: BTreeMap::new(),
                    });
                    summary.push(EnvironmentSignInMountDto {
                        harness: "ssh".into(),
                        source,
                        target: target.into(),
                        read_only: true,
                    });
                };
                let known_hosts = key.with_file_name("known_hosts");
                push(key, SSH_KEY_TARGET);
                // Optional: without it, hosts are accepted on first use into
                // the environment's own known_hosts.
                if validate_ssh_known_hosts_file(&known_hosts).is_ok() {
                    push(known_hosts, SSH_KNOWN_HOSTS_TARGET);
                }
            }
            "antigravity" => {
                let token = crate::antigravity_auth::token_file_path_for_home(home);
                let file = canonical_existing_file(&token)
                    .filter(|path| path.symlink_metadata().is_ok_and(|meta| meta.len() > 0))
                    .context(
                        "Antigravity sign-in file (~/.gemini/antigravity-cli/antigravity-oauth-token) does not exist on this device; enable file sign-in storage in Settings → Harnesses → Google Antigravity and sign in once",
                    )?;
                ensure!(
                    pick.read_only != Some(false),
                    "Antigravity sign-in uses a read-only single-file mount so host conversation history stays isolated"
                );
                let source = file.to_string_lossy().into_owned();
                let target = crate::antigravity_auth::CONTAINER_TOKEN_TARGET.to_owned();
                authentication.antigravity = EnvironmentAuthMode::NativeFile;
                credential_mounts.push(CredentialMountProposal {
                    source: source.clone(),
                    target: target.clone(),
                    read_only: true,
                    purpose: CredentialMountPurpose::Antigravity,
                    environment: BTreeMap::new(),
                });
                summary.push(EnvironmentSignInMountDto {
                    harness: "antigravity".into(),
                    source,
                    target,
                    read_only: true,
                });
            }
            "cursor" => {
                bail!("Cursor sign-in lives in the OS keyring and cannot be carried by a directory mount")
            }
            "copilot" => {
                bail!("Copilot sign-in lives in the OS keyring and cannot be carried by a directory mount")
            }
            "codex" => {
                let dir = harness_dir(home, "codex").context("Codex config dir unavailable")?;
                let canonical_dir = canonical_existing_dir(&dir)
                    .context("Codex sign-in directory (~/.codex) does not exist on this device")?;
                let ro_file = canonical_existing_file(&canonical_dir.join("auth.json"));
                let dir_clean =
                    inspect_credential_tree(&canonical_dir, CredentialMountPurpose::Codex).is_ok();
                let use_ro = match pick.read_only {
                    Some(true) => true,
                    Some(false) => !dir_clean && ro_file.is_some(),
                    None => ro_file.is_some() || !dir_clean,
                };
                let (source, target, env_value, read_only) = if use_ro {
                    let file = ro_file
                        .context("Codex auth.json does not exist for read-only sign-in mount")?;
                    (
                        file.to_string_lossy().into_owned(),
                        "/pockymoe/state/codex/auth.json".to_owned(),
                        "/pockymoe/state/codex".to_owned(),
                        true,
                    )
                } else {
                    (
                        canonical_dir.to_string_lossy().into_owned(),
                        "/credentials/codex".to_owned(),
                        "/credentials/codex".to_owned(),
                        false,
                    )
                };
                authentication.codex = EnvironmentAuthMode::NativeFile;
                credential_mounts.push(CredentialMountProposal {
                    source: source.clone(),
                    target: target.clone(),
                    read_only,
                    purpose: CredentialMountPurpose::Codex,
                    environment: BTreeMap::from([("CODEX_HOME".into(), env_value)]),
                });
                summary.push(EnvironmentSignInMountDto {
                    harness: "codex".into(),
                    source,
                    target,
                    read_only,
                });
            }
            "claude" => {
                let dir = harness_dir(home, "claude").context("Claude config dir unavailable")?;
                let canonical_dir = canonical_existing_dir(&dir).context(
                    "Claude sign-in directory (~/.claude) does not exist on this device",
                )?;
                let ro_file = canonical_existing_file(&canonical_dir.join(".credentials.json"));
                let dir_clean =
                    inspect_credential_tree(&canonical_dir, CredentialMountPurpose::Claude).is_ok();
                let use_ro = match pick.read_only {
                    Some(true) => true,
                    Some(false) => !dir_clean && ro_file.is_some(),
                    None => ro_file.is_some() || !dir_clean,
                };
                let (source, target, env_value, read_only) = if use_ro {
                    let file = ro_file.context(
                        "Claude .credentials.json does not exist for read-only sign-in mount",
                    )?;
                    (
                        file.to_string_lossy().into_owned(),
                        "/pockymoe/state/claude/.credentials.json".to_owned(),
                        "/pockymoe/state/claude".to_owned(),
                        true,
                    )
                } else {
                    (
                        canonical_dir.to_string_lossy().into_owned(),
                        "/credentials/claude".to_owned(),
                        "/credentials/claude".to_owned(),
                        false,
                    )
                };
                authentication.claude = EnvironmentAuthMode::NativeFile;
                credential_mounts.push(CredentialMountProposal {
                    source: source.clone(),
                    target: target.clone(),
                    read_only,
                    purpose: CredentialMountPurpose::Claude,
                    environment: BTreeMap::from([("CLAUDE_CONFIG_DIR".into(), env_value)]),
                });
                summary.push(EnvironmentSignInMountDto {
                    harness: "claude".into(),
                    source,
                    target,
                    read_only,
                });
            }
            "github" | "gh" => {
                let dir = harness_dir(home, "github").context("gh config dir unavailable")?;
                let canonical_dir = canonical_existing_dir(&dir)
                    .context("GitHub CLI directory (~/.config/gh) does not exist on this device")?;
                let source = canonical_dir.to_string_lossy().into_owned();
                let target = "/credentials/gh".to_owned();
                let read_only = pick.read_only.unwrap_or(true);
                credential_mounts.push(CredentialMountProposal {
                    source: source.clone(),
                    target: target.clone(),
                    read_only,
                    purpose: CredentialMountPurpose::Github,
                    environment: BTreeMap::from([("GH_CONFIG_DIR".into(), target.clone())]),
                });
                summary.push(EnvironmentSignInMountDto {
                    harness: "github".into(),
                    source,
                    target,
                    read_only,
                });
            }
            "gemini" | "grok" | "deepseek" | "opencode" => {
                let dir =
                    harness_dir(home, &harness).context("harness config directory unavailable")?;
                let canonical_dir = canonical_existing_dir(&dir).with_context(|| {
                    format!(
                        "{harness} sign-in directory ({}) does not exist on this device",
                        dir.display()
                    )
                })?;
                let source = canonical_dir.to_string_lossy().into_owned();
                let read_only = pick.read_only.unwrap_or(false);
                let (target, env_key, env_value) = match harness.as_str() {
                    "gemini" => (
                        "/credentials/gemini/.gemini".to_owned(),
                        "GEMINI_CLI_HOME",
                        "/credentials/gemini".to_owned(),
                    ),
                    "grok" => (
                        "/credentials/grok".to_owned(),
                        "GROK_HOME",
                        "/credentials/grok".to_owned(),
                    ),
                    "deepseek" => (
                        "/credentials/deepseek".to_owned(),
                        "DSH_HOME",
                        "/credentials/deepseek".to_owned(),
                    ),
                    "opencode" => (
                        "/credentials/opencode".to_owned(),
                        "OPENCODE_HOME",
                        "/credentials/opencode".to_owned(),
                    ),
                    _ => unreachable!(),
                };
                credential_mounts.push(CredentialMountProposal {
                    source: source.clone(),
                    target: target.clone(),
                    read_only,
                    purpose: CredentialMountPurpose::Generic,
                    environment: BTreeMap::from([(env_key.into(), env_value)]),
                });
                summary.push(EnvironmentSignInMountDto {
                    harness,
                    source,
                    target,
                    read_only,
                });
            }
            other => bail!("unsupported harness sign-in selection: {other}"),
        }
    }

    Ok(ExpandedSignIns {
        authentication,
        credential_mounts,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_is_reported_as_os_keyring_and_rejected_on_expand() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".gemini")).unwrap();
        let options = discover_for_installed(
            dir.path(),
            &[("antigravity".into(), "Google Antigravity".into())],
        );
        assert_eq!(options.len(), 1);
        assert!(!options[0].supported);
        assert!(!options[0].available);
        assert_eq!(options[0].note_key, "antigravityKeyring");

        // When file mode is enabled but no token file exists yet, it is supported
        // but unavailable (missingOnHost) instead of keyring-only.
        let file_mode_options = discover_for_installed_with_options(
            dir.path(),
            &[("antigravity".into(), "Google Antigravity".into())],
            true,
        );
        assert_eq!(file_mode_options.len(), 1);
        assert!(file_mode_options[0].supported);
        assert!(!file_mode_options[0].available);
        assert_eq!(file_mode_options[0].note_key, "missingOnHost");

        let err = expand_sign_in_picks(
            dir.path(),
            &[SignInPickSpec {
                harness: "antigravity".into(),
                read_only: None,
                key_path: None,
            }],
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("antigravity-oauth-token"), "unexpected: {err}");
        assert!(err.contains("Google Antigravity"), "unexpected: {err}");
    }

    #[test]
    fn antigravity_token_file_expands_to_read_only_single_file_mount_and_rejects_rw() {
        let dir = tempfile::tempdir().unwrap();
        let agy_dir = dir.path().join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&agy_dir).unwrap();
        let token = agy_dir.join(crate::antigravity_auth::TOKEN_FILE_NAME);
        std::fs::write(&token, r#"{"refresh_token":"placeholder"}"#).unwrap();
        // Host agy directories normally contain a cli.log symlink; single-file
        // mounting must ignore sibling symlinks and host conversation files.
        #[cfg(unix)]
        std::os::unix::fs::symlink("/tmp/nonexistent-agy.log", agy_dir.join("cli.log")).unwrap();

        for file_mode_enabled in [false, true] {
            let options = discover_for_installed_with_options(
                dir.path(),
                &[("antigravity".into(), "Google Antigravity".into())],
                file_mode_enabled,
            );
            assert_eq!(options.len(), 1);
            assert!(options[0].supported);
            assert!(options[0].available);
            assert!(options[0].read_only_sufficient);
            assert!(options[0].read_only_mode);
            assert!(!options[0].read_only_option_available);
            assert_eq!(options[0].note_key, "antigravityNative");
            assert_eq!(
                options[0].target_path.as_deref(),
                Some(crate::antigravity_auth::CONTAINER_TOKEN_TARGET)
            );
        }

        let expanded = expand_sign_in_picks(
            dir.path(),
            &[SignInPickSpec {
                harness: "antigravity".into(),
                read_only: None,
                key_path: None,
            }],
        )
        .unwrap();
        assert_eq!(
            expanded.authentication.antigravity,
            EnvironmentAuthMode::NativeFile
        );
        assert_eq!(expanded.credential_mounts.len(), 1);
        let mount = &expanded.credential_mounts[0];
        assert!(mount.read_only);
        assert_eq!(mount.purpose, CredentialMountPurpose::Antigravity);
        assert_eq!(
            mount.target,
            crate::antigravity_auth::CONTAINER_TOKEN_TARGET
        );
        assert!(mount.environment.is_empty());

        // Writable mounting is never permitted for Antigravity.
        let rw_err = expand_sign_in_picks(
            dir.path(),
            &[SignInPickSpec {
                harness: "antigravity".into(),
                read_only: Some(false),
                key_path: None,
            }],
        )
        .unwrap_err()
        .to_string();
        assert!(rw_err.contains("read-only"), "unexpected: {rw_err}");
    }

    #[test]
    fn codex_and_claude_expand_both_writable_dir_and_read_only_single_file() {
        let dir = tempfile::tempdir().unwrap();
        let codex = dir.path().join(".codex");
        let claude = dir.path().join(".claude");
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::create_dir_all(&claude).unwrap();
        std::fs::write(codex.join("auth.json"), "{}").unwrap();
        std::fs::write(claude.join(".credentials.json"), "{}").unwrap();

        let expanded = expand_sign_in_picks(
            dir.path(),
            &[
                SignInPickSpec {
                    harness: "codex".into(),
                    read_only: Some(false),
                    key_path: None,
                },
                SignInPickSpec {
                    harness: "claude".into(),
                    read_only: None,
                    key_path: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(
            expanded.authentication.codex,
            EnvironmentAuthMode::NativeFile
        );
        assert_eq!(
            expanded.authentication.claude,
            EnvironmentAuthMode::NativeFile
        );
        assert_eq!(expanded.credential_mounts.len(), 2);
        assert_eq!(expanded.credential_mounts[0].target, "/credentials/codex");
        assert!(!expanded.credential_mounts[0].read_only);
        assert_eq!(
            expanded.credential_mounts[1].target,
            "/pockymoe/state/claude/.credentials.json"
        );
        assert!(expanded.credential_mounts[1].read_only);
        let discovered = discover_for_installed(
            dir.path(),
            &[
                ("codex".into(), "OpenAI Codex".into()),
                ("claude".into(), "Claude Code".into()),
            ],
        );
        assert!(discovered.iter().all(|o| o.egress_hosts.is_empty()));
    }

    #[cfg(unix)]
    #[test]
    fn codex_falls_back_to_read_only_auth_file_when_dir_has_unsupported_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let codex = dir.path().join(".codex");
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::write(codex.join("auth.json"), "{}").unwrap();
        std::os::unix::fs::symlink("/tmp/other", codex.join("runtime-link")).unwrap();

        let options =
            discover_for_installed(dir.path(), &[("codex".into(), "OpenAI Codex".into())]);
        assert!(options[0].supported);
        assert!(options[0].available);
        assert!(options[0].read_only_mode);
        assert_eq!(
            options[0].target_path.as_deref(),
            Some("/pockymoe/state/codex/auth.json")
        );

        let expanded = expand_sign_in_picks(
            dir.path(),
            &[SignInPickSpec {
                harness: "codex".into(),
                read_only: Some(false),
                key_path: None,
            }],
        )
        .unwrap();
        assert!(expanded.credential_mounts[0].read_only);
        assert_eq!(
            expanded.credential_mounts[0].target,
            "/pockymoe/state/codex/auth.json"
        );
    }

    #[cfg(unix)]
    fn ssh_home() -> (tempfile::TempDir, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let ssh = home.path().join(".ssh");
        std::fs::create_dir(&ssh).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ssh = ssh.canonicalize().unwrap();
        (home, ssh)
    }

    #[cfg(unix)]
    fn write_key(ssh: &Path, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let key = ssh.join(name);
        std::fs::write(
            &key,
            "-----BEGIN OPENSSH PRIVATE KEY-----\nnot-a-real-key\n-----END OPENSSH PRIVATE KEY-----\n",
        )
        .unwrap();
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(mode)).unwrap();
        std::fs::write(
            ssh.join(format!("{name}.pub")),
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIA== someone@example\n",
        )
        .unwrap();
        key
    }

    fn ssh_pick(key_path: Option<&str>, read_only: Option<bool>) -> SignInPickSpec {
        SignInPickSpec {
            harness: "ssh".into(),
            read_only,
            key_path: key_path.map(str::to_owned),
        }
    }

    #[cfg(unix)]
    #[test]
    fn ssh_discovery_lists_standard_keys_with_fingerprints_and_reasons() {
        use base64::Engine;
        use sha2::Digest;
        use std::os::unix::fs::PermissionsExt;
        let empty = tempfile::tempdir().unwrap();
        let missing = discover_ssh_options(empty.path());
        assert_eq!(missing.len(), 1);
        assert!(!missing[0].available && missing[0].key_path.is_none());
        assert_eq!(missing[0].note_key, "sshKeyMissing");

        let (home, ssh) = ssh_home();
        let good = write_key(&ssh, "id_ed25519", 0o600);
        write_key(&ssh, "id_rsa", 0o644);
        // An agent socket at a key name is listed as unusable, never mounted.
        let _socket = std::os::unix::net::UnixListener::bind(ssh.join("id_ecdsa")).unwrap();
        let options = discover_ssh_options(home.path());
        assert_eq!(options.len(), 3);
        let by_name = |name: &str| {
            options
                .iter()
                .find(|o| o.key_path.as_deref().is_some_and(|p| p.ends_with(name)))
                .unwrap()
        };
        let ed = by_name("id_ed25519");
        assert!(ed.available && ed.read_only_mode && !ed.read_only_option_available);
        assert_eq!(ed.note_key, "sshKey");
        assert_eq!(ed.target_path.as_deref(), Some(SSH_KEY_TARGET));
        assert_eq!(ed.key_path.as_deref(), Some(good.to_str().unwrap()));
        let blob = base64::engine::general_purpose::STANDARD
            .decode("AAAAC3NzaC1lZDI1NTE5AAAAIA==")
            .unwrap();
        let expected = format!(
            "SHA256:{}",
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha2::Sha256::digest(blob))
        );
        assert_eq!(ed.fingerprint.as_deref(), Some(expected.as_str()));
        let rsa = by_name("id_rsa");
        assert!(!rsa.available);
        assert_eq!(rsa.note_key, "sshKeyUnusable");
        assert!(rsa.detail.as_deref().unwrap().contains("chmod 600"));
        let socket = by_name("id_ecdsa");
        assert!(!socket.available);
        assert!(socket.detail.as_deref().unwrap().contains("socket"));
        // Discovery never reads a private key body into its answer.
        assert!(!serde_json::to_string(&options)
            .unwrap()
            .contains("not-a-real-key"));
        std::fs::set_permissions(&good, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn ssh_pick_expands_to_read_only_key_and_known_hosts_at_fixed_targets() {
        let (home, ssh) = ssh_home();
        let key = write_key(&ssh, "id_ed25519", 0o600);
        let expanded = expand_sign_in_picks(home.path(), &[ssh_pick(None, None)]).unwrap();
        assert_eq!(expanded.credential_mounts.len(), 1);
        let mount = &expanded.credential_mounts[0];
        assert_eq!(mount.source, key.to_string_lossy());
        assert_eq!(mount.target, SSH_KEY_TARGET);
        assert!(mount.read_only && mount.environment.is_empty());
        assert_eq!(mount.purpose, CredentialMountPurpose::Ssh);
        assert_eq!(
            expanded.authentication,
            EnvironmentAuthentication::default()
        );

        std::fs::write(ssh.join("known_hosts"), "github.com ssh-ed25519 AAAA\n").unwrap();
        let work = write_key(&ssh, "id_work", 0o600);
        let expanded =
            expand_sign_in_picks(home.path(), &[ssh_pick(Some("~/.ssh/id_work"), Some(true))])
                .unwrap();
        assert_eq!(expanded.credential_mounts.len(), 2);
        assert_eq!(expanded.credential_mounts[0].source, work.to_string_lossy());
        assert_eq!(expanded.credential_mounts[1].target, SSH_KNOWN_HOSTS_TARGET);
        assert!(expanded.credential_mounts[1].read_only);
        assert!(expanded
            .summary
            .iter()
            .all(|m| m.harness == "ssh" && m.read_only));

        let refuse = |pick: SignInPickSpec| {
            expand_sign_in_picks(home.path(), &[pick])
                .unwrap_err()
                .to_string()
        };
        assert!(refuse(ssh_pick(None, Some(false))).contains("read-only"));
        write_key(&ssh, "config", 0o600);
        assert!(refuse(ssh_pick(Some("~/.ssh/config"), None)).contains("not an SSH private key"));
        assert!(refuse(ssh_pick(Some("relative/id"), None)).contains("absolute"));
        assert!(refuse(SignInPickSpec {
            harness: "codex".into(),
            read_only: None,
            key_path: Some(key.to_string_lossy().into_owned()),
        })
        .contains("only valid for the ssh"));
    }

    #[cfg(unix)]
    #[test]
    fn ssh_key_validation_refuses_links_loose_modes_outside_paths_and_missing_pub() {
        let (home, ssh) = ssh_home();
        let key = write_key(&ssh, "id_ed25519", 0o600);
        let refuse = |path: &Path| {
            expand_sign_in_picks(home.path(), &[ssh_pick(Some(path.to_str().unwrap()), None)])
                .unwrap_err()
                .to_string()
        };
        std::os::unix::fs::symlink(&key, ssh.join("id_link")).unwrap();
        std::fs::write(ssh.join("id_link.pub"), "ssh-ed25519 AAAA\n").unwrap();
        assert!(refuse(&ssh.join("id_link")).contains("symlink"));

        let other = tempfile::tempdir().unwrap();
        let outside = write_key(other.path(), "id_ed25519", 0o600);
        assert!(refuse(&outside).contains("only from ~/.ssh"));

        let loose = write_key(&ssh, "id_loose", 0o640);
        assert!(refuse(&loose).contains("chmod 600"));

        let hard = write_key(&ssh, "id_hard", 0o600);
        std::fs::hard_link(&hard, other.path().join("copy")).unwrap();
        assert!(refuse(&hard).contains("hardlinked"));

        let lonely = write_key(&ssh, "id_lonely", 0o600);
        std::fs::remove_file(ssh.join("id_lonely.pub")).unwrap();
        assert!(refuse(&lonely).contains(".pub"));

        let big = write_key(&ssh, "id_big", 0o600);
        std::fs::write(&big, vec![b'a'; 17 * 1024]).unwrap();
        assert!(refuse(&big).contains("16 KiB"));

        let _socket = std::os::unix::net::UnixListener::bind(ssh.join("agent.sock")).unwrap();
        std::fs::write(ssh.join("agent.sock.pub"), "ssh-ed25519 AAAA\n").unwrap();
        assert!(refuse(&ssh.join("agent.sock")).contains("socket"));

        // A hardlinked or symlinked known_hosts is left out, not mounted.
        std::os::unix::fs::symlink("/etc/hostname", ssh.join("known_hosts")).unwrap();
        let expanded = expand_sign_in_picks(home.path(), &[ssh_pick(None, None)]).unwrap();
        assert_eq!(expanded.credential_mounts.len(), 1);
    }
}
