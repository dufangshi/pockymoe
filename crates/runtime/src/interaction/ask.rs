//! `thread ask`: a delegate mails a passive question and blocks until the reply
//! (`--in-reply-to` that question) arrives. Because the asker is blocked, the
//! question also reaches an idle ancestor promptly instead of at the 10-minute
//! reminder, and a busy parent in its running turn where that is safe
//! (`notice.rs`; docs/thread-interaction.md, "Asking and waiting for the
//! answer").
//!
//! A question to the asker's own parent ends by itself: with the parent's (or
//! the owner's) answer, or at its deadline, when the asker is told to decide
//! and go on. `cli:asking:ASKER:QUESTION` is the one record that says which;
//! the mail repeats it for its reader. Other questions stay open until they
//! are answered or acknowledged.
use super::{
    agents::{clip, is_descendant, pause},
    enqueue,
    inbox::{self, MailFilter},
    notice::{answer_command, Waiting},
    waits::Edge,
    SendInput, SendMode,
};
use crate::Supervisor;
use anyhow::{ensure, Context, Result};
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Questions per asker that may wait for prompt delivery at once.
const MAX_PENDING_ASKS: i64 = 3;
const DEFAULT_ASK_WAIT: Duration = Duration::from_secs(600);
const QUESTION_EXCERPT: usize = 8000;

pub fn clamp_ask_wait(seconds: Option<u64>) -> Duration {
    seconds
        .map(Duration::from_secs)
        .unwrap_or(DEFAULT_ASK_WAIT)
        .min(super::agents::MAX_WAIT)
}

fn ask_key(recipient: &str, message: &str) -> String {
    format!("cli:ask:{recipient}:{message}")
}

fn asking_key(asker: &str, question: &str) -> String {
    format!("cli:asking:{asker}:{question}")
}

pub(super) fn is_past(stamp: &str, now: &str) -> bool {
    match (
        chrono::DateTime::parse_from_rfc3339(stamp),
        chrono::DateTime::parse_from_rfc3339(now),
    ) {
        (Ok(stamp), Ok(now)) => stamp <= now,
        _ => true,
    }
}

/// Whether `mail`, a question to its asker's parent, was answered or expired.
pub(super) fn is_over(mail: &Value, now: &str) -> bool {
    mail["askExpiresAt"]
        .as_str()
        .is_some_and(|expires| !mail["askEndedAt"].is_null() || is_past(expires, now))
}

/// A question to the asker's parent, as far as it got.
pub(super) struct Asking {
    pub to: String,
    expires_at: String,
    ended: Option<Ended>,
}

enum Ended {
    Answered(String),
    Expired,
}

pub(super) fn asking(conn: &Connection, asker: &str, question: &str) -> Result<Option<Asking>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [asking_key(asker, question)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let record: Value = serde_json::from_str(&raw)?;
    let ended = (!record["endedAt"].is_null()).then(|| match record["replyId"].as_str() {
        Some(reply) => Ended::Answered(reply.into()),
        None => Ended::Expired,
    });
    Ok(Some(Asking {
        to: record["to"].as_str().unwrap_or_default().into(),
        expires_at: record["expiresAt"].as_str().unwrap_or_default().into(),
        ended,
    }))
}

impl Asking {
    pub fn is_open(&self, now: &str) -> bool {
        self.ended.is_none() && !is_past(&self.expires_at, now)
    }
}

/// Ends a question to a parent: answered by `reply`, or expired. What was still
/// to deliver it goes, and no reminder repeats it.
pub(super) fn end(
    tx: &Connection,
    asker: &str,
    to: &str,
    question: &str,
    reply: Option<&str>,
    now: &str,
) -> Result<()> {
    let outcome = if reply.is_some() {
        "answered"
    } else {
        "expired"
    };
    tx.execute(
        "UPDATE kv SET value=json_set(value,'$.endedAt',?2,'$.outcome',?3,'$.replyId',?4)
         WHERE key=?1 AND json_extract(value,'$.endedAt') IS NULL",
        params![asking_key(asker, question), now, outcome, reply],
    )?;
    tx.execute(
        "UPDATE kv SET value=json_set(value,'$.askEndedAt',?2,'$.askOutcome',?3,'$.remindAfter',NULL)
         WHERE key=?1",
        params![format!("cli:inbox:{to}:{question}"), now, outcome],
    )?;
    tx.execute("DELETE FROM kv WHERE key=?1", [ask_key(to, question)])?;
    Ok(())
}

/// Who sent a reply. Only the thread that was asked, or the owner, answers.
pub(super) struct Answerer<'a> {
    /// The local sender; `None` with nothing else is the owner.
    pub thread: Option<&'a str>,
    /// Sent by another device or account, a plugin or the system.
    pub elsewhere: bool,
}

pub(super) enum ReplyOutcome {
    /// Not about a question to a parent.
    Ordinary,
    Answered,
    /// The deadline had passed, or the question was already given up.
    Late,
    NotTheAskedThread,
}

/// Judges, in the transaction that stores it, `reply` to `question` arriving
/// in `asker`'s inbox. The deadline is compared with the moment of acceptance,
/// so an answer and a timeout can never both win.
pub(super) fn reply_arrived(
    tx: &Connection,
    asker: &str,
    question: &str,
    reply: &str,
    from: Answerer<'_>,
    now: &str,
) -> Result<ReplyOutcome> {
    let Some(asked) = asking(tx, asker, question)? else {
        return Ok(ReplyOutcome::Ordinary);
    };
    if from.elsewhere || from.thread.is_some_and(|thread| thread != asked.to) {
        return Ok(ReplyOutcome::NotTheAskedThread);
    }
    match asked.ended {
        // More about a question that has its answer: ordinary mail.
        Some(Ended::Answered(_)) => return Ok(ReplyOutcome::Ordinary),
        None if !is_past(&asked.expires_at, now) => {
            end(tx, asker, &asked.to, question, Some(reply), now)?;
            return Ok(ReplyOutcome::Answered);
        }
        None => end(tx, asker, &asked.to, question, None, now)?,
        Some(Ended::Expired) => {}
    }
    // Additional information for work that went on: it asks for no turn.
    tx.execute(
        "UPDATE kv SET value=json_set(value,'$.lateReply',json('true'),'$.remindAfter',NULL) WHERE key=?1",
        [format!("cli:inbox:{asker}:{reply}")],
    )?;
    Ok(ReplyOutcome::Late)
}

/// Drops the records of questions that ended long ago (`cleanup_acknowledged`).
pub(super) fn prune(tx: &Connection, now: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM kv WHERE key GLOB 'cli:asking:*'
           AND julianday(json_extract(value,'$.expiresAt')) < julianday(?1)-30",
        [now],
    )?;
    Ok(())
}

/// Whether a delegate wake of `recipient` covers `asker`: it reports the asker
/// as blocked and quotes its questions.
pub(super) fn wake_covers(conn: &Connection, recipient: &str, asker: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv w, json_each(json_extract(w.value,'$.members')) m
         WHERE w.key GLOB ?1 AND m.value=?2)",
        params![format!("cli:wake:{recipient}:*"), asker],
        |r| r.get(0),
    )?)
}

/// A local wait starts when mail is accepted. A question from another
/// device already has a deadline that outbox delivery must never extend.
#[derive(Clone, Copy)]
pub(super) enum Deadline {
    Local(Duration),
    Peer(Option<chrono::DateTime<chrono::Utc>>),
}

/// Decides, in the acceptance transaction, whether a new `ask` question is
/// delivered promptly. Only an ancestor gets it promptly, and only one
/// unanswered prompt question per asker and recipient at a time, so a
/// delegate cannot turn questions into a stream of turns on its parent.
pub(super) fn register(
    tx: &Connection,
    recipient: &str,
    asker: &str,
    message: &str,
    deadline: Deadline,
) -> Result<(&'static str, Option<&'static str>)> {
    let key = format!("cli:inbox:{recipient}:{message}");
    tx.execute(
        "UPDATE kv SET value=json_set(value,'$.ask',json('true')) WHERE key=?1",
        [&key],
    )?;
    let now = chrono::Utc::now();
    let stamp =
        |at: chrono::DateTime<chrono::Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let expiry = match deadline {
        Deadline::Local(timeout) => {
            let parent: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND parent_thread_id=?2)",
                [asker, recipient],
                |r| r.get(0),
            )?;
            parent.then_some(now + chrono::Duration::from_std(timeout)?)
        }
        // The sender and the device it works on have both been verified
        // inside this transaction. A more distant ancestor has no right
        // to interrupt a turn or hold an open question past acknowledgement.
        Deadline::Peer(at) => {
            let member = super::remote::member(tx, asker)?;
            let parent = member
                .as_ref()
                .and_then(super::remote::RemoteMember::parent);
            at.filter(|_| parent.is_some_and(|p| p.here && p.thread_id == recipient))
                .map(|at| {
                    at.min(
                        now + chrono::Duration::from_std(super::agents::MAX_WAIT)
                            .expect("bounded wait"),
                    )
                })
        }
    };
    let parent = expiry.is_some();
    if let Some(at) = expiry {
        let expires = stamp(at);
        tx.execute(
            "UPDATE kv SET value=json_set(value,'$.askExpiresAt',?2,'$.remindAfter',
                CASE WHEN julianday(json_extract(value,'$.remindAfter')) < julianday(?2)
                     THEN json_extract(value,'$.remindAfter') END) WHERE key=?1",
            [&key, &expires],
        )?;
        tx.execute(
            "INSERT INTO kv(key,value) VALUES(?1,?2)",
            params![
                asking_key(asker, message),
                json!({"to":recipient,"expiresAt":expires,"endedAt":null}).to_string()
            ],
        )?;
        // An offline device may deliver a question long after the child
        // resumed its work. Keep the history without prompting the parent.
        if matches!(deadline, Deadline::Peer(_)) && at <= now {
            end(tx, asker, recipient, message, None, &stamp(now))?;
            return Ok(("passive", Some("the question arrived after its deadline")));
        }
    }
    if !is_descendant(tx, recipient, asker)? {
        return Ok((
            "passive",
            Some("the recipient is not your ancestor, so the question waits in its inbox"),
        ));
    }
    // A delegate wake covering the asker fires as blocked and quotes the
    // question, so a prompt turn of its own would say it twice.
    let covered = wake_covers(tx, recipient, asker)?;
    if covered {
        tx.execute(
            "UPDATE kv SET value=json_set(value,'$.askDelivery','wake') WHERE key=?1",
            [&key],
        )?;
        // Kept for a parent: cancelled, the wake no longer delivers it.
        if parent {
            await_delivery(tx, recipient, asker, message)?;
        }
        return Ok((
            "wake",
            Some("the recipient registered a wake that covers you and hears the question there"),
        ));
    }
    let open: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv q WHERE q.key GLOB ?1
           AND json_extract(q.value,'$.id') != ?3
           AND json_extract(q.value,'$.fromThreadId')=?2
           AND json_extract(q.value,'$.askDelivery')='prompt'
           AND json_extract(q.value,'$.acknowledgedAt') IS NULL
           AND json_extract(q.value,'$.askEndedAt') IS NULL
           AND (json_extract(q.value,'$.askExpiresAt') IS NULL
                OR julianday(json_extract(q.value,'$.askExpiresAt')) > julianday(?5))
           AND NOT EXISTS (SELECT 1 FROM kv r WHERE r.key GLOB ?4
               AND json_extract(r.value,'$.inReplyTo')=json_extract(q.value,'$.id')
               AND json_extract(r.value,'$.fromProject') IS NULL))",
        params![
            format!("cli:inbox:{recipient}:*"),
            asker,
            message,
            format!("cli:inbox:{asker}:*"),
            stamp(now)
        ],
        |r| r.get(0),
    )?;
    if open {
        return Ok((
            "passive",
            Some("an earlier question you asked it promptly is still unanswered, so this one waits in its inbox"),
        ));
    }
    let pending: i64 = tx.query_row(
        "SELECT COUNT(*) FROM kv WHERE key GLOB 'cli:ask:*' AND json_extract(value,'$.from')=?1",
        [asker],
        |r| r.get(0),
    )?;
    if pending >= MAX_PENDING_ASKS {
        return Ok((
            "passive",
            Some("you already have 3 questions waiting for prompt delivery"),
        ));
    }
    tx.execute(
        "UPDATE kv SET value=json_set(value,'$.askDelivery','prompt') WHERE key=?1",
        [&key],
    )?;
    await_delivery(tx, recipient, asker, message)?;
    Ok(("prompt", None))
}

fn await_delivery(tx: &Connection, recipient: &str, asker: &str, message: &str) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO kv(key,value) VALUES(?1,?2)",
        params![
            ask_key(recipient, message),
            json!({"from":asker,"createdAt":now_rfc3339()}).to_string()
        ],
    )?;
    Ok(())
}

/// The recipient will hear the question another way, or never should.
fn settled(tx: &Connection, recipient: &str, asker: &str, message: &str) -> Result<bool> {
    let Ok(question) = inbox::get(tx, recipient, message) else {
        return Ok(true);
    };
    if is_over(&question, &now_rfc3339()) {
        return Ok(true);
    }
    // Read, or carried by another Supervisor prompt (a mail wake's preview).
    if !question["acknowledgedAt"].is_null()
        || !question["readAt"].is_null()
        || !question["promptedAt"].is_null()
    {
        return Ok(true);
    }
    let answered: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv WHERE key GLOB ?1 AND json_extract(value,'$.inReplyTo')=?2)",
        params![format!("cli:inbox:{asker}:*"), message],
        |r| r.get(0),
    )?;
    if answered {
        return Ok(true);
    }
    // A delegate wake covering the asker already reports it as blocked. Of a
    // question to a parent the record stays (`wake_covers`, checked apart).
    let covered = question["askExpiresAt"].is_null() && wake_covers(tx, recipient, asker)?;
    let closed: bool = tx
        .query_row(
            "SELECT closed_at IS NOT NULL FROM threads WHERE id=?1",
            [recipient],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(true);
    Ok(covered || closed)
}

impl Supervisor {
    /// Mails `target` a question from `asker` and blocks until a reply to it
    /// arrives or `timeout` passes. A retry with the same request id resumes
    /// the wait on the same question.
    #[allow(clippy::too_many_arguments)]
    pub async fn ask_thread(
        &self,
        target: &str,
        asker: &str,
        subject: &str,
        text: String,
        request_id: Option<String>,
        timeout: Duration,
        agent: bool,
    ) -> Result<Value> {
        ensure!(target != asker, "a thread cannot ask itself");
        let input = SendInput {
            text,
            delivery: "inbox".into(),
            notify_delivery: "inbox".into(),
            from_thread_id: Some(asker.into()),
            notify_on_complete: false,
            client_request_id: request_id,
            subject: Some(subject.into()),
            kind: Some("question".into()),
            in_reply_to: None,
            interrupt_reason: None,
            topic_key: None,
            retry_failed: false,
            timing_unspecified: false,
        };
        let receipt = self.send_to_thread_impl(
            target,
            input,
            SendMode {
                consult_host: true,
                agent,
                ask: Some(Deadline::Local(timeout)),
                ..Default::default()
            },
        )?;
        let question = receipt["messageId"]
            .as_str()
            .context("the question was not stored")?
            .to_owned();
        if self.db.with(|c| asking(c, asker, &question))?.is_some() {
            return self
                .wait_for_parent(target, asker, &question, &receipt, timeout)
                .await;
        }
        // Neither thread would ever return: this one answers first.
        let _waiting = match self.interaction.wait_on_answer(asker, target, &question) {
            Ok(guard) => guard,
            Err(chain) => return self.wait_cycle(asker, target, &question, &receipt, &chain),
        };
        let filter = MailFilter {
            in_reply_to: Some(question.clone()),
            ..Default::default()
        };
        let waited = self
            .inbox_wait_matching(asker, &filter, false, timeout)
            .await?;
        let replies = waited["messages"].as_array().cloned().unwrap_or_default();
        let mut result = json!({
            "threadId": target,
            "questionId": question,
            "promptDelivery": receipt["promptDelivery"],
            "waitedSeconds": waited["waitedSeconds"],
        });
        if let Some(note) = receipt.get("promptDeliveryNote") {
            result["promptDeliveryNote"] = note.clone();
        }
        match replies.first() {
            Some(reply) => {
                result["answered"] = json!(true);
                result["reply"] = reply.clone();
                if replies.len() > 1 {
                    result["replies"] = json!(replies);
                }
                result["next"] = json!(format!(
                    "Act on the answer. It is marked read, not acknowledged: `pockymoe inbox ack {}` once handled.",
                    reply["id"].as_str().unwrap_or("MESSAGE_ID")
                ));
            }
            None => {
                result["answered"] = json!(false);
                result["timedOut"] = json!(true);
                result["next"] = json!(format!(
                    "No answer yet. The question stays open in the recipient's inbox (its waits on you report you as blocked). Wait again with `pockymoe inbox wait --in-reply-to {question} --timeout 600` (or rerun this ask with the same --request-id), or register `pockymoe inbox wait --in-reply-to {question} --wake` and end your turn."
                ));
            }
        }
        Ok(result)
    }

    /// Waits for the answer to a question to the asker's parent, or its
    /// deadline. The deadline is the one stored with the question, so the same
    /// request made again after a lost connection does not extend it.
    async fn wait_for_parent(
        &self,
        target: &str,
        asker: &str,
        question: &str,
        receipt: &Value,
        timeout: Duration,
    ) -> Result<Value> {
        let started = Instant::now();
        let mut events = self.bus.subscribe();
        let mut waiting = None;
        let mut give_up = false;
        let reply = loop {
            let now = now_rfc3339();
            let asked = self.db.with(|c| {
                let tx = c.unchecked_transaction()?;
                let asked = asking(&tx, asker, question)?.context("the question is gone")?;
                let over = asked.ended.is_none() && (give_up || !asked.is_open(&now));
                if over {
                    end(&tx, asker, &asked.to, question, None, &now)?;
                }
                tx.commit()?;
                Ok(Asking {
                    ended: if over {
                        Some(Ended::Expired)
                    } else {
                        asked.ended
                    },
                    ..asked
                })
            })?;
            match asked.ended {
                Some(Ended::Answered(reply)) => break Some(reply),
                Some(Ended::Expired) => break None,
                None => {}
            }
            if waiting.is_none() {
                waiting = match self.interaction.wait_on_answer(asker, target, question) {
                    Ok(guard) => Some(guard),
                    Err(chain) => return self.wait_cycle(asker, target, question, receipt, &chain),
                };
            }
            let left = chrono::DateTime::parse_from_rfc3339(&asked.expires_at)
                .ok()
                .and_then(|at| {
                    (at.with_timezone(&chrono::Utc) - chrono::Utc::now())
                        .to_std()
                        .ok()
                })
                .unwrap_or_default();
            // `pause` says false at the deadline; the next round settles it.
            give_up = !pause(&mut events, (started + timeout).min(Instant::now() + left)).await;
        };
        drop(waiting);
        let mut result = json!({
            "threadId": target,
            "questionId": question,
            "promptDelivery": receipt["promptDelivery"],
            "waitedSeconds": started.elapsed().as_secs(),
            "answered": reply.is_some(),
        });
        if let Some(note) = receipt.get("promptDeliveryNote") {
            result["promptDeliveryNote"] = note.clone();
        }
        if let Some(reply) = reply {
            result["reply"] = self
                .db
                .with(|c| inbox::take(c, asker, &reply))?
                .unwrap_or_else(|| json!({"id": reply}));
            result["next"] = json!(format!(
                "Act on the answer. It is marked read, not acknowledged: `pockymoe inbox ack {reply}` once handled."
            ));
            return Ok(result);
        }
        let (shown, late) = self.db.with(|c| {
            let mail = inbox::get(c, target, question).unwrap_or(Value::Null);
            let shown = ["promptedAt", "readAt", "acknowledgedAt"]
                .iter()
                .any(|field| !mail[field].is_null());
            let filter = MailFilter {
                from_thread_ids: vec![target.into()],
                in_reply_to: Some(question.into()),
                ..Default::default()
            };
            let late = inbox::matching(c, asker, &filter, &[], 1)?;
            let late = match late.first().and_then(|mail| mail["id"].as_str()) {
                Some(id) => inbox::take(c, asker, id)?,
                None => None,
            };
            Ok((shown, late))
        })?;
        // The next wake or notice no longer counts this thread as blocked.
        self.notify_interaction();
        for thread in [asker, target] {
            self.bus.emit(ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: thread.into(),
                timestamp: now_rfc3339(),
                payload: json!({"reason":"ask_expired"}),
            });
        }
        result["timedOut"] = json!(true);
        // Stored in the parent's inbox either way; whether a prompt or a read
        // showed it is all that is known beyond that.
        result["questionShown"] = json!(shown);
        result["message"] = json!("Your parent thread did not reply in time. Decide from what you know and what you are already authorized to do, and continue. Anything that needs explicit approval still has to wait for that approval.");
        result["next"] = json!("Continue your task now; do not ask again or hand the work over. Say in your result what you decided without an answer. An answer that still comes is additional information in your inbox.");
        if let Some(late) = late {
            result["lateReply"] = late;
        }
        Ok(result)
    }

    /// The later of two threads that would wait for each other gets what the
    /// other waits for instead of blocking. Its own question stays open.
    fn wait_cycle(
        &self,
        asker: &str,
        target: &str,
        question: &str,
        receipt: &Value,
        chain: &[Edge],
    ) -> Result<Value> {
        let now = now_rfc3339();
        let steps = self.db.with(|c| {
            let mut steps = Vec::new();
            for edge in chain {
                let name: Option<String> = c
                    .query_row(
                        "SELECT agent_name FROM threads WHERE id=?1",
                        [&edge.from],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
                let mut step = json!({
                    "threadId": edge.from, "name": name,
                    "waitsForThreadId": edge.to, "questionId": edge.question,
                });
                let mail = inbox::get(c, &edge.to, &edge.question).unwrap_or(Value::Null);
                step["subject"] = mail["subject"].clone();
                if edge.to == asker {
                    step["text"] = json!(clip(mail["text"].as_str().unwrap_or(""), 4000));
                    step["answerCommand"] = json!(answer_command(
                        name.as_deref().unwrap_or(&edge.from),
                        &edge.question
                    ));
                    inbox::mark_shown(c, asker, &edge.question, &now)?;
                }
                steps.push(step);
            }
            Ok(steps)
        })?;
        Ok(json!({
            "threadId": target,
            "questionId": question,
            "promptDelivery": receipt["promptDelivery"],
            "waitedSeconds": 0,
            "answered": false,
            "timedOut": false,
            "waitCycle": steps,
            "next": format!("You did not wait: that thread is itself waiting for your answer (`waitCycle`), so neither would continue. Answer that question first with its `answerCommand`. Your own question is stored and stays open; then wait for it with `pockymoe inbox wait --in-reply-to {question}`."),
        }))
    }

    /// Delivers `ask` questions to idle recipients as one queued turn each.
    /// A busy recipient gets it at its next idle moment; one that reads or
    /// answers it first, or a wake that reports the asker, makes it unneeded.
    /// A busy parent is given its delegates' questions in the running turn when
    /// that is safe (`notice.rs`).
    pub(super) async fn deliver_asks(&self) -> Result<AskScan> {
        let records: Vec<(String, String)> = self.db.with(|c| {
            let mut stmt = c.prepare("SELECT key,value FROM kv WHERE key GLOB 'cli:ask:*'")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;
        let mut watched = HashSet::new();
        for (key, raw) in &records {
            watched.extend(key.split(':').nth(2).map(str::to_owned));
            let record: Value = serde_json::from_str(raw).unwrap_or(Value::Null);
            watched.extend(record["from"].as_str().map(str::to_owned));
        }
        if records.is_empty()
            || self
                .update_draining
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(AskScan {
                watched,
                recheck: None,
            });
        }
        let mut busy: Vec<Waiting> = Vec::new();
        // Serialize with turn admission, like the inbox reminder.
        let live = self.live.lock().await;
        for (key, raw) in records {
            let mut parts = key.splitn(4, ':').skip(2);
            let (Some(recipient), Some(message)) = (parts.next(), parts.next()) else {
                continue;
            };
            let record: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let Some(asker) = record["from"].as_str() else {
                self.db
                    .with(|c| Ok(c.execute("DELETE FROM kv WHERE key=?1", [&key])?))?;
                continue;
            };
            if !record["inserting"].is_null() {
                // Supervisor stopped while putting it into a turn: whether the
                // model has it is unknown, so it is never sent again.
                self.db
                    .with(|c| super::notice::uncertain(c, recipient, &[message.into()]))?;
                continue;
            }
            if live.contains_key(recipient) {
                busy.push(Waiting {
                    recipient: recipient.into(),
                    asker: asker.into(),
                    question: message.into(),
                    since: record["createdAt"].as_str().unwrap_or_default().into(),
                });
                continue;
            }
            // The command it is blocked in returns the question.
            if self.db.with(|c| {
                Ok(inbox::get(c, recipient, message)
                    .is_ok_and(|mail| self.interaction.wait_covers_mail(recipient, &mail)))
            })? {
                continue;
            }
            let allowed = self
                .get_thread(recipient)
                .is_ok_and(|thread| self.ensure_prompt_allowed(&thread).is_ok());
            let pending = Uuid::new_v4().to_string();
            let delivered = self.db.with(|c| {
                let tx = c.unchecked_transaction()?;
                if settled(&tx, recipient, asker, message)? || !allowed {
                    tx.execute("DELETE FROM kv WHERE key=?1", [&key])?;
                    tx.commit()?;
                    return Ok(false);
                }
                // Cancelled, the wake leaves the question to this delivery.
                if wake_covers(&tx, recipient, asker)? {
                    return Ok(false);
                }
                let idle: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM threads t WHERE id=?1
                     AND status NOT IN ('running','recovering')
                     AND NOT EXISTS(SELECT 1 FROM thread_turns r WHERE r.thread_id=t.id AND r.status='inProgress')
                     AND NOT EXISTS(SELECT 1 FROM thread_pending_steers p WHERE p.thread_id=t.id))",
                    [recipient],
                    |r| r.get(0),
                )?;
                if !idle {
                    return Ok(false);
                }
                let mut question = inbox::get(&tx, recipient, message)?;
                let name: Option<String> = match tx
                    .query_row(
                        "SELECT COALESCE(agent_name,title) FROM threads WHERE id=?1",
                        [asker],
                        |r| r.get(0),
                    )
                    .optional()?
                {
                    Some(name) => name,
                    None => super::remote::member_label(&tx, asker)?.0,
                };
                // An asker on another device is answered at `DEVICE/THREAD`.
                let (from, asker) = match question["replyTo"].as_str() {
                    Some(address) => (
                        format!(
                            "{address} (device \"{}\")",
                            super::peer::display_name(
                                question["fromDeviceName"].as_str().unwrap_or("")
                            )
                        ),
                        address.to_owned(),
                    ),
                    None => (format!("thread {asker}"), asker.to_owned()),
                };
                let text = question["text"].as_str().unwrap_or("");
                let body = if text.chars().count() > QUESTION_EXCERPT {
                    format!(
                        "{}\n[Truncated; read it all with `pockymoe inbox read {message}`]",
                        clip(text, QUESTION_EXCERPT)
                    )
                } else {
                    text.to_string()
                };
                let subject = question["subject"]
                    .as_str()
                    .map(|s| format!(" | {s}"))
                    .unwrap_or_default();
                // The peer header the receiver and the Web already read; the
                // urgency line says why it did not wait in the inbox.
                let prompt = format!(
                    "[Pockymoe question from {from}{subject}]\nImmediate handling needed: {} is blocked in `pockymoe thread ask` until you reply with --in-reply-to {message}\n{body}",
                    name.as_deref().unwrap_or("the sender")
                );
                let now = now_rfc3339();
                enqueue(&tx, &pending, recipient, &prompt, None, &now)?;
                tx.execute(
                    "INSERT INTO kv(key,value) VALUES(?1,'peer')",
                    [format!("cli:prompt-origin:{pending}")],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
                    params![super::control::sender_key(&pending), asker],
                )?;
                // Its text is in the prompt; the reminder need not repeat it,
                // nor may a mail wake. Answered or acknowledged before the
                // prompt starts, the prompt is dropped (`recheck_prompt_mail`).
                inbox::mark_read(&tx, recipient, &mut question, &now)?;
                inbox::mark_prompted(&tx, recipient, &[message.to_string()], &now)?;
                super::wakes::record_prompt_mail(
                    &tx,
                    &pending,
                    recipient,
                    &[(message.to_string(), prompt.clone())],
                    true,
                    None,
                    None,
                )?;
                tx.execute("DELETE FROM kv WHERE key=?1", [&key])?;
                tx.commit()?;
                Ok(true)
            })?;
            if delivered {
                self.notify_interaction();
                self.bus.emit(ThreadEventEnvelope {
                    event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                    thread_id: recipient.into(),
                    timestamp: now_rfc3339(),
                    payload: json!({"reason":"pending_steer_updated"}),
                });
            }
        }
        drop(live);
        let recheck = self.insert_notices(busy).await?;
        Ok(AskScan { watched, recheck })
    }
}

/// What a pass over the undelivered questions learned, for the worker.
#[derive(Default)]
pub(super) struct AskScan {
    /// Recipients and askers, whose updates can make a question deliverable or
    /// unneeded.
    pub watched: HashSet<String>,
    /// When to look again although nothing announces it.
    pub recheck: Option<Duration>,
}
