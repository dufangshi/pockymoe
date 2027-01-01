//! Questions a running parent hears without having asked for them: its own
//! delegates are blocked in `thread ask`, it is busy, and neither a command it
//! waits in nor a wake it registered will tell it
//! (docs/thread-interaction.md, "Notices a running parent gets").
//!
//! Only `thread ask` of a direct child counts, never a word in a message. The
//! text goes in only where `AgentRuntime::notice_slot` says it disturbs
//! nothing; anywhere else the question waits for the parent's next wait or for
//! the end of its turn. Each question is put into a prompt at most once: when
//! it is unknown whether the harness took it, it is not sent again.
use super::{
    agents::clip,
    ask,
    digest::{excerpt, one_line, MAX_ITEMS},
    inbox,
};
use crate::{actor::NoticeInsertion, service::peer_work::WAKE_NOTE, Supervisor};
use anyhow::Result;
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope, ThreadHistoryItemDto};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};
use uuid::Uuid;

/// Adapters end earlier; this bounds the worker whatever they do.
const INSERT_WITHIN: Duration = Duration::from_secs(8);
const HEADER: &str = "[Pockymoe wake: your delegates are waiting for your answer]\n";

/// The command that answers question `id` of `thread` (its name or id).
pub(super) fn answer_command(thread: &str, id: &str) -> String {
    format!("pockymoe thread send {thread} --in-reply-to {id} \"...\"")
}

/// A question whose recipient is busy.
pub(super) struct Waiting {
    pub recipient: String,
    pub asker: String,
    pub question: String,
    /// When it was asked.
    pub since: String,
}

fn spacing_key(recipient: &str) -> String {
    format!("cli:notice-at:{recipient}")
}

fn age(stamp: &str) -> Duration {
    chrono::DateTime::parse_from_rfc3339(stamp)
        .ok()
        .and_then(|at| {
            (chrono::Utc::now() - at.with_timezone(&chrono::Utc))
                .to_std()
                .ok()
        })
        .unwrap_or_default()
}

fn sooner(a: Option<Duration>, b: Duration) -> Option<Duration> {
    Some(a.map_or(b, |a| a.min(b)))
}

/// Questions whose delivery can no longer be proved: shown as far as every
/// other path is concerned, and named as doubtful in the next digest.
pub(super) fn uncertain(conn: &Connection, recipient: &str, ids: &[String]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for id in ids {
        tx.execute(
            "UPDATE kv SET value=json_set(value,'$.noticeUncertain',json('true'),
                '$.promptedAt',COALESCE(json_extract(value,'$.promptedAt'),?2)) WHERE key=?1",
            params![format!("cli:inbox:{recipient}:{id}"), now_rfc3339()],
        )?;
        tx.execute(
            "DELETE FROM kv WHERE key=?1",
            [format!("cli:ask:{recipient}:{id}")],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// What one notice says.
struct Claim {
    ids: Vec<String>,
    text: String,
    at: String,
}

impl Supervisor {
    /// Gives each busy recipient the questions its direct children are blocked
    /// on, as one notice. Returns when to look again at those that must wait.
    pub(super) async fn insert_notices(&self, busy: Vec<Waiting>) -> Result<Option<Duration>> {
        let mut recipients: BTreeMap<String, Vec<Waiting>> = BTreeMap::new();
        for waiting in busy {
            recipients
                .entry(waiting.recipient.clone())
                .or_default()
                .push(waiting);
        }
        let mut recheck = None;
        for (recipient, questions) in recipients {
            match self.insert_notice(&recipient, questions).await {
                Ok(Some(due)) => recheck = sooner(recheck, due),
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, thread_id = %recipient, "question notice failed");
                    recheck = sooner(recheck, self.interaction.timers().notice_recheck);
                }
            }
        }
        Ok(recheck)
    }

    async fn insert_notice(
        &self,
        recipient: &str,
        mut questions: Vec<Waiting>,
    ) -> Result<Option<Duration>> {
        let timers = self.interaction.timers();
        let now = now_rfc3339();
        let last: Option<String> = self.db.with(|c| {
            let mut eligible = Vec::new();
            for question in questions.drain(..) {
                if self.notice_due(c, &question, &now)? {
                    eligible.push(question);
                }
            }
            questions = eligible;
            Ok(c.query_row(
                "SELECT value FROM kv WHERE key=?1",
                [spacing_key(recipient)],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let Some(oldest) = questions.iter().map(|q| age(&q.since)).max() else {
            return Ok(None);
        };
        // Several delegates started together tend to ask together.
        let gathering = timers.notice_gather.saturating_sub(oldest);
        let spacing = last
            .map(|last| timers.notice_spacing.saturating_sub(age(&last)))
            .unwrap_or_default();
        let wait = gathering.max(spacing);
        if !wait.is_zero() {
            return Ok(Some(wait));
        }
        let later = Ok(Some(timers.notice_recheck));
        let thread = self.get_thread(recipient)?;
        let Some(session) = thread.provider_session_id.clone() else {
            return later;
        };
        if thread.closed_at.is_some()
            || thread.status != "running"
            || self.ensure_prompt_allowed(&thread).is_err()
        {
            return later;
        }
        let runtime = self.runtime(thread.provider)?;
        // The owner is being asked something in this turn: that comes first.
        if !runtime.pending_requests(recipient).await.is_empty() {
            return later;
        }
        let Some(turn) = self.live_turn(recipient).await else {
            return later;
        };
        let Some(slot) = runtime.notice_slot(&session, &turn).await else {
            return later;
        };
        // The slot names the harness's turn; it is this turn's only if this
        // turn is still the one that runs.
        if self.live_turn(recipient).await.as_deref() != Some(turn.as_str()) {
            return later;
        }
        let Some(claim) = self.claim_notice(&questions)? else {
            return Ok(None);
        };
        let inserted = tokio::time::timeout(
            INSERT_WITHIN,
            runtime.insert_notice(&session, &slot, &claim.text),
        )
        .await
        .unwrap_or_else(|_| NoticeInsertion::Uncertain("the harness did not answer".into()));
        match inserted {
            NoticeInsertion::Inserted => {
                self.record_notice(recipient, &turn, &claim)?;
                // More than one notice carries: the rest follows after the pause.
                Ok((questions.len() > claim.ids.len()).then_some(timers.notice_spacing))
            }
            NoticeInsertion::Refused(reason) => {
                tracing::info!(%reason, thread_id = %recipient, "question notice not taken");
                self.release_notice(recipient, &claim)?;
                later
            }
            NoticeInsertion::Uncertain(reason) => {
                tracing::warn!(%reason, thread_id = %recipient, "question notice unconfirmed");
                self.db.with(|c| uncertain(c, recipient, &claim.ids))?;
                Ok(None)
            }
        }
    }

    async fn live_turn(&self, thread: &str) -> Option<String> {
        self.live
            .lock()
            .await
            .get(thread)
            .map(|live| live.turn_id.clone())
    }

    /// Whether a notice should tell `question`'s recipient about it: a direct
    /// child is blocked on it now, nothing showed it yet and nothing else will.
    fn notice_due(&self, c: &Connection, question: &Waiting, now: &str) -> Result<bool> {
        let blocked: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads t WHERE t.id=?1 AND t.parent_thread_id=?2
               AND t.closed_at IS NULL
               AND EXISTS(SELECT 1 FROM thread_turns r WHERE r.thread_id=t.id AND r.status='inProgress'))",
            params![question.asker, question.recipient],
            |r| r.get(0),
        )?;
        let Ok(mail) = inbox::get(c, &question.recipient, &question.question) else {
            return Ok(false);
        };
        let blocked = match mail["fromDeviceId"].as_str() {
            None => blocked,
            Some(device) => {
                let Some(member) = super::remote::member(c, &question.asker)? else {
                    return Ok(false);
                };
                member.active_child_of(device, &question.recipient)
                    && matches!(
                        super::remote::member_label(c, &question.asker)?
                            .1
                            .as_deref(),
                        Some("running" | "blocked")
                    )
            }
        };
        if !blocked
            || !ask::asking(c, &question.asker, &question.question)?
                .is_some_and(|asked| asked.is_open(now) && asked.to == question.recipient)
            || ask::wake_covers(c, &question.recipient, &question.asker)?
        {
            return Ok(false);
        }
        Ok(mail["acknowledgedAt"].is_null()
            && !inbox::was_shown(&mail)
            && !self
                .interaction
                .wait_covers_mail(&question.recipient, &mail))
    }

    /// Takes the questions for one notice: checked once more and marked in one
    /// transaction, before anything is written to the harness.
    fn claim_notice(&self, questions: &[Waiting]) -> Result<Option<Claim>> {
        let now = now_rfc3339();
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let mut ordered: Vec<&Waiting> = questions.iter().collect();
            ordered.sort_by(|a, b| a.since.cmp(&b.since));
            let mut ids = Vec::new();
            let mut blocks = Vec::new();
            for question in ordered {
                if ids.len() == MAX_ITEMS {
                    break;
                }
                if !self.notice_due(&tx, question, &now)? {
                    continue;
                }
                let mail = inbox::get(&tx, &question.recipient, &question.question)?;
                let name: Option<String> = tx
                    .query_row(
                        "SELECT agent_name FROM threads WHERE id=?1",
                        [&question.asker],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                blocks.push(block(question, name.as_deref(), &mail));
                ids.push(question.question.clone());
                tx.execute(
                    "UPDATE kv SET value=json_set(value,'$.inserting',?2) WHERE key=?1",
                    params![
                        format!("cli:ask:{}:{}", question.recipient, question.question),
                        now
                    ],
                )?;
            }
            let Some(first) = questions.first().filter(|_| !ids.is_empty()) else {
                return Ok(None);
            };
            inbox::mark_prompted(&tx, &first.recipient, &ids, &now)?;
            tx.commit()?;
            Ok(Some(Claim {
                text: format!(
                    "{HEADER}{WAKE_NOTE}{}\n\nAnswer when you reach a point where you can decide, then go on with your work. They wait until you answer or their time runs out.",
                    blocks.join("\n")
                ),
                ids,
                at: now,
            }))
        })
    }

    fn release_notice(&self, recipient: &str, claim: &Claim) -> Result<()> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            for id in &claim.ids {
                tx.execute(
                    "UPDATE kv SET value=json_set(value,'$.promptedAt',NULL)
                     WHERE key=?1 AND json_extract(value,'$.promptedAt')=?2",
                    params![format!("cli:inbox:{recipient}:{id}"), claim.at],
                )?;
                tx.execute(
                    "UPDATE kv SET value=json_remove(value,'$.inserting') WHERE key=?1",
                    [format!("cli:ask:{recipient}:{id}")],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// The notice as part of the turn it joined, like a steered wake report.
    fn record_notice(&self, recipient: &str, turn: &str, claim: &Claim) -> Result<()> {
        let now = now_rfc3339();
        let mut item = ThreadHistoryItemDto {
            id: format!("steer:{}", Uuid::new_v4()),
            kind: pockymoe_protocol::ThreadItemKind::UserMessage,
            text: claim.text.clone(),
            created_at: Some(claim.at.clone()),
            source_turn_id: Some(turn.into()),
            preview_text: None,
            detail_text: None,
            status: None,
            sequence: None,
            artifact: None,
            extra: Default::default(),
        };
        item.extra.insert("origin".into(), json!("system"));
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    Uuid::new_v4().to_string(), recipient, turn, item.id,
                    serde_json::to_string(&item)?, claim.at, now
                ],
            )?;
            for id in &claim.ids {
                tx.execute("DELETE FROM kv WHERE key=?1", [format!("cli:ask:{recipient}:{id}")])?;
            }
            tx.execute(
                "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![spacing_key(recipient), now],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: recipient.into(),
            timestamp: now,
            payload: json!({"reason":"pending_steer_updated","turnId":turn}),
        });
        Ok(())
    }
}

fn block(question: &Waiting, name: Option<&str>, mail: &Value) -> String {
    let id = &question.question;
    let (body, shortened) = excerpt(mail["text"].as_str().unwrap_or(""));
    let more = if shortened {
        format!("… [shortened; read it: `pockymoe inbox read {id}`]")
    } else {
        String::new()
    };
    format!(
        "- {}: blocked, waiting on: your answer\n  question {id} | {}:\n  {body}{more}\n  answer with: {}",
        match name {
            Some(name) => format!("{name} ({})", question.asker),
            None => question.asker.clone(),
        },
        clip(&one_line(mail["subject"].as_str().unwrap_or("")), 120),
        answer_command(mail["replyTo"].as_str().or(name).unwrap_or(&question.asker), id),
    )
}
