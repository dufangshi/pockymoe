//! Keeps what this device knows about its delegates elsewhere fresh. Delegates
//! something waits for are watched with one long request per device; the others
//! are asked about every few minutes. Nothing here repeats a request that
//! changes something: after a lost connection it only looks at what is true.
use super::{created_threads, is_own, target};
use crate::peer_link::{self, PeerError};
use anyhow::Result;
use futures_util::future::join_all;
use pockymoe_runtime::{
    interaction::{remote::RemoteMember, SendInput},
    Supervisor,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 3 });
const HOLD_SECONDS: u64 = if cfg!(test) { 1 } else { 10 };
/// How often open delegates nobody waits for are asked about.
const IDLE_REFRESH: Duration = Duration::from_secs(300);
const RECONCILE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// A creation is followed by its caller this long before its record is checked.
const RESERVATION_GRACE: i64 = if cfg!(test) { 4 } else { 180 };
/// A device silent this long is reported to the threads waiting for it.
const REPORT_SILENCE: i64 = if cfg!(test) { 1 } else { 120 };
const REFRESH_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Hub {
    /// Delegates a blocking wait watches, with how many.
    watched: Mutex<HashMap<String, usize>>,
    pollers: Mutex<HashSet<String>>,
    kick: tokio::sync::Notify,
}

fn hub(state: &Supervisor) -> Arc<Hub> {
    static HUBS: OnceLock<Mutex<HashMap<PathBuf, Arc<Hub>>>> = OnceLock::new();
    HUBS.get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(state.config.database_url.clone())
        .or_default()
        .clone()
}

pub(super) struct Watching {
    hub: Arc<Hub>,
    ids: Vec<String>,
}
impl Drop for Watching {
    fn drop(&mut self) {
        let mut watched = self.hub.watched.lock().unwrap();
        for id in &self.ids {
            if let Some(count) = watched.get_mut(id) {
                *count -= 1;
                if *count == 0 {
                    watched.remove(id);
                }
            }
        }
    }
}

/// Keeps `ids` under watch until the guard drops.
pub(super) fn watch(state: &Supervisor, ids: &[String]) -> Watching {
    let hub = hub(state);
    for id in ids {
        *hub.watched.lock().unwrap().entry(id.clone()).or_default() += 1;
    }
    hub.kick.notify_one();
    Watching {
        hub,
        ids: ids.to_vec(),
    }
}

/// Something new may need watching.
pub(super) fn kick(state: &Supervisor) {
    hub(state).kick.notify_one();
}

fn wanted(state: &Supervisor, hub: &Hub) -> Result<Vec<RemoteMember>> {
    let mut ids: BTreeSet<String> = state.remote_wake_members()?;
    ids.extend(hub.watched.lock().unwrap().keys().cloned());
    if ids.is_empty() {
        return Ok(vec![]);
    }
    Ok(state
        .remote_members()?
        .into_iter()
        .filter(|m| !m.deleted && m.thread_id.as_ref().is_some_and(|id| ids.contains(id)))
        .collect())
}

fn by_device(members: Vec<RemoteMember>) -> BTreeMap<String, Vec<RemoteMember>> {
    let mut groups: BTreeMap<String, Vec<RemoteMember>> = BTreeMap::new();
    for member in members {
        groups
            .entry(member.device_id.clone())
            .or_default()
            .push(member);
    }
    groups
}

/// Whether the device said no, as opposed to not answering.
fn refusal(error: &anyhow::Error) -> Option<Value> {
    let code = match error.downcast_ref::<PeerError>()? {
        PeerError::Remote {
            status: 403, code, ..
        } => code.as_str(),
        PeerError::SourceShared { .. } => "peer_source_shared",
        PeerError::IdentityChanged(_) => "peer_identity_changed",
        PeerError::TargetUnverified(_) => "peer_target_unverified",
        _ => return None,
    };
    let message = match error.downcast_ref::<PeerError>()? {
        PeerError::Remote { message, .. } => message.clone(),
        other => other.to_string(),
    };
    Some(json!({"code":code,"message":message}))
}

/// Asks one device about `members` and stores what it says. True when it answered.
async fn observe(
    state: &Supervisor,
    device: &str,
    members: &[RemoteMember],
    hold: u64,
    limit: Duration,
) -> Result<bool> {
    let mut answered = true;
    for group in members.chunks(100) {
        let ids: Vec<String> = group.iter().filter_map(|m| m.thread_id.clone()).collect();
        if ids.is_empty() {
            continue;
        }
        if target::own(state, device) {
            let asked: Vec<_> = ids.iter().map(|id| (id.clone(), None)).collect();
            let reports = state.watch_delegates(&asked, Duration::ZERO).await?;
            state.save_remote_reports(device, &reports)?;
            continue;
        }
        let threads: Vec<Value> = group
            .iter()
            .map(|m| {
                // After silence or a refusal the answer itself is the news.
                let seen = m
                    .digest
                    .as_ref()
                    .filter(|_| m.unreachable_since.is_none() && m.refused.is_none());
                json!({"threadId":m.thread_id,"digest":seen})
            })
            .collect();
        let body = json!({"operation":"delegateWatch","threads":threads,"holdSeconds":hold});
        let request = peer_link::request_json(state, device, "/api/peer/cli", &body);
        match tokio::time::timeout(limit, request).await {
            Ok(Ok(reply)) => {
                let reports = reply["threads"].as_array().cloned().unwrap_or_default();
                state.save_remote_reports(device, &reports)?;
            }
            Ok(Err(error)) => {
                state.save_remote_failure(device, &ids, refusal(&error))?;
                answered = false;
            }
            Err(_) => {
                state.save_remote_failure(device, &ids, None)?;
                answered = false;
            }
        }
    }
    Ok(answered)
}

/// Asks the devices of `ids` how they are now.
pub(super) async fn refresh(state: &Supervisor, ids: &[String]) {
    let members = match state.remote_members() {
        Ok(members) => members,
        Err(error) => {
            tracing::warn!(%error, "could not read delegates on other devices");
            return;
        }
    };
    let chosen = members
        .into_iter()
        .filter(|m| !m.deleted && m.thread_id.as_ref().is_some_and(|id| ids.contains(id)))
        .collect();
    let groups = by_device(chosen);
    let all = groups.iter().map(|(device, members)| async move {
        if let Err(error) = observe(state, device, members, 0, REFRESH_TIMEOUT).await {
            tracing::warn!(%error, "could not record the state of delegates on another device");
        }
    });
    join_all(all).await;
}

async fn poll(state: Weak<Supervisor>, hub: Arc<Hub>, device: String) {
    let mut failures = 0u32;
    loop {
        let Some(state) = state.upgrade() else { break };
        let members: Vec<RemoteMember> = wanted(&state, &hub)
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.device_id == device)
            .collect();
        if members.is_empty() {
            break;
        }
        let limit = Duration::from_secs(HOLD_SECONDS) + Duration::from_secs(20);
        let answered = observe(&state, &device, &members, HOLD_SECONDS, limit)
            .await
            .unwrap_or(false);
        drop(state);
        let pause = if answered {
            failures = 0;
            Duration::from_millis(200)
        } else {
            failures = (failures + 1).min(5);
            Duration::from_secs(if cfg!(test) { 1 } else { 1 << failures })
        };
        tokio::time::sleep(pause).await;
    }
    hub.pollers.lock().unwrap().remove(&device);
}

fn mail(state: &Supervisor, thread: &str, key: String, subject: &str, text: String) -> Result<()> {
    if state.get_thread(thread).is_err() {
        return Ok(());
    }
    state.send_to_thread_locally(
        thread,
        SendInput {
            text,
            delivery: "inbox".into(),
            kind: Some("status".into()),
            subject: Some(subject.into()),
            client_request_id: Some(key),
            notify_delivery: "inbox".into(),
            from_thread_id: None,
            notify_on_complete: false,
            in_reply_to: None,
            interrupt_reason: None,
            topic_key: None,
            retry_failed: false,
            timing_unspecified: false,
        },
    )?;
    Ok(())
}

/// Finds out what became of creations nobody is following any more, and tells
/// the parent that was left without an answer.
async fn reconcile(state: &Supervisor) -> Result<()> {
    let now = chrono::Utc::now();
    for pending in state.remote_members()? {
        let old = chrono::DateTime::parse_from_rfc3339(&pending.created_at).is_ok_and(|at| {
            now - at.with_timezone(&chrono::Utc) > chrono::Duration::seconds(RESERVATION_GRACE)
        });
        if pending.thread_id.is_some() || !old {
            continue;
        }
        let id = &pending.delegation_id;
        let reply = if is_own(state, &pending.device_id) {
            target::status(state, id)
        } else {
            let body = json!({"operation":"delegateCreated","delegationId":id});
            peer_link::request_json(state, &pending.device_id, "/api/peer/cli", &body).await
        };
        let (threads, outcome) = match reply {
            Ok(reply) if reply["status"] == "creating" => continue,
            Ok(reply) => {
                let threads = created_threads(&reply)?;
                let outcome = match threads.first() {
                    Some(thread) => format!(
                        "was created: thread {}/{}{}. Send it work or close it; do not create it again.",
                        pending.device_id,
                        thread.thread_id,
                        thread.name.as_ref().map(|n| format!(" (`{n}`)")).unwrap_or_default()
                    ),
                    None => "was not created. Create it again if it is still needed.".to_owned(),
                };
                (threads, outcome)
            }
            Err(error) => match refusal(&error) {
                Some(refused) => (
                    vec![],
                    format!(
                        "cannot be checked: the device refuses requests from this one ({}). Ask the owner; a thread may exist there.",
                        refused["message"].as_str().unwrap_or("refused")
                    ),
                ),
                None => continue,
            },
        };
        state.settle_remote(id, &threads)?;
        let parent = pending.parent().filter(|p| p.here);
        if let (Some(parent), true) = (parent, pending.uncertain.is_some()) {
            mail(
                state,
                &parent.thread_id,
                format!("delegation-{id}"),
                "Delegate creation checked",
                format!(
                    "The delegate you asked for on device {} ({}), whose creation had not been confirmed, {outcome}",
                    pending.device_name, pending.device_id
                ),
            )?;
        }
    }
    Ok(())
}

/// A wake cannot fire on a device that is gone. Its caller may have ended its
/// turn, so it is told once; the wake stays.
fn report_silence(state: &Supervisor, waited: &[RemoteMember]) -> Result<()> {
    let now = chrono::Utc::now();
    for member in waited {
        let (Some(thread), Some(since)) = (&member.thread_id, &member.unreachable_since) else {
            continue;
        };
        let long = chrono::DateTime::parse_from_rfc3339(since).is_ok_and(|at| {
            now - at.with_timezone(&chrono::Utc) > chrono::Duration::seconds(REPORT_SILENCE)
        });
        if !long || member.unreachable_reported {
            continue;
        }
        let label = member.name.as_deref().unwrap_or(thread);
        for caller in state.wake_callers(std::slice::from_ref(thread))? {
            mail(
                state,
                &caller,
                format!("silent-{thread}-{since}"),
                "A delegate's device does not answer",
                format!(
                    "Device {} has not answered since {since}, so the state of your delegate {label} is not known ({}). Last confirmed: {} at {}. Your wake stays registered and fires on what the device reports when it is back. Its work is neither finished nor lost as far as is known: do not count it as done, and do not start it a second time.",
                    member.device_name,
                    thread,
                    member.state.as_ref().and_then(|s| s["state"].as_str()).unwrap_or("nothing"),
                    member.confirmed_at.as_deref().unwrap_or("never"),
                ),
            )?;
        }
        state.update_remote_member(thread, |m| m.unreachable_reported = true)?;
    }
    Ok(())
}

async fn pass(
    weak: &Weak<Supervisor>,
    hub: &Arc<Hub>,
    checked: &mut Option<Instant>,
    refreshed: &mut Instant,
) -> Result<()> {
    let Some(state) = weak.upgrade() else {
        return Ok(());
    };
    let any: bool = state.db.with(|c| {
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv WHERE key GLOB 'peer:delegate:*')",
            [],
            |r| r.get(0),
        )?)
    })?;
    if !any {
        return Ok(());
    }
    let waited = wanted(&state, hub)?;
    for device in by_device(waited.clone()).into_keys() {
        if hub.pollers.lock().unwrap().insert(device.clone()) {
            tokio::spawn(poll(weak.clone(), hub.clone(), device));
        }
    }
    if checked.is_none_or(|at| at.elapsed() >= RECONCILE) {
        *checked = Some(Instant::now());
        report_silence(&state, &waited)?;
        reconcile(&state).await?;
    }
    if refreshed.elapsed() >= IDLE_REFRESH {
        *refreshed = Instant::now();
        state.prune_remote_members()?;
        let watched: HashSet<_> = waited.iter().filter_map(|m| m.thread_id.clone()).collect();
        let idle: Vec<String> = state
            .remote_members()?
            .into_iter()
            .filter(|m| m.open)
            .filter_map(|m| m.thread_id)
            .filter(|id| !watched.contains(id))
            .collect();
        if !idle.is_empty() {
            refresh(&state, &idle).await;
        }
    }
    Ok(())
}

/// Weak ownership lets temporary supervisors be dropped normally.
pub(crate) fn start(state: &Arc<Supervisor>) {
    if !state.host_capabilities.device_peer {
        return;
    }
    static STARTED: OnceLock<Mutex<HashMap<PathBuf, Weak<Supervisor>>>> = OnceLock::new();
    let mut started = STARTED.get_or_init(Default::default).lock().unwrap();
    started.retain(|_, state| state.strong_count() > 0);
    let key = state.config.database_url.clone();
    if started.contains_key(&key) {
        return;
    }
    let weak = Arc::downgrade(state);
    started.insert(key, weak.clone());
    let hub = hub(state);
    tokio::spawn(async move {
        let (mut checked, mut refreshed) = (None, Instant::now());
        loop {
            tokio::select! {
                _ = hub.kick.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
            if weak.strong_count() == 0 {
                break;
            }
            if let Err(error) = pass(&weak, &hub, &mut checked, &mut refreshed).await {
                tracing::warn!(%error, "could not follow delegates on other devices");
            }
        }
    });
}
