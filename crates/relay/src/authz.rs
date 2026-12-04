//! Authorization off the store lock: cached access decisions and session
//! lookups, computed on the read pool and valid until something they depend on
//! changes.
//!
//! A decision depends on rows (shares, grants, devices, accounts, sessions, org
//! membership, …), on the device's thread lineage, and on the clock. Each is
//! tracked exactly:
//!
//! - Rows: every insert, update or delete on the writer of a table outside
//!   [`UNRELATED`] fires a temporary trigger that advances the access epoch
//!   ([`Epoch`]), and releasing the writer after such a change advances it
//!   again, after the commit. The list is of tables that never feed a decision,
//!   so a table added later counts until it is listed.
//! - Lineage: `thread_groups::Lineage` raises the device's version on each
//!   change.
//! - Time: a decision records the earliest moment a row it read expires or
//!   starts to count ([`note_change_at`]), and is never kept longer than
//!   [`MAX_AGE_MS`].
//!
//! A cached decision is used only while the epoch and the device's lineage
//! version are those it was computed at and its time has not come, so a
//! revocation takes effect on the next request or message. The stamp is read
//! before the computation reads anything, and the epoch advances after the
//! change commits, so a decision computed from older rows always carries an
//! older stamp.
use super::*;
use std::cell::Cell;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use pockymoe_protocol::access::EffectiveAccess;

/// Tables whose rows no access decision or session lookup reads, and that
/// change on request, heartbeat or statistics paths: writes to them leave
/// cached decisions valid. Lineage has its own version.
const UNRELATED: &[&str] = &[
    "relay_account_preferences",
    "relay_admin_actions",
    "relay_daily_active",
    "relay_device_capabilities",
    "relay_device_connections",
    "relay_device_lineage_counts",
    "relay_device_traffic",
    "relay_device_traffic_daily",
    "relay_device_versions",
    "relay_factor_challenges",
    "relay_live_activity_devices",
    "relay_live_activity_outbox",
    "relay_live_activity_tokens",
    "relay_metrics",
    "relay_model_price_overrides",
    "relay_model_pricing",
    "relay_notification_preferences",
    "relay_oauth_challenges",
    "relay_org_audit",
    "relay_public_link_sources",
    "relay_public_link_stats",
    "relay_public_links",
    "relay_push_deliveries",
    "relay_push_events",
    "relay_push_subscriptions",
    "relay_security_events",
    "relay_settings",
    "relay_share_activity",
    "relay_site_inbox_decisions",
    "relay_site_inbox_reads",
    "relay_thread_lineage",
    "relay_thread_navigation",
    "relay_turn_subscriptions",
    "relay_unpriced_models",
    "relay_upstream_catalog",
    "relay_user_sign_ins",
];

/// Columns of a counted table that change on request paths and feed no
/// decision: an update of only these leaves cached decisions valid.
const UNRELATED_COLUMNS: &[(&str, &str)] = &[
    ("relay_users", "last_seen_at"),
    ("relay_org_sandboxes", "status_json"),
];

/// The longest a decision is reused without being computed again, for
/// time-based rules nothing records (a certificate dated slightly ahead).
pub(crate) const MAX_AGE_MS: i64 = 60_000;

/// The most decisions or sessions kept; the cache starts over beyond it.
const CAPACITY: usize = 50_000;

/// Advances on every committed change that can alter a decision.
#[derive(Default)]
pub(crate) struct Epoch {
    value: AtomicU64,
    dirty: AtomicBool,
}

impl Epoch {
    pub(crate) fn current(&self) -> u64 {
        self.value.load(Ordering::SeqCst)
    }

    /// A trigger saw a change (not committed yet).
    fn changed(&self) {
        self.dirty.store(true, Ordering::SeqCst);
        self.value.fetch_add(1, Ordering::SeqCst);
    }

    /// The writer was released with its changes committed.
    pub(crate) fn settle(&self) {
        if self.dirty.swap(false, Ordering::SeqCst) {
            self.value.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// Puts the epoch triggers on every counted table of the writer: temporary,
/// so they exist on this connection only and never in the file.
pub(crate) fn install(conn: &Connection, epoch: Arc<Epoch>) -> Result<()> {
    conn.create_scalar_function(
        "relay_access_changed",
        0,
        rusqlite::functions::FunctionFlags::SQLITE_UTF8,
        move |_| {
            epoch.changed();
            Ok(0_i64)
        },
    )?;
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut sql = String::new();
    for table in tables
        .iter()
        .filter(|table| !UNRELATED.contains(&table.as_str()))
    {
        let quoted = table.replace('"', "\"\"");
        let skipped: Vec<&str> = UNRELATED_COLUMNS
            .iter()
            .filter(|(name, _)| name == table)
            .map(|(_, column)| *column)
            .collect();
        let update_of = if skipped.is_empty() {
            String::new()
        } else {
            let columns: Vec<String> = conn
                .prepare(&format!(
                    "SELECT name FROM pragma_table_info('{}')",
                    table.replace('\'', "''")
                ))?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter(|column| !skipped.contains(&column.as_str()))
                .map(|column| format!("\"{}\"", column.replace('"', "\"\"")))
                .collect();
            format!(" OF {}", columns.join(","))
        };
        for (suffix, event) in [
            ("i", "INSERT".to_string()),
            ("u", format!("UPDATE{update_of}")),
            ("d", "DELETE".to_string()),
        ] {
            sql.push_str(&format!(
                "CREATE TEMP TRIGGER IF NOT EXISTS \"relay_access_{suffix}_{quoted}\" AFTER {event} ON main.\"{quoted}\" BEGIN SELECT relay_access_changed(); END;\n"
            ));
        }
    }
    conn.execute_batch(&sql)?;
    Ok(())
}

thread_local! {
    /// The earliest moment a decision being computed may change by itself.
    static CHANGES_AT: Cell<Option<i64>> = const { Cell::new(None) };
}

/// A row the computation in progress read stops (or starts) counting at
/// `at_ms`. Outside a cached computation it does nothing.
pub(crate) fn note_change_at(at_ms: i64) {
    CHANGES_AT.with(|cell| {
        if let Some(current) = cell.get() {
            cell.set(Some(current.min(at_ms)));
        }
    });
}

/// [`note_change_at`] for an RFC 3339 time as the store keeps them; one it
/// cannot read keeps the decision from being reused.
pub(crate) fn note_expiry_text(at: &str) {
    note_change_at(
        chrono::DateTime::parse_from_rfc3339(at)
            .map(|at| at.timestamp_millis())
            .unwrap_or(i64::MIN),
    );
}

/// Runs `compute`, returning what it gave and until when that holds by the
/// clock.
fn collect<T>(now: i64, compute: impl FnOnce() -> T) -> (T, i64) {
    let outer = CHANGES_AT.with(|cell| cell.replace(Some(now.saturating_add(MAX_AGE_MS))));
    let value = compute();
    let until = CHANGES_AT
        .with(|cell| cell.replace(outer))
        .unwrap_or(i64::MIN);
    note_change_at(until);
    (value, until)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What a cached value depends on besides the clock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    epoch: u64,
    lineage: u64,
}

struct Cached<V> {
    stamp: Stamp,
    until: i64,
    value: V,
}

struct Map<K, V>(StdMutex<HashMap<K, Cached<V>>>);

impl<K, V> Default for Map<K, V> {
    fn default() -> Self {
        Self(StdMutex::new(HashMap::new()))
    }
}

impl<K: Hash + Eq, V: Clone> Map<K, V> {
    fn get(&self, key: &K, stamp: Stamp, now: i64) -> Option<V> {
        let map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        map.get(key)
            .filter(|cached| cached.stamp == stamp && now < cached.until)
            .map(|cached| cached.value.clone())
    }

    fn put(&self, key: K, stamp: Stamp, until: i64, value: V) {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= CAPACITY && !map.contains_key(&key) {
            map.clear();
        }
        map.insert(
            key,
            Cached {
                stamp,
                until,
                value,
            },
        );
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum AccessKey {
    /// `effective_access(user, device, thread, workspace)`.
    Effective(String, String, Option<String>, Option<String>),
    /// `profile_access(user, device)`.
    Profile(String, String),
}

/// A live session: its account (enabled) and its account mode (`account`).
#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) user: UserRow,
    pub(crate) mode: String,
}

/// The cached decisions and sessions, with how often each was reused.
#[derive(Default)]
pub(crate) struct AccessCache {
    pub(crate) epoch: Arc<Epoch>,
    access: Map<AccessKey, Option<EffectiveAccess>>,
    /// By the session token's hash.
    sessions: Map<String, Option<Session>>,
    reused: AtomicU64,
    computed: AtomicU64,
}

impl AccessCache {
    /// Decisions and sessions reused and computed since the last call.
    pub(crate) fn take_counts(&self) -> (u64, u64) {
        (
            self.reused.swap(0, Ordering::Relaxed),
            self.computed.swap(0, Ordering::Relaxed),
        )
    }
}

impl RelayStore {
    fn stamp(&self, device: Option<&str>) -> Stamp {
        Stamp {
            epoch: self.access.epoch.current(),
            lineage: device.map_or(0, |device| self.lineage.version(device)),
        }
    }

    async fn cached<K: Hash + Eq, V: Clone>(
        &self,
        map: &Map<K, V>,
        key: K,
        device: Option<&str>,
        keep: fn(&V) -> bool,
        compute: impl FnOnce(&Connection) -> V,
    ) -> V {
        if let Some(value) = map.get(&key, self.stamp(device), now_ms()) {
            self.access.reused.fetch_add(1, Ordering::Relaxed);
            return value;
        }
        self.access.computed.fetch_add(1, Ordering::Relaxed);
        let conn = self.read().await;
        // Before the first read of the computation.
        let stamp = self.stamp(device);
        let (value, until) = collect(now_ms(), || compute(&conn));
        drop(conn);
        if keep(&value) {
            map.put(key, stamp, until, value.clone());
        }
        value
    }

    /// `effective_access`, reused until something it depends on changes.
    pub(crate) async fn access(
        &self,
        user: &str,
        device: &str,
        thread: Option<&str>,
        workspace: Option<&str>,
    ) -> Option<EffectiveAccess> {
        let key = AccessKey::Effective(
            user.to_owned(),
            device.to_owned(),
            thread.map(str::to_owned),
            workspace.map(str::to_owned),
        );
        self.cached(
            &self.access.access,
            key,
            Some(device),
            |_| true,
            |conn| effective_access(conn, &self.lineage, user, device, thread, workspace),
        )
        .await
    }

    /// `profile_access`, reused like [`RelayStore::access`].
    pub(crate) async fn profile_access(&self, user: &str, device: &str) -> Option<EffectiveAccess> {
        let key = AccessKey::Profile(user.to_owned(), device.to_owned());
        self.cached(
            &self.access.access,
            key,
            Some(device),
            |_| true,
            |conn| profile_access(conn, user, device),
        )
        .await
    }

    /// The access a client socket's message or event is checked with: the
    /// caller's effective access, or for a terminal message or event it does
    /// not allow, the grant that gives the caller their own profile. That
    /// reaches only the profile's sign-in terminal, which the device checks
    /// per terminal (`profile_shell_allowed`).
    pub(crate) async fn socket_access(
        &self,
        user: &str,
        device: &str,
        thread: Option<&str>,
        terminal: bool,
    ) -> Option<EffectiveAccess> {
        let access = self.access(user, device, thread, None).await;
        if !terminal {
            return access;
        }
        match access {
            Some(access)
                if access.kind == "owner"
                    || (access.allow_terminal && access.thread_access == "control") =>
            {
                Some(access)
            }
            other => self.profile_access(user, device).await.or(other),
        }
    }

    /// The live session of `token` (`load_user_by_session` and its account
    /// mode), reused until a counted change or its expiry. A token this relay
    /// did not sign is refused before the cache, and a refusal is not kept, so
    /// made-up tokens cannot crowd out live sessions.
    pub(crate) async fn session(&self, token: &str) -> Option<Session> {
        verify_session(&self.session_secret, token)?;
        let key = security::token_hash(token);
        self.cached(&self.access.sessions, key, None, Option::is_some, |conn| {
            let user = load_user_by_session(conn, &self.session_secret, token)?;
            let mode = account::session_mode(conn, token);
            Some(Session { user, mode })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (RelayStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("relay-authz-{}", Uuid::new_v4()));
        let store = RelayStore::open(dir.join("relay-store.sqlite"), "secret".into()).unwrap();
        (store, dir)
    }

    #[tokio::test]
    async fn counted_writes_advance_the_epoch_after_commit_and_unrelated_ones_do_not() {
        let (store, dir) = store();
        assert!(store.reads.size() > 0, "a store on disk reads on the pool");
        let epoch = |store: &RelayStore| store.access.epoch.current();
        let start = epoch(&store);
        {
            let conn = store.conn.lock().await;
            conn.execute(
                "INSERT INTO relay_users VALUES ('u','u@x','u','user',1,NULL,'now','s','h')",
                [],
            )
            .unwrap();
            assert!(epoch(&store) > start, "the trigger counts at once");
        }
        let inserted = epoch(&store);
        assert!(
            inserted > start + 1,
            "and again once the writer is released"
        );
        // Only `last_seen_at`: no change of any decision.
        {
            let conn = store.conn.lock().await;
            conn.execute(
                "UPDATE relay_users SET last_seen_at='later' WHERE id='u'",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO relay_security_events(user_id,event,created_at) VALUES ('u','x',1)",
                [],
            )
            .unwrap();
        }
        assert_eq!(epoch(&store), inserted);
        // Disabling the account (whose trigger also deletes its sessions).
        {
            let conn = store.conn.lock().await;
            conn.execute("UPDATE relay_users SET enabled=0 WHERE id='u'", [])
                .unwrap();
        }
        let disabled = epoch(&store);
        assert!(disabled > inserted);
        // A rolled back change is counted too (harmlessly).
        {
            let mut conn = store.conn.lock().await;
            let tx = conn.transaction().unwrap();
            tx.execute("DELETE FROM relay_users WHERE id='u'", [])
                .unwrap();
            drop(tx);
        }
        assert!(epoch(&store) > disabled);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn every_table_but_the_listed_ones_has_the_triggers() {
        let (store, dir) = store();
        let conn = store.conn.lock().await;
        let tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let triggers: std::collections::HashSet<String> = conn
            .prepare("SELECT tbl_name FROM sqlite_temp_master WHERE type='trigger' AND name LIKE 'relay_access_%'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for table in &tables {
            assert_eq!(
                triggers.contains(table),
                !UNRELATED.contains(&table.as_str()),
                "{table}"
            );
        }
        for table in [
            "relay_users",
            "relay_auth_sessions",
            "relay_devices",
            "relay_shares",
            "relay_access_grants",
            "relay_org_members",
            "relay_project_attachments",
            "relay_org_devices",
            "relay_org_sandboxes",
            "relay_account_vaults",
            "relay_trusted_browsers",
        ] {
            assert!(triggers.contains(table), "{table}");
        }
        // Every listed table exists, so the list does not go stale unnoticed
        // (Live Activity tables are being removed separately).
        for table in UNRELATED
            .iter()
            .filter(|t| !t.starts_with("relay_live_activity"))
        {
            assert!(tables.iter().any(|name| name == table), "{table}");
        }
        drop(conn);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An owner, a guest with a session, and the owner's device.
    async fn people() -> (RelayStore, PathBuf, String) {
        let (store, dir) = store();
        let conn = store.conn.lock().await;
        conn.execute_batch(
            "INSERT INTO relay_users VALUES ('owner','o@x','owner','user',1,NULL,'now','s','h'),
                                            ('guest','g@x','guest','user',1,NULL,'now','s','h');
             INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
               VALUES ('device','owner','Device','hash','p','now');",
        )
        .unwrap();
        let token = create_session(&conn, &store.session_secret, "guest").unwrap();
        drop(conn);
        (store, dir, token)
    }

    async fn write(store: &RelayStore, sql: &str) {
        store.conn.lock().await.execute_batch(sql).unwrap();
    }

    fn reused(store: &RelayStore) -> u64 {
        store.access.reused.load(Ordering::Relaxed)
    }

    fn uuid() -> String {
        Uuid::new_v4().to_string()
    }

    #[tokio::test]
    async fn revoking_a_share_or_removing_a_grant_ends_cached_access_at_the_next_check() {
        let (store, dir, _) = people().await;
        let thread = uuid();
        let check = || store.access("guest", "device", Some(&thread), None);
        assert!(check().await.is_none());
        write(&store, &format!("INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,created_at) VALUES ('share','owner','guest','device','{thread}','now')")).await;
        assert_eq!(check().await.unwrap().share_id.as_deref(), Some("share"));
        let before = reused(&store);
        assert!(check().await.is_some());
        assert_eq!(reused(&store), before + 1, "the second check reads nothing");
        write(
            &store,
            "UPDATE relay_shares SET revoked_at='now' WHERE id='share'",
        )
        .await;
        assert!(check().await.is_none(), "a revoked share");
        write(&store, "INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,created_at) VALUES ('grant','owner','guest','device','device','now')").await;
        assert_eq!(check().await.unwrap().grant_id.as_deref(), Some("grant"));
        assert!(check().await.is_some());
        write(
            &store,
            "UPDATE relay_access_grants SET thread_access='read' WHERE id='grant'",
        )
        .await;
        assert_eq!(
            check().await.unwrap().thread_access,
            "read",
            "a narrowed grant"
        );
        write(
            &store,
            "UPDATE relay_access_grants SET pending=1 WHERE id='grant'",
        )
        .await;
        assert!(
            check().await.is_none(),
            "a grant back to the safety-code check"
        );
        write(
            &store,
            "UPDATE relay_access_grants SET pending=0 WHERE id='grant'",
        )
        .await;
        assert!(check().await.is_some());
        write(&store, "DELETE FROM relay_access_grants WHERE id='grant'").await;
        assert!(check().await.is_none(), "a deleted grant");
        // Moving the device to someone else ends the owner's access.
        let owner = || store.access("owner", "device", None, None);
        assert_eq!(owner().await.unwrap().kind, "owner");
        write(
            &store,
            "UPDATE relay_devices SET owner_user_id='guest' WHERE id='device'",
        )
        .await;
        assert!(owner().await.is_none());
        assert_eq!(
            store
                .access("guest", "device", None, None)
                .await
                .unwrap()
                .kind,
            "owner"
        );
        // Deleting the device (its grants and shares go with it).
        write(&store, "DELETE FROM relay_devices WHERE id='device'").await;
        assert!(store.access("guest", "device", None, None).await.is_none());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn lineage_changes_end_access_through_ancestors_and_workspaces_at_once() {
        let (store, dir, _) = people().await;
        let [root, child, other] = [(); 3].map(|_| uuid());
        let lineage = json!([
            {"id":root,"workspaceId":"project"},
            {"id":child,"parentThreadId":root,"workspaceId":"project"},
            {"id":other,"workspaceId":"elsewhere"}
        ]);
        {
            let conn = store.conn.lock().await;
            thread_groups::replace(&conn, "device", &lineage).unwrap();
            store.lineage.replace_json("device", &lineage).unwrap();
            conn.execute(
                "INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,created_at) VALUES ('share','owner','guest','device',?1,'now')",
                [&root],
            )
            .unwrap();
        }
        let check = |thread: String| {
            let store = &store;
            async move { store.access("guest", "device", Some(&thread), None).await }
        };
        assert!(
            check(child.clone()).await.is_some(),
            "a share reaches the agent thread"
        );
        assert!(check(child.clone()).await.is_some());
        let epoch = store.access.epoch.current();
        // The device reports the agent thread gone.
        thread_groups::apply_changes(
            &*store.conn.lock().await,
            &store.lineage,
            "device",
            &json!({"remove":[child]}),
        )
        .unwrap();
        assert!(
            check(child.clone()).await.is_none(),
            "removed from the lineage"
        );
        assert_eq!(
            store.access.epoch.current(),
            epoch,
            "lineage has its own version"
        );
        // A workspace grant reaches the workspace's threads, until a thread moves.
        write(&store, "UPDATE relay_shares SET revoked_at='now'; INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,workspace_id,created_at) VALUES ('grant','owner','guest','device','workspace','project','now')").await;
        assert!(check(root.clone()).await.is_some());
        assert!(check(other.clone()).await.is_none());
        thread_groups::apply_changes(
            &*store.conn.lock().await,
            &store.lineage,
            "device",
            &json!({"upsert":[{"id":root,"workspaceId":"elsewhere"},{"id":other,"workspaceId":"project"}]}),
        )
        .unwrap();
        assert!(
            check(root.clone()).await.is_none(),
            "moved out of the workspace"
        );
        assert!(check(other.clone()).await.is_some(), "moved in");
        // A full snapshot without the thread.
        let snapshot = json!([{"id":root,"workspaceId":"elsewhere"}]);
        {
            let conn = store.conn.lock().await;
            thread_groups::replace(&conn, "device", &snapshot).unwrap();
            store.lineage.replace_json("device", &snapshot).unwrap();
        }
        assert!(
            check(other.clone()).await.is_none(),
            "gone from the snapshot"
        );
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn sessions_end_at_sign_out_password_change_and_disabling() {
        let (store, dir, token) = people().await;
        assert_eq!(store.session(&token).await.unwrap().user.id, "guest");
        assert!(store.session(&token).await.is_some());
        security::revoke_session(&*store.conn.lock().await, &token).unwrap();
        assert!(store.session(&token).await.is_none(), "signed out");
        let token =
            create_session(&*store.conn.lock().await, &store.session_secret, "guest").unwrap();
        assert!(store.session(&token).await.is_some());
        write(
            &store,
            "UPDATE relay_users SET password_hash='other' WHERE id='guest'",
        )
        .await;
        assert!(store.session(&token).await.is_none(), "password changed");
        let token =
            create_session(&*store.conn.lock().await, &store.session_secret, "guest").unwrap();
        write(&store, "INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,created_at) VALUES ('grant','owner','guest','device','device','now')").await;
        assert!(store.session(&token).await.is_some());
        assert!(store.access("guest", "device", None, None).await.is_some());
        write(&store, "UPDATE relay_users SET enabled=0 WHERE id='guest'").await;
        assert!(store.session(&token).await.is_none(), "disabled");
        assert!(store.access("guest", "device", None, None).await.is_none());
        assert!(store.session("not-a-token").await.is_none());
        assert!(store.session("").await.is_none());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn an_expiry_ends_a_cached_decision_without_any_write() {
        let (store, dir, _) = people().await;
        let soon = chrono::Utc::now() + chrono::Duration::milliseconds(700);
        write(&store, &format!("INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,created_at,expires_at) VALUES ('grant','owner','guest','device','device','now','{}')", soon.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))).await;
        assert!(store.access("guest", "device", None, None).await.is_some());
        let epoch = store.access.epoch.current();
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(store.access("guest", "device", None, None).await.is_none());
        assert_eq!(store.access.epoch.current(), epoch);
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Readers check while a revocation commits: once the revoking writer is
    /// released, no reader is allowed again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_check_after_a_revocation_sees_the_old_access() {
        let (store, dir, _) = people().await;
        let store = Arc::new(store);
        for round in 0..20 {
            write(&store, "DELETE FROM relay_access_grants; INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,created_at) VALUES ('grant','owner','guest','device','device','now')").await;
            assert!(store.access("guest", "device", None, None).await.is_some());
            let revoked = Arc::new(AtomicBool::new(false));
            let readers: Vec<_> = (0..4)
                .map(|_| {
                    let (store, revoked) = (store.clone(), revoked.clone());
                    tokio::spawn(async move {
                        for _ in 0..200 {
                            let done = revoked.load(Ordering::SeqCst);
                            let allowed =
                                store.access("guest", "device", None, None).await.is_some();
                            assert!(
                                !(done && allowed),
                                "round {round}: allowed after the revocation"
                            );
                            tokio::task::yield_now().await;
                        }
                    })
                })
                .collect();
            tokio::task::yield_now().await;
            write(&store, "UPDATE relay_access_grants SET revoked_at='now'").await;
            revoked.store(true, Ordering::SeqCst);
            for reader in readers {
                reader.await.unwrap();
            }
        }
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The point of the pool: reads go on while the writer is held, and a
    /// steady stream of checks takes the writer not once.
    #[tokio::test]
    async fn reads_and_cached_checks_do_not_take_the_writer() {
        let (store, dir, token) = people().await;
        write(&store, "INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,created_at) VALUES ('grant','owner','guest','device','device','now')").await;
        let held = store.conn.lock().await;
        let read = tokio::time::timeout(Duration::from_secs(2), async {
            store
                .read()
                .await
                .query_row("SELECT COUNT(*) FROM relay_users", [], |r| {
                    r.get::<_, i64>(0)
                })
        })
        .await
        .expect("a read does not wait for the writer");
        assert_eq!(read.unwrap(), 2);
        drop(held);
        store.conn.take_sample();
        let started = std::time::Instant::now();
        let checks = 2_000;
        for index in 0..checks {
            let thread = format!("thread-{}", index % 4);
            assert!(store.session(&token).await.is_some());
            assert!(store
                .socket_access("guest", "device", Some(&thread), false)
                .await
                .is_some());
        }
        let cached = started.elapsed();
        assert_eq!(store.conn.take_sample().acquired, 0, "no writer lock");
        let (reused, computed) = store.access.take_counts();
        assert!(
            computed <= 5 && reused >= 2 * checks - 5,
            "{reused} reused, {computed} computed"
        );
        // The same checks computed every time, as before the cache, on the writer.
        let started = std::time::Instant::now();
        for index in 0..checks {
            let thread = format!("thread-{}", index % 4);
            let conn = store.conn.lock().await;
            assert!(load_user_by_session(&conn, &store.session_secret, &token).is_some());
            assert!(effective_access(
                &conn,
                &store.lineage,
                "guest",
                "device",
                Some(&thread),
                None
            )
            .is_some());
        }
        let direct = started.elapsed();
        assert_eq!(store.conn.take_sample().acquired, checks);
        println!(
            "{checks} socket checks: cached {:?} ({:.1} µs each, no writer lock), computed on the writer {:?} ({:.1} µs each, {checks} writer locks)",
            cached,
            cached.as_secs_f64() * 1e6 / checks as f64,
            direct,
            direct.as_secs_f64() * 1e6 / checks as f64,
        );
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_store_without_a_file_reads_on_the_writer() {
        let store = RelayStore::open(PathBuf::from(":memory:"), "secret".into()).unwrap();
        assert_eq!(store.reads.size(), 0);
        write(
            &store,
            "INSERT INTO relay_users VALUES ('owner','o@x','owner','user',1,NULL,'now','s','h');
             INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
               VALUES ('device','owner','Device','hash','p','now');",
        )
        .await;
        assert_eq!(
            store
                .access("owner", "device", None, None)
                .await
                .unwrap()
                .kind,
            "owner"
        );
        assert_eq!(store.conn.take_sample().acquired, 2);
        write(&store, "DELETE FROM relay_devices").await;
        assert!(store.access("owner", "device", None, None).await.is_none());
    }

    #[test]
    fn a_computation_records_the_earliest_change_and_at_most_the_maximum_age() {
        let now = 1_000_000;
        let ((), until) = collect(now, || {});
        assert_eq!(until, now + MAX_AGE_MS);
        let ((), until) = collect(now, || {
            note_change_at(now + 5_000);
            note_change_at(now + 9_000);
        });
        assert_eq!(until, now + 5_000);
        let ((), until) = collect(now, || note_expiry_text("not a time"));
        assert!(until <= now);
        // Nested computations pass the earliest moment outwards.
        let ((), until) = collect(now, || {
            let ((), inner) = collect(now, || note_change_at(now + 1));
            assert_eq!(inner, now + 1);
        });
        assert_eq!(until, now + 1);
        // Outside a computation nothing is recorded.
        note_change_at(0);
        assert!(CHANGES_AT.with(Cell::get).is_none());
    }
}
