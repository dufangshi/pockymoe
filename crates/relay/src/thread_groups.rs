//! Device-authenticated parent edges and workspace IDs only; no
//! conversation/model/file data. The workspace ID lets a workspace grant reach
//! the conversations in that workspace.
use super::*;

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
/// snapshot limit. All or nothing, like a snapshot.
pub(super) fn apply_changes(conn: &Connection, device: &str, changes: &Value) -> Result<()> {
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
    for id in removed {
        tx.prepare_cached("DELETE FROM relay_thread_lineage WHERE device_id=?1 AND thread_id=?2")?
            .execute(params![device, id])?;
    }
    for (id, parent, workspace) in rows {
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

pub(super) fn contains(conn: &Connection, device: &str, parent: &str, target: &str) -> bool {
    if parent == target {
        return true;
    }
    conn.query_row("WITH RECURSIVE ancestors(id,depth) AS (SELECT parent_thread_id,1 FROM relay_thread_lineage WHERE device_id=?1 AND thread_id=?2 UNION ALL SELECT t.parent_thread_id,a.depth+1 FROM relay_thread_lineage t JOIN ancestors a ON t.thread_id=a.id AND t.device_id=?1 WHERE a.depth<3) SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?3)",params![device,target,parent],|r|r.get(0)).unwrap_or(false)
}

/// The workspaces of a thread and of its ancestors up to three levels, nearest
/// first, as the device last reported them. Empty for unknown threads and for
/// devices that do not report workspaces yet.
pub(super) fn workspaces(conn: &Connection, device: &str, thread: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(
        "WITH RECURSIVE chain(id,depth) AS (SELECT ?2,0 UNION ALL SELECT l.parent_thread_id,c.depth+1 FROM relay_thread_lineage l JOIN chain c ON l.thread_id=c.id AND l.device_id=?1 WHERE c.depth<3 AND l.parent_thread_id IS NOT NULL)
         SELECT l.workspace_id FROM chain c JOIN relay_thread_lineage l ON l.device_id=?1 AND l.thread_id=c.id WHERE l.workspace_id IS NOT NULL ORDER BY c.depth",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![device, thread], |row| row.get::<_, String>(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lineage_writes_only_added_changed_and_removed_rows() {
        let c = Connection::open_in_memory().unwrap();
        ensure_schema(&c).unwrap();
        let a = Uuid::new_v4().to_string();
        let b = Uuid::new_v4().to_string();
        let d = Uuid::new_v4().to_string();
        replace(&c, "device", &json!([{"id":a},{"id":b},{"id":d}])).unwrap();
        let before = c.total_changes();
        replace(&c, "device", &json!([{"id":a},{"id":b,"parentThreadId":a}])).unwrap();
        assert_eq!(
            c.total_changes() - before,
            2,
            "one update, one delete; retained root is untouched"
        );
        let before = c.total_changes();
        replace(&c, "device", &json!([{"id":b,"parentThreadId":a},{"id":a}])).unwrap();
        assert_eq!(
            c.total_changes(),
            before,
            "order does not affect lineage rows"
        );
        assert!(replace(&c, "device", &json!([{"id":a},{"id":a}])).is_err());
    }

    #[test]
    fn lineage_is_device_scoped_directional_and_replaced_atomically() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let root = Uuid::new_v4().to_string();
        let child = Uuid::new_v4().to_string();
        let grandchild = Uuid::new_v4().to_string();
        let other = Uuid::new_v4().to_string();
        replace(&conn,"device",&json!([{"id":root},{"id":child,"parentThreadId":root},{"id":grandchild,"parentThreadId":child},{"id":other}])).unwrap();
        assert!(contains(&conn, "device", &root, &child));
        assert!(contains(&conn, "device", &root, &grandchild));
        assert!(!contains(&conn, "device", &child, &root));
        assert!(!contains(&conn, "device", &root, &other));
        assert!(!contains(&conn, "another-device", &root, &child));
        assert!(replace(&conn, "device", &json!([{"id":"invalid"}])).is_err());
        assert!(contains(&conn, "device", &root, &child));
        replace(&conn, "device", &json!([{"id":root}])).unwrap();
        assert!(!contains(&conn, "device", &root, &child));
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
        ensure_schema(&conn).unwrap();
        let [root, child, other, late] = [(); 4].map(|_| Uuid::new_v4().to_string());
        replace(
            &conn,
            "device",
            &json!([{"id":root,"workspaceId":"w1"},{"id":other,"workspaceId":"w2"}]),
        )
        .unwrap();
        assert_eq!(counts(&conn), (2, 0, 2));
        // A new agent thread under the root, and the other thread deleted.
        let before = conn.total_changes();
        apply_changes(
            &conn,
            "device",
            &json!({"upsert":[{"id":child,"parentThreadId":root,"workspaceId":"w1"}],"remove":[other]}),
        )
        .unwrap();
        assert_eq!(counts(&conn), (2, 1, 1));
        assert!(contains(&conn, "device", &root, &child));
        assert_eq!(workspaces(&conn, "device", &child), ["w1", "w1"]);
        assert!(workspaces(&conn, "device", &other).is_empty());
        assert_eq!(
            conn.total_changes() - before,
            3,
            "one insert, one delete, one count update"
        );
        // An unchanged row and an unknown removal write nothing.
        let before = conn.total_changes();
        apply_changes(
            &conn,
            "device",
            &json!({"upsert":[{"id":root,"workspaceId":"w1"}],"remove":[late]}),
        )
        .unwrap();
        assert_eq!(conn.total_changes(), before);
        apply_changes(&conn, "device", &json!({})).unwrap();
        // A bad row, a repeated ID or an ID both added and removed changes nothing.
        for bad in [
            json!({"upsert":[{"id":late},{"id":"not-a-uuid"}]}),
            json!({"upsert":[{"id":late,"workspaceId":"a/b"}]}),
            json!({"upsert":[{"id":late},{"id":late}]}),
            json!({"upsert":[{"id":late}],"remove":[late]}),
            json!({"remove":[root, 7]}),
            json!({"upsert":{"id":late}}),
        ] {
            assert!(apply_changes(&conn, "device", &bad).is_err(), "{bad}");
        }
        assert!(contains(&conn, "device", &root, &child));
        assert!(workspaces(&conn, "device", &late).is_empty());
        assert_eq!(counts(&conn), (2, 1, 1));
        // A later full snapshot still replaces whatever increments left.
        replace(&conn, "device", &json!([{"id":late}])).unwrap();
        assert!(!contains(&conn, "device", &root, &child));
        assert_eq!(counts(&conn), (1, 0, 0));
        // Increments are device-scoped.
        apply_changes(&conn, "another", &json!({"remove":[late]})).unwrap();
        assert_eq!(counts(&conn), (1, 0, 0));
    }

    #[test]
    fn workspaces_follow_the_thread_then_its_ancestors() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        // An older table gains the column once; a second run is a no-op.
        ensure_schema(&conn).unwrap();
        let [root, child, grandchild, other] = [(); 4].map(|_| Uuid::new_v4().to_string());
        replace(
            &conn,
            "device",
            &json!([
                {"id":root,"workspaceId":"shared"},
                {"id":child,"parentThreadId":root,"workspaceId":"elsewhere"},
                {"id":grandchild,"parentThreadId":child},
                {"id":other,"workspaceId":"private"}
            ]),
        )
        .unwrap();
        assert_eq!(workspaces(&conn, "device", &root), ["shared"]);
        assert_eq!(workspaces(&conn, "device", &child), ["elsewhere", "shared"]);
        assert_eq!(
            workspaces(&conn, "device", &grandchild),
            ["elsewhere", "shared"]
        );
        assert_eq!(workspaces(&conn, "device", &other), ["private"]);
        assert!(workspaces(&conn, "another-device", &root).is_empty());
        assert!(workspaces(&conn, "device", &Uuid::new_v4().to_string()).is_empty());
        for bad in ["", "a/b", "a?b", "a%2fb"] {
            assert!(replace(&conn, "device", &json!([{"id":root,"workspaceId":bad}])).is_err());
        }
        assert_eq!(workspaces(&conn, "device", &root), ["shared"]);
    }
}
