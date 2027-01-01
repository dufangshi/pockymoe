//! What became of a message sent into a running turn, and the receipt its
//! sender gets (docs/thread-interaction.md, "What a correction's receipt says").
use crate::{
    actor::{SteerMode, SteerOutcome, Unconfirmed},
    Supervisor,
};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// A delivery as the history item of the message keeps it (`steering`).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Steering {
    #[serde(flatten)]
    pub outcome: SteerOutcome,
    /// An approval or question was open when the message was sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub awaiting_answer: bool,
}

/// A message that is in the turn it was sent to.
pub(crate) struct Delivered {
    pub turn_id: String,
    /// A `Steering`; null for a message an earlier version delivered.
    pub steering: Value,
}

pub(super) fn unconfirmed_key(pending: &str) -> String {
    format!("cli:steer-unconfirmed:{pending}")
}

/// Why it is not known whether the harness took this message, if so.
pub(crate) fn unconfirmed(conn: &Connection, pending: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [unconfirmed_key(pending)],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn record_unconfirmed(conn: &Connection, pending: &str, error: &str) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
        params![unconfirmed_key(pending), error],
    )?;
    Ok(())
}

pub(super) fn delivered(
    conn: &Connection,
    thread: &str,
    pending: &str,
) -> Result<Option<Delivered>> {
    let item = conn
        .query_row(
            "SELECT turn_id,json_extract(item_json,'$.steering') FROM thread_history_items
             WHERE thread_id=?1 AND item_id=?2 LIMIT 1",
            params![thread, format!("steer:{pending}")],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    if let Some((turn_id, steering)) = item {
        return Ok(Some(Delivered {
            turn_id,
            steering: steering
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or(Value::Null),
        }));
    }
    // A rewind removes the item; the submission still names its turn.
    Ok(conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [format!("cli:submission:turn:{pending}")],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|turn_id| Delivered {
            turn_id,
            steering: Value::Null,
        }))
}

fn note(steering: &Steering) -> Option<&'static str> {
    match steering.outcome.mode {
        SteerMode::Deferred => Some("The thread has an open approval or question. The harness holds this message and reads it in the same turn, after that is answered."),
        _ if steering.awaiting_answer => Some("The thread has an open approval or question, so it may read this only after that is answered."),
        SteerMode::Awakened => Some("The main agent was idle while its subagents work; this message woke it in the same turn."),
        SteerMode::ConcurrentPrompt => Some("Sent as a second prompt inside the same turn, which can end the step in progress early. The harness does not confirm it separately."),
        SteerMode::Continued => Some("The turn was only waiting for background tasks; this message continues it."),
        SteerMode::Injected if !steering.outcome.acknowledged => Some("Written to the harness, whose protocol does not confirm user input."),
        SteerMode::Injected => None,
    }
}

impl Supervisor {
    /// Delivers the message a `steer` receipt accepted and completes the
    /// receipt with what the harness reported. Other receipts stay as they
    /// are. A repeated request gets the first delivery's outcome: a delivered
    /// or unconfirmed message is never sent again.
    pub async fn settle_steer(&self, thread: &str, receipt: &mut Value) {
        if receipt["delivery"] != "steer" {
            return;
        }
        let Some(pending) = receipt["pendingSteerId"].as_str().map(str::to_owned) else {
            return;
        };
        match self.steer_pending(thread, &pending, true).await {
            Ok(delivered) => {
                receipt["delivery"] = json!("steered");
                if let Ok(steering) = serde_json::from_value::<Steering>(delivered.steering.clone())
                {
                    if let Some(note) = note(&steering) {
                        receipt["note"] = json!(note);
                    }
                    receipt["steering"] = delivered.steering;
                }
                receipt["steering"]["turnId"] = json!(delivered.turn_id);
            }
            // Withdrawn from the queue before this (repeated) request.
            Err(_) if matches!(self.find_pending_steer(thread, &pending), Ok(None)) => {
                receipt["delivery"] = json!("withdrawn");
                receipt["note"] = json!("This message was withdrawn before it was delivered. To send it again, use a new request ID.");
            }
            Err(error) => {
                // Kept as an explicitly held pending message; the background
                // continuation worker never runs it.
                let unknown = error.is::<Unconfirmed>();
                receipt["delivery"] = json!("held");
                receipt["error"] = json!(error.to_string());
                receipt["steering"] =
                    json!({"outcome": if unknown { "unknown" } else { "notDelivered" }});
                receipt["note"] = json!(if unknown {
                    "The harness may or may not have received this message. Read the thread's transcript before you send it again; it is not resent or turned into a later task, and repeating this request ID does not deliver it twice."
                } else {
                    "The message did not reach the running turn and will not run later. Check the thread's status, then send it again, or as a task for after the turn."
                });
            }
        }
    }
}
