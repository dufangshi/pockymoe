//! One-shot wakes a thread registers for itself: on its delegates settling or
//! needing attention (`thread wait --wake`), or on matching mail arriving in its
//! inbox (`inbox wait --wake`). Both kinds share `cli:wake:CALLER:ID` records,
//! the cap and the delivery: steered into a running turn that takes steers,
//! otherwise one queued continuation whose prompt origin is `system`.
use super::{
    agents::{clip, is_descendant, wake_task_context},
    coordination, enqueue,
    inbox::{self, MailFilter},
    notice::answer_command,
};
use crate::Supervisor;
use anyhow::{ensure, Result};
use pockymoe_protocol::{
    now_rfc3339, ThreadEventEnvelope, ThreadPendingMailWakeDto, ThreadPendingWakeDto,
    ThreadWakeMemberDto,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{collections::HashSet, time::Duration};
use uuid::Uuid;

/// Pending wakes of either kind per caller.
const MAX_PENDING_WAKES: usize = 3;
const WAKE_EXCERPT: usize = 1500;
const MAIL_PREVIEWS: usize = 5;
const MAIL_EXCERPT: usize = 600;

fn pending_count(conn: &Connection, caller: &str) -> Result<usize> {
    let pending: i64 = conn.query_row(
        "SELECT COUNT(*) FROM kv WHERE key GLOB ?1",
        [format!("cli:wake:{caller}:*")],
        |r| r.get(0),
    )?;
    Ok(pending as usize)
}

fn ensure_below_cap(conn: &Connection, caller: &str) -> Result<()> {
    let pending = pending_count(conn, caller)?;
    ensure!(
        pending < MAX_PENDING_WAKES,
        "you already have {pending} pending wakes (thread and mail wakes together); that is the limit"
    );
    Ok(())
}

/// A sender's name as the caller knows it: a local thread's name or title, or
/// the device name its mail carried.
fn sender_name(conn: &Connection, caller: &str, thread: &str) -> Result<Option<String>> {
    let local: Option<Option<String>> = conn
        .query_row(
            "SELECT COALESCE(agent_name,title) FROM threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(name) = local {
        return Ok(name);
    }
    Ok(conn
        .query_row(
            "SELECT json_extract(value,'$.fromDeviceName') FROM kv WHERE key GLOB ?1
             AND json_extract(value,'$.fromThreadId')=?2
             AND json_extract(value,'$.fromDeviceName') IS NOT NULL LIMIT 1",
            params![format!("cli:inbox:{caller}:*"), thread],
            |r| r.get(0),
        )
        .optional()?)
}

/// How long a mail wake waits unless its caller says otherwise, and at most.
const MAIL_WAKE_LIFETIME: Duration = Duration::from_secs(24 * 3600);
const MAIL_WAKE_MAX_LIFETIME: Duration = Duration::from_secs(7 * 24 * 3600);

/// How much of a question a wake report quotes.
const QUESTION_EXCERPT: usize = 1500;

/// A question to a caller that its asker still waits with.
#[derive(Clone)]
pub(super) struct OpenQuestion {
    pub reply_to: Option<String>,
    pub id: String,
    pub subject: String,
    pub text: String,
    /// The caller read it, or a Supervisor prompt already carried it.
    pub shown: bool,
    /// For a question to its asker's parent: when the asker stops waiting.
    pub expires_at: Option<String>,
}

/// The open questions `member` mailed to `caller`, oldest first: those
/// `inbox::OPEN_QUESTIONS` counts when it calls the member blocked.
pub(super) fn open_questions_to(
    conn: &Connection,
    caller: &str,
    member: &str,
) -> Result<Vec<OpenQuestion>> {
    let mut stmt = conn.prepare(
        "SELECT json_extract(q.value,'$.id'), COALESCE(json_extract(q.value,'$.subject'),''),
                COALESCE(json_extract(q.value,'$.text'),''),
                json_extract(q.value,'$.promptedAt') IS NOT NULL
                  OR json_extract(q.value,'$.readAt') IS NOT NULL
                  OR json_extract(q.value,'$.acknowledgedAt') IS NOT NULL,
                json_extract(q.value,'$.askExpiresAt'), json_extract(q.value,'$.replyTo')
         FROM kv q WHERE q.key GLOB ?1
           AND json_extract(q.value,'$.fromThreadId')=?2
           AND json_extract(q.value,'$.kind')='question'
           AND CASE WHEN json_extract(q.value,'$.askExpiresAt') IS NOT NULL
             THEN json_extract(q.value,'$.askEndedAt') IS NULL
               AND julianday(json_extract(q.value,'$.askExpiresAt')) > julianday(?4)
             ELSE json_extract(q.value,'$.acknowledgedAt') IS NULL
               AND NOT EXISTS (SELECT 1 FROM kv r WHERE r.key GLOB ?3
                 AND json_extract(r.value,'$.inReplyTo')=json_extract(q.value,'$.id')
                 AND json_extract(r.value,'$.fromProject') IS NULL) END
         ORDER BY json_extract(q.value,'$.createdAt') LIMIT 50",
    )?;
    let rows = stmt
        .query_map(
            params![
                format!("cli:inbox:{caller}:*"),
                member,
                format!("cli:inbox:{member}:*"),
                now_rfc3339()
            ],
            |r| {
                Ok(OpenQuestion {
                    id: r.get(0)?,
                    subject: r.get(1)?,
                    text: r.get(2)?,
                    shown: r.get(3)?,
                    expires_at: r.get(4)?,
                    reply_to: r.get(5)?,
                })
            },
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Drops the caller's delegate wakes on members that are all in `settled`:
/// what they would report was just returned to the caller.
pub(super) fn drop_delegate_wakes(tx: &Connection, caller: &str, settled: &[&str]) -> Result<()> {
    tx.execute(
        "DELETE FROM kv WHERE key GLOB ?1 AND json_extract(value,'$.kind') IS NOT 'mail'
           AND NOT EXISTS (SELECT 1 FROM json_each(json_extract(kv.value,'$.members')) m
             WHERE m.value NOT IN (SELECT value FROM json_each(?2)))",
        params![
            format!("cli:wake:{caller}:*"),
            serde_json::to_string(settled)?
        ],
    )?;
    Ok(())
}

/// Questions a delegate wake quotes per blocked member.
const QUOTED_QUESTIONS: usize = 5;

fn prompt_mail_key(pending: &str) -> String {
    format!("cli:prompt-mail:{pending}")
}

/// Mail a Supervisor-written prompt carries: the message id and the exact
/// part of the prompt text that delivers it, from the line break before it.
type Carried = Vec<(String, String)>;

/// Records, for queued prompt `pending` to `caller`, the mail it carries, so
/// the prompt is reconsidered when it would start (`recheck_prompt_mail`) and
/// the unread-mail notice of its turn leaves that mail out. `standalone` says
/// the prompt has nothing else to say once all of it is handled; `rearm` is the
/// delegate wake to register again when it is dropped that way.
pub(super) fn record_prompt_mail(
    tx: &Connection,
    pending: &str,
    caller: &str,
    carried: &[(String, String)],
    standalone: bool,
    task: Option<&str>,
    rearm: Option<&Value>,
) -> Result<()> {
    if carried.is_empty() {
        return Ok(());
    }
    let messages: Vec<Value> = carried
        .iter()
        .map(|(id, block)| json!({"id": id, "block": block}))
        .collect();
    tx.execute(
        "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
        params![
            prompt_mail_key(pending),
            json!({"threadId": caller, "messages": messages, "standalone": standalone,
                   "taskTurnId": task, "rearm": rearm})
            .to_string()
        ],
    )?;
    Ok(())
}

/// What becomes of a queued prompt that carries mail, when it would start.
pub(crate) enum PromptRecheck {
    /// Start it as queued.
    Keep,
    /// Start it with this text: some of its mail was handled meanwhile.
    Rewrite(String),
    /// All of its mail was handled and it says nothing else: it was deleted.
    Drop,
}

/// Reconsiders queued prompt `pending` when it is about to start: mail it
/// carries that its recipient acknowledged or answered meanwhile is not
/// delivered again. With none left, a standalone prompt is deleted (a delegate
/// wake that fired only on those questions is registered again, so the caller
/// still hears when its delegates settle); otherwise the handled parts are cut
/// out of its text. Call it in a transaction; on `Drop` the caller deletes the
/// queue entry.
pub(crate) fn recheck_prompt_mail(tx: &Connection, pending: &str) -> Result<PromptRecheck> {
    let Some(raw) = tx
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [prompt_mail_key(pending)],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(PromptRecheck::Keep);
    };
    let record: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let Some(text) = tx
        .query_row(
            "SELECT submitted_prompt FROM thread_pending_steers WHERE id=?1",
            [pending],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(PromptRecheck::Keep);
    };
    let caller = record["threadId"].as_str().unwrap_or_default();
    let mut open = Vec::new();
    let mut handled = Vec::new();
    for message in record["messages"].as_array().into_iter().flatten() {
        let id = message["id"].as_str().unwrap_or_default();
        if inbox::handled(tx, caller, id)? {
            handled.push(message.clone());
        } else {
            open.push(message.clone());
        }
    }
    if handled.is_empty() {
        return Ok(PromptRecheck::Keep);
    }
    if open.is_empty() && record["standalone"] == true {
        let rearmed = match record.get("rearm").filter(|r| r.is_object()) {
            Some(wake) => rearm_delegate_wake(tx, caller, wake)?,
            None => true,
        };
        if rearmed {
            tx.execute("DELETE FROM kv WHERE key=?1", [prompt_mail_key(pending)])?;
            return Ok(PromptRecheck::Drop);
        }
    }
    let mut trimmed = text;
    for message in &handled {
        // Each block starts with the line break before it.
        trimmed = trimmed.replacen(message["block"].as_str().unwrap_or_default(), "", 1);
    }
    tx.execute(
        "UPDATE thread_pending_steers SET submitted_prompt=?2, display_prompt=?2 WHERE id=?1",
        params![pending, trimmed],
    )?;
    let mut updated = record.clone();
    updated["messages"] = json!(open);
    tx.execute(
        "UPDATE kv SET value=?2 WHERE key=?1",
        params![prompt_mail_key(pending), updated.to_string()],
    )?;
    // The task context names the questions the text quotes.
    let context_key = format!("cli:peer-work:pending:{pending}");
    if let Some(task) = record["taskTurnId"].as_str() {
        tx.execute("DELETE FROM kv WHERE key=?1", [&context_key])?;
        if let Some(context) = crate::service::peer_work::context(tx, caller, task, &trimmed)? {
            tx.execute(
                "INSERT INTO kv(key,value) VALUES(?1,?2)",
                params![context_key, context.to_string()],
            )?;
        }
    }
    Ok(PromptRecheck::Rewrite(trimmed))
}

/// Registers again a delegate wake whose report was dropped unread. Nothing to
/// do when the caller already has a wake on the same delegates; false when it
/// is at the cap, so the report is delivered instead and no wake is lost.
fn rearm_delegate_wake(tx: &Connection, caller: &str, wake: &Value) -> Result<bool> {
    let members: Vec<String> = serde_json::from_value(wake["members"].clone()).unwrap_or_default();
    if members.is_empty() || same_delegate_wake(tx, caller, &members)?.is_some() {
        return Ok(true);
    }
    if pending_count(tx, caller)? >= MAX_PENDING_WAKES {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2)",
        params![
            format!("cli:wake:{caller}:{}", Uuid::new_v4()),
            json!({"members": members, "createdAt": wake["createdAt"], "taskTurnId": wake["taskTurnId"]}).to_string()
        ],
    )?;
    Ok(true)
}

/// The caller's pending delegate wake on exactly `members`, if any.
fn same_delegate_wake(
    conn: &Connection,
    caller: &str,
    members: &[String],
) -> Result<Option<String>> {
    let wanted: HashSet<&str> = members.iter().map(String::as_str).collect();
    let mut stmt = conn.prepare("SELECT key,value FROM kv WHERE key GLOB ?1")?;
    let rows = stmt
        .query_map([format!("cli:wake:{caller}:*")], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for (key, raw) in rows {
        let Ok(record) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        if record["kind"] == "mail" {
            continue;
        }
        let have: HashSet<&str> = record["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if have == wanted {
            return Ok(key.rsplit(':').next().map(str::to_owned));
        }
    }
    Ok(None)
}

/// Takes the record of the mail queued prompt `pending` carries when it starts
/// a turn: the ids, which that turn's unread-mail notice leaves out.
pub(crate) fn take_prompt_mail(tx: &Connection, pending: &str) -> Result<Vec<String>> {
    let raw: Option<String> = tx
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [prompt_mail_key(pending)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    tx.execute("DELETE FROM kv WHERE key=?1", [prompt_mail_key(pending)])?;
    let record: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    Ok(record["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(str::to_owned))
        .collect())
}

/// Deletes what belongs to a queued prompt that will not start.
pub(crate) fn forget_prompt_mail(tx: &Connection, pending: &str) -> Result<()> {
    tx.execute("DELETE FROM kv WHERE key=?1", [prompt_mail_key(pending)])?;
    Ok(())
}

/// Stores a mail wake on mail that is not in the inbox yet; its receipt.
fn insert_mail_wake(
    c: &Connection,
    caller: &str,
    turn: Option<&str>,
    filter: &MailFilter,
    lifetime: Option<Duration>,
) -> Result<Value> {
    let lifetime = lifetime
        .unwrap_or(MAIL_WAKE_LIFETIME)
        .clamp(Duration::from_secs(1), MAIL_WAKE_MAX_LIFETIME);
    let expires = (chrono::Utc::now()
        + chrono::Duration::from_std(lifetime).unwrap_or(chrono::Duration::days(1)))
    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    ensure_below_cap(c, caller)?;
    // `--new` semantics: mail already waiting is the caller's to read now.
    let seen = inbox::matching_ids(c, caller, filter)?;
    let task = turn
        .map(|turn| crate::service::peer_work::root_turn(c, caller, turn))
        .transpose()?;
    let id = Uuid::new_v4().to_string();
    c.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2)",
        params![
            format!("cli:wake:{caller}:{id}"),
            json!({"kind":"mail","filter":filter,"seen":seen,"createdAt":now_rfc3339(),"expiresAt":expires,"taskTurnId":task}).to_string()
        ],
    )?;
    Ok(json!({
        "registered": true, "wakeId": id, "threadId": caller, "kind": "mail", "filter": filter, "expiresAt": expires,
        "behavior": "When new mail matching this filter arrives in your inbox, its previews join your running turn if your harness takes steers, or are queued as your next turn. Mail you were already shown does not fire it. If nothing matches before expiresAt, the wake is dropped and a status note is left in your inbox. You may end your turn now.",
    }))
}

fn wake_members(conn: &Connection, ids: &[String]) -> Result<Vec<ThreadWakeMemberDto>> {
    let mut members = Vec::new();
    for id in ids {
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT COALESCE(agent_name,title),status FROM threads WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (name, status) = match row {
            Some(row) => row,
            // A delegate on another device, as it last reported.
            None => super::remote::member_label(conn, id)?,
        };
        members.push(ThreadWakeMemberDto {
            thread_id: id.clone(),
            name,
            status,
        });
    }
    Ok(members)
}

impl Supervisor {
    /// One-shot: when every listed delegate settles (or one blocks or stalls),
    /// queue a single turn on the caller carrying their outcomes. The only path
    /// by which delegates wake their parent, and only because the parent asked.
    pub fn register_wake(&self, caller: &str, ids: &[String]) -> Result<Value> {
        ensure!(
            !ids.is_empty() && ids.len() <= 20,
            "wake on 1 to 20 threads"
        );
        let caller_thread = self.get_thread(caller)?;
        self.ensure_prompt_allowed(&caller_thread)?;
        let fresh = Uuid::new_v4().to_string();
        let (id, existing) = self.db.with(|c| {
            for member in ids {
                ensure!(
                    is_descendant(c, caller, member)?,
                    "you can only wake on your own delegates; {member} is not one"
                );
            }
            let task = caller_thread
                .active_turn_id
                .as_deref()
                .map(|turn| crate::service::peer_work::root_turn(c, caller, turn))
                .transpose()?;
            // The same delegates again: one wake, or they would report twice.
            // It now belongs to the current task.
            if let Some(existing) = same_delegate_wake(c, caller, ids)? {
                if let Some(task) = task {
                    c.execute(
                        "UPDATE kv SET value=json_set(value,'$.taskTurnId',?2) WHERE key=?1",
                        params![format!("cli:wake:{caller}:{existing}"), task],
                    )?;
                }
                return Ok((existing, true));
            }
            ensure_below_cap(c, caller)?;
            c.execute(
                "INSERT INTO kv(key,value) VALUES(?1,?2)",
                params![
                    format!("cli:wake:{caller}:{fresh}"),
                    json!({"members":ids,"createdAt":now_rfc3339(),"taskTurnId":task}).to_string()
                ],
            )?;
            Ok((fresh, false))
        })?;
        self.emit_wake_registered(caller);
        let mut receipt = json!({"registered":true,"wakeId":id,"threadId":caller,"members":ids,"behavior":"When all of these settle or one blocks or stalls, their report joins your running turn if your harness takes steers, or is queued as your next turn. You may end your turn now."});
        if existing {
            receipt["alreadyRegistered"] = json!(true);
        }
        Ok(receipt)
    }

    /// `thread wait --wake`: registers the wake unless it would fire at once,
    /// because every member has settled, or one blocks on something new or
    /// stalled. Then a wake would only replay that a moment later, so the
    /// caller gets it now, in the turn it is still running, with a warning for
    /// each settled member that holds an unread task from the caller in its
    /// inbox (mailed, never queued). A question that arrives between this check
    /// and the registration fires the wake, which reads states, not events.
    pub async fn wake_or_report(&self, caller: &str, ids: &[String]) -> Result<Value> {
        ensure!(
            !ids.is_empty() && ids.len() <= 20,
            "wake on 1 to 20 threads"
        );
        self.db.with(|c| {
            for member in ids {
                ensure!(
                    is_descendant(c, caller, member)?,
                    "you can only wake on your own delegates; {member} is not one"
                );
            }
            Ok(())
        })?;
        let stalls = match self
            .delegate_wake_report(caller, &json!({"members": ids}))
            .await?
        {
            WakeCheck::Ready((_, stalls, _, _)) => stalls,
            WakeCheck::Waiting(_) => {
                let mut receipt = self.register_wake(caller, ids)?;
                let open = self.db.with(|c| {
                    let mut open = Vec::new();
                    for member in ids {
                        open.extend(open_questions_to(c, caller, member)?.into_iter().map(
                            |q| json!({"id": q.id, "threadId": member, "subject": q.subject}),
                        ));
                    }
                    Ok(open)
                })?;
                if !open.is_empty() {
                    receipt["unansweredQuestions"] = json!(open);
                    receipt["note"] = json!("You were shown these questions and have not answered them; the wake does not repeat them. Answer with `pockymoe thread send NAME --in-reply-to ID \"...\"` before you end your turn.");
                }
                return Ok(receipt);
            }
        };
        let mut now = self
            .wait_threads_for(Some(caller), ids, false, Duration::ZERO)
            .await?;
        now["registered"] = json!(false);
        now["threadId"] = json!(caller);
        if !stalls.is_empty() {
            self.db.with(|c| {
                for member in &stalls {
                    coordination::mark_stall_reported(c, member, caller)?;
                }
                Ok(())
            })?;
        }
        if now["blocked"] == true || now["stalled"] == true || now["allSettled"] != true {
            let what = now["next"].as_str().unwrap_or_default().to_owned();
            now["next"] = json!(format!("No wake was registered, because this is what it would report now. {what} For the others, register the wake again afterwards."));
            return Ok(now);
        }
        let unstarted = self.db.with(|c| {
            let mut waiting = Vec::new();
            for member in ids {
                let count: i64 = c.query_row(
                    "SELECT COUNT(*) FROM kv WHERE key GLOB ?1
                       AND json_extract(value,'$.fromThreadId')=?2
                       AND json_extract(value,'$.kind')='task'
                       AND json_extract(value,'$.readAt') IS NULL
                       AND json_extract(value,'$.acknowledgedAt') IS NULL",
                    params![format!("cli:inbox:{member}:*"), caller],
                    |r| r.get(0),
                )?;
                if count > 0 {
                    waiting.push(json!({"threadId": member, "unreadTasksFromYou": count}));
                }
            }
            Ok(waiting)
        })?;
        let next = if unstarted.is_empty() {
            "No wake was registered: these threads have already settled and nothing is queued for them, so their last results are here. If you meant to wait for new work, queue it first (`pockymoe thread send NAME --task TEXT`) and then register the wake."
        } else {
            "No wake was registered: these threads are idle. A task you sent sits unread in a delegate's inbox (`unstartedTasks`): inbox delivery never starts a turn. Send it again with `thread send NAME --task TEXT` (the mailed copy stays in its inbox; say so in the new message or it may be read as a second task), then register the wake."
        };
        now["unstartedTasks"] = json!(unstarted);
        now["next"] = json!(next);
        Ok(now)
    }

    /// `inbox wait --wake`: mail that matches and was not shown to the caller
    /// yet is returned now; only without any is the wake registered. One
    /// transaction, so an answer faster than the registration is never missed.
    pub fn mail_wake_or_report(
        &self,
        caller: &str,
        filter: &MailFilter,
        lifetime: Option<Duration>,
    ) -> Result<Value> {
        filter.validate()?;
        let caller_thread = self.get_thread(caller)?;
        self.ensure_prompt_allowed(&caller_thread)?;
        let (arrived, receipt) = self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let shown = inbox::shown_ids(&tx, caller)?;
            let mut arrived = Vec::new();
            for mail in inbox::matching(&tx, caller, filter, &shown, 50)? {
                let id = mail["id"].as_str().unwrap_or_default();
                arrived.extend(inbox::take(&tx, caller, id)?);
                tx.execute(
                    "DELETE FROM kv WHERE key=?1",
                    [format!("cli:ask:{caller}:{id}")],
                )?;
            }
            let receipt = if arrived.is_empty() {
                let turn = caller_thread.active_turn_id.as_deref();
                insert_mail_wake(&tx, caller, turn, filter, lifetime)?
            } else {
                Value::Null
            };
            tx.commit()?;
            Ok((arrived, receipt))
        })?;
        if arrived.is_empty() {
            self.emit_wake_registered(caller);
            return Ok(receipt);
        }
        Ok(json!({
            "registered": false, "threadId": caller, "kind": "mail", "filter": filter,
            "messages": arrived,
            "next": "No wake was registered: this matching mail had already arrived. Handle it and acknowledge it with `pockymoe inbox ack ID...`. If you wait for more, register the wake again.",
        }))
    }

    /// One-shot: when mail matching `filter` that was not already waiting
    /// arrives in the caller's inbox, deliver its previews like a delegate wake.
    /// Works for mail from any device, so it is how a caller waits for work it
    /// sent to another device.
    ///
    /// A mail wake expires (24 hours unless `lifetime` says otherwise, at most
    /// 7 days): mail that never comes must not hold one of the caller's three
    /// wakes forever. Expiry leaves a passive status note in the caller's inbox.
    pub fn register_mail_wake(
        &self,
        caller: &str,
        filter: &MailFilter,
        lifetime: Option<Duration>,
    ) -> Result<Value> {
        filter.validate()?;
        let caller_thread = self.get_thread(caller)?;
        self.ensure_prompt_allowed(&caller_thread)?;
        let receipt = self.db.with(|c| {
            let turn = caller_thread.active_turn_id.as_deref();
            insert_mail_wake(c, caller, turn, filter, lifetime)
        })?;
        self.emit_wake_registered(caller);
        Ok(receipt)
    }

    /// The caller's wakes that have not fired, and optionally cancels some:
    /// `cancel` names wake ids, `all` every one. A cancelled wake never fires.
    pub fn manage_wakes(&self, caller: &str, cancel: &[String], all: bool) -> Result<Value> {
        let mut cancelled = Vec::new();
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let ids: Vec<String> = if all {
                let mut stmt = tx.prepare("SELECT key FROM kv WHERE key GLOB ?1")?;
                let keys = stmt
                    .query_map([format!("cli:wake:{caller}:*")], |r| r.get::<_, String>(0))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                keys.iter()
                    .filter_map(|key| key.rsplit(':').next().map(str::to_owned))
                    .collect()
            } else {
                cancel.to_vec()
            };
            for id in ids {
                ensure!(
                    id.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '-'),
                    "invalid wake id {id}"
                );
                if tx.execute(
                    "DELETE FROM kv WHERE key=?1",
                    [format!("cli:wake:{caller}:{id}")],
                )? > 0
                {
                    cancelled.push(id);
                }
            }
            tx.commit()?;
            Ok(())
        })?;
        if !cancelled.is_empty() {
            self.emit_wake_registered(caller);
        }
        Ok(json!({
            "threadId": caller,
            "cancelled": cancelled,
            "pendingWakes": self.pending_wakes(caller)?,
            "limit": MAX_PENDING_WAKES,
        }))
    }

    /// Drops mail wakes past their `expiresAt` and tells each caller in its inbox.
    fn expire_mail_wakes(&self) -> Result<()> {
        let now = now_rfc3339();
        let expired = self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let rows: Vec<(String, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT key,value FROM kv WHERE key GLOB 'cli:wake:*'
                       AND json_extract(value,'$.kind')='mail'
                       AND json_extract(value,'$.expiresAt') IS NOT NULL
                       AND julianday(json_extract(value,'$.expiresAt')) <= julianday(?1)",
                )?;
                let rows = stmt
                    .query_map([&now], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                rows
            };
            let mut callers = Vec::new();
            for (key, raw) in rows {
                let caller = key.split(':').nth(2).unwrap_or_default().to_string();
                let registered: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
                let filter: MailFilter =
                    serde_json::from_value(registered["filter"].clone()).unwrap_or_default();
                // Mail that matches is the wake's to report, not to expire.
                let mut seen: Vec<String> =
                    serde_json::from_value(registered["seen"].clone()).unwrap_or_default();
                seen.extend(inbox::shown_ids(&tx, &caller)?);
                if !inbox::matching(&tx, &caller, &filter, &seen, 1)?.is_empty() {
                    continue;
                }
                tx.execute("DELETE FROM kv WHERE key=?1", [&key])?;
                let exists = tx
                    .query_row("SELECT 1 FROM threads WHERE id=?1", [&caller], |_| Ok(()))
                    .optional()?
                    .is_some();
                if exists {
                    inbox::store(
                        &tx,
                        &caller,
                        &Uuid::new_v4().to_string(),
                        None,
                        &format!(
                            "The mail wake you registered at {} expired: no matching mail arrived (filter: {}). If you still depend on it, check the sender (`pockymoe thread status ID`, `pockymoe outbox`) and register the wake again.",
                            registered["createdAt"].as_str().unwrap_or("an earlier time"),
                            registered["filter"]
                        ),
                        &now,
                        inbox::Envelope {
                            turn_id: None,
                            subject: Some("Mail wake expired"),
                            kind: "status",
                            in_reply_to: None,
                            topic_key: None,
                        },
                    )?;
                    callers.push(caller);
                }
            }
            tx.commit()?;
            Ok(callers)
        })?;
        for caller in expired {
            self.emit_wake_registered(&caller);
        }
        Ok(())
    }

    fn emit_wake_registered(&self, caller: &str) {
        // A wake registered on delegates that already settled fires at once.
        self.notify_interaction();
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: caller.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"wake_registered"}),
        });
    }

    /// Wakes `thread` registered that have not fired, for its detail view.
    pub fn pending_wakes(&self, thread: &str) -> Result<Vec<ThreadPendingWakeDto>> {
        self.db.with(|c| {
            let mut stmt = c.prepare("SELECT key,value FROM kv WHERE key GLOB ?1 ORDER BY key")?;
            let rows = stmt
                .query_map([format!("cli:wake:{thread}:*")], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut wakes = Vec::new();
            for (key, raw) in rows {
                let Ok(record) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                let id = key.rsplit(':').next().unwrap_or_default().to_string();
                let created_at = record["createdAt"].as_str().map(str::to_owned);
                if record["kind"] == "mail" {
                    let filter: MailFilter =
                        serde_json::from_value(record["filter"].clone()).unwrap_or_default();
                    let mut from = Vec::new();
                    for sender in &filter.from_thread_ids {
                        let local = wake_members(c, std::slice::from_ref(sender))?.remove(0);
                        from.push(ThreadWakeMemberDto {
                            name: match local.name {
                                Some(name) => Some(name),
                                None => sender_name(c, thread, sender)?,
                            },
                            ..local
                        });
                    }
                    // Clients from before `kind` list members: the local senders.
                    let members = from
                        .iter()
                        .filter(|m| m.status.is_some())
                        .cloned()
                        .collect();
                    wakes.push(ThreadPendingWakeDto {
                        id,
                        created_at,
                        members,
                        kind: "mail".into(),
                        mail: Some(ThreadPendingMailWakeDto {
                            from,
                            kinds: filter.kinds,
                            in_reply_to: filter.in_reply_to,
                        }),
                    });
                    continue;
                }
                let ids: Vec<String> = record["members"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                wakes.push(ThreadPendingWakeDto {
                    id,
                    created_at,
                    members: wake_members(c, &ids)?,
                    kind: "threads".into(),
                    mail: None,
                });
            }
            wakes.sort_by(|a, b| a.created_at.cmp(&b.created_at));
            Ok(wakes)
        })
    }

    /// The report of a delegate wake that is ready to fire, the members whose
    /// stall it reports, the questions to the caller it quotes and whether it
    /// says nothing else (it fired only on those questions); or, for one that
    /// is not ready, when it becomes ready with no event to say so.
    async fn delegate_wake_report(
        &self,
        caller: &str,
        registered: &Value,
    ) -> Result<WakeCheck<(String, Vec<String>, Carried, bool)>> {
        let members: Vec<String> =
            serde_json::from_value(registered["members"].clone()).unwrap_or_default();
        let mut states = Vec::new();
        let mut fresh_stalls = Vec::new();
        let mut recheck: Option<Duration> = None;
        for member in &members {
            let Ok((state, stall)) = self.member_state_detail(member).await else {
                continue;
            };
            if state["state"] == "stalled" {
                // A stall fires each caller's wake once; a wake registered again
                // after hearing about it waits for the delegate to change.
                let told = stall
                    .record
                    .as_ref()
                    .is_some_and(|record| coordination::stall_reported_to(record, caller));
                if !told {
                    fresh_stalls.push(member.clone());
                }
            }
            if let Some(due) = stall.due {
                recheck = Some(recheck.map_or(due, |at| at.min(due)));
            }
            states.push(state);
        }
        // A blocked member's questions to the caller are quoted in full, with the
        // command that answers them, so the wake turn can reply at once. A
        // question the caller read or another Supervisor prompt carried to it (a
        // mail wake, a `thread ask` delivery, an earlier report) is not quoted
        // again, and a member blocked only on such questions is no news: the
        // wake then waits for it to settle or ask something new.
        let mut questions = std::collections::HashMap::new();
        let mut blocked = false;
        let mut only_questions = true;
        let mut told_members = HashSet::new();
        for s in states.iter().filter(|s| s["state"] == "blocked") {
            let Some(member) = s["threadId"].as_str() else {
                continue;
            };
            let open = self.db.with(|c| open_questions_to(c, caller, member))?;
            let waiting = s["waitingOn"].as_array().map_or(0, Vec::len);
            let fresh: Vec<_> = open
                .iter()
                .filter(|q| !q.shown)
                .take(QUOTED_QUESTIONS)
                .cloned()
                .collect();
            let told = !open.is_empty() && fresh.is_empty() && waiting == open.len();
            blocked |= !told;
            only_questions &= waiting == open.len();
            if told {
                told_members.insert(member.to_string());
            }
            questions.insert(member.to_string(), fresh);
        }
        // `settled` includes `blocked`; a member blocked only on what the caller
        // was already told is still waiting for the caller, not news.
        let all_settled = states.iter().all(|s| {
            s["settled"] == true
                && !s["threadId"]
                    .as_str()
                    .is_some_and(|member| told_members.contains(member))
        });
        let ready = all_settled || blocked || !fresh_stalls.is_empty();
        if !ready {
            return Ok(WakeCheck::Waiting(recheck));
        }
        let mut asked: Carried = Vec::new();
        let lines = states
            .iter()
            .map(|s| {
                let label = s["name"].as_str().map_or_else(
                    || s["threadId"].as_str().unwrap_or("").to_string(),
                    |n| format!("{n} ({})", s["threadId"].as_str().unwrap_or("")),
                );
                let mut line = format!("- {label}: {}", s["state"].as_str().unwrap_or(""));
                if let Some(waiting) = s["waitingOn"].as_array() {
                    let waiting = waiting
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join("; ");
                    line.push_str(&format!(", waiting on: {waiting}"));
                }
                let target = s["name"]
                    .as_str()
                    .or(s["threadId"].as_str())
                    .unwrap_or("ID");
                for OpenQuestion {
                    id,
                    subject,
                    text,
                    reply_to,
                    ..
                } in s["threadId"]
                    .as_str()
                    .and_then(|member| questions.get(member))
                    .into_iter()
                    .flatten()
                {
                    let body = if text.chars().count() > QUESTION_EXCERPT {
                        format!(
                            "{}\n  [Truncated; read it all with `pockymoe inbox read {id}`]",
                            clip(text, QUESTION_EXCERPT)
                        )
                    } else {
                        text.clone()
                    };
                    let block = format!(
                        "\n  question {id} | {subject}:\n  {}\n  answer with: {}",
                        body.replace('\n', "\n  "),
                        answer_command(reply_to.as_deref().unwrap_or(target), id)
                    );
                    line.push_str(&block);
                    asked.push((id.clone(), block));
                }
                if let Some(failures) = s["consecutiveFailures"].as_i64().filter(|n| *n > 0) {
                    line.push_str(&format!(", {failures} failed turns in a row"));
                }
                if let Some(outcome) = coordination::outcome_line(&s["outcome"]) {
                    line.push_str(&format!("\n  outcome: {}", clip(&outcome, WAKE_EXCERPT)));
                }
                // A stalled delegate's last closing message belongs to an earlier
                // task; next to the stall it reads as this task's result.
                if let Some(message) = s["lastTurn"]["closingMessage"]
                    .as_str()
                    .filter(|_| s["state"] != "stalled")
                {
                    line.push_str(&format!(
                        "\n  closing message: {}",
                        clip(message, WAKE_EXCERPT)
                    ));
                }
                line
            })
            .collect::<Vec<_>>()
            .join("\n");
        use crate::service::peer_work::{WAKE_BLOCKED, WAKE_NOTE, WAKE_SETTLED, WAKE_STALLED};
        let header = if blocked {
            WAKE_BLOCKED
        } else if !fresh_stalls.is_empty() {
            WAKE_STALLED
        } else {
            WAKE_SETTLED
        };
        let hint = if fresh_stalls.is_empty() {
            String::new()
        } else {
            format!("\n\n{}", coordination::STALLED_NEXT)
        };
        // It fired only on the questions it quotes: some member is blocked and
        // none stalled, settled for good or blocked on anything else.
        let standalone = fresh_stalls.is_empty()
            && only_questions
            && states.iter().any(|s| s["state"] == "blocked")
            && states
                .iter()
                .all(|s| s["state"] == "blocked" || s["settled"] != true);
        Ok(WakeCheck::Ready((
            format!(
                "{header}{WAKE_NOTE}{lines}{hint}\n\nVerify results before acting on them. Full transcripts: pockymoe transcript ID --limit 1"
            ),
            fresh_stalls,
            asked,
            standalone,
        )))
    }

    /// The report of a mail wake whose mail has arrived, the messages it
    /// previews and whether that is all it has to say. Mail another Supervisor
    /// prompt already carried to the caller (a delegate wake that quoted it, an
    /// earlier mail wake, a `thread ask` delivery) is not new: it neither fires
    /// the wake nor appears in its report.
    fn mail_wake_report(
        &self,
        caller: &str,
        registered: &Value,
    ) -> Result<Option<(String, Carried, bool)>> {
        let filter: MailFilter =
            serde_json::from_value(registered["filter"].clone()).unwrap_or_default();
        let mut seen: Vec<String> =
            serde_json::from_value(registered["seen"].clone()).unwrap_or_default();
        self.db.with(|c| {
            seen.extend(inbox::shown_ids(c, caller)?);
            let mut mail = inbox::matching(c, caller, &filter, &seen, 50)?;
            // A command the caller is blocked in returns it first.
            mail.retain(|mail| !self.interaction.wait_covers_mail(caller, mail));
            if mail.is_empty() {
                return Ok(None);
            }
            let mut lines: Vec<String> = Vec::new();
            let mut carried: Carried = Vec::new();
            for message in mail.iter().take(MAIL_PREVIEWS) {
                // Another account's mail: no subject, text or names in the
                // prompt, only what it is and where to read it.
                // A plugin's mail: neither its subject nor its text, which carry
                // what other people wrote (a Plane issue), outside its data fence.
                if let Some(label) = inbox::plugin_mail_label(message) {
                    lines.push(format!(
                        "- {label} · message {}",
                        message["id"].as_str().unwrap_or("")
                    ));
                    continue;
                }
                if !message["fromProject"].is_null() {
                    lines.push(format!(
                        "- {} project mail from {} · message {}\n  (written by another account; read it with `pockymoe inbox read {}`)",
                        message["kind"].as_str().unwrap_or("status"),
                        message["replyTo"].as_str().unwrap_or("another device"),
                        message["id"].as_str().unwrap_or(""),
                        message["id"].as_str().unwrap_or(""),
                    ));
                    continue;
                }
                let from = message["fromThreadId"].as_str();
                let sender = match from {
                    Some(thread) => {
                        let name = sender_name(c, caller, thread)?;
                        let address = match message["replyTo"].as_str() {
                            Some(remote) => remote.to_string(),
                            None => thread.to_string(),
                        };
                        match name.map(|n| super::peer::display_name(&n)) {
                            Some(name) => format!("{name} [{address}]"),
                            None => address,
                        }
                    }
                    None => "the owner".into(),
                };
                let text = message["text"].as_str().unwrap_or("").replace('\n', " ");
                lines.push(format!(
                    "- {} \"{}\" from {sender} · message {}\n  {}",
                    message["kind"].as_str().unwrap_or("status"),
                    message["subject"].as_str().unwrap_or("(no subject)"),
                    message["id"].as_str().unwrap_or(""),
                    clip(text.trim(), MAIL_EXCERPT)
                ));
            }
            for (message, line) in mail.iter().zip(&lines) {
                if let Some(id) = message["id"].as_str() {
                    carried.push((id.to_string(), format!("\n{line}")));
                }
            }
            let more = if mail.len() > MAIL_PREVIEWS {
                format!(
                    "\n{} more matching messages are waiting: `pockymoe inbox list`.",
                    mail.len() - MAIL_PREVIEWS
                )
            } else {
                String::new()
            };
            Ok(Some((
                format!(
                    "{}{}{}{more}\n\nRead each in full with `pockymoe inbox read MESSAGE_ID`; acknowledge what you handled with `pockymoe inbox ack MESSAGE_ID...`. Reply with `pockymoe thread send SENDER --in-reply-to MESSAGE_ID TEXT` (for another device's mail, SENDER is its replyTo).",
                    crate::service::peer_work::WAKE_MAIL,
                    crate::service::peer_work::WAKE_MAIL_NOTE,
                    lines.join("\n")
                ),
                carried,
                mail.len() <= MAIL_PREVIEWS,
            )))
        })
    }

    /// Fires the pending wakes that are ready; with `expire`, first drops mail
    /// wakes past their `expiresAt`. The interaction worker calls it when
    /// something that can make a wake ready changed (`WakeScan`).
    pub(super) async fn fire_wakes(&self, expire: bool) -> Result<WakeScan> {
        if expire {
            self.expire_mail_wakes()?;
        }
        // Delegate wakes first: when one quotes a question a mail wake of the
        // same caller also matches, the question arrives once, quoted in full
        // with how to answer it, and the mail wake keeps waiting for new mail.
        let wakes: Vec<(String, String)> = self.db.with(|c| {
            let mut stmt = c.prepare(
                "SELECT key,value FROM kv WHERE key GLOB 'cli:wake:*'
                 ORDER BY json_extract(value,'$.kind') IS 'mail', key",
            )?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        })?;
        let mut scan = WakeScan::default();
        for (key, raw) in wakes {
            let caller = key.split(':').nth(2).unwrap_or_default().to_string();
            let Ok(registered) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            scan.watched.insert(caller.clone());
            let mail = registered["kind"] == "mail";
            let (text, stalls, carried, standalone) = if mail {
                let filter: MailFilter =
                    serde_json::from_value(registered["filter"].clone()).unwrap_or_default();
                scan.watched.extend(filter.from_thread_ids);
                match self.mail_wake_report(&caller, &registered)? {
                    Some((text, carried, standalone)) => (text, Vec::new(), carried, standalone),
                    None => continue,
                }
            } else {
                let members: Vec<String> =
                    serde_json::from_value(registered["members"].clone()).unwrap_or_default();
                // The `thread wait` it is blocked in reports them; when that
                // returns, the worker looks again.
                let waited = self.interaction.wait_covers_threads(&caller, &members);
                scan.watched.extend(members);
                if waited {
                    continue;
                }
                match self.delegate_wake_report(&caller, &registered).await? {
                    WakeCheck::Ready(report) => report,
                    WakeCheck::Waiting(recheck) => {
                        if let Some(due) = recheck {
                            scan.recheck = Some(scan.recheck.map_or(due, |at| at.min(due)));
                        }
                        continue;
                    }
                }
            };
            // A running turn that takes steers hears the report now, e.g. Claude
            // waiting on a native subagent; otherwise it is the caller's next turn.
            let steer_turn = self.get_thread(&caller).ok().and_then(|thread| {
                let steer = thread
                    .provider_session_id
                    .as_deref()
                    .is_some_and(|session| {
                        self.runtime(thread.provider).is_ok_and(|runtime| {
                            runtime
                                .session_negotiated_caps(thread.agent_id.as_deref(), session)
                                .turns
                                .steer
                        })
                    });
                thread
                    .active_turn_id
                    .filter(|_| steer && thread.status == "running")
            });
            let now = now_rfc3339();
            let pending = Uuid::new_v4().to_string();
            // Dropped unread, a delegate wake that fired only on questions is
            // registered again (`recheck_prompt_mail`).
            let rearm = (!mail && standalone).then(|| {
                json!({"members": registered["members"], "createdAt": registered["createdAt"],
                       "taskTurnId": registered["taskTurnId"]})
            });
            let mut claimed = false;
            let queued = self.db.with(|c| {
                let tx = c.unchecked_transaction()?;
                // Something else showed the caller this mail since the report
                // was written: it is written again without it.
                for (id, _) in &carried {
                    if inbox::get(&tx, &caller, id).map_or(true, |mail| inbox::was_shown(&mail)) {
                        claimed = true;
                        return Ok(false);
                    }
                }
                // Another tick may have fired it meanwhile.
                if tx
                    .query_row("SELECT 1 FROM kv WHERE key=?1", [&key], |_| Ok(()))
                    .optional()?
                    .is_none()
                {
                    return Ok(false);
                }
                let exists = tx
                    .query_row("SELECT 1 FROM threads WHERE id=?1", [&caller], |_| Ok(()))
                    .optional()?
                    .is_some();
                if exists {
                    enqueue(&tx, &pending, &caller, &text, None, &now)?;
                    tx.execute(
                        "INSERT INTO kv(key,value) VALUES(?1,'system')",
                        [format!("cli:prompt-origin:{pending}")],
                    )?;
                    match &steer_turn {
                        // Held for that turn, so the queue worker cannot start it too.
                        Some(turn) => {
                            tx.execute(
                                "UPDATE thread_pending_steers SET delivery='cli-steer',turn_id=?2 WHERE id=?1",
                                params![pending, turn],
                            )?;
                        }
                        None => {
                            wake_task_context(&tx, &caller, &pending, &registered, &text)?;
                            record_prompt_mail(
                                &tx,
                                &pending,
                                &caller,
                                &carried,
                                standalone,
                                registered["taskTurnId"].as_str(),
                                rearm.as_ref(),
                            )?;
                        }
                    }
                    for member in &stalls {
                        coordination::mark_stall_reported(&tx, member, &caller)?;
                    }
                    // The report carries this mail: no other wake, `thread ask`
                    // delivery or reminder delivers it again.
                    let ids: Vec<String> = carried.iter().map(|(id, _)| id.clone()).collect();
                    inbox::mark_prompted(&tx, &caller, &ids, &now)?;
                    for id in &ids {
                        tx.execute(
                            "DELETE FROM kv WHERE key=?1",
                            [format!("cli:ask:{caller}:{id}")],
                        )?;
                        // A delegate wake quotes questions in full, so they are
                        // read; a mail wake only previews.
                        if !mail {
                            tx.execute(
                                "UPDATE kv SET value=json_set(value,'$.readAt',?2)
                                 WHERE key=?1 AND json_extract(value,'$.readAt') IS NULL",
                                params![format!("cli:inbox:{caller}:{id}"), now],
                            )?;
                        }
                    }
                }
                tx.execute("DELETE FROM kv WHERE key=?1", [&key])?;
                tx.commit()?;
                Ok(exists)
            })?;
            if claimed {
                scan.recheck = Some(Duration::from_millis(50));
                continue;
            }
            if queued && steer_turn.is_some() {
                if let Err(error) = self.steer_pending(&caller, &pending, true).await {
                    // This report might already be in the active turn. Keep it
                    // held for inspection, never repeat it as a continuation.
                    if error.is::<crate::actor::Unconfirmed>() {
                        let ids = carried.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
                        self.db
                            .with(|conn| super::notice::uncertain(conn, &caller, &ids))?;
                        tracing::warn!(thread_id = %caller, "wake delivery unconfirmed");
                        continue;
                    }
                    // A wake must not be lost: the turn ended or refused it, so
                    // it becomes the next turn, nested under the original task.
                    tracing::info!(%error, thread_id = %caller, "wake queued instead of steered");
                    self.db.with(|c| {
                        let tx = c.unchecked_transaction()?;
                        if tx.execute(
                            "UPDATE thread_pending_steers SET delivery='continuation',turn_id='' WHERE id=?1 AND delivery='cli-steer'",
                            [&pending],
                        )? > 0
                        {
                            wake_task_context(&tx, &caller, &pending, &registered, &text)?;
                            record_prompt_mail(
                                &tx,
                                &pending,
                                &caller,
                                &carried,
                                standalone,
                                registered["taskTurnId"].as_str(),
                                rearm.as_ref(),
                            )?;
                        }
                        tx.commit()?;
                        Ok(())
                    })?;
                }
            }
            // The report is a queued continuation, or may have become one.
            self.notify_interaction();
            self.bus.emit(ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: caller,
                timestamp: now,
                payload: json!({"reason":"pending_steer_updated"}),
            });
        }
        Ok(scan)
    }
}

/// What a pass over the pending wakes learned, for the interaction worker.
#[derive(Default)]
pub(super) struct WakeScan {
    /// Threads whose updates can make a pending wake ready: its callers, the
    /// members of delegate wakes and the senders mail wakes filter on.
    pub watched: HashSet<String>,
    /// When a waiting wake becomes ready with no event to announce it: a
    /// member's failing queue that is about to count as stalled.
    pub recheck: Option<Duration>,
}

/// A delegate wake's readiness.
enum WakeCheck<T> {
    Ready(T),
    /// Not ready; it may become ready, unannounced, after this long.
    Waiting(Option<Duration>),
}
