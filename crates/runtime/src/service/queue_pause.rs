//! Messages a person queued behind a task wait for them when that task did not
//! finish (docs/execution-reliability.md, "Queued messages after a stop or a
//! failure"): what was written for its result should not run against half of it.
//! Work the Supervisor or another agent queued is not a person's to restart, so
//! it goes on as before.
use super::*;
use crate::interaction::coordination::interrupt_key;

pub(super) const STOPPED: &str = "stopped";
pub(super) const FAILED: &str = "failed";
pub(super) const LIMIT: &str = "limit";
/// The device lost the task: a crash, or a harness that went away.
pub(super) const INTERRUPTED: &str = "interrupted";

fn lost_key(turn: &str) -> String {
    format!("queue-lost:{turn}")
}

/// Notes when a turn's outcome became unknown. What is queued until then was
/// written for its result; what comes later is the next instruction.
pub(super) fn lost(conn: &Connection, turn: &str, now: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO kv(key,value) VALUES(?1,?2)",
        params![lost_key(turn), now],
    )?;
    Ok(())
}

/// The outcome of a lost turn is known: it did not finish.
pub(super) fn settle_lost(conn: &Connection, thread: &str, turn: &str, now: &str) -> Result<()> {
    if let Some(since) = conn
        .query_row("SELECT value FROM kv WHERE key=?1", [lost_key(turn)], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    {
        pause_before(conn, thread, turn, INTERRUPTED, now, Some(&since))?;
        forget_lost(conn, turn)?;
    }
    Ok(())
}

pub(super) fn forget_lost(conn: &Connection, turn: &str) -> Result<()> {
    conn.execute("DELETE FROM kv WHERE key=?1", [lost_key(turn)])?;
    Ok(())
}

/// The id that names every paused message of a thread in the queue routes.
pub const ALL_PAUSED: &str = "paused";

/// Pauses what a person queued before `turn` ended. Returns how many.
pub(super) fn pause(
    conn: &Connection,
    thread: &str,
    turn: &str,
    reason: &str,
    now: &str,
) -> Result<usize> {
    let stopped: Option<Value> = conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [interrupt_key(turn)],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|raw| serde_json::from_str(&raw).ok());
    // A Supervisor update stops and continues the same task by itself.
    if stopped.as_ref().is_some_and(|by| by["by"] == "restart") {
        return Ok(0);
    }
    // What was sent after Stop was pressed is the next instruction, not one
    // left over from the stopped task.
    let before = stopped
        .as_ref()
        .filter(|_| reason == STOPPED)
        .and_then(|by| by["at"].as_str());
    pause_before(conn, thread, turn, reason, now, before)
}

fn pause_before(
    conn: &Connection,
    thread: &str,
    turn: &str,
    reason: &str,
    now: &str,
    before: Option<&str>,
) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE thread_pending_steers
         SET delivery='paused', updated_at=?4,
             payload_json=json_set(payload_json,'$.paused',json_object('reason',?3,'at',?4,'turnId',?2))
         WHERE thread_id=?1 AND delivery='continuation' AND payload_json IS NOT NULL
           AND json_extract(payload_json,'$.afterRefusal') IS NULL
           AND (?5 IS NULL OR created_at<=?5)
           AND NOT EXISTS(SELECT 1 FROM kv WHERE key='cli:prompt-origin:'||thread_pending_steers.id)
           AND NOT EXISTS(SELECT 1 FROM automation_runs WHERE pending_id=thread_pending_steers.id)",
        params![thread, turn, reason, now, before],
    )?)
}

/// Puts paused messages back in the queue: one, or all (of one reason).
pub(super) fn release(
    conn: &Connection,
    thread: &str,
    only: Option<&str>,
    reason: Option<&str>,
    now: &str,
) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE thread_pending_steers
         SET delivery='continuation', turn_id='', updated_at=?4,
             payload_json=json_remove(payload_json,'$.paused')
         WHERE thread_id=?1 AND delivery='paused' AND (?2 IS NULL OR id=?2)
           AND (?3 IS NULL OR json_extract(payload_json,'$.paused.reason')=?3)",
        params![thread, only, reason, now],
    )?)
}

impl Supervisor {
    fn announce_queue(&self, thread: &str) -> Result<()> {
        self.notify_interaction();
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"pending_steer_updated","pendingSteers":self.load_steers(thread)?}),
        });
        Ok(())
    }

    /// Sends paused messages in order: `id`, or all of them for [`ALL_PAUSED`].
    pub async fn resume_paused_prompts(
        self: &Arc<Self>,
        thread: &str,
        id: &str,
    ) -> Result<ThreadDetailDto> {
        self.ensure_prompt_allowed(&self.get_thread(thread)?)?;
        let only = (id != ALL_PAUSED).then_some(id);
        let released = self
            .db
            .with(|conn| release(conn, thread, only, None, &now_rfc3339()))?;
        ensure!(released > 0, "Pending queued prompt was not found.");
        self.announce_queue(thread)?;
        self.dispatch_inbox(thread.into());
        self.thread_action_detail(thread).await
    }

    /// Withdraws every paused message.
    pub async fn clear_paused_prompts(&self, thread: &str) -> Result<ThreadDetailDto> {
        let ids = self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM thread_pending_steers WHERE thread_id=?1 AND delivery='paused'",
            )?;
            let ids = stmt
                .query_map([thread], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })?;
        for id in &ids {
            self.cancel_pending_steer(thread, id).await?;
        }
        self.thread_action_detail(thread).await
    }

    /// Marks what a person wrote when they refused a request: it answers the
    /// refusal, so it runs even when the refusal ends the task.
    pub(super) fn keep_after_refusal(&self, pending: &str) -> Result<()> {
        self.db.with(|conn| {
            conn.execute(
                "UPDATE thread_pending_steers SET payload_json=json_set(payload_json,'$.afterRefusal',json('true'))
                 WHERE id=?1 AND payload_json IS NOT NULL",
                [pending],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
#[path = "queue_pause_tests.rs"]
mod tests;
