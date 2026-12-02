//! Owner-only device setting and status probes for storing Google Antigravity
//! (`agy`) sign-in credentials in a plain file (`0600`) so isolated environments
//! can mount it. Never reads or logs credential contents or OS keyring items.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, RwLock,
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::io::AsyncReadExt;

use crate::db::Database;

/// Undocumented `agy` switch verified on `agy` 1.5.21 (`codeassistclient.forceFileFromEnv`).
pub const FORCE_FILE_STORAGE_ENV: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
pub const TOKEN_FILE_NAME: &str = "antigravity-oauth-token";
pub const TOKEN_FILE_RELATIVE: &str = ".gemini/antigravity-cli/antigravity-oauth-token";
pub const CONTAINER_TOKEN_TARGET: &str =
    "/pockymoe/state/.gemini/antigravity-cli/antigravity-oauth-token";

/// Exact HTTPS hosts required by `agy` when authenticating with its Google OAuth
/// token file inside an isolated environment.
pub const EGRESS_HOSTS: &[&str] = &[
    "cloudcode-pa.googleapis.com",
    "daily-cloudcode-pa.googleapis.com",
    "oauth2.googleapis.com",
    "www.googleapis.com",
];

const KV_ENABLED_KEY: &str = "antigravity_file_token_storage";
const KV_ENV_IGNORED_KEY: &str = "antigravity_file_token_storage_ignored";
const PROBE_CACHE_TTL: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SignInLocation {
    Keyring,
    File,
    Both,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityFileStorageStatus {
    pub enabled: bool,
    pub path: String,
    pub file_exists: bool,
    pub location: SignInLocation,
    pub sign_in_required_for_file_mode: bool,
    pub env_var_ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    exists: bool,
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Debug, Clone)]
struct CachedProbe {
    program: PathBuf,
    args: Vec<String>,
    file: FileFingerprint,
    keyring_signed_in: bool,
    file_signed_in: bool,
    observed_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeOutcome {
    SignedIn,
    SignedOut,
    Unknown,
}

/// Shared device-level state for Antigravity file-backed sign-in storage.
pub struct AntigravityAuthState {
    enabled: AtomicBool,
    env_var_ignored: AtomicBool,
    home_override: RwLock<Option<PathBuf>>,
    probe_cache: Mutex<Option<CachedProbe>>,
}

impl Default for AntigravityAuthState {
    fn default() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            env_var_ignored: AtomicBool::new(false),
            home_override: RwLock::new(None),
            probe_cache: Mutex::new(None),
        }
    }
}

impl AntigravityAuthState {
    pub fn new(db: &Database) -> Self {
        let enabled = db
            .get_kv(KV_ENABLED_KEY)
            .ok()
            .flatten()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let env_var_ignored = enabled
            && db
                .get_kv(KV_ENV_IGNORED_KEY)
                .ok()
                .flatten()
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let state = Self {
            enabled: AtomicBool::new(enabled),
            env_var_ignored: AtomicBool::new(env_var_ignored),
            home_override: RwLock::new(None),
            probe_cache: Mutex::new(None),
        };
        if state.token_file_present() {
            state.env_var_ignored.store(false, Ordering::Relaxed);
        }
        state
    }

    /// Test helper: isolate token-file checks to a throwaway HOME directory.
    pub fn with_home_override(self, home: PathBuf) -> Self {
        *self.home_override.write().unwrap() = Some(home);
        self
    }

    pub fn set_home_override(&self, home: Option<PathBuf>) {
        *self.home_override.write().unwrap() = home;
        self.invalidate_cache();
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, db: &Database, enabled: bool) -> Result<()> {
        db.set_kv(KV_ENABLED_KEY, if enabled { "1" } else { "0" })?;
        self.enabled.store(enabled, Ordering::Relaxed);
        if !enabled || self.token_file_present() {
            let _ = db.set_kv(KV_ENV_IGNORED_KEY, "0");
            self.env_var_ignored.store(false, Ordering::Relaxed);
        }
        self.invalidate_cache();
        Ok(())
    }

    pub fn env_var_ignored(&self) -> bool {
        self.enabled() && !self.token_file_present() && self.env_var_ignored.load(Ordering::Relaxed)
    }

    pub fn record_env_var_ignored(&self, db: Option<&Database>, ignored: bool) {
        let effective = ignored && self.enabled() && !self.token_file_present();
        self.env_var_ignored.store(effective, Ordering::Relaxed);
        if let Some(db) = db {
            let _ = db.set_kv(KV_ENV_IGNORED_KEY, if effective { "1" } else { "0" });
        }
        self.invalidate_cache();
    }

    pub fn invalidate_cache(&self) {
        *self.probe_cache.lock().unwrap() = None;
    }

    pub fn home_dir(&self) -> PathBuf {
        self.home_override
            .read()
            .unwrap()
            .clone()
            .unwrap_or_else(crate::config::home_dir)
    }

    pub fn token_file_path(&self) -> PathBuf {
        token_file_path_for_home(&self.home_dir())
    }

    /// Metadata-only check: regular, non-symlink, non-empty file. Never reads contents.
    pub fn token_file_present(&self) -> bool {
        token_file_fingerprint(&self.token_file_path()).exists
    }

    /// Environment additions for `agy` processes started by Pockymoe on the host.
    pub fn env_vars(&self) -> Vec<(&'static str, String)> {
        if self.enabled() {
            vec![(FORCE_FILE_STORAGE_ENV, "true".into())]
        } else {
            Vec::new()
        }
    }

    /// Owned-key variant for shell/PTY sign-in commands.
    pub fn sign_in_env_vars(&self) -> Vec<(String, String)> {
        self.env_vars()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect()
    }

    /// Returns whether ambient API-key or ADC environment variables are configured,
    /// in which case `agy` can authenticate without writing an OAuth token file.
    pub fn ambient_non_oauth_auth() -> bool {
        ["GEMINI_API_KEY", "GOOGLE_API_KEY", "AGY_ADC_AUTH"]
            .iter()
            .any(|key| {
                std::env::var(key)
                    .ok()
                    .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
            })
    }

    /// Inspect Antigravity sign-in storage status by combining file metadata and
    /// `agy models` exit/error output. Never reads keyring items or token files.
    pub async fn status(&self, agy_base_command: &str) -> AntigravityFileStorageStatus {
        let enabled = self.enabled();
        let home = self.home_dir();
        let path = token_file_path_for_home(&home);
        let file = token_file_fingerprint(&path);
        if file.exists {
            self.env_var_ignored.store(false, Ordering::Relaxed);
        }

        let resolved = resolve_base_command(agy_base_command);
        let Some((program, args)) = resolved else {
            let location = if file.exists {
                SignInLocation::File
            } else {
                SignInLocation::None
            };
            return AntigravityFileStorageStatus {
                enabled,
                path: path.to_string_lossy().into_owned(),
                file_exists: file.exists,
                location,
                sign_in_required_for_file_mode: enabled && !file.exists,
                env_var_ignored: enabled
                    && !file.exists
                    && self.env_var_ignored.load(Ordering::Relaxed),
            };
        };

        let (keyring_signed_in, file_signed_in) = {
            let cached = self.probe_cache.lock().unwrap().clone();
            if let Some(entry) = cached.filter(|entry| {
                entry.program == program
                    && entry.args == args
                    && entry.file == file
                    && entry.observed_at.elapsed() < PROBE_CACHE_TTL
            }) {
                (entry.keyring_signed_in, entry.file_signed_in)
            } else {
                let (keyring_outcome, file_outcome) = tokio::join!(
                    probe_keyring(&program, &args),
                    probe_file(&program, &args, &home, file.exists),
                );
                let keyring_ok = matches!(keyring_outcome, ProbeOutcome::SignedIn);
                // If offline/timed-out while the token file exists on disk, trust
                // file presence rather than falsely reporting "none".
                let file_ok = matches!(file_outcome, ProbeOutcome::SignedIn)
                    || (file.exists && matches!(file_outcome, ProbeOutcome::Unknown));
                *self.probe_cache.lock().unwrap() = Some(CachedProbe {
                    program,
                    args,
                    file: file.clone(),
                    keyring_signed_in: keyring_ok,
                    file_signed_in: file_ok,
                    observed_at: Instant::now(),
                });
                (keyring_ok, file_ok)
            }
        };

        let location = match (keyring_signed_in, file_signed_in) {
            (true, true) => SignInLocation::Both,
            (true, false) => SignInLocation::Keyring,
            (false, true) => SignInLocation::File,
            (false, false) => SignInLocation::None,
        };

        AntigravityFileStorageStatus {
            enabled,
            path: path.to_string_lossy().into_owned(),
            file_exists: file.exists,
            location,
            sign_in_required_for_file_mode: enabled && !file_signed_in,
            env_var_ignored: enabled
                && !file.exists
                && self.env_var_ignored.load(Ordering::Relaxed),
        }
    }
}

pub fn token_file_path_for_home(home: &Path) -> PathBuf {
    home.join(TOKEN_FILE_RELATIVE)
}

pub fn is_token_file_present(home: &Path) -> bool {
    token_file_fingerprint(&token_file_path_for_home(home)).exists
}

fn token_file_fingerprint(path: &Path) -> FileFingerprint {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() && meta.len() > 0 => FileFingerprint {
            exists: true,
            len: meta.len(),
            modified: meta.modified().ok(),
        },
        _ => FileFingerprint {
            exists: false,
            len: 0,
            modified: None,
        },
    }
}

fn resolve_base_command(command: &str) -> Option<(PathBuf, Vec<String>)> {
    let parts = shell_words::split(command).ok()?;
    let (exe, rest) = parts.split_first()?;
    let program = crate::management::resolve(exe).ok()?;
    Some((program, rest.to_vec()))
}

fn is_auth_error_output(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("please sign in")
        || lower.contains("authentication required")
        || lower.contains("waiting for authentication")
        || lower.contains("not signed in")
        || lower.contains("not logged in")
        || lower.contains("login required")
        || lower.contains("authentication failed")
}

/// Runs `<agy> models` with an empty throwaway HOME and without
/// `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`: it can only succeed if the OS keyring
/// holds a live Antigravity sign-in.
async fn probe_keyring(program: &Path, base_args: &[String]) -> ProbeOutcome {
    let Ok(tmp) = tempfile::tempdir() else {
        return ProbeOutcome::Unknown;
    };
    run_models_probe(program, base_args, tmp.path(), false).await
}

/// Runs `<agy> models` against the real HOME with
/// `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`, proving whether the file store holds
/// a usable sign-in without reading its contents.
async fn probe_file(
    program: &Path,
    base_args: &[String],
    home: &Path,
    file_exists: bool,
) -> ProbeOutcome {
    if !file_exists {
        return ProbeOutcome::SignedOut;
    }
    run_models_probe(program, base_args, home, true).await
}

async fn run_models_probe(
    program: &Path,
    base_args: &[String],
    home: &Path,
    force_file: bool,
) -> ProbeOutcome {
    let mut command = tokio::process::Command::new(program);
    crate::child_process::hide_tokio(&mut command);
    for key in crate::child_process::supervisor_secret_env() {
        command.env_remove(key);
    }
    for key in [
        FORCE_FILE_STORAGE_ENV,
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AGY_ADC_AUTH",
        "ANTIGRAVITY_APP_DATA_DIR",
    ] {
        command.env_remove(key);
    }
    command
        .env("PATH", crate::acp::child_path())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .args(base_args)
        .arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if force_file {
        command.env(FORCE_FILE_STORAGE_ENV, "true");
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return ProbeOutcome::Unknown,
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let result = tokio::time::timeout(PROBE_TIMEOUT, async {
        let out_task = async {
            let mut buf = Vec::new();
            if let Some(out) = stdout_pipe {
                let _ = out.take(64 * 1024).read_to_end(&mut buf).await;
            }
            buf
        };
        let err_task = async {
            let mut buf = Vec::new();
            if let Some(err) = stderr_pipe {
                let _ = err.take(64 * 1024).read_to_end(&mut buf).await;
            }
            buf
        };
        tokio::join!(child.wait(), out_task, err_task)
    })
    .await;

    match result {
        Ok((Ok(status), stdout, stderr)) => {
            if status.success() {
                ProbeOutcome::SignedIn
            } else {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&stdout),
                    String::from_utf8_lossy(&stderr)
                );
                if is_auth_error_output(&combined) {
                    ProbeOutcome::SignedOut
                } else {
                    ProbeOutcome::Unknown
                }
            }
        }
        _ => {
            let _ = child.kill().await;
            ProbeOutcome::Unknown
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake_agy_script(dir: &Path, keyring_signed_in: bool, file_mode_offline: bool) -> String {
        let script = dir.join(format!("fake-agy-{keyring_signed_in}-{file_mode_offline}"));
        let body = format!(
            r#"#!/bin/sh
if [ "$1" = "models" ]; then
  if [ "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = "true" ]; then
    if [ "{file_mode_offline}" = "true" ]; then
      echo "network unreachable" >&2
      exit 1
    fi
    if [ -s "$HOME/.gemini/antigravity-cli/antigravity-oauth-token" ]; then
      echo "gemini-4-neon-high"
      exit 0
    fi
    echo "Error: Please sign in to view available models." >&2
    exit 1
  else
    if [ "{keyring_signed_in}" = "true" ]; then
      echo "gemini-4-neon-high"
      exit 0
    fi
    echo "Error: Please sign in to view available models." >&2
    exit 1
  fi
fi
exit 0
"#
        );
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script.to_string_lossy().into_owned()
    }

    #[test]
    fn setting_defaults_off_and_persists_in_kv() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
        let state = AntigravityAuthState::new(&db).with_home_override(dir.path().to_path_buf());
        assert!(!state.enabled());
        assert!(state.env_vars().is_empty());

        state.set_enabled(&db, true).unwrap();
        assert!(state.enabled());
        assert_eq!(
            state.env_vars(),
            vec![(FORCE_FILE_STORAGE_ENV, "true".to_string())]
        );

        let reloaded = AntigravityAuthState::new(&db).with_home_override(dir.path().to_path_buf());
        assert!(reloaded.enabled());

        reloaded.set_enabled(&db, false).unwrap();
        assert!(!reloaded.enabled());
        assert!(reloaded.env_vars().is_empty());
    }

    #[test]
    fn token_file_present_checks_metadata_only_and_rejects_empty_or_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
        let state = AntigravityAuthState::new(&db).with_home_override(dir.path().to_path_buf());
        let token = state.token_file_path();
        assert!(!state.token_file_present());

        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        // Empty file does not count.
        std::fs::write(&token, b"").unwrap();
        assert!(!state.token_file_present());

        // Symlink does not count.
        std::fs::remove_file(&token).unwrap();
        let target = dir.path().join("other");
        std::fs::write(&target, b"{}").unwrap();
        std::os::unix::fs::symlink(&target, &token).unwrap();
        assert!(!state.token_file_present());

        // Non-empty regular file counts.
        std::fs::remove_file(&token).unwrap();
        std::fs::write(&token, b"{}").unwrap();
        assert!(state.token_file_present());
    }

    #[tokio::test]
    async fn status_reports_all_four_sign_in_locations_and_file_mode_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
        let state = AntigravityAuthState::new(&db).with_home_override(home.clone());

        // 1. Neither keyring nor file -> none.
        let agy_none = fake_agy_script(dir.path(), false, false);
        let status = state.status(&agy_none).await;
        assert_eq!(status.location, SignInLocation::None);
        assert!(!status.file_exists);
        assert!(!status.sign_in_required_for_file_mode);

        // 2. Keyring only -> keyring; turning file mode on flags sign-in needed.
        let agy_keyring = fake_agy_script(dir.path(), true, false);
        let status = state.status(&agy_keyring).await;
        assert_eq!(status.location, SignInLocation::Keyring);
        assert!(!status.sign_in_required_for_file_mode);

        state.set_enabled(&db, true).unwrap();
        let status = state.status(&agy_keyring).await;
        assert_eq!(status.location, SignInLocation::Keyring);
        assert!(status.sign_in_required_for_file_mode);

        // 3. Create non-empty token file -> both (keyring + file), no longer requires sign-in.
        let token = state.token_file_path();
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, b"{\"placeholder\":true}").unwrap();
        let status = state.status(&agy_keyring).await;
        assert_eq!(status.location, SignInLocation::Both);
        assert!(status.file_exists);
        assert!(!status.sign_in_required_for_file_mode);

        // 4. File only (no keyring) -> file.
        let status = state.status(&agy_none).await;
        assert_eq!(status.location, SignInLocation::File);
        assert!(!status.sign_in_required_for_file_mode);

        // 5. Offline network failure with existing file still reports file rather than none.
        let agy_offline = fake_agy_script(dir.path(), false, true);
        let status = state.status(&agy_offline).await;
        assert_eq!(status.location, SignInLocation::File);
    }

    #[tokio::test]
    async fn env_var_ignored_flag_persists_until_file_appears_or_mode_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
        let state = AntigravityAuthState::new(&db).with_home_override(home.clone());
        state.set_enabled(&db, true).unwrap();
        state.record_env_var_ignored(Some(&db), true);
        assert!(state.env_var_ignored());

        let agy_keyring = fake_agy_script(dir.path(), true, false);
        let status = state.status(&agy_keyring).await;
        assert!(status.env_var_ignored);

        // Turning off clears the warning.
        state.set_enabled(&db, false).unwrap();
        assert!(!state.env_var_ignored());

        // Re-enabling and marking ignored clears automatically once the file exists.
        state.set_enabled(&db, true).unwrap();
        state.record_env_var_ignored(Some(&db), true);
        assert!(state.env_var_ignored());
        let token = state.token_file_path();
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::write(&token, b"{\"placeholder\":true}").unwrap();
        assert!(!state.env_var_ignored());
        let status = state.status(&agy_keyring).await;
        assert!(!status.env_var_ignored);
    }
}
