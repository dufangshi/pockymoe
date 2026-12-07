//! Deleting a thread in two steps (docs/harness-lifecycle.md, "Deleting a
//! thread"). One short transaction removes the thread row, its turns, search
//! documents and settings and leaves a durable job; the request answers then.
//! The job deletes the history in bounded batches and the checkpoint refs with
//! one Git transaction per repository, off the async workers, and survives a
//! restart. A large thread used to take minutes on one async worker (one Git
//! process per checkpoint row) and stalled the relay tunnel with it.
use super::*;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// The job of a deleted thread whose history or refs may remain.
const JOB_PREFIX: &str = "thread-deletion:";
/// History rows per transaction: a few tens of milliseconds on a large
/// database, so other requests and the relay tunnel interleave.
const HISTORY_BATCH: usize = 500;
/// A failed job (Git unavailable, a locked ref) is retried this often.
const RETRY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(600);

#[derive(Default)]
pub(crate) struct ThreadDeletions {
    started: AtomicBool,
    wake: Arc<tokio::sync::Notify>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Job {
    requested_at: String,
    /// Git directories that may hold `refs/pockymoe/checkpoints/THREAD/`.
    #[serde(default)]
    git_dirs: Vec<String>,
    /// Set when a checkpointed copy had no stored row: its repository is found
    /// by scanning this workspace.
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    last_error: Option<String>,
}

fn job_key(id: &str) -> String {
    format!("{JOB_PREFIX}{id}")
}

/// Runs blocking work without holding up the other tasks of this async worker
/// (including a task it just woke, which no other worker may take).
pub(crate) fn off_worker<T>(work: impl FnOnce() -> T) -> T {
    match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(work),
        _ => work(),
    }
}

/// Removes everything that makes the thread visible, in the caller's
/// transaction, and queues the rest. Bounded by the thread's turns and search
/// documents, not its history or checkpoints.
pub(crate) fn queue_thread_deletion(
    conn: &Connection,
    id: &str,
    workspace: Option<&str>,
) -> Result<()> {
    let (git_dirs, unregistered) =
        crate::worktrees::checkpoints::thread_ref_repositories(conn, id)?;
    let job = Job {
        requested_at: now_rfc3339(),
        git_dirs,
        workspace: unregistered.then(|| workspace.map(str::to_owned)).flatten(),
        attempts: 0,
        last_error: None,
    };
    conn.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![job_key(id), serde_json::to_string(&job)?],
    )?;
    conn.execute(
        "DELETE FROM kv WHERE substr(key,1,length(?1))=?1",
        [format!("thread:{id}:plugin:")],
    )?;
    for kind in ["contract", "role", "pending"] {
        conn.execute(
            "DELETE FROM kv WHERE key=?1",
            [format!("handoff:{kind}:{id}")],
        )?;
    }
    conn.execute(
        "DELETE FROM thread_pending_steers WHERE thread_id=?1",
        params![id],
    )?;
    conn.execute("DELETE FROM thread_turns WHERE thread_id=?1", params![id])?;
    // Cascades to checkpoints and copy associations; triggers remove the
    // search documents. The history stays for the job.
    conn.execute("DELETE FROM threads WHERE id=?1", params![id])?;
    Ok(())
}

impl Supervisor {
    /// The first step: the thread is gone from every list and route when this
    /// returns.
    pub(crate) fn begin_thread_deletion(&self, id: &str) -> Result<()> {
        let workspace = self
            .get_thread(id)
            .ok()
            .and_then(|thread| self.get_workspace(&thread.workspace_id).ok())
            .map(|workspace| workspace.abs_path);
        off_worker(|| {
            self.db.with(|conn| {
                let tx = conn.unchecked_transaction()?;
                queue_thread_deletion(&tx, id, workspace.as_deref())?;
                tx.commit()?;
                Ok(())
            })
        })?;
        self.context_steps.remove(id);
        Ok(())
    }

    /// Hands queued work to the background job, or does it now when no job
    /// runs (tests and embedders that start no workers).
    pub(crate) fn continue_thread_deletion(&self, id: &str) {
        if self.thread_deletions.started.load(Ordering::SeqCst) {
            self.thread_deletions.wake.notify_one();
        } else if let Err(error) = off_worker(|| self.finish_thread_deletion(id)) {
            tracing::warn!(%error, thread_id = id, "thread deletion left work for later");
        }
    }

    /// Starts the background job and resumes deletions a restart interrupted.
    pub fn spawn_thread_deletions(self: &Arc<Self>) {
        if self.thread_deletions.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let Some(state) = weak.upgrade() else { break };
                let worker = state.clone();
                let failed = tokio::task::spawn_blocking(move || worker.finish_thread_deletions())
                    .await
                    .unwrap_or(true);
                let wait = if failed {
                    RETRY_INTERVAL
                } else {
                    // Woken by a new deletion; the timeout only re-checks.
                    RETRY_INTERVAL * 6
                };
                // A deletion stores a permit, so one that lands before this
                // wait still wakes it; the weak handle lets the Supervisor drop.
                let wake = state.thread_deletions.wake.clone();
                drop(state);
                let _ = tokio::time::timeout(wait, wake.notified()).await;
            }
        });
    }

    /// Ids of deletions not finished yet.
    pub(crate) fn pending_thread_deletions(&self) -> Result<Vec<String>> {
        self.db.with(|conn| {
            let mut stmt = conn.prepare("SELECT key FROM kv WHERE key GLOB ?1 ORDER BY key")?;
            let ids = stmt
                .query_map([format!("{JOB_PREFIX}*")], |r| r.get::<_, String>(0))?
                .filter_map(|key| key.ok()?.strip_prefix(JOB_PREFIX).map(str::to_owned))
                .collect();
            Ok(ids)
        })
    }

    /// Finishes every queued deletion. Blocking; true when one failed.
    fn finish_thread_deletions(&self) -> bool {
        let Ok(ids) = self.pending_thread_deletions() else {
            return true;
        };
        let mut failed = false;
        for id in ids {
            if let Err(error) = self.finish_thread_deletion(&id) {
                tracing::warn!(%error, thread_id = id, "thread deletion will be retried");
                failed = true;
            }
        }
        failed
    }

    /// Deletes a queued thread's history and checkpoint refs. Blocking.
    pub(crate) fn finish_thread_deletion(&self, id: &str) -> Result<()> {
        let key = job_key(id);
        let Some(raw) = self.db.get_kv(&key)? else {
            return Ok(());
        };
        let mut job: Job = serde_json::from_str(&raw).unwrap_or_default();
        let result = self.finish_job(id, &job);
        match &result {
            Ok(()) => {
                self.db.with(|conn| {
                    conn.execute("DELETE FROM kv WHERE key=?1", [&key])?;
                    Ok(())
                })?;
            }
            Err(error) => {
                job.attempts = job.attempts.saturating_add(1);
                job.last_error = Some(error.to_string());
                let value = serde_json::to_string(&job)?;
                self.db.with(|conn| {
                    conn.execute("UPDATE kv SET value=?2 WHERE key=?1", params![key, value])?;
                    Ok(())
                })?;
            }
        }
        result
    }

    fn finish_job(&self, id: &str, job: &Job) -> Result<()> {
        // Thread ids are random; should one come back anyway, leave its rows.
        let back: bool = self.db.with(|conn| {
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
                [id],
                |r| r.get(0),
            )?)
        })?;
        if back {
            tracing::warn!(
                thread_id = id,
                "deleted thread id is in use again; leaving its rows"
            );
            return Ok(());
        }
        loop {
            let deleted = self.db.with(|conn| {
                let tx = conn.unchecked_transaction()?;
                let deleted = tx.execute(
                    "DELETE FROM thread_history_items WHERE rowid IN
                       (SELECT rowid FROM thread_history_items WHERE thread_id=?1 LIMIT ?2)",
                    params![id, HISTORY_BATCH as i64],
                )?;
                tx.commit()?;
                Ok(deleted)
            })?;
            if deleted < HISTORY_BATCH {
                break;
            }
        }
        let mut dirs = job.git_dirs.clone();
        if let Some(workspace) = &job.workspace {
            dirs.extend(crate::worktrees::checkpoints::workspace_repositories(
                Path::new(workspace),
            ));
            dirs.sort();
            dirs.dedup();
        }
        for dir in dirs {
            let dir = Path::new(&dir);
            if dir.is_dir() {
                crate::worktrees::checkpoints::delete_thread_refs(dir, id)
                    .with_context(|| format!("delete checkpoint refs in {}", dir.display()))?;
            }
        }
        Ok(())
    }
}
