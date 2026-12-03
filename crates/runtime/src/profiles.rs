//! Personal profiles on a shared device (docs/device-profiles.md).
//!
//! The owner keeps the real HOME as the implicit owner profile. A recipient
//! whose live device grant carries `ownProfile` gets a profile of their own: a
//! pseudo-HOME under `<database>.profiles/<pid>/home/`. Every thread is pinned
//! when it is created to its creator's profile (`threads.profile_user_id`,
//! NULL for the owner's). This module stores profiles and decides whether a
//! pinned thread may run now.
//!
//! A profile's harness runs with the environment of `launch`
//! (`crate::profile_launch`): its own harness homes, git configuration and
//! SSH key, without the owner's ambient credentials. A runtime that cannot
//! launch in a profile (`AgentRuntime::profile_launch_supported`: ACP on
//! Linux only) refuses with `profile_launch_unavailable` instead of running
//! on the owner's sign-ins.
//!
//! A profile keeps sign-ins and billing apart. It is not a security boundary:
//! every profile's agents run as the same operating-system user.

use crate::Supervisor;
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use pockymoe_protocol::Provider;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use crate::profile_launch as launch;

pub(crate) fn migrate(conn: &Connection) -> Result<()> {
    // `dir` is the profile's directory name under `<database>.profiles`; times
    // are Unix milliseconds. A deleted profile keeps its row (`deleted_at`) so
    // its pinned threads still name their holder. `account_key_id` is the key
    // the profile was created for; `generation` counts its re-creations after
    // a deletion, and a thread is pinned to one generation.
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS identity_profiles(
           user_id TEXT PRIMARY KEY,
           account_key_id TEXT NOT NULL,
           label TEXT NOT NULL,
           dir TEXT NOT NULL,
           created_at INTEGER NOT NULL,
           last_used_at INTEGER,
           deleted_at INTEGER,
           generation INTEGER NOT NULL DEFAULT 1);",
    )?;
    for (table, column) in [
        ("threads", "profile_user_id TEXT"),
        ("threads", "profile_generation INTEGER"),
        ("thread_turns", "profile_user_id TEXT"),
    ] {
        let name = column.split(' ').next().unwrap_or(column);
        if !crate::db::table_columns(conn, table)?.contains(name) {
            conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column}"), [])?;
        }
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS threads_profile_idx
         ON threads(profile_user_id) WHERE profile_user_id IS NOT NULL",
        [],
    )?;
    Ok(())
}

/// `<database>.profiles`: a sidecar that starts with the database path, so the
/// sandbox credential-mount source policy, which refuses anything under that
/// prefix, never mounts a profile.
pub fn root(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(".profiles");
    PathBuf::from(path)
}

/// A profile's directory name: the first 22 characters of the unpadded
/// base64url SHA-256 of the holder's relay user ID.
pub fn profile_id(user_id: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(user_id.as_bytes()))[..22].to_owned()
}

/// The harness and tool homes a profile may hold, by the id the owner's list
/// reports, relative to the profile's `home/`. Existence only: a directory
/// that exists is not proof of a sign-in.
const HOMES: &[(&str, &str)] = &[
    ("codex", ".codex"),
    ("claude", ".claude"),
    ("gemini", ".gemini"),
    ("grok", ".grok"),
    ("dsh", ".dsh"),
    ("opencode", ".local/share/opencode"),
    ("antigravity", ".gemini/antigravity-cli"),
    ("github-cli", ".config/gh"),
    ("ssh", ".ssh"),
];

/// The person a profile belongs to, from a live grant the device verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileHolder {
    pub user_id: String,
    pub account_key_id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRecord {
    pub user_id: String,
    pub account_key_id: String,
    pub label: String,
    pub dir: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub deleted_at: Option<i64>,
    pub generation: i64,
}

/// Whether a person profile is live, answered from the device's grants. The
/// Supervisor installs it (`Supervisor::set_profile_authority`); without one
/// every person profile counts as disabled.
pub trait ProfileAuthority: Send + Sync {
    /// `user_id` holds a live grant with `ownProfile` on this device for the
    /// account key `account_key_id`.
    fn live(&self, conn: &Connection, user_id: &str, account_key_id: &str) -> Result<bool>;
}

/// A profile rule refused the request. `code` is the API error code.
#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct ProfileRefusal {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl ProfileRefusal {
    pub fn disabled(label: &str) -> Self {
        Self {
            status: 409,
            code: "profile_disabled",
            message: format!(
                "{label}'s access to this device ended; this conversation is read-only."
            ),
        }
    }
    pub fn mismatch(label: &str) -> Self {
        Self {
            status: 403,
            code: "profile_mismatch",
            message: format!(
                "This conversation runs with {label}'s sign-ins; only {label} or the device owner can continue it."
            ),
        }
    }
    pub fn launch_unavailable() -> Self {
        let message = if cfg!(target_os = "linux") {
            "This device cannot run agents with a personal profile yet. Update the device; until then this conversation does not start, so it never uses the owner's sign-ins."
        } else {
            "Personal profiles run agents only on Linux devices for now. This conversation does not start on this device, so it never uses the owner's sign-ins."
        };
        Self {
            status: 409,
            code: "profile_launch_unavailable",
            message: message.into(),
        }
    }
    pub fn harness_unsupported(agent: &str) -> Self {
        Self {
            status: 409,
            code: "profile_harness_unsupported",
            message: format!(
                "{agent} cannot run with a personal profile: its sign-in is kept in the device's shared keyring, or it does not run through an ACP adapter."
            ),
        }
    }
    pub fn host_unsupported() -> Self {
        Self {
            status: 409,
            code: "profile_host_unsupported",
            message: "Source-control host actions use the device owner's host sign-in, so a conversation with a personal profile cannot use them. Run gh or git in the conversation instead; they use the profile's own sign-in.".into(),
        }
    }
    pub fn connection_refused() -> Self {
        Self {
            status: 409,
            code: "profile_connection_refused",
            message: "The device owner's connections and model keys are not available to a conversation with a personal profile.".into(),
        }
    }
    pub fn busy() -> Self {
        Self {
            status: 409,
            code: "profile_busy",
            message: "A conversation that uses this profile is running. Stop it first.".into(),
        }
    }
    pub fn key_mismatch() -> Self {
        Self {
            status: 409,
            code: "profile_key_mismatch",
            message: "This person's grant names another account key than the one their profile on this device was created for. The device owner must delete that profile first.".into(),
        }
    }
    pub fn enabled() -> Self {
        Self {
            status: 409,
            code: "profile_enabled",
            message: "This person's grant still gives them their own profile. Remove the grant first, or delete with force.".into(),
        }
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Creates `path` and any missing parents, and makes `path` itself `0700`.
fn private_dir(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).with_context(|| format!("create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn record(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProfileRecord> {
    Ok(ProfileRecord {
        user_id: row.get(0)?,
        account_key_id: row.get(1)?,
        label: row.get(2)?,
        dir: row.get(3)?,
        created_at: row.get(4)?,
        last_used_at: row.get(5)?,
        deleted_at: row.get(6)?,
        generation: row.get(7)?,
    })
}

const RECORD: &str = "SELECT user_id,account_key_id,label,dir,created_at,last_used_at,deleted_at,generation FROM identity_profiles";

/// Profiles being deleted: `ensure_profile` refuses them until the files are
/// gone, so a deletion never removes a directory created after it began.
static DELETING: std::sync::Mutex<std::collections::BTreeSet<String>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

struct Deleting(String);
impl Drop for Deleting {
    fn drop(&mut self) {
        DELETING.lock().unwrap().remove(&self.0);
    }
}

/// `path` is a real directory under `home`: no component is a symbolic link.
fn real_dir_under(home: &Path, path: &str) -> bool {
    let mut current = home.to_path_buf();
    if !std::fs::symlink_metadata(&current).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    for part in path.split('/') {
        current.push(part);
        if !std::fs::symlink_metadata(&current).is_ok_and(|m| m.is_dir()) {
            return false;
        }
    }
    true
}

/// Bytes in regular files under `dir`, without following symbolic links.
fn size_of(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size_of(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map(|m| m.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}

impl Supervisor {
    /// Installs the grant check behind `profile_live`. The first one stays;
    /// answers whether this call installed it.
    pub fn set_profile_authority(&self, authority: Arc<dyn ProfileAuthority>) -> bool {
        self.profile_authority.set(authority).is_ok()
    }

    /// One device's profile in `DELETING` (a process may hold several).
    fn deleting_key(&self, user_id: &str) -> String {
        format!("{}\n{user_id}", self.profiles_root().display())
    }

    pub fn profiles_root(&self) -> PathBuf {
        root(&self.config.database_url)
    }

    /// A profile's directory (`<database>.profiles/<pid>`).
    pub fn profile_dir(&self, user_id: &str) -> PathBuf {
        self.profiles_root().join(profile_id(user_id))
    }

    pub fn profile_record(&self, user_id: &str) -> Result<Option<ProfileRecord>> {
        self.db.with(|c| {
            Ok(
                c.query_row(&format!("{RECORD} WHERE user_id=?1"), [user_id], record)
                    .optional()?,
            )
        })
    }

    /// Profiles not deleted, oldest first.
    pub fn profile_records(&self) -> Result<Vec<ProfileRecord>> {
        self.db.with(|c| {
            Ok(c.prepare(&format!(
                "{RECORD} WHERE deleted_at IS NULL ORDER BY created_at,user_id"
            ))?
            .query_map([], record)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// The profile exists, is not deleted or being deleted, and a live grant
    /// gives it to its holder for the account key it was created for.
    pub fn profile_live(&self, user_id: &str) -> Result<bool> {
        self.profile_live_at(user_id, None)
    }

    /// As `profile_live`, and for `Some(generation)` also of that generation:
    /// a thread pinned before a deletion stays read-only after a re-creation.
    pub fn profile_live_at(&self, user_id: &str, generation: Option<i64>) -> Result<bool> {
        let Some(authority) = self.profile_authority.get() else {
            return Ok(false);
        };
        if DELETING
            .lock()
            .unwrap()
            .contains(&self.deleting_key(user_id))
        {
            return Ok(false);
        }
        self.db.with(|c| {
            let Some(saved) = c
                .query_row(&format!("{RECORD} WHERE user_id=?1"), [user_id], record)
                .optional()?
            else {
                return Ok(false);
            };
            Ok(saved.deleted_at.is_none()
                && generation.is_none_or(|g| g == saved.generation)
                && authority.live(c, user_id, &saved.account_key_id)?)
        })
    }

    /// The holder's profile, created on first use: the directory with its
    /// pseudo-HOME (each level `0700`), `profile.json` (no secrets) and the
    /// row. A deleted profile comes back empty under the same name, as a new
    /// generation. A profile created for another account key of the same user
    /// is refused (`profile_key_mismatch`) until the owner deletes it.
    pub fn ensure_profile(&self, holder: &ProfileHolder) -> Result<ProfileRecord> {
        if DELETING
            .lock()
            .unwrap()
            .contains(&self.deleting_key(&holder.user_id))
        {
            return Err(ProfileRefusal::busy().into());
        }
        if self.profile_record(&holder.user_id)?.is_some_and(|saved| {
            saved.deleted_at.is_none() && saved.account_key_id != holder.account_key_id
        }) {
            return Err(ProfileRefusal::key_mismatch().into());
        }
        let dir = profile_id(&holder.user_id);
        let root = self.profiles_root();
        let path = root.join(&dir);
        private_dir(&root)?;
        private_dir(&path)?;
        private_dir(&path.join("home"))?;
        let time = now();
        let saved = self.db.with(|c| {
            c.execute(
                "INSERT INTO identity_profiles(user_id,account_key_id,label,dir,created_at,last_used_at,deleted_at)
                 VALUES(?1,?2,?3,?4,?5,NULL,NULL)
                 ON CONFLICT(user_id) DO UPDATE SET
                   account_key_id=CASE WHEN deleted_at IS NULL THEN account_key_id ELSE excluded.account_key_id END,
                   label=excluded.label,
                   dir=excluded.dir,
                   created_at=CASE WHEN deleted_at IS NULL THEN created_at ELSE excluded.created_at END,
                   last_used_at=CASE WHEN deleted_at IS NULL THEN last_used_at END,
                   generation=CASE WHEN deleted_at IS NULL THEN generation ELSE generation+1 END,
                   deleted_at=NULL",
                params![holder.user_id, holder.account_key_id, holder.label, dir, time],
            )?;
            Ok(c.query_row(
                &format!("{RECORD} WHERE user_id=?1"),
                [&holder.user_id],
                record,
            )?)
        })?;
        crate::upstreams::private_write(
            &path.join("profile.json"),
            &serde_json::to_vec_pretty(&serde_json::json!({
                "version": 1,
                "userId": saved.user_id,
                "label": saved.label,
                "createdAt": saved.created_at,
            }))?,
        )?;
        Ok(saved)
    }

    /// The harness and tool homes that exist in a profile (`HOMES`), as real
    /// directories: symbolic links are never followed.
    pub fn profile_homes(&self, user_id: &str) -> Vec<&'static str> {
        let home = self.profile_dir(user_id).join("home");
        HOMES
            .iter()
            .filter(|(_, path)| real_dir_under(&home, path))
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn profile_size(&self, user_id: &str) -> u64 {
        size_of(&self.profile_dir(user_id))
    }

    /// Threads pinned to the profile, including closed and agent ones.
    pub fn profile_threads(&self, user_id: &str) -> Result<Vec<String>> {
        self.db.with(|c| {
            Ok(
                c.prepare("SELECT id FROM threads WHERE profile_user_id=?1 ORDER BY created_at")?
                    .query_map([user_id], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?,
            )
        })
    }

    /// Ends the harness processes of the profile's threads (as `/release`
    /// with `interrupt`), after its grant ended or before it is deleted.
    pub async fn release_profile_threads(&self, user_id: &str) -> Result<()> {
        for thread in self.profile_threads(user_id)? {
            if let Err(error) = self.release_thread_harness(&thread, true, None).await {
                tracing::warn!(%error, thread, "could not release a disabled profile's harness");
            }
        }
        Ok(())
    }

    /// Deletes the profile: marks the row deleted first (so no turn starts
    /// and no re-creation happens from then on), then ends its harness
    /// processes, then removes the files. Its threads stay as read-only
    /// history. Refused with `profile_busy` while one runs. A failure after
    /// the mark leaves the profile deleted, never active.
    pub async fn delete_profile(&self, user_id: &str) -> Result<()> {
        let key = self.deleting_key(user_id);
        if !DELETING.lock().unwrap().insert(key.clone()) {
            return Err(ProfileRefusal::busy().into());
        }
        let _deleting = Deleting(key);
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let present = tx
                .query_row(
                    "SELECT deleted_at IS NULL FROM identity_profiles WHERE user_id=?1",
                    [user_id],
                    |r| r.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false);
            if !present {
                return Err(anyhow!("profile not found"));
            }
            let running: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE profile_user_id=?1 AND status IN ('running','recovering'))",
                [user_id],
                |r| r.get(0),
            )?;
            if running {
                return Err(ProfileRefusal::busy().into());
            }
            tx.execute(
                "UPDATE identity_profiles SET deleted_at=?2 WHERE user_id=?1",
                params![user_id, now()],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.release_profile_threads(user_id).await?;
        // The name is derived again, never read from the row, so a damaged
        // row cannot point the removal elsewhere.
        let path = self.profile_dir(user_id);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
        }
    }

    /// May a harness run for `thread` now (`ensure_profile_launch`)?
    pub(crate) fn ensure_thread_profile(
        &self,
        thread: &pockymoe_protocol::ThreadDto,
    ) -> Result<()> {
        self.ensure_profile_launch(
            thread.profile_user_id.as_deref(),
            Some(thread.profile_generation.unwrap_or(0)),
            thread.provider,
            thread.agent_key().as_deref(),
        )
    }

    /// May a harness run for a thread pinned to `profile` (of `generation`;
    /// `None` for the current one) on `provider` and `agent` (the runtime's
    /// agent key) now? The owner's profile (`None`) always may. A person
    /// profile must be live, of that generation, the harness must not keep
    /// its sign-in in the shared keyring, and the runtime must be able to
    /// launch it in the profile; nothing ever falls back to the owner's
    /// sign-ins.
    pub(crate) fn ensure_profile_launch(
        &self,
        profile: Option<&str>,
        generation: Option<i64>,
        provider: Provider,
        agent: Option<&str>,
    ) -> Result<()> {
        let Some(user_id) = profile else {
            return Ok(());
        };
        if !self.profile_live_at(user_id, generation)? {
            return Err(ProfileRefusal::disabled(&self.profile_label(user_id)).into());
        }
        if let Some(agent) = agent.filter(|agent| !launch::harness_supported(agent)) {
            return Err(ProfileRefusal::harness_unsupported(agent).into());
        }
        let runtime = self.runtime(provider)?;
        if !runtime.profile_launch_supported() {
            return Err(ProfileRefusal::launch_unavailable().into());
        }
        if !runtime.profile_harness_supported(agent) {
            return Err(
                ProfileRefusal::harness_unsupported(agent.unwrap_or(provider.as_str())).into(),
            );
        }
        Ok(())
    }

    /// Refuses an action that would use the owner's host sign-in (source
    /// control) for a thread pinned to a person's profile.
    pub fn ensure_owner_host_allowed(&self, thread_id: &str) -> Result<()> {
        if self.thread_launch_profile(thread_id)?.is_some() {
            return Err(ProfileRefusal::host_unsupported().into());
        }
        Ok(())
    }

    /// Refuses the owner's connections and model keys (the model proxy) to a
    /// thread pinned to a person's profile.
    pub fn ensure_owner_connections_allowed(&self, thread_id: &str) -> Result<()> {
        if self.thread_launch_profile(thread_id)?.is_some() {
            return Err(ProfileRefusal::connection_refused().into());
        }
        Ok(())
    }

    /// Records that a thread pinned to `profile` started or ran a turn.
    pub(crate) fn mark_profile_used(&self, profile: Option<&str>) {
        let Some(user_id) = profile else {
            return;
        };
        let marked = self.db.with(|c| {
            c.execute(
                "UPDATE identity_profiles SET last_used_at=?2 WHERE user_id=?1",
                params![user_id, now()],
            )?;
            Ok(())
        });
        if let Err(error) = marked {
            tracing::warn!(%error, "could not record a profile's last use");
        }
    }

    /// The driving rule for agents (docs/device-profiles.md): a message,
    /// question or stop for a thread pinned to a person's profile comes only
    /// from a thread pinned to that same profile. The owner (the Web or the
    /// machine's own credential) is exempt; another device never is.
    pub fn ensure_agent_drives(
        &self,
        requester: crate::interaction::AgentRequester<'_>,
        target: &str,
    ) -> Result<()> {
        use crate::interaction::AgentRequester;
        let Some(profile) = self.get_thread(target)?.profile_user_id else {
            return Ok(());
        };
        let allowed = match requester {
            AgentRequester::Owner => true,
            AgentRequester::Thread(caller) => {
                self.get_thread(caller)?.profile_user_id.as_deref() == Some(profile.as_str())
            }
            AgentRequester::Outsider | AgentRequester::Peer => false,
        };
        if allowed {
            Ok(())
        } else {
            Err(ProfileRefusal::mismatch(&self.profile_label(&profile)).into())
        }
    }

    /// The holder's account name as the profile recorded it.
    pub fn profile_label(&self, user_id: &str) -> String {
        self.profile_record(user_id)
            .ok()
            .flatten()
            .map(|saved| saved.label)
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| "this person".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_names_are_stable_short_and_path_safe() {
        let id = profile_id("user-1");
        assert_eq!(id.len(), 22);
        assert_eq!(id, profile_id("user-1"));
        assert_ne!(id, profile_id("user-2"));
        assert!(id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[test]
    fn the_migration_adds_the_store_and_the_pin_columns_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
        db.with(|c| {
            for table in ["threads", "thread_turns"] {
                assert!(crate::db::table_columns(c, table)?.contains("profile_user_id"));
            }
            assert!(crate::db::table_columns(c, "threads")?.contains("profile_generation"));
            let columns = crate::db::table_columns(c, "identity_profiles")?;
            for column in [
                "user_id",
                "account_key_id",
                "label",
                "dir",
                "created_at",
                "last_used_at",
                "deleted_at",
                "generation",
            ] {
                assert!(columns.contains(column), "{column}");
            }
            // A downgrade can leave it applied: running it again changes nothing.
            migrate(c)?;
            let version: i64 = c.query_row(
                "SELECT version FROM __remote_codex_runtime_migrations WHERE name='identity_profiles'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(version, 36);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn the_profile_root_is_under_the_database_prefix() {
        let database = Path::new("/data/supervisor.sqlite");
        let profiles = root(database);
        assert_eq!(profiles, Path::new("/data/supervisor.sqlite.profiles"));
        // The sandbox mount source policy refuses anything with this prefix.
        assert!(profiles
            .to_string_lossy()
            .starts_with(database.to_string_lossy().as_ref()));
    }
}

#[cfg(test)]
#[path = "profiles_tests.rs"]
mod service_tests;
