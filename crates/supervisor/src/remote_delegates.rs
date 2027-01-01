//! Delegates on other devices of the owner, from the side that uses them:
//! creating, addressing, waiting, stopping and ending them with the commands
//! and rules of a local delegate. Contract: docs/cross-device-peer.zh.md §18.
//!
//! `route` runs before an operation is handled here or forwarded, and takes
//! those that involve a lineage across devices. `target` answers such requests
//! from other devices; `sync` keeps what is known about delegates there fresh;
//! `ask` waits for answers.
mod ask;
mod sync;
pub(crate) mod target;
#[cfg(test)]
mod tests;

use crate::{
    interaction, peer_api,
    peer_link::{self, PeerError},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use futures_util::future::BoxFuture;
use pockymoe_runtime::{
    interaction::{
        clamp_wait,
        remote::{CreatedMember, LocalDelegation, Reservation, ThreadRef},
    },
    service::MAX_LINEAGE_DEPTH,
    Supervisor,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

pub(crate) use ask::{arrived as reply_arrived, outbox_settled};
pub(crate) use sync::start;

const CREATES: [&str; 3] = ["create", "createConfigured", "createBatch"];

fn own_device(state: &Supervisor) -> Result<String> {
    Ok(peer_link::relay_identity(state)
        .context("this device is not connected to a relay, so it cannot reach other devices")?
        .device_id)
}

fn is_own(state: &Supervisor, device: &str) -> bool {
    peer_link::relay_identity(state).is_some_and(|i| i.device_id.eq_ignore_ascii_case(device))
}

fn is_local(state: &Supervisor, thread: &str) -> bool {
    state.get_thread(thread).is_ok()
}

/// The result of a request never arrived, so it may or may not have taken effect.
fn outcome_unknown(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref(),
        Some(PeerError::Timeout(_) | PeerError::RelayUnavailable)
    )
}

fn retryable(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<PeerError>()
        .is_some_and(PeerError::retryable)
}

fn lacks_operation(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(PeerError::Remote { code, .. }) if code == "peer_operation_forbidden")
}

fn needs_upgrade(device: &str) -> anyhow::Error {
    anyhow!(
        "device {device} runs a Pockymoe version without cross-device delegates, so nothing was done there. \
         Update that device (Settings, Update), or start an independent thread on it with `thread create --detach --device {device}`"
    )
}

/// One operation on another device. Refusals read as the same refusal here
/// would; an older device's as the update it needs.
async fn call(state: &Supervisor, device: &str, body: &Value) -> Result<Value> {
    peer_link::request_json(state, device, "/api/peer/cli", body)
        .await
        .map_err(|error| {
            if lacks_operation(&error) {
                return needs_upgrade(device);
            }
            match error.downcast_ref() {
                Some(PeerError::Remote { code, message, .. })
                    if matches!(code.as_str(), "forbidden" | "conflict") =>
                {
                    anyhow!("{code}: {message}")
                }
                Some(PeerError::Remote { code, message, .. }) if code == "not_found" => {
                    anyhow!("{message}")
                }
                _ => error,
            }
        })
}

/// A lineage as another device sees it: `here` is each device's own view.
fn wire(chain: &[ThreadRef]) -> Vec<Value> {
    chain
        .iter()
        .map(|t| json!({"deviceId":t.device_id,"threadId":t.thread_id}))
        .collect()
}

/// Reads a lineage another device sent, marking this device's threads.
fn read_chain(state: &Supervisor, value: &Value) -> Result<Vec<ThreadRef>> {
    let mut chain: Vec<ThreadRef> =
        serde_json::from_value(value.clone()).context("invalid lineage")?;
    for thread in &mut chain {
        Uuid::parse_str(&thread.thread_id)?;
        thread.here = is_own(state, &thread.device_id);
    }
    Ok(chain)
}

/// The caller, checked like every operation that acts as a thread.
fn caller_of<'a>(caller: Option<&'a str>, input: &'a Value, what: &str) -> Result<&'a str> {
    let from = input["fromThreadId"].as_str().filter(|id| !id.is_empty());
    if let Some(caller) = caller {
        ensure!(
            from.is_none_or(|from| from == caller),
            "forbidden: --from cannot override the authenticated caller"
        );
        return Ok(caller);
    }
    from.with_context(|| {
        format!("{what} a delegate on another device needs the delegating thread's identity; run it from that thread or pass --from ID")
    })
}

/// Handles `input` when it concerns delegates across devices. `device` is the
/// target the caller named, resolved and not this device. `None` leaves the
/// operation to the ordinary local or forwarding path.
///
/// Boxed: the operations behind it are large, and run on a worker's stack.
pub(crate) fn route<'a>(
    state: &'a Arc<Supervisor>,
    caller: Option<&'a str>,
    input: &'a Value,
    device: Option<&'a str>,
) -> BoxFuture<'a, Result<Option<Value>>> {
    Box::pin(dispatch(state, caller, input, device))
}

async fn dispatch(
    state: &Arc<Supervisor>,
    caller: Option<&str>,
    input: &Value,
    device: Option<&str>,
) -> Result<Option<Value>> {
    let operation = input["operation"].as_str().unwrap_or("");
    let from = caller
        .or_else(|| input["fromThreadId"].as_str())
        .filter(|id| !id.is_empty());
    if CREATES.contains(&operation) {
        return Box::pin(create(state, caller, input, device)).await;
    }
    if device.is_none() {
        match operation {
            "resolve" => return resolve(state, from, input["name"].as_str().unwrap_or("")).await,
            "tree" => return tree(state, from, input).await,
            "wait" | "wake" => return wait(state, caller, from, input).await,
            _ => {}
        }
    }
    let Some(thread) = input["threadId"].as_str().filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    // A delegate known here is found by its ID alone, like a local thread.
    let member = if device.is_none() && is_local(state, thread) {
        None
    } else {
        state.remote_member(thread)?
    };
    let device = match (device, &member) {
        (Some(device), _) => device.to_owned(),
        (None, Some(member)) if !is_own(state, &member.device_id) => member.device_id.clone(),
        _ => {
            if operation == "send" {
                ensure_slot(state, thread, input).await?;
            }
            return Ok(None);
        }
    };
    match operation {
        "ask" => Ok(Some(ask::run(state, caller, input, &device, thread).await?)),
        "send" => send(state, from, input, &device, thread).await.map(Some),
        "stop" | "queueList" | "queueRemove" | "close" | "delete" => {
            control(state, caller, input, operation, &device, thread)
                .await
                .map(Some)
        }
        "status" | "show" | "transcript" => {
            let mut request = input.clone();
            request.as_object_mut().unwrap().remove("deviceId");
            match peer_link::request_json(state, &device, "/api/peer/cli", &request).await {
                Ok(mut reply) => {
                    if reply.is_object() && member.is_some() {
                        reply["deviceId"] = json!(device);
                    }
                    Ok(Some(reply))
                }
                // What was last confirmed is worth more than an error, as long
                // as it says so.
                Err(error)
                    if operation != "transcript" && member.is_some() && retryable(&error) =>
                {
                    state.save_remote_failure(&device, &[thread.to_owned()], None)?;
                    let view = state
                        .wait_threads(&[thread.to_owned()], true, Duration::ZERO)
                        .await?;
                    let mut reply = view["threads"][0].clone();
                    reply["unreachable"] = json!(true);
                    reply["error"] = json!(error.to_string());
                    reply["next"] = json!("The device did not answer. This is its last confirmed state, not the current one; check again when it is back.");
                    Ok(Some(reply))
                }
                Err(error) => Err(error),
            }
        }
        _ => Ok(None),
    }
}

// ---- Names and the tree ----------------------------------------------------------

/// A root on another device, and the local thread the request acts as.
async fn ask_root(
    state: &Supervisor,
    root: &ThreadRef,
    mut body: Value,
    from: &str,
) -> Result<Value> {
    body["fromThreadId"] = json!(from);
    call(state, &root.device_id, &body).await.map_err(|error| {
        if retryable(&error) {
            anyhow!(
                "the device of this lineage's root thread ({}) does not answer ({error}), and it keeps the names, limits and tree of the lineage. Try again when it is back; nothing was changed",
                root.device_id
            )
        } else {
            error
        }
    })
}

fn address(state: &Supervisor, thread: &ThreadRef) -> Value {
    if thread.here || is_own(state, &thread.device_id) {
        json!({"threadId":thread.thread_id})
    } else {
        json!({"threadId":thread.thread_id,"deviceId":thread.device_id})
    }
}

/// Names as the lineage's root on this device knows them.
fn resolve_at_root(state: &Supervisor, root: &str, name: &str) -> Result<Value> {
    if let Some(member) = state.remote_named(root, name)? {
        return Ok(
            json!({"threadId":member.thread_id,"deviceId":member.device_id,"deviceName":member.device_name}),
        );
    }
    Ok(json!({"threadId":state.resolve_agent(Some(root), name)?}))
}

async fn resolve(state: &Supervisor, from: Option<&str>, name: &str) -> Result<Option<Value>> {
    let Some(from) = from.filter(|_| Uuid::parse_str(name).is_err() && name != "self") else {
        return Ok(None);
    };
    let me = state.get_thread(from)?;
    let local_root = me.root_thread_id.clone().unwrap_or_else(|| me.id.clone());
    let Some(lineage) = state.remote_lineage(from)? else {
        // The root is here: only a delegate elsewhere needs more than the
        // ordinary lookup.
        return Ok(match state.remote_named(&local_root, name)? {
            Some(_) => Some(resolve_at_root(state, &local_root, name)?),
            None => None,
        });
    };
    let root = lineage.root().context("lineage has no root")?;
    match name {
        "parent" => {
            return Ok(match (&me.parent_thread_id, lineage.parent()) {
                (None, Some(parent)) => {
                    let mut found = address(state, parent);
                    found["deviceName"] = json!(lineage.device_name);
                    Some(found)
                }
                _ => None,
            })
        }
        "root" => return Ok(Some(address(state, root))),
        _ => {}
    }
    if root.here {
        return strip_own(state, resolve_at_root(state, &root.thread_id, name)?).map(Some);
    }
    // A name is unique in the whole lineage, so one found here is the one.
    if state.get_thread(&local_root)?.agent_name.as_deref() == Some(name) {
        return Ok(Some(json!({"threadId":local_root})));
    }
    if let Ok(thread) = state.resolve_agent(Some(from), name) {
        return Ok(Some(json!({"threadId":thread})));
    }
    let found = ask_root(
        state,
        root,
        json!({"operation":"lineageResolve","name":name}),
        from,
    )
    .await?;
    strip_own(state, found).map(Some)
}

fn strip_own(state: &Supervisor, mut found: Value) -> Result<Value> {
    if found["deviceId"].as_str().is_some_and(|d| is_own(state, d)) {
        for field in ["deviceId", "deviceName"] {
            found.as_object_mut().unwrap().remove(field);
        }
    }
    Ok(found)
}

async fn tree(state: &Supervisor, from: Option<&str>, input: &Value) -> Result<Option<Value>> {
    let Some(from) = from.filter(|_| input["rootThreadId"].is_null()) else {
        return Ok(None);
    };
    let Some(lineage) = state.remote_lineage(from)? else {
        return Ok(None);
    };
    let root = lineage.root().context("lineage has no root")?;
    let all = input["all"] == true;
    if root.here {
        return Ok(Some(state.agent_tree(&root.thread_id, all).await?));
    }
    match ask_root(
        state,
        root,
        json!({"operation":"lineageTree","all":all}),
        from,
    )
    .await
    {
        Ok(mut tree) => {
            for thread in tree["threads"].as_array_mut().into_iter().flatten() {
                *thread = strip_own(state, thread.take())?;
            }
            Ok(Some(tree))
        }
        Err(error) => {
            // This device's part of the lineage is still worth showing.
            let mut tree = state.lineage_tree(from, all).await?;
            tree["partial"] = json!(true);
            tree["error"] = json!(format!("{error:#}"));
            Ok(Some(tree))
        }
    }
}

// ---- Creating --------------------------------------------------------------------

struct Create<'a> {
    from: &'a str,
    chain: Vec<ThreadRef>,
    delegation: String,
    device: String,
    names: Vec<String>,
    count: i64,
    batch: bool,
}

/// Names and number of threads a create request asks for.
fn requested(input: &Value) -> Result<(Vec<String>, i64, bool)> {
    let mut names: Vec<String> = input["name"]
        .as_str()
        .map(str::to_owned)
        .into_iter()
        .collect();
    if input["operation"] != "createBatch" {
        return Ok((names, 1, false));
    }
    let count = match (input["count"].as_i64(), input["members"].as_array()) {
        (Some(count), None) => count,
        (None, Some(members)) => {
            names.extend(
                members
                    .iter()
                    .filter_map(|m| m["name"].as_str())
                    .map(str::to_owned),
            );
            members.len() as i64
        }
        _ => bail!("a batch takes either count or members"),
    };
    ensure!(
        input["clientRequestId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "a batch needs a clientRequestId, so that repeating it creates nothing twice"
    );
    // One unusable entry is that entry's error, reported by the batch.
    names.retain(|name| pockymoe_runtime::interaction::remote::valid_name(name));
    Ok((names, count, true))
}

async fn create(
    state: &Arc<Supervisor>,
    caller: Option<&str>,
    input: &Value,
    device: Option<&str>,
) -> Result<Option<Value>> {
    let from = input["fromThreadId"].as_str().filter(|id| !id.is_empty());
    if let Some(caller) = caller {
        ensure!(
            from.is_none_or(|from| from == caller),
            "forbidden: --from cannot override the authenticated caller for create"
        );
    }
    let Some(from) = caller.or(from) else {
        // The owner's own new thread, here or on another device.
        return Ok(None);
    };
    let detach = input["detach"] == true;
    let Some(device) = device else {
        // A thread here whose lineage starts on another device: its root
        // counts and names this one too.
        if detach {
            return Ok(None);
        }
        let Some(lineage) = state.remote_lineage(from)? else {
            return Ok(None);
        };
        let root = lineage.root().context("lineage has no root")?.clone();
        return Box::pin(create_here(state, caller, input, from, root))
            .await
            .map(Some);
    };
    ensure!(
        input["workspaceId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "cross-device create requires workspaceId"
    );
    // Remote creation runs in the destination owner's environment. A
    // personal profile must not cross that boundary through a bare create.
    if let Some(caller) = caller {
        state.ensure_owner_host_allowed(caller)?;
        state.ensure_owner_connections_allowed(caller)?;
    }
    if detach {
        ensure!(
            input["name"].is_null(),
            "--name addresses a thread within a lineage, and a detached thread starts its own; use --title"
        );
        // Only a batch is repeated while it runs.
        let me = ThreadRef {
            device_id: own_device(state)?,
            thread_id: from.to_owned(),
            here: true,
        };
        let request_id =
            (input["operation"] == "createBatch").then(|| delegation_id(&me, device, input));
        let taken = state.take_remote_detach(from, request_id.as_deref())?;
        let mut request = input.clone();
        let fields = request.as_object_mut().context("invalid request")?;
        for field in ["detach", "deviceId"] {
            fields.remove(field);
        }
        request["fromThreadId"] = json!(from);
        peer_api::note_contact(state, device, from)?;
        let reply = call(state, device, &request).await;
        if let (Err(error), Some(taken)) = (&reply, &taken) {
            if !outcome_unknown(error) {
                state.return_remote_detach(taken)?;
            }
        }
        let mut reply = reply?;
        reply["deviceId"] = json!(device);
        reply["detached"] = json!(true);
        return Ok(Some(reply));
    }
    let (names, count, batch) = requested(input)?;
    let chain = state.lineage_chain(&own_device(state)?, from)?;
    ensure!(
        chain.len() as i64 <= MAX_LINEAGE_DEPTH,
        "agent thread nesting is limited to {MAX_LINEAGE_DEPTH} levels; \
         delegate from the root thread instead of chaining deeper"
    );
    let plan = Create {
        from,
        delegation: delegation_id(&chain[0], device, input),
        chain,
        device: device.to_owned(),
        names,
        count,
        batch,
    };
    Box::pin(create_there(state, input, plan)).await.map(Some)
}

/// The same request ID names the same delegation, so a repeated batch or
/// create finds what it already made.
fn delegation_id(from: &ThreadRef, device: &str, input: &Value) -> String {
    match input["clientRequestId"].as_str() {
        Some(key) => hex::encode(Sha256::digest(format!(
            "{}\n{}\n{device}\n{}\n{key}",
            from.device_id, from.thread_id, input["operation"]
        )))[..32]
            .to_owned(),
        None => Uuid::new_v4().simple().to_string(),
    }
}

/// A device's name for text, from what is known here.
async fn device_name(state: &Supervisor, device: &str) -> String {
    if let Ok(Some(member)) = state.remote_members().map(|all| {
        all.into_iter()
            .find(|m| m.device_id.eq_ignore_ascii_case(device))
    }) {
        return member.device_name;
    }
    peer_link::directory(state)
        .await
        .ok()
        .and_then(|devices| {
            devices
                .iter()
                .find(|d| d["deviceId"] == device)
                .and_then(|d| d["name"].as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| device.to_owned())
}

/// Takes the slots and names a creation needs from the lineage's root, here or
/// on its device, after refreshing what it knows when it refuses.
async fn reserve(state: &Supervisor, plan: &Create<'_>) -> Result<(i64, Vec<String>)> {
    let root = plan.chain.last().context("lineage has no root")?;
    let device_name = device_name(state, &plan.device).await;
    let reservation = |root: Option<String>| Reservation {
        delegation_id: plan.delegation.clone(),
        device_id: plan.device.clone(),
        device_name: device_name.clone(),
        ancestors: plan.chain.clone(),
        names: plan.names.clone(),
        count: plan.count,
        batch: plan.batch,
        root,
    };
    if root.here {
        return reserve_at_root(state, || reservation(Some(root.thread_id.clone()))).await;
    }
    // A thread created on this device needs no record here: its local parent
    // link says everything.
    let elsewhere = !is_own(state, &plan.device);
    if elsewhere {
        state.reserve_remote(reservation(None))?;
    }
    let granted = ask_root(
        state,
        root,
        json!({"operation":"lineageReserve","delegationId":plan.delegation,"deviceId":plan.device,
            "deviceName":device_name,"names":plan.names,"count":plan.count,"batch":plan.batch}),
        plan.from,
    )
    .await;
    match granted {
        Ok(granted) => Ok((
            granted["slots"].as_i64().context("invalid reservation")?,
            serde_json::from_value(granted["taken"].clone()).unwrap_or_default(),
        )),
        Err(error) => {
            if elsewhere {
                state.settle_remote(&plan.delegation, &[])?;
            }
            Err(error)
        }
    }
}

/// A slot or name may be free by now: a delegate elsewhere closed since it was
/// last heard of. Ask before refusing.
async fn reserve_at_root(
    state: &Supervisor,
    reservation: impl Fn() -> Reservation,
) -> Result<(i64, Vec<String>)> {
    match state.reserve_remote(reservation()) {
        Ok(granted) => Ok(granted),
        Err(error) => {
            let Some(root) = reservation().root else {
                return Err(error);
            };
            let open: Vec<String> = state
                .remote_members()?
                .into_iter()
                .filter(|m| m.open && m.root_here.as_deref() == Some(&root))
                .filter_map(|m| m.thread_id)
                .collect();
            if open.is_empty() {
                return Err(error);
            }
            sync::refresh(state, &open).await;
            state.reserve_remote(reservation()).map_err(|_| error)
        }
    }
}

/// Settles a reservation at every device that keeps the record.
async fn settle(state: &Supervisor, plan: &Create<'_>, created: &[CreatedMember]) {
    if let Err(error) = state.settle_remote(&plan.delegation, created) {
        tracing::warn!(%error, "could not record delegates on another device");
    }
    let Some(root) = plan.chain.last().filter(|root| !root.here) else {
        return;
    };
    let body = json!({"operation":"lineageCommit","delegationId":plan.delegation,
        "threads":created.iter().map(wire_member).collect::<Vec<_>>()});
    // The root asks for itself when this does not reach it (`sync::reconcile`).
    if let Err(error) = ask_root(state, root, body, plan.from).await {
        tracing::info!(%error, "the lineage's root device will reconcile a delegation later");
    }
}

fn wire_member(member: &CreatedMember) -> Value {
    let mut value = json!(member);
    value["ancestors"] = json!(wire(&member.ancestors));
    value
}

fn created_threads(reply: &Value) -> Result<Vec<CreatedMember>> {
    Ok(serde_json::from_value(reply["threads"].clone()).unwrap_or_default())
}

/// How long a creation is followed before its result is left to `sync`.
const CREATE_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 100 });

async fn create_there(state: &Arc<Supervisor>, input: &Value, plan: Create<'_>) -> Result<Value> {
    // An earlier call of the same batch may have created some already; only a
    // confirmed answer may release what it holds.
    let repeated = state.remote_reservation(&plan.delegation)?.is_some();
    let (slots, taken) = reserve(state, &plan).await?;
    let me = state.get_thread(plan.from)?;
    let mut request = input.clone();
    let fields = request.as_object_mut().context("invalid request")?;
    for field in ["deviceId", "fromThreadId", "parentThreadId", "detach"] {
        fields.remove(field);
    }
    let body = json!({"operation":"delegateCreate","fromThreadId":plan.from,
        "delegationId":plan.delegation,"ancestors":wire(&plan.chain),
        "parentName":me.agent_name.as_ref().unwrap_or(&me.title),
        "slots":slots,"takenNames":taken,"request":request});
    // Answers from the delegate come back even with this device's peer access off.
    peer_api::note_contact(state, &plan.device, plan.from)?;
    let started = std::time::Instant::now();
    let (mut failure, mut attempt) = (None, 0u64);
    while attempt == 0 || started.elapsed() < CREATE_PATIENCE {
        let reply = if attempt == 0 {
            call(state, &plan.device, &body).await
        } else {
            tokio::time::sleep(Duration::from_millis(500 * attempt.min(10))).await;
            call(
                state,
                &plan.device,
                &json!({"operation":"delegateCreated","delegationId":plan.delegation}),
            )
            .await
        };
        attempt += 1;
        match reply {
            Ok(reply) => match reply["status"].as_str() {
                Some("created") => {
                    settle(state, &plan, &created_threads(&reply)?).await;
                    state.remote_children_changed(plan.from);
                    sync::kick(state);
                    return Ok(receipt(&plan, reply["receipt"].clone()));
                }
                // A batch answers while it still works; its caller asks again.
                Some("creating") if !reply["receipt"].is_null() => {
                    return Ok(receipt(&plan, reply["receipt"].clone()));
                }
                Some("creating") => failure = None,
                Some("failed") => {
                    settle(state, &plan, &created_threads(&reply)?).await;
                    bail!(
                        "{}",
                        reply["error"]
                            .as_str()
                            .unwrap_or("the device could not create the thread")
                    );
                }
                // The request never arrived there.
                _ => {
                    settle(state, &plan, &[]).await;
                    return Err(failure.unwrap_or_else(|| {
                        anyhow!("device {} did not accept the request", plan.device)
                    }));
                }
            },
            Err(error) if outcome_unknown(&error) => failure = Some(error),
            Err(error) if attempt == 1 || !retryable(&error) => {
                if !repeated {
                    settle(state, &plan, &[]).await;
                }
                if retryable(&error) {
                    bail!("device {} is offline, so nothing was created there. A creation is never saved for later; run it again when the device is back", plan.device);
                }
                return Err(error);
            }
            // It went offline after the request was sent.
            Err(error) => failure = Some(error),
        }
    }
    state.remote_creation_uncertain(&plan.delegation)?;
    sync::kick(state);
    bail!(
        "conflict: device {} did not confirm the creation ({}), so it is not known whether the thread exists. \
         It is recorded as delegation {} (`pockymoe thread tree`), still holds its slot, and is checked when the device answers again; you then get a message saying what happened. Do not create it a second time",
        plan.device,
        failure.map_or_else(|| "it is still working".into(), |e| e.to_string()),
        plan.delegation
    )
}

fn receipt(plan: &Create<'_>, mut reply: Value) -> Value {
    reply["deviceId"] = json!(plan.device);
    if !plan.batch {
        reply["parentThreadId"] = json!(plan.from);
        reply["rootThreadId"] = json!(plan.chain.last().map(|r| &r.thread_id));
        reply["delegationId"] = json!(plan.delegation);
    }
    reply
}

/// A delegate on this device of a thread whose lineage starts elsewhere.
async fn create_here(
    state: &Arc<Supervisor>,
    caller: Option<&str>,
    input: &Value,
    from: &str,
    root: ThreadRef,
) -> Result<Value> {
    let (names, count, _) = requested(input)?;
    let own = own_device(state)?;
    let chain = state.lineage_chain(&own, from)?;
    ensure!(
        chain
            .last()
            .is_some_and(|last| last.is(&root.device_id, &root.thread_id)),
        "lineage changed; try again"
    );
    let plan = Create {
        from,
        delegation: delegation_id(&chain[0], &own, input),
        chain,
        device: own.clone(),
        names,
        count,
        // The local batch checks names against this device only, so the whole
        // request must fit.
        batch: false,
    };
    let (_, taken) = reserve(state, &plan).await?;
    let result = target::record_local(
        state,
        LocalDelegation {
            id: plan.delegation.clone(),
            taken,
        },
        &plan.chain,
        input.clone(),
        caller.map(str::to_owned),
    )
    .await;
    let threads = target::threads(state, &plan.delegation)?;
    let running = result
        .as_ref()
        .is_ok_and(|reply| input["operation"] == "createBatch" && reply["complete"] != true);
    if !running {
        settle(state, &plan, &threads).await;
    }
    result
}

// ---- Messages --------------------------------------------------------------------

/// Executable work reopens a closed delegate, so it must fit under the cap of a
/// root on another device again, as under a local one.
async fn ensure_slot(state: &Supervisor, thread: &str, input: &Value) -> Result<()> {
    if input["delivery"].as_str().unwrap_or("inbox") == "inbox" {
        return Ok(());
    }
    let member = state.remote_member(thread)?;
    let (ancestor, closed) = match state.get_thread(thread) {
        Ok(local) => {
            if local.closed_at.is_none() {
                return Ok(());
            }
            (local.id, true)
        }
        Err(_) => match &member {
            Some(m) => match m.parent().filter(|p| p.here) {
                Some(parent) => (parent.thread_id.clone(), !m.open),
                None => return state.reopen_remote(thread).map(|_| ()),
            },
            None => return Ok(()),
        },
    };
    if !closed {
        return Ok(());
    }
    state.reopen_remote(thread)?;
    let lineage = state.remote_lineage(&ancestor)?;
    if let Some(root) = lineage.as_ref().and_then(|l| l.root()).filter(|r| !r.here) {
        ask_root(
            state,
            root,
            json!({"operation":"lineageReopen","threadId":thread}),
            &ancestor,
        )
        .await?;
    }
    Ok(())
}

async fn send(
    state: &Arc<Supervisor>,
    from: Option<&str>,
    input: &Value,
    device: &str,
    thread: &str,
) -> Result<Value> {
    crate::interaction::ensure_reply_target(state, from, input, Some(device), false)?;
    let question = input["inReplyTo"].as_str();
    if let Some(from) = from {
        state.get_thread(from)?;
        if let Some(question) = question {
            state.ensure_reply_target(from, question, device, thread)?;
        }
        peer_api::note_contact(state, device, from)?;
    }
    ensure_slot(state, thread, input).await?;
    let mut request = input.clone();
    request
        .as_object_mut()
        .context("CLI input must be an object")?
        .remove("deviceId");
    request["fromThreadId"] = json!(from);
    request
        .as_object_mut()
        .context("CLI input must be an object")?
        .remove("replyToSender");
    let receipt = crate::peer_send::send(state, device.to_owned(), request).await;
    if state.remote_member(thread)?.is_some() {
        // Its state is about to change; a wait that follows must not read the
        // one from before this message.
        sync::refresh(state, &[thread.to_owned()]).await;
    }
    let receipt = receipt?;
    if let (Some(from), Some(question)) = (from, question) {
        let reply = receipt["messageId"]
            .as_str()
            .or(receipt["outboxId"].as_str())
            .unwrap_or("sent");
        state.record_remote_reply(
            from,
            question,
            thread,
            reply,
            input["kind"].as_str().unwrap_or("status"),
        )?;
    }
    Ok(receipt)
}

// ---- Waiting ---------------------------------------------------------------------

/// How long a device may stay silent before a blocking wait returns.
const SILENCE: Duration = Duration::from_secs(30);

/// Makes sure a delegate named as `DEVICE/THREAD` is recorded: a parent's or
/// root's device has it, one in between learns of it here.
async fn known(state: &Supervisor, from: &str, target: &str) -> Result<String> {
    let Some((device, thread)) = target.split_once('/') else {
        return Ok(target.to_owned());
    };
    let thread = Uuid::parse_str(thread)?.to_string();
    if is_own(state, device) || state.remote_member(&thread)?.is_some() {
        return Ok(thread);
    }
    let found = call(
        state,
        device,
        &json!({"operation":"delegateWatch","fromThreadId":from,"holdSeconds":0,
            "threads":[{"threadId":thread}]}),
    )
    .await?;
    let report = &found["threads"][0];
    ensure!(
        report["status"] == "ok",
        "{}",
        report["message"]
            .as_str()
            .unwrap_or("that thread does not exist on its device")
    );
    let ancestors = read_chain(state, &report["ancestors"])?;
    ensure!(
        ancestors.iter().any(|a| a.here && a.thread_id == from),
        "forbidden: you can only wait on your own delegates; {target} is not one"
    );
    state.adopt_remote_member(
        device,
        &device_name(state, device).await,
        report["delegationId"].as_str().unwrap_or(&thread),
        None,
        &CreatedMember {
            thread_id: thread.clone(),
            name: report["member"]["name"].as_str().map(str::to_owned),
            title: report["member"]["title"].as_str().map(str::to_owned),
            ancestors,
            open: report["open"] == true,
        },
    )?;
    Ok(thread)
}

async fn wait(
    state: &Arc<Supervisor>,
    caller: Option<&str>,
    from: Option<&str>,
    input: &Value,
) -> Result<Option<Value>> {
    let targets: Vec<&str> = input["threadIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut elsewhere = false;
    for target in &targets {
        elsewhere |= target.contains('/')
            || (!is_local(state, target) && state.remote_member(target)?.is_some());
    }
    if !elsewhere {
        return Ok(None);
    }
    let me = caller_of(caller, input, "waiting for")?;
    ensure!(from == Some(me), "forbidden: wait as yourself");
    let mut ids = Vec::new();
    for target in targets {
        ids.push(known(state, me, target).await?);
    }
    let remote: Vec<String> = ids
        .iter()
        .filter(|id| !is_local(state, id))
        .cloned()
        .collect();
    for id in &ids {
        state.ensure_agent_reaches_thread(interaction::requester(caller, false), id)?;
    }
    for id in &remote {
        ensure!(
            state.is_thread_descendant(me, id)?,
            "forbidden: you can only wait on your own delegates; {id} is not one"
        );
    }
    sync::refresh(state, &remote).await;
    if input["operation"] == "wake" {
        let mut reply = state.wake_or_report(me, &ids).await?;
        sync::kick(state);
        if reply["registered"] == true {
            let silent = silent(state, &remote, Duration::ZERO)?;
            if !silent.is_empty() {
                reply["unverified"] = json!(silent);
                reply["note"] = json!("A device does not answer now. The wake stays registered and fires on what it reports when it is back; if it stays away you get a message in your inbox.");
            }
        }
        return Ok(Some(reply));
    }
    let any = input["any"] == true;
    let _watching = sync::watch(state, &remote);
    let mut reply = tokio::select! {
        reply = state.wait_threads_for(Some(me), &ids, any, clamp_wait(input["timeoutSeconds"].as_u64())) => reply?,
        // Nothing more will be learned from a device that is gone.
        _ = until_silent(state, &remote) => {
            let mut reply = state.wait_threads_for(Some(me), &ids, any, Duration::ZERO).await?;
            reply["timedOut"] = json!(false);
            reply["unreachable"] = json!(true);
            reply
        }
    };
    let unverified: Vec<Value> = reply["threads"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["state"] == "unverified")
        .map(|t| t["threadId"].clone())
        .collect();
    if !unverified.is_empty() {
        reply["unverified"] = json!(unverified);
    }
    let refused = reply["threads"]
        .as_array()
        .is_some_and(|threads| threads.iter().any(|t| t["refused"].is_object()));
    if refused {
        reply["refused"] = json!(true);
        reply["next"] = json!("A device no longer accepts requests from this one, so its delegates can be neither read nor controlled from here. Ask the owner whether that is intended; do not count their work as done.");
    } else if !unverified.is_empty() && reply["done"] != true {
        reply["next"] = json!("A device does not answer, so its delegates are `unverified`: lastConfirmedState is old and says nothing about now. Continue other work and wait again later, or register `pockymoe thread wait NAME --wake`; do not count their work as done or start it a second time.");
    }
    Ok(Some(reply))
}

/// Delegates whose device has not answered for `at_least`.
fn silent(state: &Supervisor, ids: &[String], at_least: Duration) -> Result<Vec<String>> {
    let now = chrono::Utc::now();
    Ok(state
        .remote_members()?
        .into_iter()
        .filter(|m| {
            m.thread_id.as_ref().is_some_and(|id| ids.contains(id))
                && m.unreachable_since
                    .as_deref()
                    .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                    .is_some_and(|at| {
                        now.signed_duration_since(at).to_std().unwrap_or_default() >= at_least
                    })
        })
        .filter_map(|m| m.thread_id)
        .collect())
}

async fn until_silent(state: &Supervisor, ids: &[String]) {
    let limit = if cfg!(test) {
        Duration::from_secs(1)
    } else {
        SILENCE
    };
    loop {
        tokio::time::sleep(limit / 10).await;
        if silent(state, ids, limit).is_ok_and(|ids| !ids.is_empty()) {
            return;
        }
    }
}

// ---- Control ---------------------------------------------------------------------

async fn control(
    state: &Arc<Supervisor>,
    caller: Option<&str>,
    input: &Value,
    operation: &str,
    device: &str,
    thread: &str,
) -> Result<Value> {
    if operation == "delete" {
        ensure!(
            caller.is_some(),
            "forbidden: deletion requires a managed thread credential; reconnect the parent session to obtain one"
        );
    }
    let from = caller_of(caller, input, "controlling")?;
    state.get_thread(from)?;
    if operation == "stop" {
        ensure!(
            input["reason"].is_string(),
            "stopping a delegate requires a reason (--reason): what is wrong with what it is doing"
        );
    }
    let mut request = json!({"operation":"delegateControl","action":operation,
        "fromThreadId":from,"threadId":thread});
    for field in [
        "reason",
        "clearQueue",
        "messageIds",
        "all",
        "removeWorktree",
        "stopPreviewServers",
    ] {
        if !input[field].is_null() {
            request[field] = input[field].clone();
        }
    }
    match call(state, device, &request).await {
        Ok(mut reply) => {
            reply["deviceId"] = json!(device);
            match operation {
                "close" => state.update_remote_member(thread, |m| m.open = false)?,
                "delete" => state.update_remote_member(thread, |m| {
                    m.open = false;
                    m.deleted = true;
                })?,
                _ => {}
            }
            if operation != "queueList" {
                sync::refresh(state, &[thread.to_owned()]).await;
                state.remote_children_changed(from);
            }
            Ok(reply)
        }
        Err(error) if operation == "queueList" || !retryable(&error) => Err(error),
        // A stop or deletion that runs hours later would hit other work, so
        // none is ever saved or repeated.
        Err(error) if outcome_unknown(&error) => {
            state.update_remote_member(thread, |m| {
                m.uncertain = Some(json!({"operation":operation,
                    "at":chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)}));
            })?;
            bail!(
                "conflict: device {device} did not confirm `{operation}` ({error}), so it may or may not have taken effect. It is not sent again. Check with `pockymoe thread status {thread}` before repeating it"
            )
        }
        Err(_) => bail!(
            "device {device} is offline, so `{operation}` was not carried out. It is not saved for later: run it again when the device is back"
        ),
    }
}
