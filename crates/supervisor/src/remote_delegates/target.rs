//! What this device does for lineages on other devices of the owner. The
//! transport proved which device asks; each request is then checked against
//! the lineage recorded here, never against what it says about itself.
use super::{is_own, own_device, read_chain, reserve_at_root, resolve_at_root, wire, wire_member};
use crate::interaction;
use anyhow::{anyhow, bail, ensure, Context, Result};
use futures_util::future::BoxFuture;
use pockymoe_runtime::{
    interaction::{
        remote::{
            with_delegation, CreatedMember, Delegation, RemoteLineage, RemoteMember, Reservation,
            ThreadRef,
        },
        AgentRequester, RemoteSender,
    },
    service::{MAX_LINEAGE_DEPTH, MAX_OPEN_AGENT_THREADS},
    Supervisor,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

/// Requests about delegates on this device, for the devices above them.
const DELEGATE: [&str; 4] = [
    "delegateCreate",
    "delegateCreated",
    "delegateWatch",
    "delegateControl",
];
/// Requests to the device of a lineage's root, from delegates elsewhere.
const LINEAGE: [&str; 5] = [
    "lineageReserve",
    "lineageCommit",
    "lineageResolve",
    "lineageTree",
    "lineageReopen",
];

pub(crate) fn handles(operation: &str) -> bool {
    DELEGATE.contains(&operation) || LINEAGE.contains(&operation)
}

/// With peer access off, this device takes no work from others, but the
/// delegates it created elsewhere still belong to their lineage here: they may
/// answer it and look it up. Asked by the recorded device only.
pub(crate) fn belongs(state: &Supervisor, operation: &str, device: &str, input: &Value) -> bool {
    let Some(from) = input["fromThreadId"].as_str() else {
        return false;
    };
    let recorded = state
        .remote_member(from)
        .ok()
        .flatten()
        .filter(|m| m.open && !m.deleted && m.device_id.eq_ignore_ascii_case(device));
    let Some(member) = recorded else {
        return false;
    };
    LINEAGE.contains(&operation)
        || (operation == "send"
            && input["delivery"].as_str().unwrap_or("inbox") == "inbox"
            && member
                .ancestors
                .iter()
                .any(|a| a.here && input["threadId"] == a.thread_id.as_str()))
}

/// Boxed, like `route`.
pub(crate) fn handle<'a>(
    state: &'a Arc<Supervisor>,
    operation: &'a str,
    input: Value,
    sender: RemoteSender,
) -> BoxFuture<'a, Result<Value>> {
    Box::pin(dispatch(state, operation, input, sender))
}

async fn dispatch(
    state: &Arc<Supervisor>,
    operation: &str,
    input: Value,
    sender: RemoteSender,
) -> Result<Value> {
    match operation {
        "delegateCreate" => create(state, input, sender).await,
        "delegateCreated" => {
            let id = delegation(&input)?;
            if let Some(record) = Record::load(state, id)? {
                ensure!(
                    record.known_to(&sender.device_id),
                    "forbidden: this delegation belongs to another device"
                );
            }
            status(state, id)
        }
        "delegateWatch" => watch(state, input, sender).await,
        "delegateControl" => control(state, input, sender).await,
        _ => lineage(state, operation, input, sender).await,
    }
}

// ---- Creating --------------------------------------------------------------------

const RECORD: &str = "peer:delegation:";
const RECORD_DAYS: i64 = 30;
/// Below the relay's 30 s for one request.
const REPLY_WAIT: Duration = Duration::from_secs(25);

/// One creation asked for from another device (or made here for a lineage that
/// starts there), so that its outcome can be asked for after a lost reply.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: String,
    device_id: String,
    ancestors: Vec<ThreadRef>,
    fingerprint: String,
    /// `creating`, `created` or `failed`.
    status: String,
    receipt: Option<Value>,
    error: Option<String>,
    /// Threads without a remote lineage of their own (created here).
    #[serde(default)]
    threads: Vec<String>,
    updated_at: String,
}

impl Record {
    fn load(state: &Supervisor, id: &str) -> Result<Option<Self>> {
        state
            .db
            .get_kv(&format!("{RECORD}{id}"))?
            .map(|raw| serde_json::from_str(&raw).context("unreadable delegation record"))
            .transpose()
    }
    fn save(&mut self, state: &Supervisor) -> Result<()> {
        self.updated_at = chrono::Utc::now().to_rfc3339();
        state.db.set_kv(
            &format!("{RECORD}{}", self.id),
            &serde_json::to_string(self)?,
        )
    }
    fn known_to(&self, device: &str) -> bool {
        self.device_id.eq_ignore_ascii_case(device)
            || self
                .ancestors
                .iter()
                .any(|a| a.device_id.eq_ignore_ascii_case(device))
    }
}

fn prune(state: &Supervisor) -> Result<()> {
    state.db.with(|c| {
        c.execute(
            "DELETE FROM kv WHERE key GLOB 'peer:delegation:*'
               AND julianday(json_extract(value,'$.updatedAt')) < julianday('now')-?1",
            [RECORD_DAYS],
        )?;
        Ok(())
    })
}

/// Creations running now. One that a restart cut short is recorded as
/// `creating` but not here.
type Running = Mutex<HashSet<(PathBuf, String)>>;
fn running() -> &'static Running {
    static RUNNING: OnceLock<Running> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}
struct Job((PathBuf, String));
impl Job {
    fn begin(state: &Supervisor, id: &str) -> Option<Self> {
        let key = (state.config.database_url.clone(), id.to_owned());
        running()
            .lock()
            .unwrap()
            .insert(key.clone())
            .then_some(Self(key))
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        running().lock().unwrap().remove(&self.0);
    }
}
fn is_running(state: &Supervisor, id: &str) -> bool {
    running()
        .lock()
        .unwrap()
        .contains(&(state.config.database_url.clone(), id.to_owned()))
}

fn delegation(input: &Value) -> Result<&str> {
    input["delegationId"]
        .as_str()
        .filter(|id| (16..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit()))
        .context("invalid delegationId")
}

/// The threads of a delegation that exist, with their lineage.
fn threads(state: &Supervisor, id: &str, record: Option<&Record>) -> Result<Vec<CreatedMember>> {
    let own = own_device(state)?;
    let mut ids = state.delegated_threads(id)?;
    for thread in record.into_iter().flat_map(|r| &r.threads) {
        if !ids.contains(thread) && state.get_thread(thread).is_ok() {
            ids.push(thread.clone());
        }
    }
    ids.iter()
        .map(|id| state.created_member(&own, id))
        .collect()
}

/// What became of a delegation: `creating`, `created`, `failed` or `unknown`.
pub(super) fn status(state: &Supervisor, id: &str) -> Result<Value> {
    let record = Record::load(state, id)?;
    let threads = threads(state, id, record.as_ref())?;
    let status = match &record {
        _ if is_running(state, id) => "creating",
        Some(record) if record.status != "creating" => &record.status,
        // Cut short by a restart: what exists is what was created.
        _ if !threads.is_empty() => "created",
        Some(_) => "failed",
        None => "unknown",
    };
    let receipt = record.as_ref().and_then(|r| r.receipt.clone()).or_else(|| {
        threads.first().map(
            |t| json!({"threadId":t.thread_id,"name":t.name,"note":"Creation was interrupted after the thread was made."}),
        )
    });
    Ok(json!({
        "status": status,
        "receipt": if status == "creating" { None } else { receipt },
        "error": match status {
            "failed" => Some(record.and_then(|r| r.error).unwrap_or_else(|| "the creation was interrupted; nothing was created".into())),
            _ => None,
        },
        "threads": threads.iter().map(wire_member).collect::<Vec<_>>(),
    }))
}

async fn create(state: &Arc<Supervisor>, input: Value, sender: RemoteSender) -> Result<Value> {
    let id = delegation(&input)?.to_owned();
    let ancestors = read_chain(state, &input["ancestors"])?;
    ensure!(
        sender.thread_id.as_deref().is_some_and(|from| {
            ancestors
                .first()
                .is_some_and(|parent| parent.is(&sender.device_id, from))
        }),
        "forbidden: the parent thread must be on the device that asks"
    );
    ensure!(
        ancestors.len() as i64 <= MAX_LINEAGE_DEPTH,
        "agent thread nesting is limited to {MAX_LINEAGE_DEPTH} levels; \
         delegate from the root thread instead of chaining deeper"
    );
    let mut request = input["request"].clone();
    let batch = request["operation"] == "createBatch";
    ensure!(
        batch
            || matches!(
                request["operation"].as_str(),
                Some("create" | "createConfigured")
            ),
        "a delegation creates threads"
    );
    ensure!(
        request["workspaceId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "workspaceId required for remote create"
    );
    ensure!(
        request["detach"] != true,
        "a detached thread has no parent; create it without a delegation"
    );
    let fields = request.as_object_mut().context("invalid request")?;
    // Identity and lineage come from the verified request around it.
    for field in ["fromThreadId", "parentThreadId", "deviceId"] {
        fields.remove(field);
    }
    if let Some(name) = request["name"].as_str() {
        ensure!(
            pockymoe_runtime::interaction::remote::valid_name(name),
            "name must match [a-z][a-z0-9_-]{{0,31}} and not be reserved"
        );
    }
    let slots = input["slots"]
        .as_i64()
        .unwrap_or(0)
        .clamp(0, MAX_OPEN_AGENT_THREADS);
    let taken: Vec<String> =
        serde_json::from_value(input["takenNames"].clone()).unwrap_or_default();
    let lineage = RemoteLineage {
        delegation_id: id.clone(),
        device_name: sender.device_name.clone(),
        parent_name: input["parentName"]
            .as_str()
            .map(pockymoe_runtime::interaction::display_name),
        ancestors: ancestors.clone(),
        name: None,
        created_at: chrono::Utc::now().to_rfc3339(),
    };
    let scope = Delegation::new(lineage, slots, taken);
    let mut record = Record {
        id: id.clone(),
        device_id: sender.device_id.clone(),
        ancestors,
        fingerprint: hex::encode(Sha256::digest(serde_json::to_vec(&request)?)),
        status: "creating".into(),
        receipt: None,
        error: None,
        threads: vec![],
        updated_at: String::new(),
    };
    let earlier = Record::load(state, &id)?;
    if let Some(earlier) = &earlier {
        ensure!(
            earlier.device_id.eq_ignore_ascii_case(&sender.device_id),
            "forbidden: this delegation belongs to another device"
        );
    }
    if let Err(error) = prune(state) {
        tracing::warn!(%error, "could not remove old delegation records");
    }
    if batch {
        // A batch keeps its own record of every member and answers repeated
        // calls itself; here only its end matters.
        record.save(state)?;
        let result = with_delegation(scope, creates(state, request, &sender)).await;
        match result {
            Ok(receipt) => {
                if receipt["complete"] != false {
                    record.status = "created".into();
                }
                record.receipt = Some(receipt);
            }
            Err(error) => {
                record.status = "failed".into();
                record.error = Some(format!("{error:#}"));
            }
        }
        record.save(state)?;
        let mut reply = status(state, &id)?;
        reply["receipt"] = json!(record.receipt);
        return Ok(reply);
    }
    if let Some(earlier) = earlier {
        ensure!(
            earlier.fingerprint == record.fingerprint,
            "conflict: this request ID was used for a different thread"
        );
        // Made already, or still being made. A failure may be tried again.
        let now = status(state, &id)?;
        if now["status"] == "created" {
            return Ok(now);
        }
    }
    if let Some(job) = Job::begin(state, &id) {
        record.save(state)?;
        let (state, sender) = (state.clone(), sender);
        // Its own task: a caller that stops waiting leaves no half-made thread.
        tokio::spawn(async move {
            let result = with_delegation(scope, creates(&state, request, &sender)).await;
            match result {
                Ok(receipt) => {
                    if let Some(thread) = receipt["threadId"].as_str() {
                        if let Err(error) = origin(&state, thread, &sender) {
                            tracing::warn!(%error, "could not record where a thread came from");
                        }
                    }
                    record.status = "created".into();
                    record.receipt = Some(receipt);
                }
                Err(error) => {
                    record.status = "failed".into();
                    record.error = Some(format!("{error:#}"));
                }
            }
            if let Err(error) = record.save(&state) {
                tracing::warn!(%error, "could not record a delegation's result");
            }
            drop(job);
        });
    }
    let deadline = tokio::time::Instant::now() + REPLY_WAIT;
    while is_running(state, &id) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    status(state, &id)
}

fn origin(state: &Supervisor, thread: &str, sender: &RemoteSender) -> Result<()> {
    state.db.set_kv(
        &format!("peer:origin:{thread}"),
        &serde_json::to_string(sender)?,
    )
}

/// The creation itself, with the rules every request from a peer follows.
fn creates<'a>(
    state: &'a Arc<Supervisor>,
    request: Value,
    sender: &'a RemoteSender,
) -> BoxFuture<'a, Result<Value>> {
    if request["operation"] == "createBatch" {
        return Box::pin(crate::thread_batch::from_peer(
            state,
            request,
            sender.clone(),
        ));
    }
    Box::pin(interaction::run_from_peer(state, request))
}

/// A creation on this device for a lineage whose root is elsewhere, recorded so
/// that the root's device can ask what became of it.
pub(super) async fn record_local(
    state: &Arc<Supervisor>,
    id: &str,
    chain: &[ThreadRef],
    request: Value,
    caller: Option<String>,
) -> Result<Value> {
    let mut record = Record {
        id: id.into(),
        device_id: own_device(state)?,
        ancestors: chain.to_vec(),
        fingerprint: String::new(),
        status: "creating".into(),
        receipt: None,
        error: None,
        threads: vec![],
        updated_at: String::new(),
    };
    record.save(state)?;
    let job = Job::begin(state, id);
    let run: BoxFuture<'_, Result<Value>> = Box::pin(interaction::run(state, request, caller));
    let result = run.await;
    record.threads = thread_ids(result.as_ref().ok());
    record.status = match &result {
        Ok(reply) if reply["complete"] == false => "creating",
        Ok(_) => "created",
        Err(_) => "failed",
    }
    .into();
    record.error = result.as_ref().err().map(|e| format!("{e:#}"));
    record.save(state)?;
    drop(job);
    result
}

fn thread_ids(reply: Option<&Value>) -> Vec<String> {
    let Some(reply) = reply else { return vec![] };
    std::iter::once(&reply["threadId"])
        .chain(
            reply["members"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| &m["threadId"]),
        )
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect()
}

pub(super) fn local_threads(
    state: &Supervisor,
    reply: Option<&Value>,
) -> Result<Vec<CreatedMember>> {
    let own = own_device(state)?;
    thread_ids(reply)
        .iter()
        .map(|id| state.created_member(&own, id))
        .collect()
}

// ---- Watching and control ----------------------------------------------------------

const MAX_HOLD: u64 = 10;
const NOT_YOURS: &str = "forbidden: only your own delegates (threads under you in the lineage) may be read, stopped, changed or ended from another device";

fn reaches(state: &Supervisor, thread: &str) -> Result<()> {
    state.ensure_agent_reaches_thread(AgentRequester::Peer, thread)
}

async fn watch(state: &Supervisor, input: Value, sender: RemoteSender) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Asked {
        thread_id: String,
        digest: Option<String>,
    }
    let asked: Vec<Asked> =
        serde_json::from_value(input["threads"].clone()).context("invalid threads")?;
    ensure!(
        !asked.is_empty() && asked.len() <= 100,
        "watch 1 to 100 threads"
    );
    let (mut refused, mut allowed) = (Vec::new(), Vec::new());
    for thread in asked {
        let id = thread.thread_id;
        // A device watches what any of its threads delegated; a thread, its own.
        let checked = match (state.get_thread(&id), &sender.thread_id) {
            (Err(_), _) => Ok(()),
            (Ok(_), Some(_)) => state.controlled_by_peer(&sender, &id).and_then(|own| {
                ensure!(own, "{NOT_YOURS}");
                reaches(state, &id)
            }),
            (Ok(_), None) => state.device_above(&sender.device_id, &id).and_then(|own| {
                ensure!(own, "{NOT_YOURS}");
                reaches(state, &id)
            }),
        };
        match checked {
            Ok(()) => allowed.push((id, thread.digest)),
            Err(error) => {
                let message = error.to_string();
                refused.push(json!({"threadId":id,"status":"refused",
                    "message":message.strip_prefix("forbidden: ").unwrap_or(&message)}));
            }
        }
    }
    let hold = if refused.is_empty() {
        Duration::from_secs(input["holdSeconds"].as_u64().unwrap_or(0).min(MAX_HOLD))
    } else {
        Duration::ZERO
    };
    let mut reports = if allowed.is_empty() {
        vec![]
    } else {
        state.watch_delegates(&allowed, hold).await?
    };
    if sender.thread_id.is_some() {
        let own = own_device(state)?;
        for report in reports.iter_mut().filter(|r| r["status"] == "ok") {
            let id = report["threadId"].as_str().unwrap_or_default().to_owned();
            report["ancestors"] = json!(wire(&state.created_member(&own, &id)?.ancestors));
            report["delegationId"] = json!(state.remote_lineage(&id)?.map(|l| l.delegation_id));
        }
    }
    reports.extend(refused);
    Ok(json!({"threads":reports}))
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// Stop, queue, close and delete for an ancestor on another device: the checks
/// and refusals of the local operation, with the lineage recorded here as the
/// proof of who may.
async fn control(state: &Arc<Supervisor>, input: Value, sender: RemoteSender) -> Result<Value> {
    let id = input["threadId"].as_str().context("threadId required")?;
    let address = sender
        .reply_to()
        .context("forbidden: control needs the delegating thread's identity")?;
    state.get_thread(id)?;
    ensure!(state.controlled_by_peer(&sender, id)?, "{NOT_YOURS}");
    reaches(state, id)?;
    state.ensure_agent_drives(AgentRequester::Peer, id)?;
    let action = input["action"].as_str().unwrap_or("");
    let all = input["all"] == true;
    match action {
        "stop" => {
            let reason = input["reason"].as_str().context(
                "stopping a delegate requires a reason (--reason): what is wrong with what it is doing",
            )?;
            state
                .stop_thread_for_agent(
                    id,
                    Some(reason),
                    input["clearQueue"] == true,
                    Some(&address),
                )
                .await
        }
        "queueList" => state.queued_messages(id, Some(&address)),
        "queueRemove" => {
            state
                .remove_queued_messages(id, &strings(&input["messageIds"]), all, Some(&address))
                .await
        }
        "close" | "delete" => {
            let served = crate::ports::served_by_thread(state, id).await;
            ensure!(
                served.is_empty() || input["stopPreviewServers"] == true,
                "{}",
                crate::ports::serving_previews_refusal(action, &served)
            );
            let mut ended = if action == "close" {
                state
                    .close_agent_thread_releasing(None, id, input["removeWorktree"] == true)
                    .await?
            } else {
                state.delete_child_for_peer(&sender, id).await?
            };
            if !served.is_empty() {
                ended["stoppedPreviewServers"] = json!(served);
            }
            Ok(ended)
        }
        _ => bail!("unknown control action"),
    }
}

// ---- The lineage's root -------------------------------------------------------------

/// The delegate that asks, as recorded here, and its root on this device.
fn delegate(state: &Supervisor, sender: &RemoteSender) -> Result<(RemoteMember, String)> {
    let refuse = || anyhow!("forbidden: this thread is not a delegate of a thread on this device");
    let from = sender.thread_id.as_deref().ok_or_else(refuse)?;
    let member = state
        .remote_member(from)?
        .filter(|m| !m.deleted && m.device_id.eq_ignore_ascii_case(&sender.device_id))
        .ok_or_else(refuse)?;
    let root = member.root_here.clone().ok_or_else(refuse)?;
    Ok((member, root))
}

async fn lineage(
    state: &Arc<Supervisor>,
    operation: &str,
    input: Value,
    sender: RemoteSender,
) -> Result<Value> {
    let (member, root) = delegate(state, &sender)?;
    match operation {
        "lineageReserve" => {
            let id = delegation(&input)?;
            let device = input["deviceId"].as_str().context("deviceId required")?;
            let names: Vec<String> = serde_json::from_value(input["names"].clone())?;
            // The new thread's ancestors are this record's, not the request's.
            let mut ancestors = vec![ThreadRef {
                device_id: member.device_id.clone(),
                thread_id: member.thread_id.clone().unwrap_or_default(),
                here: false,
            }];
            ancestors.extend(member.ancestors.iter().cloned());
            let (slots, taken) = reserve_at_root(state, || Reservation {
                delegation_id: id.into(),
                device_id: device.into(),
                device_name: pockymoe_runtime::interaction::display_name(
                    input["deviceName"].as_str().unwrap_or(device),
                ),
                ancestors: ancestors.clone(),
                names: names.clone(),
                count: input["count"].as_i64().unwrap_or(1),
                batch: input["batch"] == true,
                root: Some(root.clone()),
            })
            .await?;
            Ok(json!({"slots":slots,"taken":taken}))
        }
        "lineageCommit" => {
            let id = delegation(&input)?;
            if let Some(pending) = state.remote_reservation(id)? {
                ensure!(
                    pending.parent().is_some_and(|p| p.is(
                        &sender.device_id,
                        sender.thread_id.as_deref().unwrap_or_default()
                    )),
                    "forbidden: this delegation belongs to another thread"
                );
                let threads: Vec<CreatedMember> = serde_json::from_value(input["threads"].clone())?;
                state.settle_remote(id, &threads)?;
                state.remote_children_changed(&root);
                super::sync::kick(state);
            }
            Ok(json!({"recorded":true}))
        }
        "lineageResolve" => {
            let mut found = resolve_at_root(
                state,
                &root,
                input["name"].as_str().context("name required")?,
            )?;
            if found["deviceId"].is_null() {
                found["deviceId"] = json!(own_device(state)?);
            }
            Ok(found)
        }
        "lineageTree" => {
            let own = own_device(state)?;
            let mut tree = state.agent_tree(&root, input["all"] == true).await?;
            for thread in tree["threads"].as_array_mut().into_iter().flatten() {
                if thread["deviceId"].is_null() {
                    thread["deviceId"] = json!(own);
                }
            }
            tree["rootDeviceId"] = json!(own);
            Ok(tree)
        }
        "lineageReopen" => {
            let id = input["threadId"].as_str().context("threadId required")?;
            let known = state
                .remote_member(id)?
                .is_some_and(|m| m.root_here.as_deref() == Some(&root));
            ensure!(known, "forbidden: that thread is not in this lineage");
            Ok(json!({"reopened":state.reopen_remote(id)?}))
        }
        _ => bail!("unknown lineage operation"),
    }
}

/// Whether `device` still has a say here; for the sync worker's own device.
pub(super) fn own(state: &Supervisor, device: &str) -> bool {
    is_own(state, device)
}
