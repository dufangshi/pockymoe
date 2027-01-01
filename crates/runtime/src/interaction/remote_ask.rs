//! `thread ask` between devices (docs/cross-device-peer.zh.md §18). The asking
//! device keeps `peer:ask:ASKER:REQUEST`: which thread was asked, until when,
//! the message ID once the other device confirmed it, and the one outcome. It
//! judges a reply in the transaction that looks at it, so an answer and a
//! timeout can never both win. The asked device keeps only the mail, with the
//! deadline of a question to the asker's parent in `askExpiresAt`.
use super::{agents::clip, inbox, remote, RemoteSender, SendInput, SendMode};
use crate::Supervisor;
use anyhow::{ensure, Context, Result};
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const ASK: &str = "peer:ask:";
const ASK_DAYS: i64 = 30;

/// A question one thread here asked a thread on another device.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAsk {
    pub request_id: String,
    pub device_id: String,
    pub thread_id: String,
    /// Asked of the asker's own parent: it ends at the deadline.
    pub parent: bool,
    pub expires_at: String,
    /// Set once the other device confirmed that it stored the question.
    #[serde(default)]
    pub question_id: Option<String>,
    #[serde(default)]
    pub prompt_delivery: Option<Value>,
    /// `answered`, `expired` or `refused`.
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub reply_id: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: String,
}

fn past(stamp: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(stamp).is_ok_and(|at| at <= now)
}

/// Whether `mail`, a question to its asker's parent, was answered or expired.
pub(super) fn is_over(mail: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    !mail["askEndedAt"].is_null()
        || mail["askExpiresAt"]
            .as_str()
            .is_some_and(|at| past(at, now))
}

fn key(asker: &str, request: &str) -> String {
    format!("{ASK}{asker}:{request}")
}

fn load(conn: &Connection, asker: &str, request: &str) -> Result<Option<RemoteAsk>> {
    Ok(conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [key(asker, request)],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|raw| serde_json::from_str(&raw))
        .transpose()?)
}

fn save(conn: &Connection, asker: &str, ask: &RemoteAsk) -> Result<()> {
    conn.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![key(asker, &ask.request_id), serde_json::to_string(ask)?],
    )?;
    Ok(())
}

fn by_question(conn: &Connection, asker: &str, question: &str) -> Result<Option<RemoteAsk>> {
    Ok(conn
        .query_row(
            "SELECT value FROM kv WHERE key GLOB ?1 AND json_extract(value,'$.questionId')=?2",
            params![format!("{ASK}{asker}:*"), question],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|raw| serde_json::from_str(&raw))
        .transpose()?)
}

/// Judges `reply`, already in `asker`'s inbox, against the question's deadline.
/// True when it came too late to answer.
fn judge(conn: &Connection, asker: &str, ask: &mut RemoteAsk, reply: &str) -> Result<bool> {
    match ask.outcome.as_deref() {
        Some("answered") => return Ok(false),
        // Only a question to the parent ends by itself; the answer to any
        // other still counts, and the same request collects it.
        _ if !ask.parent || !past(&ask.expires_at, chrono::Utc::now()) => {
            ask.outcome = Some("answered".into());
            ask.reply_id = Some(reply.into());
            save(conn, asker, ask)?;
            return Ok(false);
        }
        _ => {
            ask.outcome = Some("expired".into());
            save(conn, asker, ask)?;
        }
    }
    // Additional information for work that went on: it asks for no turn.
    conn.execute(
        "UPDATE kv SET value=json_set(value,'$.lateReply',json('true'),'$.remindAfter',NULL) WHERE key=?1",
        [format!("cli:inbox:{asker}:{reply}")],
    )?;
    Ok(true)
}

fn from_asked(mail: &Value, ask: &RemoteAsk) -> bool {
    mail["fromThreadId"] == ask.thread_id.as_str()
        && mail["fromProject"].is_null()
        && mail["fromDeviceId"]
            .as_str()
            .is_some_and(|d| d.eq_ignore_ascii_case(&ask.device_id))
}

impl Supervisor {
    // ---- The asking device -----------------------------------------------------

    /// Starts a question, or returns the one the same request ID already asked.
    /// Asking again never extends the deadline of a question to the parent; for
    /// any other thread it resumes the wait.
    pub fn begin_remote_ask(
        &self,
        asker: &str,
        request_id: &str,
        device_id: &str,
        thread_id: &str,
        parent: bool,
        timeout: Duration,
    ) -> Result<RemoteAsk> {
        let now = chrono::Utc::now();
        let expires_at = (now + chrono::Duration::from_std(timeout)?)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM kv WHERE key GLOB 'peer:ask:*'
                   AND julianday(json_extract(value,'$.createdAt')) < julianday(?1)-?2",
                params![now_rfc3339(), ASK_DAYS],
            )?;
            let ask = match load(&tx, asker, request_id)? {
                Some(mut ask) => {
                    ensure!(
                        ask.device_id.eq_ignore_ascii_case(device_id) && ask.thread_id == thread_id,
                        "conflict: clientRequestId was used for a question to another thread"
                    );
                    if ask.outcome.as_deref() == Some("refused") {
                        ask.outcome = None;
                        ask.error = None;
                    }
                    if !ask.parent && ask.outcome.is_none() {
                        ask.expires_at = expires_at;
                    }
                    ask
                }
                None => RemoteAsk {
                    request_id: request_id.into(),
                    device_id: device_id.into(),
                    thread_id: thread_id.into(),
                    parent,
                    expires_at,
                    question_id: None,
                    prompt_delivery: None,
                    outcome: None,
                    reply_id: None,
                    error: None,
                    created_at: now_rfc3339(),
                },
            };
            save(&tx, asker, &ask)?;
            tx.commit()?;
            Ok(ask)
        })
    }

    /// The other device stored the question.
    pub fn remote_ask_delivered(
        &self,
        asker: &str,
        request_id: &str,
        receipt: &Value,
    ) -> Result<()> {
        let question = receipt["messageId"]
            .as_str()
            .context("the other device returned no message ID")?;
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            if let Some(mut ask) = load(&tx, asker, request_id)? {
                ask.question_id = Some(question.into());
                ask.prompt_delivery = Some(json!({
                    "promptDelivery": receipt["promptDelivery"],
                    "promptDeliveryNote": receipt["promptDeliveryNote"],
                }));
                save(&tx, asker, &ask)?;
                // The answer can overtake the receipt.
                let filter = super::MailFilter {
                    in_reply_to: Some(question.into()),
                    from_thread_ids: vec![ask.thread_id.clone()],
                    ..Default::default()
                };
                let early = inbox::matching(&tx, asker, &filter, &[], 20)?
                    .into_iter()
                    .find(|mail| from_asked(mail, &ask));
                if let Some(id) = early.as_ref().and_then(|mail| mail["id"].as_str()) {
                    judge(&tx, asker, &mut ask, id)?;
                }
            }
            tx.commit()?;
            Ok(())
        })?;
        self.ask_changed(asker);
        Ok(())
    }

    /// The other device refused the question, so no answer can come.
    pub fn remote_ask_refused(&self, asker: &str, request_id: &str, error: &str) -> Result<()> {
        self.db.with(|c| {
            if let Some(mut ask) = load(c, asker, request_id)? {
                if ask.outcome.is_none() {
                    ask.outcome = Some("refused".into());
                    ask.error = Some(clip(error, 1000));
                    save(c, asker, &ask)?;
                }
            }
            Ok(())
        })?;
        self.ask_changed(asker);
        Ok(())
    }

    /// Judges a reply another device just put in `asker`'s inbox. Returns what
    /// its sender should know, as for a local late reply.
    pub fn remote_reply_arrived(
        &self,
        asker: &str,
        question: &str,
        reply: &str,
        sender: &RemoteSender,
    ) -> Result<Option<Value>> {
        let verdict = self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let Some(mut ask) = by_question(&tx, asker, question)? else {
                return Ok(None);
            };
            let Ok(mail) = inbox::get(&tx, asker, reply) else {
                return Ok(None);
            };
            if sender.project.is_some() || !from_asked(&mail, &ask) {
                return Ok(Some(json!({"note":"Stored in its inbox, but it does not answer the question: the thread waits for an answer from the thread it asked."})));
            }
            let late = judge(&tx, asker, &mut ask, reply)?;
            tx.commit()?;
            Ok(late.then(|| json!({"lateReply":true,"note":"The question had expired: the thread was told to decide by itself and went on. This reached its inbox as additional information and reopens nothing. If it must change course, send it a correction with --now."})))
        })?;
        self.ask_changed(asker);
        Ok(verdict)
    }

    /// Waits until the question has an outcome or its deadline passes, which is
    /// then its outcome.
    pub async fn wait_remote_ask(&self, asker: &str, request_id: &str) -> Result<RemoteAsk> {
        let mut events = self.bus.subscribe();
        loop {
            let ask = self.db.with(|c| {
                let tx = c.unchecked_transaction()?;
                let mut ask = load(&tx, asker, request_id)?.context("the question is gone")?;
                if ask.outcome.is_none() && past(&ask.expires_at, chrono::Utc::now()) && ask.parent
                {
                    ask.outcome = Some("expired".into());
                    save(&tx, asker, &ask)?;
                }
                tx.commit()?;
                Ok(ask)
            })?;
            let now = chrono::Utc::now();
            if ask.outcome.is_some() || past(&ask.expires_at, now) {
                return Ok(ask);
            }
            let left = chrono::DateTime::parse_from_rfc3339(&ask.expires_at)?
                .signed_duration_since(now)
                .to_std()
                .unwrap_or_default();
            super::agents::pause(&mut events, Instant::now() + left).await;
        }
    }

    /// A message of `thread` as a blocking command returns it: marked read, its
    /// text clipped.
    pub fn take_mail(&self, thread: &str, id: &str) -> Result<Value> {
        self.db.with(|c| {
            let mut mail = inbox::get(c, thread, id)?;
            inbox::mark_read(c, thread, &mut mail, &now_rfc3339())?;
            let text = mail["text"].as_str().unwrap_or("").to_owned();
            mail["textLength"] = json!(text.chars().count());
            mail["text"] = json!(clip(&text, 4000));
            Ok(mail)
        })
    }

    fn ask_changed(&self, asker: &str) {
        self.notify_interaction();
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: asker.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"ask_updated"}),
        });
    }

    // ---- The asked device ------------------------------------------------------

    /// A `thread ask` question from another device. Delivered promptly only when
    /// the recipient is a verified ancestor of the asking thread, as for a local
    /// delegate; anyone else's waits in the inbox. `expires_at` counts only for
    /// a question to the asker's recorded parent.
    pub fn ask_from_peer(
        &self,
        id: &str,
        mut input: SendInput,
        sender: RemoteSender,
        expires_at: Option<&str>,
    ) -> Result<Value> {
        ensure!(
            input.delivery == "inbox" && input.kind.as_deref() == Some("question"),
            "a question is passive mail"
        );
        if let Some(at) = expires_at {
            chrono::DateTime::parse_from_rfc3339(at)?;
        }
        input.from_thread_id = sender.sender_id();
        let parent = self.db.with(|c| {
            Ok(remote::is_member(c, &sender)?
                && remote::member(c, sender.thread_id.as_deref().unwrap_or_default())?
                    .as_ref()
                    .and_then(remote::RemoteMember::parent)
                    .is_some_and(|p| p.here && p.thread_id == id))
        })?;
        let receipt = self.send_to_thread_impl(id, input, SendMode::ask_from(sender))?;
        if let (true, Some(at), Some(message)) = (parent, expires_at, receipt["messageId"].as_str())
        {
            // A reminder at or after the deadline would wake the parent for a
            // question nobody waits with any more.
            self.db.with(|c| {
                c.execute(
                    "UPDATE kv SET value=json_set(value,'$.askExpiresAt',?2,'$.remindAfter',
                        CASE WHEN julianday(json_extract(value,'$.remindAfter')) < julianday(?2)
                             THEN json_extract(value,'$.remindAfter') END)
                     WHERE key=?1",
                    params![format!("cli:inbox:{id}:{message}"), at],
                )?;
                Ok(())
            })?;
            self.notify_interaction();
        }
        Ok(receipt)
    }

    /// The mail a reply names must have come from the thread the reply goes to:
    /// a recreated or same-named thread is not its sender.
    pub fn ensure_reply_target(
        &self,
        from: &str,
        message: &str,
        device: &str,
        thread: &str,
    ) -> Result<()> {
        self.db.with(|c| {
            let Ok(mail) = inbox::get(c, from, message) else {
                return Ok(());
            };
            ensure!(
                mail["fromThreadId"] == thread
                    && mail["fromDeviceId"]
                        .as_str()
                        .is_some_and(|d| d.eq_ignore_ascii_case(device)),
                "conflict: message {message} did not come from {device}/{thread}; answer its sender, {}",
                mail["replyTo"]
                    .as_str()
                    .or(mail["fromThreadId"].as_str())
                    .unwrap_or("the owner")
            );
            Ok(())
        })
    }

    /// Notes here that `from` answered mail of a thread on another device. The
    /// answer itself goes to that device; without this trace the question would
    /// stay open in every check that looks for a reply in the asker's mail.
    pub fn record_remote_reply(
        &self,
        from: &str,
        question: &str,
        thread: &str,
        reply: &str,
        kind: &str,
    ) -> Result<()> {
        let now = now_rfc3339();
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let Ok(mail) = inbox::get(&tx, from, question) else {
                return Ok(());
            };
            tx.execute(
                "INSERT OR IGNORE INTO kv(key,value) VALUES(?1,?2)",
                params![
                    format!("cli:inbox:{thread}:{reply}"),
                    json!({"id":reply,"threadId":thread,"fromThreadId":from,"kind":kind,"text":"",
                        "inReplyTo":question,"createdAt":now,"acknowledgedAt":now,"readAt":now,
                        "remindedAt":now,"remoteReply":true})
                    .to_string()
                ],
            )?;
            if !mail["askExpiresAt"].is_null() && mail["askEndedAt"].is_null() {
                let outcome = if is_over(&mail, chrono::Utc::now()) {
                    "expired"
                } else {
                    "answered"
                };
                tx.execute(
                    "UPDATE kv SET value=json_set(value,'$.askEndedAt',?2,'$.askOutcome',?3,'$.remindAfter',NULL) WHERE key=?1",
                    params![format!("cli:inbox:{from}:{question}"), now, outcome],
                )?;
            }
            tx.execute(
                "DELETE FROM kv WHERE key=?1",
                [format!("cli:ask:{from}:{question}")],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.notify_interaction();
        Ok(())
    }
}
