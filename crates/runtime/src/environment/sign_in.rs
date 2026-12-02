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
    pub egress_hosts: Vec<String>,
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
    discover_for_installed_with_options(&home, &installed, antigravity_file_storage)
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
            &["auth.openai.com", "chatgpt.com"],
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
            &["api.anthropic.com", "platform.claude.com"],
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
        },
        "github" => generic_dir_option(
            id,
            name,
            canonical_dir.as_deref(),
            display_dir,
            "/credentials/gh",
            "GH_CONFIG_DIR",
            &["github.com", "api.github.com"],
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
            &[],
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
            &[],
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
            &[],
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
            &[],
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
            egress_hosts: crate::antigravity_auth::EGRESS_HOSTS
                .iter()
                .map(|s| (*s).into())
                .collect(),
            in_default_image: false,
            note_key: "antigravityNative".into(),
            detail: None,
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
            egress_hosts: crate::antigravity_auth::EGRESS_HOSTS
                .iter()
                .map(|s| (*s).into())
                .collect(),
            in_default_image: false,
            note_key: "missingOnHost".into(),
            detail: Some("missing".into()),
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
    egress: &[&str],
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
        egress_hosts: egress.iter().map(|s| (*s).into()).collect(),
        in_default_image: true,
        note_key: if canonical_dir.is_none() {
            "missingOnHost".into()
        } else {
            note_key.into()
        },
        detail,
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
    egress: &[&str],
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
        egress_hosts: egress.iter().map(|s| (*s).into()).collect(),
        in_default_image,
        note_key: if canonical_dir.is_none() {
            "missingOnHost".into()
        } else if tree_err.is_some() {
            "treeUnsupported".into()
        } else {
            note_key.into()
        },
        detail: tree_err.map(|e| e.to_string()),
    }
}

/// Expand simplified harness sign-in picks into exact `CredentialMountProposal`s,
/// `EnvironmentAuthentication`, and required HTTPS egress hosts.
pub fn expand_sign_in_picks(home: &Path, picks: &[SignInPickSpec]) -> Result<ExpandedSignIns> {
    let mut authentication = EnvironmentAuthentication::default();
    let mut credential_mounts = Vec::new();
    let mut egress_hosts = Vec::new();
    let mut summary = Vec::new();
    let mut seen = std::collections::BTreeSet::new();

    for pick in picks {
        let harness = pick.harness.trim().to_ascii_lowercase();
        ensure!(
            seen.insert(harness.clone()),
            "duplicate sign-in mount selection: {harness}"
        );
        match harness.as_str() {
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
                egress_hosts.extend(
                    crate::antigravity_auth::EGRESS_HOSTS
                        .iter()
                        .map(|h| (*h).to_owned()),
                );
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
                egress_hosts.extend(["auth.openai.com".into(), "chatgpt.com".into()]);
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
                egress_hosts.extend(["api.anthropic.com".into(), "platform.claude.com".into()]);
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
                egress_hosts.extend(["github.com".into(), "api.github.com".into()]);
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

    egress_hosts.sort();
    egress_hosts.dedup();
    Ok(ExpandedSignIns {
        authentication,
        credential_mounts,
        egress_hosts,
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
        for host in crate::antigravity_auth::EGRESS_HOSTS {
            assert!(
                expanded.egress_hosts.iter().any(|h| h == host),
                "missing egress host {host}"
            );
        }

        // Writable mounting is never permitted for Antigravity.
        let rw_err = expand_sign_in_picks(
            dir.path(),
            &[SignInPickSpec {
                harness: "antigravity".into(),
                read_only: Some(false),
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
                },
                SignInPickSpec {
                    harness: "claude".into(),
                    read_only: None,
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
        assert!(expanded
            .egress_hosts
            .contains(&"auth.openai.com".to_owned()));
        assert!(expanded.egress_hosts.contains(&"chatgpt.com".to_owned()));
        assert!(expanded
            .egress_hosts
            .contains(&"api.anthropic.com".to_owned()));
        assert!(expanded
            .egress_hosts
            .contains(&"platform.claude.com".to_owned()));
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
            }],
        )
        .unwrap();
        assert!(expanded.credential_mounts[0].read_only);
        assert_eq!(
            expanded.credential_mounts[0].target,
            "/pockymoe/state/codex/auth.json"
        );
    }
}
