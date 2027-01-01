//! Delegation between devices of one owner (docs/cross-device-peer.zh.md §18).
//!
//! The device a delegate runs on (the target) keeps `peer:lineage:THREAD`: its
//! ancestors, nearest first, as the two Supervisors agreed at creation. Every
//! control request is checked against that record, never against what the
//! request says about itself. The device of a lineage's root, and the device of
//! a delegate's parent, keep `peer:delegate:ID` member records: the slot and
//! name the delegate holds, and what its device last confirmed about it.
use super::{
    agents::{is_descendant, MemberStall},
    coordination, inbox, RemoteSender,
};
use crate::{
    service::{MAX_LINEAGE_DEPTH, MAX_OPEN_AGENT_THREADS},
    Supervisor,
};
use anyhow::{anyhow, bail, ensure, Result};
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    any::Any,
    collections::BTreeSet,
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// A confirmed state older than this says nothing about now. The watcher
/// confirms a watched delegate at least every 10 seconds.
const FRESH: chrono::Duration = chrono::Duration::seconds(45);

const MEMBER: &str = "peer:delegate:";
const LINEAGE: &str = "peer:lineage:";
/// `DELEGATION:THREAD`, for threads that have a local parent instead of a
/// `peer:lineage:` record. Removed with the delegation's record.
const MADE: &str = "peer:delegation-thread:";

pub fn valid_name(name: &str) -> bool {
    super::agents::validate_name(name).is_ok()
}

/// A thread on one of the owner's devices. `here` marks this device; it is set
/// from this device's own identity, never from a request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRef {
    pub device_id: String,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
}

impl ThreadRef {
    pub fn is(&self, device: &str, thread: &str) -> bool {
        self.device_id.eq_ignore_ascii_case(device) && self.thread_id == thread
    }
}

/// What the target knows about a delegate's place in its lineage.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteLineage {
    pub delegation_id: String,
    /// The parent's device, for text a person or agent reads.
    pub device_name: String,
    pub parent_name: Option<String>,
    /// Nearest first; the last one is the root.
    pub ancestors: Vec<ThreadRef>,
    pub name: Option<String>,
    pub created_at: String,
}

impl RemoteLineage {
    pub fn parent(&self) -> Option<&ThreadRef> {
        self.ancestors.first()
    }
    pub fn root(&self) -> Option<&ThreadRef> {
        self.ancestors.last()
    }
}

/// A delegate (or a reservation for one) on another device.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMember {
    pub delegation_id: String,
    pub device_id: String,
    pub device_name: String,
    /// `None` while the creation is not confirmed yet.
    pub thread_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    pub ancestors: Vec<ThreadRef>,
    /// The local root whose slots and names this record counts against.
    pub root_here: Option<String>,
    /// Slots held: a batch's reservation, 1, or 0 once its last turn failed or
    /// was interrupted. Like a local thread, it keeps its name until closed.
    pub slots: i64,
    #[serde(default)]
    pub names: Vec<String>,
    pub open: bool,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub state: Option<Value>,
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub confirmed_at: Option<String>,
    #[serde(default)]
    pub unreachable_since: Option<String>,
    #[serde(default)]
    pub unreachable_reported: bool,
    /// The target's refusal of this device: `{code, message}`.
    #[serde(default)]
    pub refused: Option<Value>,
    /// A request whose result never arrived: `{operation, at}`. Reported until
    /// the next confirmed state, never sent again by itself.
    #[serde(default)]
    pub uncertain: Option<Value>,
    pub created_at: String,
}

impl RemoteMember {
    fn key(&self) -> String {
        match &self.thread_id {
            Some(thread) => format!("{MEMBER}{}:{thread}", self.delegation_id),
            None => format!("{MEMBER}{}", self.delegation_id),
        }
    }
    pub fn parent(&self) -> Option<&ThreadRef> {
        self.ancestors.first()
    }
    pub(super) fn active_child_of(&self, device: &str, parent: &str) -> bool {
        self.open
            && !self.deleted
            && self.refused.is_none()
            && self.unreachable_since.is_none()
            && self.device_id.eq_ignore_ascii_case(device)
            && self
                .parent()
                .is_some_and(|p| p.here && p.thread_id == parent)
    }
    fn under(&self, thread: &str) -> bool {
        self.ancestors
            .iter()
            .any(|a| a.here && a.thread_id == thread)
    }
}

/// A created thread as the target reports it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedMember {
    pub thread_id: String,
    pub name: Option<String>,
    pub title: Option<String>,
    pub ancestors: Vec<ThreadRef>,
    pub open: bool,
}

/// A request for slots and names below a local root.
pub struct Reservation {
    pub delegation_id: String,
    pub device_id: String,
    pub device_name: String,
    pub ancestors: Vec<ThreadRef>,
    pub names: Vec<String>,
    pub count: i64,
    /// A batch takes what is free and reports each member; one thread fails.
    pub batch: bool,
    /// `None` keeps the record for its parent only: the root, and with it the
    /// slots, are on another device.
    pub root: Option<String>,
}

// ---- The target's creation scope --------------------------------------------

/// Set by the Supervisor while it creates threads for a verified parent on
/// another device. Every thread created in the scope without a local parent
/// joins that parent's lineage in the transaction that creates it.
#[derive(Clone, Debug)]
pub struct Delegation {
    pub lineage: RemoteLineage,
    admission: Arc<Mutex<Admission>>,
}

#[derive(Debug)]
struct Admission {
    slots: i64,
    taken: BTreeSet<String>,
}

impl Delegation {
    pub fn new(lineage: RemoteLineage, slots: i64, taken: Vec<String>) -> Self {
        Self {
            lineage,
            admission: Arc::new(Mutex::new(Admission {
                slots,
                taken: taken.into_iter().collect(),
            })),
        }
    }

    /// Takes one granted slot and a name; both return when the creation fails.
    pub(crate) fn admit(&self, name: Option<&str>) -> Result<Admitted> {
        let mut admission = self.admission.lock().unwrap();
        ensure!(admission.slots > 0, "{}", full(MAX_OPEN_AGENT_THREADS));
        if let Some(name) = name {
            ensure!(
                !admission.taken.contains(name),
                "conflict: an open thread in this lineage is already named `{name}`; address it by name, or close it first"
            );
            admission.taken.insert(name.to_owned());
        }
        admission.slots -= 1;
        Ok(Admitted {
            admission: self.admission.clone(),
            name: name.map(str::to_owned),
            kept: false,
        })
    }

    pub(crate) fn name_free(&self, name: &str) -> bool {
        !self.admission.lock().unwrap().taken.contains(name)
    }
}

pub(crate) struct Admitted {
    admission: Arc<Mutex<Admission>>,
    name: Option<String>,
    kept: bool,
}
impl Admitted {
    pub(crate) fn keep(mut self) {
        self.kept = true;
    }
}
impl Drop for Admitted {
    fn drop(&mut self) {
        if !self.kept {
            let mut admission = self.admission.lock().unwrap();
            admission.slots += 1;
            if let Some(name) = &self.name {
                admission.taken.remove(name);
            }
        }
    }
}

/// A creation by a local parent whose lineage starts on another device.
#[derive(Clone)]
pub struct LocalDelegation {
    pub id: String,
    /// Names open threads of the lineage have, as its root said.
    pub taken: Vec<String>,
}

/// What the threads created in a task belong to.
#[derive(Clone)]
struct Scope {
    /// The remote parent's lineage they join.
    delegation: Option<Delegation>,
    /// The delegation a local parent creates them for, when its lineage's root
    /// is on another device.
    made_for: Option<LocalDelegation>,
    /// Lives as long as any task of the creation.
    _running: Arc<dyn Any + Send + Sync>,
}

tokio::task_local! { static SCOPE: Scope; }

/// The remote parent's delegation that threads are being created for in this
/// task, if any.
pub fn current_delegation() -> Option<Delegation> {
    SCOPE.try_with(|s| s.delegation.clone()).ok().flatten()
}

/// Whether the lineage that threads are being created in has an open thread
/// named `name` that this device may not know of.
pub fn name_taken_elsewhere(name: &str) -> bool {
    SCOPE
        .try_with(|scope| match (&scope.delegation, &scope.made_for) {
            (Some(delegation), _) => !delegation.name_free(name),
            (None, Some(local)) => local.taken.iter().any(|taken| taken == name),
            (None, None) => false,
        })
        .unwrap_or(false)
}

/// Runs `future` as the creation a remote parent asked for. `running` is kept
/// until the creation, with every task that inherits it, has ended.
pub async fn with_delegation<T>(
    delegation: Delegation,
    running: Arc<dyn Any + Send + Sync>,
    future: impl Future<Output = T>,
) -> T {
    let scope = Scope {
        delegation: Some(delegation),
        made_for: None,
        _running: running,
    };
    SCOPE.scope(scope, future).await
}

/// Runs `future` as a local parent's creation for `delegation`, and records
/// each thread it makes.
pub async fn with_local_delegation<T>(
    delegation: LocalDelegation,
    running: Arc<dyn Any + Send + Sync>,
    future: impl Future<Output = T>,
) -> T {
    let scope = Scope {
        delegation: None,
        made_for: Some(delegation),
        _running: running,
    };
    SCOPE.scope(scope, future).await
}

/// Carries this task's creation into a task spawned from it, which does not
/// inherit it by itself: `tokio::spawn(inherit_delegation(future))`.
pub fn inherit_delegation<F: Future>(future: F) -> impl Future<Output = F::Output> {
    let scope = SCOPE.try_with(Clone::clone).ok();
    async move {
        match scope {
            Some(scope) => SCOPE.scope(scope, future).await,
            None => future.await,
        }
    }
}

// ---- Records -----------------------------------------------------------------

fn full(open: i64) -> String {
    format!(
        "this thread already has {open} unfinished agent threads, which is the limit of \
         {MAX_OPEN_AGENT_THREADS} (threads on every device count). Do not retry: creating another \
         will fail the same way. Close delegates whose work you have collected with \
         `pockymoe thread close NAME`, wait for running ones, or reuse an idle peer instead of \
         creating more."
    )
}

/// Where a delegate's lineage on other devices is kept; deleted with it.
pub(crate) fn lineage_key(thread: &str) -> String {
    format!("{LINEAGE}{thread}")
}

pub(crate) fn lineage(conn: &Connection, thread: &str) -> Result<Option<RemoteLineage>> {
    Ok(conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [lineage_key(thread)],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .map(|raw| serde_json::from_str(&raw))
        .transpose()?)
}

pub(crate) fn record_lineage(
    conn: &Connection,
    thread: &str,
    delegation: &Delegation,
    name: Option<&str>,
) -> Result<()> {
    let record = RemoteLineage {
        name: name.map(str::to_owned),
        ..delegation.lineage.clone()
    };
    conn.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2)",
        params![lineage_key(thread), serde_json::to_string(&record)?],
    )?;
    Ok(())
}

/// Notes a thread made for a delegation of a local parent, in the transaction
/// that creates it.
pub(crate) fn record_made(conn: &Connection, thread: &str) -> Result<()> {
    let Some(LocalDelegation { id, .. }) = SCOPE.try_with(|s| s.made_for.clone()).ok().flatten()
    else {
        return Ok(());
    };
    conn.execute(
        "INSERT OR IGNORE INTO kv(key,value) VALUES(?1,?2)",
        params![format!("{MADE}{id}:{thread}"), now_rfc3339()],
    )?;
    Ok(())
}

fn local_parent(conn: &Connection, thread: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT parent_thread_id FROM threads WHERE id=?1",
            [thread],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// `thread`'s local ancestors, nearest first, and the lineage its topmost local
/// ancestor (or itself) has on other devices.
fn climb(conn: &Connection, thread: &str) -> Result<(Vec<String>, Option<RemoteLineage>)> {
    let (mut local, mut current) = (Vec::new(), thread.to_owned());
    // Lineages are shallow; the bound only guards against a corrupt loop.
    for _ in 0..16 {
        match local_parent(conn, &current)? {
            Some(parent) => {
                local.push(parent.clone());
                current = parent;
            }
            None => break,
        }
    }
    let remote = lineage(conn, &current)?;
    Ok((local, remote))
}

/// Whether the thread `sender` names, on the device the transport verified, is
/// an ancestor of local thread `id`.
pub(crate) fn controlled_by(conn: &Connection, sender: &RemoteSender, id: &str) -> Result<bool> {
    let (None, Some(thread)) = (&sender.project, &sender.thread_id) else {
        return Ok(false);
    };
    Ok(climb(conn, id)?.1.is_some_and(|lineage| {
        lineage
            .ancestors
            .iter()
            .any(|a| a.is(&sender.device_id, thread))
    }))
}

/// The part of `is_descendant` the local parent links do not answer: `id` has
/// no local parent, or is not a local thread.
pub(super) fn descends(conn: &Connection, ancestor: &str, id: &str) -> Result<bool> {
    if let Some(lineage) = lineage(conn, id)? {
        return Ok(lineage
            .ancestors
            .iter()
            .any(|a| a.here && a.thread_id == ancestor));
    }
    Ok(member(conn, id)?.is_some_and(|m| m.under(ancestor)))
}

pub(super) fn records(conn: &Connection) -> Result<Vec<RemoteMember>> {
    let mut stmt = conn.prepare("SELECT value FROM kv WHERE key GLOB ?1 ORDER BY key")?;
    let rows = stmt
        .query_map([format!("{MEMBER}*")], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .iter()
        .filter_map(|raw| serde_json::from_str(raw).ok())
        .collect())
}

pub(crate) fn member(conn: &Connection, thread: &str) -> Result<Option<RemoteMember>> {
    Ok(records(conn)?
        .into_iter()
        .find(|m| m.thread_id.as_deref() == Some(thread)))
}

fn save(conn: &Connection, member: &RemoteMember) -> Result<()> {
    conn.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![member.key(), serde_json::to_string(member)?],
    )?;
    Ok(())
}

/// Slots delegates on other devices (and reservations for them) hold below `root`.
pub(crate) fn remote_slots(conn: &Connection, root: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(json_extract(value,'$.slots')),0) FROM kv WHERE key GLOB ?1
           AND json_extract(value,'$.rootHere')=?2 AND json_extract(value,'$.open')=1",
        params![format!("{MEMBER}*"), root],
        |r| r.get(0),
    )?)
}

/// Names open remote delegates below `root` hold.
pub(crate) fn remote_names(conn: &Connection, root: &str) -> Result<Vec<String>> {
    Ok(records(conn)?
        .into_iter()
        .filter(|m| m.open && m.root_here.as_deref() == Some(root))
        .flat_map(|m| m.name.into_iter().chain(m.names))
        .collect())
}

pub(crate) fn open_slots(conn: &Connection, root: &str) -> Result<i64> {
    let local: i64 = conn.query_row(
        "SELECT COUNT(*) FROM threads WHERE root_thread_id=?1 AND closed_at IS NULL
           AND COALESCE(status,'idle') NOT IN ('completed','failed','interrupted')",
        [root],
        |r| r.get(0),
    )?;
    Ok(local + remote_slots(conn, root)?)
}

fn taken_names(conn: &Connection, root: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT agent_name FROM threads WHERE root_thread_id=?1 AND agent_name IS NOT NULL AND closed_at IS NULL",
    )?;
    let mut names = stmt
        .query_map([root], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    names.extend(remote_names(conn, root)?);
    Ok(names)
}

/// Whether `sender` is a delegate recorded here, on the device recorded for it.
pub(super) fn is_member(conn: &Connection, sender: &RemoteSender) -> Result<bool> {
    let (None, Some(thread)) = (&sender.project, &sender.thread_id) else {
        return Ok(false);
    };
    Ok(member(conn, thread)?
        .is_some_and(|m| !m.deleted && m.device_id.eq_ignore_ascii_case(&sender.device_id)))
}

/// A remote delegate's name (or title) and last confirmed state.
pub(super) fn member_label(
    conn: &Connection,
    thread: &str,
) -> Result<(Option<String>, Option<String>)> {
    let Some(m) = member(conn, thread)? else {
        return Ok((None, None));
    };
    let state = member_view(conn, &m)?["state"].as_str().map(str::to_owned);
    Ok((m.name.or(m.title), state))
}

/// Whether `thread` still owns delegates on other devices.
pub(crate) fn has_remote_children(conn: &Connection, thread: &str) -> Result<bool> {
    Ok(records(conn)?.iter().any(|m| {
        !m.deleted
            && m.parent()
                .is_some_and(|parent| parent.here && parent.thread_id == thread)
    }))
}

/// Work for `thread` still in this device's outbox: it has not reached the
/// delegate, so an idle state there does not mean it is done.
fn undelivered_work(conn: &Connection, thread: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM kv WHERE key GLOB 'peer:outbox:*'
           AND json_extract(value,'$.request.threadId')=?1
           AND json_extract(value,'$.request.delivery')='queue'",
        [thread],
        |r| r.get(0),
    )?)
}

/// Questions `thread` asked threads here that still want an answer: neither
/// answered, acknowledged, nor past the deadline of a question to its parent.
fn open_questions(conn: &Connection, thread: &str) -> Result<Vec<String>> {
    let now = now_rfc3339();
    let mut stmt = conn.prepare(inbox::OPEN_QUESTIONS)?;
    let rows = stmt
        .query_map([thread], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut open = Vec::new();
    for (id, subject, to) in rows {
        if !super::ask::is_over(&inbox::get(conn, &to, &id)?, &now) {
            open.push(format!("question {id} to {to}: {subject}"));
        }
    }
    Ok(open)
}

fn short(value: &str) -> String {
    super::agents::clip(value, 300)
}

/// The coordination state of a delegate on another device, from its last
/// confirmed report. Without a fresh one it is `unverified`, which never counts
/// as settled: an unreachable delegate is not a finished one.
fn member_view(conn: &Connection, m: &RemoteMember) -> Result<Value> {
    let thread = m.thread_id.as_deref().unwrap_or_default();
    let mut view = m.state.clone().unwrap_or_else(|| json!({}));
    for key in [
        "waitingOn",
        "outcome",
        "consecutiveFailures",
        "lastTurn",
        "title",
    ] {
        if view.get(key).is_none() {
            view[key] = Value::Null;
        }
    }
    view["threadId"] = json!(thread);
    view["deviceId"] = json!(m.device_id);
    view["deviceName"] = json!(m.device_name);
    view["name"] = json!(m.name);
    // Creation already supplied the title. A first listing or a listing
    // while offline cannot rely on a state refresh having arrived.
    if view["title"].as_str().is_none_or(|t| t.trim().is_empty()) {
        view["title"] = json!(m.title);
    }
    view["lastConfirmedAt"] = json!(m.confirmed_at);
    if let Some(uncertain) = &m.uncertain {
        view["unconfirmedRequest"] = uncertain.clone();
    }
    if m.deleted {
        view["state"] = json!("deleted");
        view["settled"] = json!(true);
        view["waitingOn"] = Value::Null;
        view["outcome"] = json!({"kind":"deleted"});
        return Ok(view);
    }
    if let Some(refused) = &m.refused {
        // Needs a person or coordinator now, like an approval nobody answered.
        let line = format!(
            "device {} refuses requests from this device ({}): {}",
            m.device_name,
            refused["code"].as_str().unwrap_or("refused"),
            short(refused["message"].as_str().unwrap_or(""))
        );
        view["lastConfirmedState"] = view["state"].clone();
        view["state"] = json!("blocked");
        view["settled"] = json!(false);
        view["refused"] = refused.clone();
        view["waitingOn"] = json!([line]);
        view["outcome"] =
            json!({"kind":"refused","code":refused["code"],"error":refused["message"]});
        return Ok(view);
    }
    let fresh = m.unreachable_since.is_none()
        && m.confirmed_at
            .as_deref()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| chrono::Utc::now() - at.with_timezone(&chrono::Utc) < FRESH);
    if !fresh {
        view["lastConfirmedState"] = view["state"].clone();
        view["state"] = json!("unverified");
        view["settled"] = json!(false);
        view["unreachableSince"] = json!(m.unreachable_since);
        view["waitingOn"] = Value::Null;
        view["outcome"] = Value::Null;
        return Ok(view);
    }
    let undelivered = undelivered_work(conn, thread)?;
    if undelivered > 0 && view["state"] != "running" && view["state"] != "blocked" {
        view["state"] = json!("queued");
        view["settled"] = json!(false);
        view["undeliveredCount"] = json!(undelivered);
        view["outcome"] = Value::Null;
    }
    if matches!(view["state"].as_str(), Some("running" | "blocked")) {
        let mut waiting: Vec<Value> = view["waitingOn"].as_array().cloned().unwrap_or_default();
        for question in open_questions(conn, thread)? {
            if !waiting.iter().any(|w| w == &question) {
                waiting.push(json!(question));
            }
        }
        if !waiting.is_empty() {
            view["state"] = json!("blocked");
            view["settled"] = json!(true);
            view["outcome"] = json!({"kind":"blocked","waitingOn":waiting});
            view["waitingOn"] = json!(waiting);
        }
    }
    Ok(view)
}

/// Keeps a remote stall where local ones are, so a wake reports it once.
fn sync_stall(conn: &Connection, thread: &str, state: &Value) -> Result<()> {
    let key = format!("cli:stall:{thread}");
    if state["state"] != "stalled" {
        conn.execute("DELETE FROM kv WHERE key=?1", [key])?;
        return Ok(());
    }
    let outcome = &state["outcome"];
    let previous: Option<Value> = conn
        .query_row("SELECT value FROM kv WHERE key=?1", [&key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let reported = previous
        .filter(|p| p["since"] == outcome["since"])
        .map(|p| p["reported"].clone())
        .unwrap_or_else(|| json!([]));
    conn.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![
            key,
            json!({"since":outcome["since"],"lastAt":now_rfc3339(),"failures":outcome["failures"],
                "error":outcome["error"],"reported":reported})
            .to_string()
        ],
    )?;
    Ok(())
}

/// The delegate contract of a first task from an ancestor on another device.
pub(crate) fn stage_contract(conn: &Connection, thread: &str, sender: &RemoteSender) -> Result<()> {
    let Some(address) = sender.reply_to() else {
        return Ok(());
    };
    let lineage = climb(conn, thread)?;
    let direct = lineage.0.is_empty()
        && lineage
            .1
            .as_ref()
            .and_then(RemoteLineage::parent)
            .is_some_and(|p| {
                p.is(
                    &sender.device_id,
                    sender.thread_id.as_deref().unwrap_or_default(),
                )
            });
    let name = lineage
        .1
        .filter(|_| direct)
        .and_then(|l| l.parent_name)
        .map(|n| super::peer::display_name(&n));
    let device = super::peer::display_name(&sender.device_name);
    let who = match name {
        Some(name) => format!("{name} ({address}, on device \"{device}\")"),
        None => format!("{address} (on device \"{device}\")"),
    };
    coordination::stage_contract_as(conn, thread, &who, if direct { "parent" } else { &address })
}

impl Supervisor {
    /// The lineage a local thread has on other devices, directly or through its
    /// local ancestors.
    pub fn remote_lineage(&self, thread: &str) -> Result<Option<RemoteLineage>> {
        self.db.with(|c| Ok(climb(c, thread)?.1))
    }

    /// `thread` and all its ancestors on every device, nearest first. `device`
    /// is this device's relay ID.
    pub fn lineage_chain(&self, device: &str, thread: &str) -> Result<Vec<ThreadRef>> {
        self.get_thread(thread)?;
        self.db.with(|c| {
            let (local, remote) = climb(c, thread)?;
            Ok(std::iter::once(thread.to_owned())
                .chain(local)
                .map(|thread_id| ThreadRef {
                    device_id: device.into(),
                    thread_id,
                    here: true,
                })
                .chain(remote.into_iter().flat_map(|l| l.ancestors))
                .collect())
        })
    }

    pub fn controlled_by_peer(&self, sender: &RemoteSender, id: &str) -> Result<bool> {
        self.db.with(|c| controlled_by(c, sender, id))
    }

    /// Whether any thread of `device` is an ancestor of local thread `id`.
    pub fn device_above(&self, device: &str, id: &str) -> Result<bool> {
        self.db.with(|c| {
            Ok(climb(c, id)?.1.is_some_and(|l| {
                l.ancestors
                    .iter()
                    .any(|a| a.device_id.eq_ignore_ascii_case(device))
            }))
        })
    }

    pub fn remote_member(&self, thread: &str) -> Result<Option<RemoteMember>> {
        self.db.with(|c| member(c, thread))
    }

    pub fn remote_members(&self) -> Result<Vec<RemoteMember>> {
        self.db.with(records)
    }

    /// Whether `ancestor` is above `thread`, on any device.
    pub fn is_thread_descendant(&self, ancestor: &str, thread: &str) -> Result<bool> {
        self.db.with(|c| is_descendant(c, ancestor, thread))
    }

    /// The open remote delegate named `name` in `caller`'s lineage, for a root
    /// on this device.
    pub fn remote_named(&self, root: &str, name: &str) -> Result<Option<RemoteMember>> {
        self.db.with(|c| {
            Ok(records(c)?.into_iter().find(|m| {
                m.open
                    && m.thread_id.is_some()
                    && m.root_here.as_deref() == Some(root)
                    && m.name.as_deref() == Some(name)
            }))
        })
    }

    /// Takes slots and names for delegates on another device, in one
    /// transaction with the local count. Returns the granted slots and the
    /// names already in use. Asking again with the same ID reuses what the
    /// first request holds or created.
    pub fn reserve_remote(&self, r: Reservation) -> Result<(i64, Vec<String>)> {
        ensure!(
            (1..=MAX_OPEN_AGENT_THREADS).contains(&r.count),
            "create 1 to {MAX_OPEN_AGENT_THREADS} threads"
        );
        ensure!(
            r.ancestors.len() as i64 <= MAX_LINEAGE_DEPTH,
            "agent thread nesting is limited to {MAX_LINEAGE_DEPTH} levels; \
             delegate from the root thread instead of chaining deeper"
        );
        for name in &r.names {
            super::agents::validate_name(name)?;
        }
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let earlier: Vec<RemoteMember> = records(&tx)?
                .into_iter()
                .filter(|m| m.delegation_id == r.delegation_id)
                .collect();
            let created: Vec<&RemoteMember> =
                earlier.iter().filter(|m| m.thread_id.is_some()).collect();
            let pending = RemoteMember {
                delegation_id: r.delegation_id.clone(),
                device_id: r.device_id.clone(),
                device_name: r.device_name.clone(),
                thread_id: None,
                name: None,
                title: None,
                ancestors: r.ancestors.clone(),
                root_here: r.root.clone(),
                slots: 0,
                names: vec![],
                open: true,
                deleted: false,
                state: None,
                digest: None,
                confirmed_at: None,
                unreachable_since: None,
                unreachable_reported: false,
                refused: None,
                uncertain: None,
                created_at: now_rfc3339(),
            };
            tx.execute("DELETE FROM kv WHERE key=?1", [pending.key()])?;
            let wanted = (r.count - created.len() as i64).max(0);
            let Some(root) = &r.root else {
                save(
                    &tx,
                    &RemoteMember {
                        slots: wanted,
                        ..pending
                    },
                )?;
                tx.commit()?;
                return Ok((wanted, vec![]));
            };
            let open = open_slots(&tx, root)?;
            let free = MAX_OPEN_AGENT_THREADS - open;
            ensure!(
                wanted == 0 || free >= if r.batch { 1 } else { wanted },
                "{}",
                full(open)
            );
            let mut taken = taken_names(&tx, root)?;
            // A retry meets its own threads' names; the target matches those.
            taken.retain(|name| {
                !created
                    .iter()
                    .any(|m| m.name.as_deref() == Some(name.as_str()))
            });
            if !r.batch {
                if let Some(name) = r.names.iter().find(|n| taken.contains(n)) {
                    bail!("conflict: an open thread in this lineage is already named `{name}`; address it by name, or close it first");
                }
            }
            let granted = wanted.min(free.max(0));
            save(
                &tx,
                &RemoteMember {
                    slots: granted,
                    names: r
                        .names
                        .iter()
                        .filter(|n| !taken.contains(n))
                        .cloned()
                        .collect(),
                    ..pending
                },
            )?;
            tx.commit()?;
            Ok((granted, taken))
        })
    }

    /// Turns a reservation into the threads the target created, and frees the rest.
    pub fn settle_remote(&self, delegation: &str, created: &[CreatedMember]) -> Result<()> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let all = records(&tx)?;
            let Some(template) = all.iter().find(|m| m.delegation_id == delegation).cloned() else {
                return Ok(());
            };
            for thread in created {
                if all
                    .iter()
                    .any(|m| m.thread_id.as_deref() == Some(&thread.thread_id))
                {
                    continue;
                }
                save(
                    &tx,
                    &RemoteMember {
                        thread_id: Some(thread.thread_id.clone()),
                        name: thread.name.clone(),
                        title: thread.title.clone(),
                        slots: 1,
                        names: vec![],
                        open: thread.open,
                        uncertain: None,
                        ..template.clone()
                    },
                )?;
            }
            tx.execute(
                "DELETE FROM kv WHERE key=?1",
                [format!("{MEMBER}{delegation}")],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.notify_interaction();
        Ok(())
    }

    /// The open reservation of delegation `id`.
    pub fn remote_reservation(&self, id: &str) -> Result<Option<RemoteMember>> {
        self.db.with(|c| {
            Ok(records(c)?
                .into_iter()
                .find(|m| m.delegation_id == id && m.thread_id.is_none()))
        })
    }

    /// Drops records nothing here needs: of ancestors that were deleted, and of
    /// delegates deleted a week ago.
    pub fn prune_remote_members(&self) -> Result<()> {
        self.db.with(|c| {
            let before = chrono::Utc::now() - chrono::Duration::days(7);
            for m in records(c)? {
                let mut needed = false;
                for ancestor in m.ancestors.iter().filter(|a| a.here) {
                    needed |= c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
                        [&ancestor.thread_id],
                        |r| r.get::<_, bool>(0),
                    )?;
                }
                let old = m
                    .confirmed_at
                    .as_deref()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .is_some_and(|at| at < before);
                if !needed || (m.deleted && old) {
                    c.execute("DELETE FROM kv WHERE key=?1", [m.key()])?;
                }
            }
            Ok(())
        })
    }

    /// Notes that a reservation's creation has no confirmed result.
    pub fn remote_creation_uncertain(&self, delegation: &str) -> Result<()> {
        self.db.with(|c| {
            c.execute(
                "UPDATE kv SET value=json_set(value,'$.uncertain',json(?2)) WHERE key=?1",
                params![
                    format!("{MEMBER}{delegation}"),
                    json!({"operation":"create","at":now_rfc3339()}).to_string()
                ],
            )?;
            Ok(())
        })
    }

    /// Records a delegate this device did not create or reserve: its device
    /// confirmed that a thread here is among its ancestors.
    pub fn adopt_remote_member(
        &self,
        device_id: &str,
        device_name: &str,
        delegation: &str,
        root: Option<&str>,
        thread: &CreatedMember,
    ) -> Result<()> {
        self.db.with(|c| {
            if member(c, &thread.thread_id)?.is_some() {
                return Ok(());
            }
            save(
                c,
                &RemoteMember {
                    delegation_id: delegation.into(),
                    device_id: device_id.into(),
                    device_name: device_name.into(),
                    thread_id: Some(thread.thread_id.clone()),
                    name: thread.name.clone(),
                    title: thread.title.clone(),
                    ancestors: thread.ancestors.clone(),
                    root_here: root.map(str::to_owned),
                    slots: 1,
                    names: vec![],
                    open: thread.open,
                    deleted: false,
                    state: None,
                    digest: None,
                    confirmed_at: None,
                    unreachable_since: None,
                    unreachable_reported: false,
                    refused: None,
                    uncertain: None,
                    created_at: now_rfc3339(),
                },
            )
        })
    }

    /// Takes a slot and the name again for a closed delegate that gets new work.
    /// False when it is already open (or not counted here).
    pub fn reopen_remote(&self, thread: &str) -> Result<bool> {
        self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let Some(mut m) = member(&tx, thread)? else {
                return Ok(false);
            };
            if m.open || m.deleted {
                return Ok(false);
            }
            if let Some(root) = &m.root_here {
                ensure!(
                    open_slots(&tx, root)? < MAX_OPEN_AGENT_THREADS,
                    "this lineage is at its open-thread limit; close another delegate before reopening this one"
                );
                if let Some(name) = &m.name {
                    if taken_names(&tx, root)?.contains(name) {
                        m.name = None;
                    }
                }
            }
            m.open = true;
            m.slots = 1;
            save(&tx, &m)?;
            tx.commit()?;
            Ok(true)
        })
    }

    pub fn update_remote_member(
        &self,
        thread: &str,
        change: impl FnOnce(&mut RemoteMember),
    ) -> Result<()> {
        self.db.with(|c| {
            if let Some(mut m) = member(c, thread)? {
                change(&mut m);
                save(c, &m)?;
            }
            Ok(())
        })?;
        self.notify_interaction();
        Ok(())
    }

    /// Stores what `device` reported about its threads.
    pub fn save_remote_reports(&self, device: &str, reports: &[Value]) -> Result<()> {
        let now = now_rfc3339();
        let changed = self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let mut changed = false;
            for mut m in records(&tx)? {
                let Some(thread) = m.thread_id.clone() else {
                    continue;
                };
                if !m.device_id.eq_ignore_ascii_case(device) {
                    continue;
                }
                let Some(report) = reports.iter().find(|r| r["threadId"] == thread.as_str()) else {
                    continue;
                };
                if report["status"] == "refused" {
                    let refused = json!({"code":"not_a_delegate","message":report["message"]});
                    changed |= m.refused.as_ref() != Some(&refused);
                    m.refused = Some(refused);
                    save(&tx, &m)?;
                    continue;
                }
                changed |= m.unreachable_since.is_some()
                    || m.refused.is_some()
                    || m.confirmed_at.is_none()
                    || m.digest.as_deref() != report["digest"].as_str();
                m.confirmed_at = Some(now.clone());
                m.unreachable_since = None;
                m.unreachable_reported = false;
                m.refused = None;
                m.uncertain = None;
                if report["status"] == "missing" {
                    m.deleted = true;
                    m.open = false;
                } else {
                    m.digest = report["digest"].as_str().map(str::to_owned);
                    m.open = report["open"] == true;
                    m.slots = report["slots"].as_i64().unwrap_or(1).clamp(0, 1);
                    sync_stall(&tx, &thread, &report["member"])?;
                    m.state = Some(report["member"].clone());
                }
                save(&tx, &m)?;
            }
            tx.commit()?;
            Ok(changed)
        })?;
        if changed {
            self.notify_interaction();
        }
        Ok(())
    }

    /// Stores that `device` did not answer (`refused` is `None`) or refused.
    pub fn save_remote_failure(
        &self,
        device: &str,
        threads: &[String],
        refused: Option<Value>,
    ) -> Result<()> {
        let now = now_rfc3339();
        let changed = self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let mut changed = false;
            for mut m in records(&tx)? {
                if !m.device_id.eq_ignore_ascii_case(device)
                    || !m.thread_id.as_ref().is_some_and(|t| threads.contains(t))
                {
                    continue;
                }
                match &refused {
                    Some(refused) => {
                        changed |= m.refused.as_ref() != Some(refused);
                        m.refused = Some(refused.clone());
                    }
                    None => {
                        changed |= m.unreachable_since.is_none();
                        m.unreachable_since.get_or_insert(now.clone());
                    }
                }
                save(&tx, &m)?;
            }
            tx.commit()?;
            Ok(changed)
        })?;
        if changed {
            self.notify_interaction();
        }
        Ok(())
    }

    /// Follow remote delegates while a wake or a pending question needs live
    /// state. Otherwise a busy parent that did not register a wait could see
    /// only a stale snapshot, preventing a verified mid-turn notice.
    pub fn remote_wake_members(&self) -> Result<BTreeSet<String>> {
        self.db.with(|c| {
            let mut stmt = c.prepare(
                "SELECT m.value FROM kv w, json_each(json_extract(w.value,'$.members')) m
                 WHERE w.key GLOB 'cli:wake:*'
                 UNION
                 SELECT json_extract(value,'$.from') FROM kv
                 WHERE key GLOB 'cli:ask:*' AND json_type(value,'$.from')='text'",
            )?;
            let ids = stmt
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            if ids.is_empty() {
                return Ok(ids);
            }
            Ok(records(c)?
                .into_iter()
                .filter_map(|m| m.thread_id)
                .filter(|id| ids.contains(id))
                .collect())
        })
    }

    /// Threads with a pending wake on any of `members`.
    pub fn wake_callers(&self, members: &[String]) -> Result<Vec<String>> {
        self.db.with(|c| {
            let mut stmt = c.prepare(
                "SELECT DISTINCT substr(w.key,10,36) FROM kv w, json_each(json_extract(w.value,'$.members')) m
                 WHERE w.key GLOB 'cli:wake:*' AND m.value IN (SELECT value FROM json_each(?1))",
            )?;
            let callers = stmt
                .query_map([serde_json::to_string(members)?], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(callers)
        })
    }

    pub(super) fn remote_member_state(&self, id: &str) -> Result<Option<(Value, MemberStall)>> {
        self.db.with(|c| {
            let local: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1)",
                [id],
                |r| r.get(0),
            )?;
            if local {
                return Ok(None);
            }
            let Some(m) = member(c, id)? else {
                return Ok(None);
            };
            let view = member_view(c, &m)?;
            let record = if view["state"] == "stalled" {
                c.query_row(
                    "SELECT value FROM kv WHERE key=?1",
                    [format!("cli:stall:{id}")],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|raw| serde_json::from_str(&raw).ok())
            } else {
                None
            };
            Ok(Some((view, MemberStall { record, due: None })))
        })
    }

    /// The remote delegates below local root `root`, parents first, for `thread tree`.
    pub fn remote_tree(&self, root: &str, all: bool) -> Result<Vec<Value>> {
        self.db.with(|c| {
            let mut members = records(c)?;
            members.retain(|m| m.root_here.as_deref() == Some(root) && (all || m.open));
            // A parent comes before its delegates, and siblings by age.
            members.sort_by(|a, b| {
                (a.ancestors.len(), &a.created_at).cmp(&(b.ancestors.len(), &b.created_at))
            });
            let mut rows = Vec::new();
            for m in members {
                let parent = m.parent().cloned();
                let mut row = if m.thread_id.is_some() {
                    member_view(c, &m)?
                } else {
                    json!({"threadId":null,"state":"creating","settled":false,"deviceId":m.device_id,
                        "deviceName":m.device_name,"name":m.names.first(),"delegationId":m.delegation_id,
                        "reservedSlots":m.slots,"unconfirmedRequest":m.uncertain})
                };
                if let Some(turn) = row["lastTurn"].as_object_mut() {
                    turn.remove("closingMessage");
                }
                row["depth"] = json!(m.ancestors.len());
                row["open"] = json!(m.open);
                row["parentThreadId"] = json!(parent.as_ref().map(|p| &p.thread_id));
                if let Some(parent) = parent.filter(|p| !p.here) {
                    row["parentDeviceId"] = json!(parent.device_id);
                }
                rows.push(row);
            }
            Ok(rows)
        })
    }

    // ---- The target's side ---------------------------------------------------

    /// Whether local thread `id` is not closed, and the slots it holds.
    fn delegate_open(&self, id: &str) -> Result<Option<(bool, i64)>> {
        self.db.with(|c| {
            Ok(c.query_row(
                "SELECT closed_at IS NULL,
                        closed_at IS NULL AND COALESCE(status,'idle') NOT IN ('completed','failed','interrupted')
                 FROM threads WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
    }

    async fn delegate_report(&self, id: &str) -> Result<Value> {
        let Some((open, slots)) = self.delegate_open(id)? else {
            return Ok(json!({"threadId":id,"status":"missing","digest":"missing"}));
        };
        let member = self.member_state(id).await?;
        let digest = hex::encode(Sha256::digest(format!("{open}{slots}{member}")));
        Ok(
            json!({"threadId":id,"status":"ok","open":open,"slots":slots,"digest":digest,"member":member}),
        )
    }

    /// The states of local threads for the device that delegated them: at once
    /// when one differs from what the caller has seen, else when one changes or
    /// `hold` passes.
    pub async fn watch_delegates(
        &self,
        asked: &[(String, Option<String>)],
        hold: Duration,
    ) -> Result<Vec<Value>> {
        ensure!(
            !asked.is_empty() && asked.len() <= 100,
            "watch 1 to 100 threads"
        );
        let deadline = Instant::now() + hold;
        let mut events = self.bus.subscribe();
        loop {
            let mut reports = Vec::new();
            for (id, _) in asked {
                reports.push(self.delegate_report(id).await?);
            }
            let changed = reports
                .iter()
                .zip(asked)
                .any(|(report, (_, seen))| report["digest"].as_str() != seen.as_deref());
            if changed || !super::agents::pause(&mut events, deadline).await {
                return Ok(reports);
            }
        }
    }

    /// Local threads created by delegation `id`.
    pub fn delegated_threads(&self, id: &str) -> Result<Vec<String>> {
        self.db.with(|c| {
            let mut stmt = c.prepare(
                "SELECT id FROM threads WHERE id IN (
                   SELECT substr(key,?3) FROM kv WHERE key GLOB ?1 AND json_extract(value,'$.delegationId')=?2
                   UNION ALL SELECT substr(key,?5) FROM kv WHERE key GLOB ?4)
                 ORDER BY created_at,rowid",
            )?;
            let made = format!("{MADE}{id}:");
            let ids = stmt
                .query_map(
                    params![
                        format!("{LINEAGE}*"),
                        id,
                        LINEAGE.len() as i64 + 1,
                        format!("{made}*"),
                        made.len() as i64 + 1
                    ],
                    |r| r.get(0),
                )?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
    }

    /// Local thread `id` as its lineage's other devices record it. `own` is
    /// this device's relay ID.
    pub fn created_member(&self, own: &str, id: &str) -> Result<CreatedMember> {
        let thread = self.get_thread(id)?;
        let mut ancestors = self.lineage_chain(own, id)?;
        ancestors.remove(0);
        Ok(CreatedMember {
            open: self.delegate_open(id)?.is_some_and(|(open, _)| open),
            thread_id: thread.id,
            name: thread.agent_name,
            title: Some(thread.title),
            ancestors,
        })
    }

    // ---- Ending a delegate for its remote ancestor -----------------------------

    /// Deletes a delegate for its direct parent on another device; the same
    /// idle, queue and descendant checks as `delete_child_thread`.
    pub async fn delete_child_for_peer(&self, sender: &RemoteSender, id: &str) -> Result<Value> {
        let mut deleted = self
            .delete_child(crate::service::child_delete::Parent::Remote(sender), id)
            .await?;
        deleted["parentThreadId"] = json!(sender.thread_id);
        deleted["parentDeviceId"] = json!(sender.device_id);
        Ok(deleted)
    }

    /// Tells open views of a local parent that its delegates elsewhere changed.
    pub fn remote_children_changed(&self, thread: &str) {
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"children_changed"}),
        });
    }
}

/// `validate` of a child's deletion, for a parent on another device.
pub(crate) fn ensure_remote_parent(
    conn: &Connection,
    sender: &RemoteSender,
    id: &str,
) -> Result<()> {
    let thread = sender
        .thread_id
        .as_deref()
        .ok_or_else(|| anyhow!("forbidden: deletion requires the parent thread's identity"))?;
    ensure!(
        lineage(conn, id)?
            .as_ref()
            .and_then(RemoteLineage::parent)
            .is_some_and(|p| p.is(&sender.device_id, thread)),
        "forbidden: only your own direct child may be deleted"
    );
    Ok(())
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;
