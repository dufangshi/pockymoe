//! When the owner last opened a workspace (`lastOpenedAt`,
//! docs/workspaces.md#created-and-last-opened).
//!
//! A workspace counts as opened when the owner's page opens its thread list
//! (`POST /api/workspaces/{id}/open`) or displays one of its threads (the
//! page's `thread.view`). Agent activity, CLI reads and share recipients do
//! not count. Writes are throttled per workspace: a page that keeps a thread
//! open, switches tabs or reconnects writes at most once a minute.

use super::*;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A workspace opened again within this interval keeps its recorded time.
pub(crate) const OPEN_MARK_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct WorkspaceOpens {
    marked: Mutex<HashMap<String, Instant>>,
}

impl WorkspaceOpens {
    /// The workspaces among `ids` not marked within the interval; marks them.
    fn due(&self, ids: impl IntoIterator<Item = String>, now: Instant) -> Vec<String> {
        let mut marked = self.marked.lock().unwrap();
        marked.retain(|_, at| now.duration_since(*at) < OPEN_MARK_INTERVAL);
        ids.into_iter()
            .filter(|id| {
                if marked.contains_key(id) {
                    return false;
                }
                marked.insert(id.clone(), now);
                true
            })
            .collect()
    }
}

/// The stored time, or none when it only repeats the creation time: before
/// opens were recorded, a new workspace stored its creation time here.
pub(crate) fn recorded_open(created_at: &str, last_opened_at: Option<String>) -> Option<String> {
    last_opened_at.filter(|opened| opened != created_at)
}

impl Supervisor {
    /// The owner opened this workspace's thread list.
    pub fn open_workspace(&self, id: &str) -> Result<WorkspaceDto> {
        let workspace = self.get_workspace(id)?;
        self.mark_workspaces_opened(vec![workspace.id])?;
        self.get_workspace(id)
    }

    /// The owner's page displays these threads: their workspaces were opened.
    pub fn note_threads_opened(&self, thread_ids: &[String]) -> Result<()> {
        let ids: Vec<&String> = thread_ids
            .iter()
            .take(MAX_VIEWED_THREADS)
            .filter(|id| !id.is_empty())
            .collect();
        if ids.is_empty() {
            return Ok(());
        }
        let workspaces = self.db.with(|conn| {
            let placeholders = vec!["?"; ids.len()].join(",");
            let mut stmt = conn.prepare(&format!(
                "SELECT DISTINCT workspace_id FROM threads WHERE id IN ({placeholders})"
            ))?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(ids.iter()), |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        self.mark_workspaces_opened(workspaces)
    }

    fn mark_workspaces_opened(&self, workspaces: Vec<String>) -> Result<()> {
        let due = self.workspace_opens.due(workspaces, Instant::now());
        if due.is_empty() {
            return Ok(());
        }
        let now = now_rfc3339();
        self.db.with(|conn| {
            let mut stmt = conn.prepare("UPDATE workspaces SET last_opened_at=?1 WHERE id=?2")?;
            for id in &due {
                stmt.execute(params![now, id])?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fixture() -> (tempfile::TempDir, Supervisor, WorkspaceDto, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::from_env().unwrap();
        config.database_url = dir.path().join("opens.sqlite");
        config.workspace_root = dir.path().to_owned();
        config.relay_server_url = None;
        config.relay_agent_token = None;
        config.fake_runtime = true;
        let db = Database::open(&config.database_url).unwrap();
        let s = Supervisor::new(
            config,
            db,
            vec![Arc::new(crate::fake::FakeRuntime::new(Provider::Codex))],
        );
        let ws = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into()),
                git_url: None,
                label: None,
            })
            .unwrap();
        let thread = s
            .create_thread(CreateThreadInput {
                workspace_id: ws.id.clone(),
                title: None,
                provider: Some(Provider::Codex),
                agent_id: None,
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        (dir, s, ws, thread.id)
    }

    fn stored(s: &Supervisor, id: &str) -> Option<String> {
        s.db.with(|c| {
            Ok(c.query_row(
                "SELECT last_opened_at FROM workspaces WHERE id=?1",
                params![id],
                |row| row.get(0),
            )?)
        })
        .unwrap()
    }

    fn set_stored(s: &Supervisor, id: &str, value: &str) {
        s.db.with(|c| {
            c.execute(
                "UPDATE workspaces SET last_opened_at=?1 WHERE id=?2",
                params![value, id],
            )?;
            Ok(())
        })
        .unwrap();
    }

    #[tokio::test]
    async fn a_new_workspace_is_not_opened_and_creating_a_thread_does_not_open_it() {
        let (_dir, s, ws, _thread) = fixture().await;
        assert_eq!(ws.last_opened_at, None);
        assert_eq!(s.get_workspace(&ws.id).unwrap().last_opened_at, None);
    }

    #[tokio::test]
    async fn displaying_a_thread_opens_its_workspace_at_most_once_a_minute() {
        let (_dir, s, ws, thread) = fixture().await;
        s.note_threads_opened(&[thread.clone(), "missing".into()])
            .unwrap();
        let first = s.get_workspace(&ws.id).unwrap().last_opened_at.unwrap();
        set_stored(&s, &ws.id, "2020-01-01T00:00:00.000Z");
        // Within the interval the page reconnecting or switching tabs writes nothing.
        s.note_threads_opened(std::slice::from_ref(&thread))
            .unwrap();
        assert_eq!(
            stored(&s, &ws.id).as_deref(),
            Some("2020-01-01T00:00:00.000Z")
        );
        // After it, the next view writes again.
        s.workspace_opens.marked.lock().unwrap().clear();
        s.note_threads_opened(&[thread]).unwrap();
        assert!(stored(&s, &ws.id).unwrap() >= first);
    }

    #[tokio::test]
    async fn opening_the_workspace_records_it_and_shares_the_throttle() {
        let (_dir, s, ws, thread) = fixture().await;
        let opened = s.open_workspace(&ws.id).unwrap();
        assert!(opened.last_opened_at.is_some());
        set_stored(&s, &ws.id, "2020-01-01T00:00:00.000Z");
        s.note_threads_opened(&[thread]).unwrap();
        assert_eq!(
            stored(&s, &ws.id).as_deref(),
            Some("2020-01-01T00:00:00.000Z")
        );
        assert!(s.open_workspace("missing").is_err());
    }

    #[tokio::test]
    async fn a_stored_creation_time_reads_as_not_opened() {
        let (_dir, s, ws, _thread) = fixture().await;
        set_stored(&s, &ws.id, &ws.created_at);
        assert_eq!(s.get_workspace(&ws.id).unwrap().last_opened_at, None);
    }

    #[test]
    fn the_throttle_forgets_old_marks() {
        let opens = WorkspaceOpens::default();
        let start = Instant::now();
        assert_eq!(
            opens.due(["a".to_string(), "a".to_string()], start),
            vec!["a"]
        );
        assert!(opens
            .due(["a".to_string()], start + Duration::from_secs(59))
            .is_empty());
        assert_eq!(
            opens.due(["a".to_string()], start + OPEN_MARK_INTERVAL),
            vec!["a"]
        );
    }
}
