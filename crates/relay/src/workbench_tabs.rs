//! The account's open tabs and tab folders, shared by its browsers.
//!
//! One document per account: the shared strip (`items`) and, for browsers that
//! keep their own, that browser's loose tabs (`browsers`). A change names the
//! revision it was made from, so two browsers changing at once never overwrite
//! each other: the later one gets the newest document (409) and merges.
//!
//! - A tab is a reference and never grants access to its thread, and losing
//!   access never removes it.
//! - Closing a tab is an ordinary change. A thread the person deleted for good
//!   is named in `deleted`; its key is kept and filtered from every later
//!   change, and taken out of the saved layouts too, so neither an offline
//!   browser nor a restored layout brings it back. Only a browser that saw the
//!   deletion succeed can say so: the relay sees encrypted device answers as
//!   200 whatever they hold, and a thread that leaves a device's lineage may
//!   only be hidden.
//! - Past layouts stay for 30 days after they were replaced, thinned out.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

const MAX_BODY_BYTES: usize = 1024 * 1024;
/// The whole document: the shared strip and every browser's own list, as
/// stored. Every answer carries it and every browser keeps a copy, so a change
/// that would exceed it is refused and what was saved stays.
const MAX_DOCUMENT_BYTES: usize = 512 * 1024;
/// Tabs in the shared strip, and in one browser's own list.
const MAX_TABS: usize = 1000;
const MAX_FOLDERS: usize = 200;
/// Browsers with their own list; the one unchanged for longest makes room. Its
/// saved layouts stay, and it adds its list again when it is next used.
const MAX_BROWSERS: usize = 20;
/// Deletions in one change.
const MAX_DELETED: usize = 1000;
/// Deletions kept and enforced per account. None is ever dropped to make room,
/// which could bring its tab back: past this, a further one is refused.
const DELETIONS_KEPT: i64 = 100_000;
/// The newest deletions a document lists. Older ones are still enforced, and
/// the answer to a change that names one lists it as well.
const DELETIONS_LISTED: i64 = 2_000;
const MAX_TEXT_BYTES: usize = 4096;
const OPERATIONS_KEPT: i64 = 500;

const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;
const HISTORY_MS: i64 = 30 * DAY_MS;
/// The newest layouts are all kept; older ones one per hour for two days, then
/// one per day.
const HISTORY_RECENT: usize = 20;
const HISTORY_HOURLY_MS: i64 = 2 * DAY_MS;
const HISTORY_BYTES: i64 = 4 * 1024 * 1024;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS relay_workbench_tabs (
           user_id TEXT PRIMARY KEY REFERENCES relay_users(id) ON DELETE CASCADE,
           revision INTEGER NOT NULL, items TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS relay_workbench_tab_browsers (
           user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
           browser_id TEXT NOT NULL, tabs TEXT NOT NULL, updated_at INTEGER NOT NULL,
           PRIMARY KEY(user_id,browser_id)
         );
         CREATE TABLE IF NOT EXISTS relay_workbench_tab_deletions (
           user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
           tab_key TEXT NOT NULL, deleted_at INTEGER NOT NULL,
           PRIMARY KEY(user_id,tab_key)
         ) WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS relay_workbench_tab_deletions_recent
           ON relay_workbench_tab_deletions(user_id,deleted_at,tab_key);
         CREATE TABLE IF NOT EXISTS relay_workbench_tab_history (
           user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
           revision INTEGER NOT NULL, saved_at INTEGER NOT NULL,
           items TEXT NOT NULL, browsers TEXT NOT NULL,
           PRIMARY KEY(user_id,revision)
         );
         CREATE TABLE IF NOT EXISTS relay_workbench_tab_operations (
           id INTEGER PRIMARY KEY,
           user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
           operation_id TEXT NOT NULL, digest TEXT NOT NULL,
           UNIQUE(user_id,operation_id)
         );",
    )?;
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/relay/account/workbench/tabs",
            get(load)
                .put(save)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/relay/account/workbench/tabs/history", get(history))
}

/// Removes layouts replaced more than 30 days ago, also for accounts that no
/// longer change theirs.
pub(super) fn prune(conn: &Connection) -> rusqlite::Result<()> {
    prune_at(conn, now_ms())
}

fn prune_at(conn: &Connection, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        // One pass over all accounts: comparing each layout with its successors
        // held the store for seconds once many accounts had a history.
        "DELETE FROM relay_workbench_tab_history WHERE rowid IN(
           SELECT h.rowid FROM (
             SELECT user_id,MAX(revision) AS last FROM relay_workbench_tab_history
             WHERE saved_at<?1 GROUP BY user_id) replaced
           JOIN relay_workbench_tab_history h
             ON h.user_id=replaced.user_id AND h.revision<replaced.last)",
        [now - HISTORY_MS],
    )?;
    Ok(())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A conversation's tab. Where it opens and its open files belong to the
/// browser, so a tab that carries them is refused.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Tab {
    /// `deviceId:rootThreadId`.
    key: String,
    title: String,
    subtitle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Folder {
    folder: String,
    name: String,
    tabs: Vec<Tab>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
enum Item {
    Folder(Folder),
    Tab(Tab),
}

type Browsers = BTreeMap<String, Vec<Tab>>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    /// The account the browser believes it is signed in to. The session decides
    /// whose document changes; this refuses one sent across an account switch.
    user_id: String,
    expected_revision: i64,
    operation_id: String,
    items: Vec<Item>,
    /// Threads just deleted for good, never the whole list.
    deleted: Vec<String>,
    browser_id: Option<String>,
    browser_tabs: Option<Vec<Tab>>,
}

/// What a browser that polls already has. Anything but a whole number is no
/// answer to that, and gets the whole document.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Known {
    known_revision: Option<String>,
}

/// The answer when the document is still the one the browser has.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Unchanged {
    user_id: String,
    revision: i64,
    unchanged: bool,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    user_id: String,
    revision: i64,
    items: Vec<Item>,
    deleted: Vec<String>,
    browsers: Browsers,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    revision: i64,
    saved_at: String,
    items: Vec<Item>,
    browsers: Browsers,
}

/// Why a change cannot be accepted.
#[derive(Debug, PartialEq)]
enum Refusal {
    Invalid(&'static str),
    TooMany(&'static str),
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, code, message) = match self {
            Self::Invalid(message) => (StatusCode::BAD_REQUEST, "invalid_tabs", message),
            Self::TooMany(message) => (StatusCode::UNPROCESSABLE_ENTITY, "too_many_tabs", message),
        };
        answer(status, ApiError::new(code, message))
    }
}

/// A tab's key is a real device and a canonical thread UUID, so one thread has
/// one key. `local` is a page without a relay device and is never uploaded.
fn valid_key(key: &str) -> bool {
    key.split_once(':').is_some_and(|(device, thread)| {
        !device.is_empty()
            && device != "local"
            && device.len() <= 128
            && device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && Uuid::parse_str(thread).is_ok_and(|id| id.to_string() == thread)
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn check_tabs<'a>(tabs: impl Iterator<Item = &'a Tab>) -> Result<usize, Refusal> {
    let mut count = 0;
    for tab in tabs {
        count += 1;
        if !valid_key(&tab.key) {
            return Err(Refusal::Invalid("A tab's key is not a device and a thread"));
        }
        if tab.title.len() > MAX_TEXT_BYTES || tab.subtitle.len() > MAX_TEXT_BYTES {
            return Err(Refusal::Invalid("A tab's title is too long"));
        }
        if tab.agent.as_ref().is_some_and(|agent| !valid_id(agent)) {
            return Err(Refusal::Invalid("A tab's agent is not valid"));
        }
    }
    Ok(count)
}

impl Change {
    fn check(&self) -> Result<(), Refusal> {
        if self.expected_revision < 0 || !valid_id(&self.operation_id) {
            return Err(Refusal::Invalid("The revision or operation is not valid"));
        }
        if self.browser_id.is_some() != self.browser_tabs.is_some() {
            return Err(Refusal::Invalid("A browser's tabs need its ID"));
        }
        if let Some(id) = &self.browser_id {
            if !Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == *id) {
                return Err(Refusal::Invalid("The browser ID is not a UUID"));
            }
        }
        let folders = || {
            self.items.iter().filter_map(|item| match item {
                Item::Folder(folder) => Some(folder),
                Item::Tab(_) => None,
            })
        };
        for folder in folders() {
            if !valid_id(&folder.folder) || folder.name.len() > MAX_TEXT_BYTES {
                return Err(Refusal::Invalid("A folder is not valid"));
            }
        }
        if !self.deleted.iter().all(|key| valid_key(key)) {
            return Err(Refusal::Invalid(
                "A deleted key is not a device and a thread",
            ));
        }
        let shared = check_tabs(tabs(&self.items))?;
        let own = check_tabs(self.browser_tabs.iter().flatten())?;
        if shared > MAX_TABS || own > MAX_TABS {
            return Err(Refusal::TooMany("Too many open tabs"));
        }
        if folders().count() > MAX_FOLDERS {
            return Err(Refusal::TooMany("Too many tab folders"));
        }
        if self.deleted.len() > MAX_DELETED {
            return Err(Refusal::TooMany("Too many deleted threads at once"));
        }
        Ok(())
    }

    /// Names what the operation does, without the revision it was sent from.
    fn digest(&self) -> Result<String> {
        let content = serde_json::to_vec(&json!([
            self.items,
            self.deleted,
            self.browser_id,
            self.browser_tabs
        ]))?;
        Ok(hex::encode(Sha256::digest(content)))
    }
}

/// Every tab of the strip, in its folder or not.
fn tabs(items: &[Item]) -> impl Iterator<Item = &Tab> {
    items.iter().flat_map(|item| match item {
        Item::Folder(folder) => folder.tabs.as_slice(),
        Item::Tab(tab) => std::slice::from_ref(tab),
    })
}

/// Keeps the tabs `keep` accepts.
fn retain(items: &mut Vec<Item>, mut keep: impl FnMut(&Tab) -> bool) {
    items.retain_mut(|item| match item {
        Item::Folder(folder) => {
            folder.tabs.retain(&mut keep);
            true
        }
        Item::Tab(tab) => keep(tab),
    });
}

/// One tab per thread and one folder per ID, the first of each, as the strip
/// itself reads them: a repeated folder's tabs stay, outside it.
fn unique(items: Vec<Item>) -> Vec<Item> {
    let mut folders = HashSet::new();
    let mut items: Vec<Item> = items
        .into_iter()
        .flat_map(|item| match item {
            Item::Folder(folder) if !folders.insert(folder.folder.clone()) => {
                folder.tabs.into_iter().map(Item::Tab).collect()
            }
            item => vec![item],
        })
        .collect();
    let mut seen = HashSet::new();
    retain(&mut items, |tab| seen.insert(tab.key.clone()));
    items
}

fn stored(conn: &Connection, user: &str) -> Result<(i64, Vec<Item>)> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT revision,items FROM relay_workbench_tabs WHERE user_id=?1",
            [user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((revision, items)) => (revision, serde_json::from_str(&items)?),
        None => (0, Vec::new()),
    })
}

/// The document's revision, without reading the document.
fn stored_revision(conn: &Connection, user: &str) -> rusqlite::Result<i64> {
    let revision = conn
        .prepare_cached("SELECT revision FROM relay_workbench_tabs WHERE user_id=?1")?
        .query_row([user], |r| r.get(0))
        .optional()?;
    Ok(revision.unwrap_or(0))
}

fn browsers(conn: &Connection, user: &str) -> Result<Browsers> {
    let mut stmt = conn.prepare_cached(
        "SELECT browser_id,tabs FROM relay_workbench_tab_browsers WHERE user_id=?1",
    )?;
    let rows = stmt
        .query_map([user], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(id, tabs)| Ok((id, serde_json::from_str(&tabs)?)))
        .collect()
}

/// Read inside a transaction, so its parts belong to one revision. `named` are
/// deleted threads to list however old their deletion is.
fn document(conn: &Connection, user: &str, named: &BTreeSet<String>) -> Result<Document> {
    let (revision, items) = stored(conn, user)?;
    let mut stmt = conn.prepare_cached(
        "SELECT tab_key FROM relay_workbench_tab_deletions WHERE user_id=?1
         ORDER BY deleted_at DESC,tab_key DESC LIMIT ?2",
    )?;
    let mut deleted = stmt
        .query_map(params![user, DELETIONS_LISTED], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let listed: HashSet<&String> = deleted.iter().collect();
    let older: Vec<_> = named.iter().filter(|key| !listed.contains(key)).collect();
    deleted.extend(older.into_iter().cloned());
    Ok(Document {
        user_id: user.into(),
        revision,
        items,
        deleted,
        browsers: browsers(conn, user)?,
    })
}

enum Saved {
    Current(Document),
    Conflict(Document),
    Refused(Refusal),
}

/// Applies a checked change, or answers the newest document when it was made
/// from another revision. All or nothing.
fn apply(conn: &Connection, user: &str, change: Change, now: i64) -> Result<Saved> {
    let tx = conn.unchecked_transaction()?;
    let digest = change.digest()?;
    // The threads this change names that are deleted for good.
    let mut gone = BTreeSet::new();
    {
        let mut find = tx.prepare_cached(
            "SELECT 1 FROM relay_workbench_tab_deletions WHERE user_id=?1 AND tab_key=?2",
        )?;
        for tab in tabs(&change.items).chain(change.browser_tabs.iter().flatten()) {
            if !gone.contains(&tab.key) && find.exists(params![user, tab.key])? {
                gone.insert(tab.key.clone());
            }
        }
    }
    // A repeat of a change already applied answers what is there now. The same
    // ID with other content is another change: it is compared like any other,
    // never taken for the one applied.
    let applied: Option<String> = tx
        .query_row(
            "SELECT digest FROM relay_workbench_tab_operations WHERE user_id=?1 AND operation_id=?2",
            params![user, change.operation_id],
            |r| r.get(0),
        )
        .optional()?;
    if applied.as_ref() == Some(&digest) {
        return Ok(Saved::Current(document(&tx, user, &gone)?));
    }
    let (revision, previous) = stored(&tx, user)?;
    if revision != change.expected_revision {
        return Ok(Saved::Conflict(document(&tx, user, &gone)?));
    }

    let mut removed = HashSet::new();
    for key in change.deleted {
        let added = tx
            .prepare_cached(
                "INSERT OR IGNORE INTO relay_workbench_tab_deletions(user_id,tab_key,deleted_at) VALUES(?1,?2,?3)",
            )?
            .execute(params![user, key, now])?;
        if added > 0 {
            removed.insert(key.clone());
        }
        gone.insert(key);
    }
    if !removed.is_empty() {
        let kept: i64 = tx.query_row(
            "SELECT COUNT(*) FROM relay_workbench_tab_deletions WHERE user_id=?1",
            [user],
            |r| r.get(0),
        )?;
        if kept > DELETIONS_KEPT {
            return Ok(Saved::Refused(Refusal::TooMany("Too many deleted threads")));
        }
    }
    let mut items = unique(change.items);
    retain(&mut items, |tab| !gone.contains(&tab.key));

    let before = browsers(&tx, user)?;
    if !removed.is_empty() {
        forget(&tx, user, &before, &removed)?;
    }
    if let Some((id, mut own)) = change.browser_id.zip(change.browser_tabs) {
        let mut seen = HashSet::new();
        own.retain(|tab| !gone.contains(&tab.key) && seen.insert(tab.key.clone()));
        tx.execute(
            "INSERT INTO relay_workbench_tab_browsers(user_id,browser_id,tabs,updated_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(user_id,browser_id) DO UPDATE SET tabs=excluded.tabs,updated_at=excluded.updated_at",
            params![user, id, serde_json::to_string(&own)?, now],
        )?;
        tx.execute(
            "DELETE FROM relay_workbench_tab_browsers WHERE user_id=?1 AND browser_id<>?2 AND browser_id NOT IN(
               SELECT browser_id FROM relay_workbench_tab_browsers WHERE user_id=?1 AND browser_id<>?2
               ORDER BY updated_at DESC,browser_id LIMIT ?3)",
            params![user, id, MAX_BROWSERS as i64 - 1],
        )?;
    }
    let after = browsers(&tx, user)?;
    // The same layout again is no new revision, so browsers that only agree
    // with each other do not keep making each other reload.
    if revision == 0 || items != previous || after != before || !removed.is_empty() {
        let items = serde_json::to_string(&items)?;
        let browsers = serde_json::to_string(&after)?;
        if items.len() + browsers.len() > MAX_DOCUMENT_BYTES {
            return Ok(Saved::Refused(Refusal::TooMany(
                "The open tabs of this account take too much space",
            )));
        }
        tx.execute(
            "INSERT INTO relay_workbench_tabs(user_id,revision,items) VALUES(?1,?2,?3)
             ON CONFLICT(user_id) DO UPDATE SET revision=excluded.revision,items=excluded.items",
            params![user, revision + 1, items],
        )?;
        tx.execute(
            "INSERT INTO relay_workbench_tab_history(user_id,revision,saved_at,items,browsers) VALUES(?1,?2,?3,?4,?5)",
            params![user, revision + 1, now, items, browsers],
        )?;
        thin_history(&tx, user, now)?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO relay_workbench_tab_operations(user_id,operation_id,digest) VALUES(?1,?2,?3)",
        params![user, change.operation_id, digest],
    )?;
    tx.execute(
        "DELETE FROM relay_workbench_tab_operations WHERE user_id=?1 AND id<=(
           SELECT id FROM relay_workbench_tab_operations WHERE user_id=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        params![user, OPERATIONS_KEPT],
    )?;
    let document = document(&tx, user, &gone)?;
    tx.commit()?;
    Ok(Saved::Current(document))
}

/// Takes deleted threads out of every browser's list and every saved layout.
fn forget(
    tx: &Connection,
    user: &str,
    current: &Browsers,
    removed: &HashSet<String>,
) -> Result<()> {
    let keep = |tab: &Tab| !removed.contains(&tab.key);
    for (id, tabs) in current {
        if tabs.iter().all(keep) {
            continue;
        }
        let tabs: Vec<_> = tabs.iter().filter(|tab| keep(tab)).collect();
        // `updated_at` stays: the browser itself changed nothing.
        tx.execute(
            "UPDATE relay_workbench_tab_browsers SET tabs=?3 WHERE user_id=?1 AND browser_id=?2",
            params![user, id, serde_json::to_string(&tabs)?],
        )?;
    }
    let mut stmt = tx.prepare(
        "SELECT revision,items,browsers FROM relay_workbench_tab_history WHERE user_id=?1",
    )?;
    let layouts = stmt
        .query_map([user], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (revision, items, browsers) in layouts {
        if !removed
            .iter()
            .any(|key| items.contains(key.as_str()) || browsers.contains(key.as_str()))
        {
            continue;
        }
        let mut items: Vec<Item> = serde_json::from_str(&items)?;
        let mut browsers: Browsers = serde_json::from_str(&browsers)?;
        retain(&mut items, keep);
        for tabs in browsers.values_mut() {
            tabs.retain(keep);
        }
        tx.execute(
            "UPDATE relay_workbench_tab_history SET items=?3,browsers=?4 WHERE user_id=?1 AND revision=?2",
            params![
                user,
                revision,
                serde_json::to_string(&items)?,
                serde_json::to_string(&browsers)?
            ],
        )?;
    }
    Ok(())
}

fn thin_history(tx: &Connection, user: &str, now: i64) -> Result<()> {
    let rows = tx
        .prepare_cached(
            "SELECT revision,saved_at,octet_length(items)+octet_length(browsers)
             FROM relay_workbench_tab_history WHERE user_id=?1 ORDER BY revision DESC",
        )?
        .query_map([user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for revision in surplus(&rows, now) {
        tx.prepare_cached(
            "DELETE FROM relay_workbench_tab_history WHERE user_id=?1 AND revision=?2",
        )?
        .execute(params![user, revision])?;
    }
    Ok(())
}

/// The layouts (revision, saved at, bytes; newest first) to drop. A layout ages
/// from when the next one replaced it, so the one in use for months can still
/// be restored the day after it was changed.
fn surplus(rows: &[(i64, i64, i64)], now: i64) -> Vec<i64> {
    let mut periods = HashSet::new();
    let mut bytes = 0;
    let mut drop = Vec::new();
    for (at, &(revision, saved_at, size)) in rows.iter().enumerate() {
        let period = if now - saved_at < HISTORY_HOURLY_MS {
            (HOUR_MS, saved_at.div_euclid(HOUR_MS))
        } else {
            (DAY_MS, saved_at.div_euclid(DAY_MS))
        };
        let keep = at == 0
            || (rows[at - 1].1 >= now - HISTORY_MS
                && bytes + size <= HISTORY_BYTES
                && (at < HISTORY_RECENT || periods.insert(period)));
        if keep {
            bytes += size;
        } else {
            drop.push(revision);
        }
    }
    drop
}

/// The layouts that can be restored, newest (the one in use) first.
fn layouts(conn: &Connection, user: &str, now: i64) -> Result<Vec<Layout>> {
    let rows = conn
        .prepare_cached(
            "SELECT revision,saved_at,items,browsers FROM relay_workbench_tab_history h
             WHERE user_id=?1 AND NOT EXISTS(
               SELECT 1 FROM relay_workbench_tab_history n
               WHERE n.user_id=h.user_id AND n.revision>h.revision AND n.saved_at<?2)
             ORDER BY revision DESC",
        )?
        .query_map(params![user, now - HISTORY_MS], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(revision, saved_at, items, browsers)| {
            Ok(Layout {
                revision,
                saved_at: chrono::DateTime::from_timestamp_millis(saved_at)
                    .context("invalid time")?
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                items: serde_json::from_str(&items)?,
                browsers: serde_json::from_str(&browsers)?,
            })
        })
        .collect()
}

fn answer(status: StatusCode, value: impl Serialize) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

fn failed(error: anyhow::Error) -> Response {
    tracing::warn!(%error, "could not read or save the account's tabs");
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// The document, or with `?knownRevision=` only that it is still that one: every
/// open page asks every few seconds. A 200 rather than a 304, so it names its
/// account and needs no request header (which would cost a page on another
/// origin a preflight each time).
async fn load(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Query(known): Query<Known>,
) -> Response {
    let Some(user) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let known = known
        .known_revision
        .and_then(|known| known.parse::<i64>().ok());
    let conn = state.store.read().await;
    if let Some(revision) = known {
        match stored_revision(&conn, &user.id) {
            Ok(stored) if stored == revision => {
                drop(conn);
                return answer(
                    StatusCode::OK,
                    Unchanged {
                        user_id: user.id,
                        revision,
                        unchanged: true,
                    },
                );
            }
            Ok(_) => {}
            Err(error) => return failed(error.into()),
        }
    }
    let read = conn
        .unchecked_transaction()
        .map_err(anyhow::Error::from)
        .and_then(|tx| document(&tx, &user.id, &BTreeSet::new()));
    // The answer is written without the connection, here and below.
    drop(conn);
    match read {
        Ok(document) => answer(StatusCode::OK, document),
        Err(error) => failed(error),
    }
}

async fn history(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    let Some(user) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let conn = state.store.read().await;
    let read = layouts(&conn, &user.id, now_ms());
    drop(conn);
    match read {
        // Names its account, so a page left open across an account switch can
        // tell these are not its layouts.
        Ok(layouts) => answer(
            StatusCode::OK,
            json!({ "userId": user.id, "history": layouts }),
        ),
        Err(error) => failed(error),
    }
}

async fn save(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    body: Bytes,
) -> Response {
    // Read and checked before the store is locked.
    let change = serde_json::from_slice::<Change>(&body)
        .map_err(|_| Refusal::Invalid("The tabs are not in the expected form"))
        .and_then(|change| change.check().map(|()| change));
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let change = match change {
        Ok(change) => change,
        Err(refusal) => return refusal.into_response(),
    };
    if change.user_id != user.id {
        return answer(
            StatusCode::FORBIDDEN,
            ApiError::new(
                "account_changed",
                "This browser is signed in to another account",
            ),
        );
    }
    let saved = apply(&conn, &user.id, change, now_ms());
    drop(conn);
    match saved {
        Ok(Saved::Current(document)) => answer(StatusCode::OK, document),
        Ok(Saved::Conflict(document)) => answer(StatusCode::CONFLICT, document),
        Ok(Saved::Refused(refusal)) => refusal.into_response(),
        Err(error) => failed(error),
    }
}

#[cfg(test)]
#[path = "workbench_tabs_tests.rs"]
mod tests;
