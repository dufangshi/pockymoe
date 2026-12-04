//! Device-authenticated parent edges and workspace IDs only; no
//! conversation/model/file data. The workspace ID lets a workspace grant reach
//! the conversations in that workspace.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS relay_thread_lineage(device_id TEXT NOT NULL,thread_id TEXT NOT NULL,parent_thread_id TEXT,PRIMARY KEY(device_id,thread_id));CREATE INDEX IF NOT EXISTS relay_lineage_parent ON relay_thread_lineage(device_id,parent_thread_id);")?;
    let has_workspace = conn
        .prepare("PRAGMA table_info(relay_thread_lineage)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .flatten()
        .any(|column| column == "workspace_id");
    if !has_workspace {
        conn.execute(
            "ALTER TABLE relay_thread_lineage ADD COLUMN workspace_id TEXT",
            [],
        )?;
    }
    // Threads, agent threads and workspaces per device, written with each
    // snapshot so the admin console never counts the lineage table.
    if !table_exists(conn, "relay_devices") || !table_exists(conn, "relay_settings") {
        return Ok(());
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS relay_device_lineage_counts(
           device_id TEXT PRIMARY KEY REFERENCES relay_devices(id) ON DELETE CASCADE,
           threads INTEGER NOT NULL, agents INTEGER NOT NULL, workspaces INTEGER NOT NULL
         ) WITHOUT ROWID;",
    )?;
    if relay_setting(conn, "lineageCounts").is_none() {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO relay_device_lineage_counts(device_id,threads,agents,workspaces)
             SELECT device_id,COUNT(*),COUNT(parent_thread_id),COUNT(DISTINCT workspace_id)
             FROM relay_thread_lineage WHERE device_id IN (SELECT id FROM relay_devices) GROUP BY device_id",
            [],
        )?;
        tx.execute(
            "INSERT INTO relay_settings(key,value) VALUES ('lineageCounts','1')",
            [],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// The most threads a device reports, in one snapshot or in total.
const LIMIT: usize = 100_000;

/// One reported row, checked: a thread UUID, its parent's UUID and its
/// workspace ID. A full snapshot and an increment check rows alike.
fn row(value: &Value) -> Result<(&str, Option<&str>, Option<&str>)> {
    let id = value["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("invalid thread id"))?;
    Uuid::parse_str(id)?;
    let parent = value["parentThreadId"].as_str();
    if let Some(parent) = parent {
        Uuid::parse_str(parent)?;
    }
    let workspace = value["workspaceId"].as_str();
    if let Some(workspace) = workspace {
        anyhow::ensure!(
            !workspace.is_empty()
                && workspace.len() <= 256
                && !workspace.contains(['/', '?', '#', '%', '\\', '\n', '\r']),
            "invalid workspace id"
        );
    }
    Ok((id, parent, workspace))
}

pub(super) fn replace(conn: &Connection, device: &str, rows: &Value) -> Result<()> {
    let rows = rows
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("invalid lineage snapshot"))?;
    anyhow::ensure!(rows.len() <= LIMIT, "lineage snapshot is too large");
    let rows = rows.iter().map(row).collect::<Result<Vec<_>>>()?;
    let desired: std::collections::BTreeMap<_, _> = rows
        .iter()
        .map(|(id, parent, workspace)| (*id, (*parent, *workspace)))
        .collect();
    anyhow::ensure!(desired.len() == rows.len(), "duplicate thread id");
    let tx = conn.unchecked_transaction()?;
    let previous = {
        let mut stmt = tx.prepare_cached("SELECT thread_id,parent_thread_id,workspace_id FROM relay_thread_lineage WHERE device_id=?1")?;
        let rows = stmt
            .query_map([device], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ),
                ))
            })?
            .collect::<rusqlite::Result<std::collections::BTreeMap<_, _>>>()?;
        rows
    };
    for id in previous
        .keys()
        .filter(|id| !desired.contains_key(id.as_str()))
    {
        tx.prepare_cached("DELETE FROM relay_thread_lineage WHERE device_id=?1 AND thread_id=?2")?
            .execute(params![device, id])?;
    }
    for (id, (parent, workspace)) in desired {
        if previous.get(id).map(|(p, w)| (p.as_deref(), w.as_deref())) == Some((parent, workspace))
        {
            continue;
        }
        tx.prepare_cached("INSERT INTO relay_thread_lineage(device_id,thread_id,parent_thread_id,workspace_id) VALUES(?1,?2,?3,?4) ON CONFLICT(device_id,thread_id) DO UPDATE SET parent_thread_id=excluded.parent_thread_id,workspace_id=excluded.workspace_id")?.execute(params![device,id,parent,workspace])?;
    }
    let agents = rows
        .iter()
        .filter(|(_, parent, _)| parent.is_some())
        .count();
    let workspaces = rows
        .iter()
        .filter_map(|(_, _, workspace)| *workspace)
        .collect::<std::collections::HashSet<_>>()
        .len();
    store_counts(&tx, device, rows.len(), agents, workspaces)?;
    tx.commit()?;
    Ok(())
}

/// Applies a device's lineage increment (`threadLineageChanges`): rows to add
/// or replace (`upsert`, checked like a snapshot's) and thread IDs to remove
/// (`remove`). An ID appears once; the device's total stays within the
/// snapshot limit. All or nothing, like a snapshot; `lineage` changes the same
/// way once the transaction commits.
pub(super) fn apply_changes(
    conn: &Connection,
    lineage: &Lineage,
    device: &str,
    changes: &Value,
) -> Result<()> {
    let list = |key: &str| -> Result<&[Value]> {
        match changes.get(key) {
            None | Some(Value::Null) => Ok(&[]),
            Some(value) => value
                .as_array()
                .map(Vec::as_slice)
                .ok_or_else(|| anyhow::anyhow!("invalid lineage change")),
        }
    };
    let (upsert, remove) = (list("upsert")?, list("remove")?);
    anyhow::ensure!(
        upsert.len() + remove.len() <= LIMIT,
        "lineage change is too large"
    );
    let rows = upsert.iter().map(row).collect::<Result<Vec<_>>>()?;
    let removed = remove
        .iter()
        .map(|id| {
            let id = id
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("invalid thread id"))?;
            Uuid::parse_str(id)?;
            Ok(id)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut seen = std::collections::HashSet::new();
    anyhow::ensure!(
        rows.iter()
            .map(|(id, _, _)| *id)
            .chain(removed.iter().copied())
            .all(|id| seen.insert(id)),
        "duplicate thread id"
    );
    if seen.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for id in &removed {
        tx.prepare_cached("DELETE FROM relay_thread_lineage WHERE device_id=?1 AND thread_id=?2")?
            .execute(params![device, id])?;
    }
    for &(id, parent, workspace) in &rows {
        tx.prepare_cached(
            "INSERT INTO relay_thread_lineage(device_id,thread_id,parent_thread_id,workspace_id) VALUES(?1,?2,?3,?4)
             ON CONFLICT(device_id,thread_id) DO UPDATE SET parent_thread_id=excluded.parent_thread_id,workspace_id=excluded.workspace_id
             WHERE parent_thread_id IS NOT excluded.parent_thread_id OR workspace_id IS NOT excluded.workspace_id",
        )?
        .execute(params![device, id, parent, workspace])?;
    }
    let (threads, agents, workspaces): (i64, i64, i64) = tx.query_row(
        "SELECT COUNT(*),COUNT(parent_thread_id),COUNT(DISTINCT workspace_id) FROM relay_thread_lineage WHERE device_id=?1",
        [device],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    anyhow::ensure!(threads as usize <= LIMIT, "lineage is too large");
    store_counts(
        &tx,
        device,
        threads as usize,
        agents as usize,
        workspaces as usize,
    )?;
    tx.commit()?;
    lineage.apply(device, &rows, &removed);
    Ok(())
}

/// The admin console's per-device totals, written with the lineage they count.
fn store_counts(
    tx: &Connection,
    device: &str,
    threads: usize,
    agents: usize,
    workspaces: usize,
) -> Result<()> {
    if table_exists(tx, "relay_device_lineage_counts") {
        tx.execute(
        "INSERT INTO relay_device_lineage_counts(device_id,threads,agents,workspaces)
         SELECT ?1,?2,?3,?4 WHERE EXISTS(SELECT 1 FROM relay_devices WHERE id=?1)
         ON CONFLICT(device_id) DO UPDATE SET threads=excluded.threads,agents=excluded.agents,workspaces=excluded.workspaces WHERE threads<>excluded.threads OR agents<>excluded.agents OR workspaces<>excluded.workspaces",
        params![device, threads as i64, agents as i64, workspaces as i64],
    )?;
    }
    Ok(())
}

/// How far up a thread's ancestors a share, a thread grant or a workspace
/// reaches (the protocol's lineage rule).
const DEPTH: usize = 3;

/// A thread ID: a canonical (lowercase, hyphenated) UUID in 16 bytes, any other
/// text as it is, so a lookup matches exactly the rows SQL would.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Id {
    Uuid(uuid::Bytes),
    Text(Box<str>),
}

impl Id {
    fn of(id: &str) -> Self {
        match Uuid::try_parse(id) {
            Ok(uuid) if uuid.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == id => {
                Self::Uuid(*uuid.as_bytes())
            }
            _ => Self::Text(id.into()),
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Uuid(bytes) => Uuid::from_bytes(*bytes).hyphenated().to_string(),
            Self::Text(text) => text.to_string(),
        }
    }
}

struct Node {
    parent: Option<Id>,
    workspace: Option<Arc<str>>,
}

#[derive(Default)]
struct DeviceLineage {
    /// Raised on every change of this device's rows; a cached access decision
    /// for the device is valid only at the version it was computed at.
    version: u64,
    threads: HashMap<Id, Node>,
    /// Workspace IDs, each held once.
    names: std::collections::HashSet<Arc<str>>,
}

impl DeviceLineage {
    fn put(&mut self, id: &str, parent: Option<&str>, workspace: Option<&str>) {
        let workspace = workspace.map(|name| match self.names.get(name) {
            Some(name) => name.clone(),
            None => {
                let name: Arc<str> = name.into();
                self.names.insert(name.clone());
                name
            }
        });
        self.threads.insert(
            Id::of(id),
            Node {
                parent: parent.map(Id::of),
                workspace,
            },
        );
    }

    /// The thread itself (when `with_self` and known), then its parent, its
    /// grandparent and its great-grandparent, as far as they are recorded.
    fn chain(&self, thread: &str, with_self: bool) -> Vec<(Id, Option<&Node>)> {
        let start = Id::of(thread);
        let mut out = Vec::with_capacity(DEPTH + 1);
        let mut node = self.threads.get(&start);
        if with_self {
            out.push((start, node));
        }
        for _ in 0..DEPTH {
            let Some(parent) = node.and_then(|node| node.parent.clone()) else {
                break;
            };
            node = self.threads.get(&parent);
            out.push((parent, node));
        }
        out
    }
}

/// Every device's lineage in memory: device -> thread -> (parent, workspace).
/// Loaded once from `relay_thread_lineage` when the store opens, then changed
/// only by the two lineage write paths ([`replace`] through
/// [`Lineage::replace_json`], and [`apply_changes`]) after their transaction
/// commits, so authorization walks ancestors without SQLite.
#[derive(Default)]
pub(crate) struct Lineage {
    devices: std::sync::RwLock<HashMap<Box<str>, DeviceLineage>>,
    versions: AtomicU64,
}

impl Lineage {
    pub(crate) fn load(conn: &Connection) -> Result<Self> {
        let lineage = Self::default();
        {
            let mut devices = lineage.write();
            let mut stmt = conn.prepare(
                "SELECT device_id,thread_id,parent_thread_id,workspace_id FROM relay_thread_lineage",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let device: String = row.get(0)?;
                let id: String = row.get(1)?;
                let parent: Option<String> = row.get(2)?;
                let workspace: Option<String> = row.get(3)?;
                devices.entry(device.into_boxed_str()).or_default().put(
                    &id,
                    parent.as_deref(),
                    workspace.as_deref(),
                );
            }
            for device in devices.values_mut() {
                device.version = lineage.versions.fetch_add(1, Ordering::SeqCst) + 1;
            }
        }
        Ok(lineage)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, HashMap<Box<str>, DeviceLineage>> {
        self.devices.write().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, HashMap<Box<str>, DeviceLineage>> {
        self.devices.read().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, device: &str, apply: impl FnOnce(&mut DeviceLineage)) {
        let mut devices = self.write();
        let entry = devices.entry(device.into()).or_default();
        apply(entry);
        entry.version = self.versions.fetch_add(1, Ordering::SeqCst) + 1;
    }

    /// The device's rows become `rows`, a snapshot [`replace`] committed.
    pub(crate) fn replace_json(&self, device: &str, rows: &Value) -> Result<()> {
        let rows = rows
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("invalid lineage snapshot"))?
            .iter()
            .map(row)
            .collect::<Result<Vec<_>>>()?;
        self.change(device, |entry| {
            *entry = DeviceLineage::default();
            for (id, parent, workspace) in rows {
                entry.put(id, parent, workspace);
            }
        });
        Ok(())
    }

    fn apply(&self, device: &str, rows: &[(&str, Option<&str>, Option<&str>)], removed: &[&str]) {
        self.change(device, |entry| {
            for id in removed {
                entry.threads.remove(&Id::of(id));
            }
            for (id, parent, workspace) in rows {
                entry.put(id, *parent, *workspace);
            }
        });
    }

    /// Reads the whole table again, for a test that wrote lineage rows itself.
    #[cfg(test)]
    pub(crate) fn reload(&self, conn: &Connection) {
        let fresh = std::mem::take(&mut *Self::load(conn).unwrap().write());
        let mut devices = self.write();
        let gone: Vec<Box<str>> = devices
            .keys()
            .filter(|device| !fresh.contains_key(*device))
            .cloned()
            .collect();
        *devices = fresh;
        for device in gone {
            devices.insert(device, DeviceLineage::default());
        }
        for entry in devices.values_mut() {
            entry.version = self.versions.fetch_add(1, Ordering::SeqCst) + 1;
        }
    }

    /// The version of `device`'s rows (0 before the device ever reported).
    pub(crate) fn version(&self, device: &str) -> u64 {
        self.read().get(device).map_or(0, |entry| entry.version)
    }

    /// The thread's parent, grandparent and great-grandparent, nearest first.
    pub(crate) fn ancestors(&self, device: &str, thread: &str) -> Vec<String> {
        let devices = self.read();
        let Some(entry) = devices.get(device) else {
            return Vec::new();
        };
        entry
            .chain(thread, false)
            .into_iter()
            .map(|(id, _)| id.text())
            .collect()
    }

    /// Whether `target` is `parent` or one of its agent threads up to three
    /// levels down.
    pub(crate) fn contains(&self, device: &str, parent: &str, target: &str) -> bool {
        if parent == target {
            return true;
        }
        let parent = Id::of(parent);
        let devices = self.read();
        devices.get(device).is_some_and(|entry| {
            entry
                .chain(target, false)
                .iter()
                .any(|(id, _)| *id == parent)
        })
    }

    /// The workspaces of a thread and of its ancestors up to three levels,
    /// nearest first, as the device last reported them. Empty for unknown
    /// threads and for devices that do not report workspaces yet.
    pub(crate) fn workspaces(&self, device: &str, thread: &str) -> Vec<String> {
        let devices = self.read();
        let Some(entry) = devices.get(device) else {
            return Vec::new();
        };
        entry
            .chain(thread, true)
            .into_iter()
            .filter_map(|(_, node)| node.and_then(|node| node.workspace.as_deref()))
            .map(str::to_owned)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lineage table and its in-memory index side by side; every lookup
    /// checks that the index answers what SQL over the table answers.
    struct Fixture {
        conn: Connection,
        lineage: Lineage,
    }

    impl Fixture {
        fn new(conn: Connection) -> Self {
            ensure_schema(&conn).unwrap();
            let lineage = Lineage::load(&conn).unwrap();
            Self { conn, lineage }
        }

        fn replace(&self, device: &str, rows: &Value) -> Result<()> {
            replace(&self.conn, device, rows)?;
            self.lineage.replace_json(device, rows)
        }

        fn apply(&self, device: &str, changes: &Value) -> Result<()> {
            apply_changes(&self.conn, &self.lineage, device, changes)
        }

        fn contains(&self, device: &str, parent: &str, target: &str) -> bool {
            let indexed = self.lineage.contains(device, parent, target);
            assert_eq!(indexed, sql_contains(&self.conn, device, parent, target));
            indexed
        }

        fn workspaces(&self, device: &str, thread: &str) -> Vec<String> {
            let indexed = self.lineage.workspaces(device, thread);
            assert_eq!(indexed, sql_workspaces(&self.conn, device, thread));
            assert_eq!(
                self.lineage.ancestors(device, thread),
                sql_ancestors(&self.conn, device, thread)
            );
            // The index after a reload from the table answers the same.
            let reloaded = Lineage::load(&self.conn).unwrap();
            assert_eq!(reloaded.workspaces(device, thread), indexed);
            indexed
        }
    }

    // The SQL the relay used before the index, kept as the reference.
    fn sql_contains(conn: &Connection, device: &str, parent: &str, target: &str) -> bool {
        if parent == target {
            return true;
        }
        conn.query_row("WITH RECURSIVE ancestors(id,depth) AS (SELECT parent_thread_id,1 FROM relay_thread_lineage WHERE device_id=?1 AND thread_id=?2 UNION ALL SELECT t.parent_thread_id,a.depth+1 FROM relay_thread_lineage t JOIN ancestors a ON t.thread_id=a.id AND t.device_id=?1 WHERE a.depth<3) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?3)",params![device,target,parent],|r|r.get(0)).unwrap_or(false)
    }

    fn sql_ancestors(conn: &Connection, device: &str, thread: &str) -> Vec<String> {
        let mut stmt = conn.prepare("WITH RECURSIVE ancestors(id,depth) AS (SELECT parent_thread_id,1 FROM relay_thread_lineage WHERE device_id=?1 AND thread_id=?2 UNION ALL SELECT t.parent_thread_id,a.depth+1 FROM relay_thread_lineage t JOIN ancestors a ON t.thread_id=a.id AND t.device_id=?1 WHERE a.depth<3) SELECT id FROM ancestors WHERE id IS NOT NULL ORDER BY depth").unwrap();
        stmt.query_map(params![device, thread], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn sql_workspaces(conn: &Connection, device: &str, thread: &str) -> Vec<String> {
        let mut stmt = conn.prepare(
            "WITH RECURSIVE chain(id,depth) AS (SELECT ?2,0 UNION ALL SELECT l.parent_thread_id,c.depth+1 FROM relay_thread_lineage l JOIN chain c ON l.thread_id=c.id AND l.device_id=?1 WHERE c.depth<3 AND l.parent_thread_id IS NOT NULL)
             SELECT l.workspace_id FROM chain c JOIN relay_thread_lineage l ON l.device_id=?1 AND l.thread_id=c.id WHERE l.workspace_id IS NOT NULL ORDER BY c.depth",
        ).unwrap();
        stmt.query_map(params![device, thread], |row| row.get::<_, String>(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    #[test]
    fn lineage_writes_only_added_changed_and_removed_rows() {
        let f = Fixture::new(Connection::open_in_memory().unwrap());
        let c = &f.conn;
        let a = Uuid::new_v4().to_string();
        let b = Uuid::new_v4().to_string();
        let d = Uuid::new_v4().to_string();
        f.replace("device", &json!([{"id":a},{"id":b},{"id":d}]))
            .unwrap();
        let before = c.total_changes();
        f.replace("device", &json!([{"id":a},{"id":b,"parentThreadId":a}]))
            .unwrap();
        assert_eq!(
            c.total_changes() - before,
            2,
            "one update, one delete; retained root is untouched"
        );
        let before = c.total_changes();
        f.replace("device", &json!([{"id":b,"parentThreadId":a},{"id":a}]))
            .unwrap();
        assert_eq!(
            c.total_changes(),
            before,
            "order does not affect lineage rows"
        );
        assert!(f.replace("device", &json!([{"id":a},{"id":a}])).is_err());
        assert!(f.contains("device", &a, &b));
    }

    #[test]
    fn lineage_is_device_scoped_directional_and_replaced_atomically() {
        let f = Fixture::new(Connection::open_in_memory().unwrap());
        let root = Uuid::new_v4().to_string();
        let child = Uuid::new_v4().to_string();
        let grandchild = Uuid::new_v4().to_string();
        let other = Uuid::new_v4().to_string();
        f.replace("device",&json!([{"id":root},{"id":child,"parentThreadId":root},{"id":grandchild,"parentThreadId":child},{"id":other}])).unwrap();
        assert!(f.contains("device", &root, &child));
        assert!(f.contains("device", &root, &grandchild));
        assert!(!f.contains("device", &child, &root));
        assert!(!f.contains("device", &root, &other));
        assert!(!f.contains("another-device", &root, &child));
        let version = f.lineage.version("device");
        assert!(f.replace("device", &json!([{"id":"invalid"}])).is_err());
        assert_eq!(f.lineage.version("device"), version);
        assert!(f.contains("device", &root, &child));
        f.replace("device", &json!([{"id":root}])).unwrap();
        assert!(f.lineage.version("device") > version);
        assert!(!f.contains("device", &root, &child));
        assert_eq!(f.lineage.version("another-device"), 0);
    }

    fn counts(conn: &Connection) -> (i64, i64, i64) {
        conn.query_row(
            "SELECT threads,agents,workspaces FROM relay_device_lineage_counts WHERE device_id='device'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    }

    #[test]
    fn increments_add_and_remove_rows_and_keep_the_counts() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE relay_devices(id TEXT PRIMARY KEY);
             CREATE TABLE relay_settings(key TEXT PRIMARY KEY,value TEXT);
             INSERT INTO relay_devices VALUES ('device');",
        )
        .unwrap();
        let f = Fixture::new(conn);
        let conn = &f.conn;
        let [root, child, other, late] = [(); 4].map(|_| Uuid::new_v4().to_string());
        f.replace(
            "device",
            &json!([{"id":root,"workspaceId":"w1"},{"id":other,"workspaceId":"w2"}]),
        )
        .unwrap();
        assert_eq!(counts(conn), (2, 0, 2));
        // A new agent thread under the root, and the other thread deleted.
        let before = conn.total_changes();
        let version = f.lineage.version("device");
        f.apply(
            "device",
            &json!({"upsert":[{"id":child,"parentThreadId":root,"workspaceId":"w1"}],"remove":[other]}),
        )
        .unwrap();
        assert!(f.lineage.version("device") > version);
        assert_eq!(counts(conn), (2, 1, 1));
        assert!(f.contains("device", &root, &child));
        assert_eq!(f.workspaces("device", &child), ["w1", "w1"]);
        assert!(f.workspaces("device", &other).is_empty());
        assert_eq!(
            conn.total_changes() - before,
            3,
            "one insert, one delete, one count update"
        );
        // An unchanged row and an unknown removal write nothing.
        let before = conn.total_changes();
        f.apply(
            "device",
            &json!({"upsert":[{"id":root,"workspaceId":"w1"}],"remove":[late]}),
        )
        .unwrap();
        assert_eq!(conn.total_changes(), before);
        let version = f.lineage.version("device");
        f.apply("device", &json!({})).unwrap();
        // A bad row, a repeated ID or an ID both added and removed changes nothing.
        for bad in [
            json!({"upsert":[{"id":late},{"id":"not-a-uuid"}]}),
            json!({"upsert":[{"id":late,"workspaceId":"a/b"}]}),
            json!({"upsert":[{"id":late},{"id":late}]}),
            json!({"upsert":[{"id":late}],"remove":[late]}),
            json!({"remove":[root, 7]}),
            json!({"upsert":{"id":late}}),
        ] {
            assert!(f.apply("device", &bad).is_err(), "{bad}");
        }
        assert_eq!(f.lineage.version("device"), version);
        assert!(f.contains("device", &root, &child));
        assert!(f.workspaces("device", &late).is_empty());
        assert_eq!(counts(conn), (2, 1, 1));
        // A later full snapshot still replaces whatever increments left.
        f.replace("device", &json!([{"id":late}])).unwrap();
        assert!(!f.contains("device", &root, &child));
        assert_eq!(counts(conn), (1, 0, 0));
        // Increments are device-scoped.
        f.apply("another", &json!({"remove":[late]})).unwrap();
        assert_eq!(counts(conn), (1, 0, 0));
        assert!(f.workspaces("device", &late).is_empty());
    }

    #[test]
    fn workspaces_follow_the_thread_then_its_ancestors() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        // An older table gains the column once; a second run is a no-op.
        let f = Fixture::new(conn);
        let [root, child, grandchild, other] = [(); 4].map(|_| Uuid::new_v4().to_string());
        f.replace(
            "device",
            &json!([
                {"id":root,"workspaceId":"shared"},
                {"id":child,"parentThreadId":root,"workspaceId":"elsewhere"},
                {"id":grandchild,"parentThreadId":child},
                {"id":other,"workspaceId":"private"}
            ]),
        )
        .unwrap();
        assert_eq!(f.workspaces("device", &root), ["shared"]);
        assert_eq!(f.workspaces("device", &child), ["elsewhere", "shared"]);
        assert_eq!(f.workspaces("device", &grandchild), ["elsewhere", "shared"]);
        assert_eq!(f.workspaces("device", &other), ["private"]);
        assert!(f.workspaces("another-device", &root).is_empty());
        assert!(f
            .workspaces("device", &Uuid::new_v4().to_string())
            .is_empty());
        for bad in ["", "a/b", "a?b", "a%2fb"] {
            assert!(f
                .replace("device", &json!([{"id":root,"workspaceId":bad}]))
                .is_err());
        }
        assert_eq!(f.workspaces("device", &root), ["shared"]);
    }

    /// The index answers exactly what SQL answers: four levels deep, cycles,
    /// missing parents, and IDs in other spellings of the same UUID (which SQL
    /// compares as text, so they are different threads).
    #[test]
    fn the_index_matches_sql_on_deep_cyclic_and_odd_lineage() {
        let f = Fixture::new(Connection::open_in_memory().unwrap());
        let ids: Vec<String> = (0..7).map(|_| Uuid::new_v4().to_string()).collect();
        let upper = ids[0].to_uppercase();
        let missing = Uuid::new_v4().to_string();
        f.replace(
            "device",
            &json!([
                {"id":ids[0],"workspaceId":"w0"},
                {"id":ids[1],"parentThreadId":ids[0],"workspaceId":"w1"},
                {"id":ids[2],"parentThreadId":ids[1]},
                {"id":ids[3],"parentThreadId":ids[2],"workspaceId":"w3"},
                {"id":ids[4],"parentThreadId":ids[3],"workspaceId":"w4"},
                // A cycle, and a parent the device never reported.
                {"id":ids[5],"parentThreadId":ids[6],"workspaceId":"w5"},
                {"id":ids[6],"parentThreadId":ids[5]},
                {"id":upper,"parentThreadId":missing,"workspaceId":"upper"},
            ]),
        )
        .unwrap();
        // Rows a test or an older relay wrote without the checks.
        f.conn
            .execute_batch(
                "INSERT INTO relay_thread_lineage VALUES ('device','plain','parent','w');
                 INSERT INTO relay_thread_lineage VALUES ('device','parent',NULL,'p');",
            )
            .unwrap();
        let f = Fixture {
            lineage: Lineage::load(&f.conn).unwrap(),
            conn: f.conn,
        };
        let mut all: Vec<&str> = ids.iter().map(String::as_str).collect();
        all.extend([upper.as_str(), missing.as_str(), "plain", "parent", "nope"]);
        for thread in &all {
            f.workspaces("device", thread);
            for parent in &all {
                f.contains("device", parent, thread);
            }
        }
        assert!(!f.contains("device", &ids[0], &ids[4]), "four levels up");
        assert!(f.contains("device", &ids[1], &ids[4]));
        assert!(!f.contains("device", &ids[0], &upper));
        assert!(f.contains("device", "parent", "plain"));
        assert_eq!(f.workspaces("device", "plain"), ["w", "p"]);
    }
}
