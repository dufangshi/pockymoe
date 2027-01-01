//! Deleting a thread in two steps (docs/harness-lifecycle.md, "Deleting a
//! thread"). One short transaction removes the thread row, its turns, search
//! documents and settings and leaves a durable job; the request answers then.
//! The job deletes the history in bounded batches, off the async workers, and
//! survives a restart. The same job removes the refs that the retired turn
//! checkpoints left behind, once (`worktrees::legacy_checkpoints`).
use super::*;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

/// The job of a deleted thread whose history may remain.
const JOB_PREFIX: &str = "thread-deletion:";
/// History rows per transaction: a few tens of milliseconds on a large
/// database, so other requests and the relay tunnel interleave.
const HISTORY_BATCH: usize = 500;
/// A failed job (a busy database, Git unavailable) is retried this often.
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
/// documents, not its history.
pub(crate) fn queue_thread_deletion(conn: &Connection, id: &str) -> Result<()> {
    let job = Job {
        requested_at: now_rfc3339(),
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
    for key in [
        super::usage_limit::hold_key(id),
        crate::interaction::template_prompt::key(id),
    ] {
        conn.execute("DELETE FROM kv WHERE key=?1", [key])?;
    }
    conn.execute(
        "DELETE FROM kv WHERE key=?1",
        [crate::interaction::remote::lineage_key(id)],
    )?;
    conn.execute(
        "DELETE FROM thread_pending_steers WHERE thread_id=?1",
        params![id],
    )?;
    // What the thread used stays in the statistics, as one line of deleted
    // conversations: tokens, model, times and price tier, no text. Deleting the
    // `threads` row removes its rows from the accounting table (a trigger from
    // migration 28), so they go back in afterwards.
    let spent = take_turn_accounting(conn, id)?;
    conn.execute("DELETE FROM thread_turns WHERE thread_id=?1", params![id])?;
    // Cascades to copy associations; triggers remove the
    // search documents. The history stays for the job.
    conn.execute("DELETE FROM threads WHERE id=?1", params![id])?;
    for turn in spent {
        conn.execute(
            "INSERT OR IGNORE INTO rewound_turn_accounting(id,thread_id,status,started_at,completed_at,model,token_usage_json,pricing_model_key,pricing_tier_key,origin)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            rusqlite::params_from_iter(turn),
        )?;
    }
    Ok(())
}

/// The accounting of the thread's own turns, rewound ones included. Turns a
/// fork copied belong to their source and are left out, which also keeps a
/// deleted thread out of the attachment lineage.
fn take_turn_accounting(conn: &Connection, id: &str) -> Result<Vec<Vec<rusqlite::types::Value>>> {
    let mut stmt = conn.prepare_cached(
        "SELECT a.id,a.thread_id,
                CASE WHEN a.status IN ('inProgress','recovering') THEN 'interrupted' ELSE a.status END,
                a.started_at,a.completed_at,a.model,a.token_usage_json,a.pricing_model_key,
                -- The thread's fast mode prices a turn without its own tier.
                COALESCE(a.pricing_tier_key, CASE WHEN t.fast_mode<>0 THEN 'fast' ELSE 'standard' END),
                a.origin
         FROM all_turn_accounting a JOIN threads t ON t.id=a.thread_id
         WHERE a.thread_id=?1 AND a.history_copy_of IS NULL",
    )?;
    let turns = stmt
        .query_map([id], |row| (0..10).map(|i| row.get(i)).collect())?
        .collect::<rusqlite::Result<_>>()?;
    Ok(turns)
}

impl Supervisor {
    /// The first step: the thread is gone from every list and route when this
    /// returns.
    pub(crate) fn begin_thread_deletion(&self, id: &str) -> Result<()> {
        let kept = off_worker(|| {
            self.db.with(|conn| {
                let tx = conn.unchecked_transaction()?;
                let has_children: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM threads WHERE parent_thread_id=?1 OR root_thread_id=?1)",
                    [id], |row| row.get(0),
                )?;
                let kept = if has_children {
                    super::workspace_delete::keep_lineages(&tx, &HashSet::from([id.to_owned()]))?
                } else {
                    Vec::new()
                };
                queue_thread_deletion(&tx, id)?;
                tx.commit()?;
                Ok(kept)
            })
        })?;
        self.notify_lineage_changes(kept);
        self.revoke_cli_thread_token(id);
        self.context_steps.remove(id);
        // Its quick asks went with it (ON DELETE CASCADE); stop their answers.
        self.quick_asks.cancel_thread(id);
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

    /// Finishes every queued deletion and the one-time checkpoint ref
    /// cleanup. Blocking; true when one failed.
    fn finish_thread_deletions(&self) -> bool {
        let Ok(ids) = self.pending_thread_deletions() else {
            return true;
        };
        let mut failed = false;
        if let Err(error) = self.finish_checkpoint_ref_cleanup() {
            tracing::warn!(%error, "checkpoint ref cleanup will be retried");
            failed = true;
        }
        for id in ids {
            if let Err(error) = self.finish_thread_deletion(&id) {
                tracing::warn!(%error, thread_id = id, "thread deletion will be retried");
                failed = true;
            }
        }
        failed
    }

    /// Deletes a queued thread's history. Blocking.
    pub(crate) fn finish_thread_deletion(&self, id: &str) -> Result<()> {
        let key = job_key(id);
        let Some(raw) = self.db.get_kv(&key)? else {
            return Ok(());
        };
        let mut job: Job = serde_json::from_str(&raw).unwrap_or_default();
        let result = self.finish_job(id);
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

    fn finish_job(&self, id: &str) -> Result<()> {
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
        Ok(())
    }
}
