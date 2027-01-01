//! Whether a mapping may forward now: which listener it is bound to, whether
//! that listener is still there, and what happens when it is not. A temporary
//! mapping ends; a kept one pauses and keeps its address.
use super::*;
use anyhow::{ensure, Context};
use pockymoe_runtime::ListenerIdentity;
use std::time::Duration;

/// How long a mapping waits for its first listener.
const STARTUP_MS: i64 = 300_000;
/// An observation older than this says nothing about now.
const FRESH_MS: i64 = 60_000;

/// Why a kept mapping does not forward although it exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pause {
    /// The service it was bound to no longer listens.
    ServiceStopped,
    /// Something else listens on the port.
    ServiceChanged,
    /// The system does not say who listens, so nothing can be confirmed.
    IdentityUnknown,
    /// No service started in time after the address was reserved.
    NotConfirmed,
    /// The device now belongs to another relay device entry.
    DeviceChanged,
}
impl Pause {
    fn code(self) -> &'static str {
        match self {
            Self::ServiceStopped => "serviceStopped",
            Self::ServiceChanged => "serviceChanged",
            Self::IdentityUnknown => "identityUnknown",
            Self::NotConfirmed => "notConfirmed",
            Self::DeviceChanged => "deviceChanged",
        }
    }
    pub(super) fn refusal(self) -> Refusal {
        match self {
            Self::ServiceStopped => Refusal::ServiceNotRunning,
            _ => Refusal::Paused,
        }
    }
}

enum Standing {
    /// The listener is the one the mapping was made for.
    Bound,
    /// Nothing listens yet, or (a temporary mapping) any more.
    Waiting,
    Paused(Pause),
    /// A temporary mapping ended: its port has another listener.
    Stopped,
}

/// Memory of the last observations. Losing it on a restart is safe: every
/// connection checks the listener itself ([`verify_listener`]).
#[derive(Default)]
struct Watch {
    failures: u8,
    checked: Option<i64>,
    paused: Option<(Pause, i64)>,
    /// A listener the service manager did not vouch for, and when.
    rejected: Option<(ListenerIdentity, i64)>,
    /// A share or change of terms under way.
    pending: Option<Uuid>,
    /// The state viewers were last told of.
    announced: Option<&'static str>,
}

type Watches = Mutex<HashMap<(std::path::PathBuf, String), Watch>>;

fn watches() -> &'static Watches {
    static ALL: OnceLock<Watches> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

fn key(state: &Supervisor, id: &str) -> (std::path::PathBuf, String) {
    (state.config.database_url.clone(), id.to_owned())
}

pub(super) fn forget(state: &Supervisor, id: &str) {
    watches().lock().unwrap().remove(&key(state, id));
}

pub(super) fn set_pending(state: &Supervisor, id: &str, pending: Uuid) {
    watches()
        .lock()
        .unwrap()
        .entry(key(state, id))
        .or_default()
        .pending = Some(pending);
}

/// Clears the share under way. False when it is no longer `expected`.
pub(super) fn take_pending(state: &Supervisor, id: &str, expected: Option<Uuid>) -> bool {
    let mut all = watches().lock().unwrap();
    let watch = all.entry(key(state, id)).or_default();
    if expected.is_some() && watch.pending != expected {
        return false;
    }
    watch.pending = None;
    true
}

pub(super) fn paused(state: &Supervisor, id: &str) -> Option<Pause> {
    let all = watches().lock().unwrap();
    all.get(&key(state, id))?.paused.map(|(pause, _)| pause)
}

/// Mappings the system makes for its own panels: always temporary and private.
pub(super) fn internal(mapping: &Mapping) -> bool {
    mapping.managed || mapping.environment_id.is_some() || mapping.label.starts_with(DSH_CONSOLE)
}

pub(super) fn protected(state: &Supervisor, mapping: &Mapping) -> bool {
    internal(mapping) || upstream_cookie(state, &mapping.id).is_some()
}

/// Whether the mapping stays when its service goes: a long-term one, or a
/// temporary one until the date of its guest link.
pub(super) fn kept(mapping: &Mapping) -> bool {
    mapping.persistent
        || mapping
            .guest
            .as_ref()
            .is_some_and(|guest| guest.keeps(crate::owner_trust::now()))
}

/// After a mapping was created again: another holder ends its guest access.
pub(super) fn reconcile(state: &Supervisor, mapping: &Mapping) {
    if mapping.guest.is_some() && guests::of(state, mapping).is_none() {
        guests::drop_ended(state);
    }
}

/// What may leave the device: everything but its own notes on the mapping.
fn metadata(mapping: &Mapping) -> Value {
    let mut item = json!(mapping);
    let fields = item.as_object_mut().unwrap();
    for private in [
        "listener",
        "listenerEpoch",
        "service",
        "reservedAt",
        "homeDevice",
        "guest",
    ] {
        fields.remove(private);
    }
    item
}

/// The mapping with its state, for its owner's Web and CLI.
///
/// `health` has the values older clients know. `forwarding` adds `paused`, and
/// `active` is the one definition of a mapping that can be used now: the count
/// on the Ports entry and the CLI's `activeCount` are its sum.
pub(crate) fn view(state: &Supervisor, mapping: &Mapping) -> Value {
    let mut item = metadata(mapping);
    item["persistent"] = json!(mapping.persistent);
    item["sharing"] = guests::describe(state, mapping);
    let all = watches().lock().unwrap();
    let watch = all.get(&key(state, &mapping.id));
    let checked = watch.and_then(|watch| watch.checked);
    let forwarding = forwarding(mapping, watch);
    let fresh = checked.is_some_and(|at| (crate::owner_trust::now() - at).abs() <= FRESH_MS);
    item["checkedAt"] = json!(checked);
    item["forwarding"] = json!(forwarding);
    item["health"] = json!(if forwarding == "paused" {
        "unreachable"
    } else {
        forwarding
    });
    item["paused"] = match watch.and_then(|watch| watch.paused) {
        Some((pause, since)) => json!({"reason":pause.code(),"since":since}),
        None => Value::Null,
    };
    item["active"] = json!(forwarding == "online" && fresh);
    // How long the address itself stays when its service goes: `null` while a
    // long-term mapping has no end, absent for an ordinary temporary one.
    if mapping.persistent {
        item["keptUntil"] = Value::Null;
    } else if kept(mapping) {
        item["keptUntil"] = json!(mapping.guest.as_ref().and_then(|guest| guest.expires_at));
    }
    item
}

fn forwarding(mapping: &Mapping, watch: Option<&Watch>) -> &'static str {
    if watch.is_some_and(|watch| watch.paused.is_some()) {
        "paused"
    } else if watch.is_some_and(|watch| watch.failures > 0) {
        "unreachable"
    } else if mapping.listener.is_none() {
        "starting"
    } else if watch.is_some_and(|watch| watch.checked.is_some()) {
        "online"
    } else {
        "checking"
    }
}

/// How many of these mappings someone can use now; `None` while the Relay is
/// not connected, when nobody can tell.
pub(crate) fn active_count(state: &Supervisor, views: &[Value]) -> Option<usize> {
    state
        .relay_connected
        .load(std::sync::atomic::Ordering::SeqCst)
        .then(|| views.iter().filter(|view| view["active"] == true).count())
}

pub(crate) fn catalog(state: &Supervisor) -> Vec<Value> {
    snapshot(state)
        .iter()
        .map(|mapping| {
            let mut item = metadata(mapping);
            if let Some(guest) = guests::for_relay(state, mapping) {
                item["guest"] = guest;
            }
            item
        })
        .collect()
}

pub(super) async fn identity(port: u16) -> Result<ListenerIdentity> {
    Ok(tokio::task::spawn_blocking(move || pockymoe_runtime::listener_identity(port)).await?)
}

pub(super) fn current(state: &Supervisor, id: &str) -> Result<Mapping> {
    snapshot(state)
        .into_iter()
        .find(|mapping| mapping.id == id)
        .context("Port mapping stopped")
}

/// Whether `found` is the very listener the mapping is bound to. A kept
/// mapping needs proof. A temporary one also accepts a record or a system
/// without an epoch, as it always did.
pub(super) fn same_listener(mapping: &Mapping, found: &ListenerIdentity) -> bool {
    mapping.listener.as_ref() == Some(&found.ids)
        && match (&mapping.listener_epoch, &found.epoch) {
            (Some(bound), Some(now)) => bound == now && (!found.ids.is_empty() || !kept(mapping)),
            _ => !kept(mapping),
        }
}

/// Compares the port's listener with the one the mapping is bound to, binds
/// the first one, and pauses or ends the mapping otherwise. `connected` means
/// a connection to the port succeeded, so something listens even if the system
/// does not show it.
async fn settle(state: &Supervisor, id: &str, connected: bool) -> Result<Standing> {
    let found = identity(current(state, id)?.port).await?;
    // Read after the identity: a rebind in between is judged by the next check.
    let mapping = current(state, id)?;
    let gone = found.ids.is_empty() && !connected;
    if !kept(&mapping) {
        pause(state, id, None);
        if gone {
            return Ok(Standing::Waiting);
        }
        if bind_first(state, id, &found)? {
            return Ok(Standing::Bound);
        }
        remove_mapping(state, id)?;
        return Ok(Standing::Stopped);
    }
    let device = crate::peer_link::relay_identity(state).map(|relay| relay.device_id);
    let moved = matches!((&mapping.home_device, &device), (Some(home), Some(now)) if home != now);
    if mapping.home_device.is_none() && device.is_some() {
        edit(state, id, |_, entry| {
            entry.home_device = device;
            Ok(())
        })?;
    }
    let proven = found.epoch.is_some() && !found.ids.is_empty();
    let waiting = mapping
        .reserved_at
        .is_some_and(|since| (0..STARTUP_MS).contains(&(crate::owner_trust::now() - since)));
    let standing = if moved {
        Standing::Paused(Pause::DeviceChanged)
    } else if mapping.listener.is_none() {
        match (gone && found.epoch.is_some(), waiting) {
            (true, true) => Standing::Waiting,
            (_, false) => Standing::Paused(Pause::NotConfirmed),
            (false, true) if !proven => Standing::Paused(Pause::IdentityUnknown),
            (false, true) => {
                if bind_first(state, id, &found)? {
                    long_term::remember_service(state, id).await;
                    Standing::Bound
                } else {
                    Standing::Paused(Pause::ServiceChanged)
                }
            }
        }
    } else if same_listener(&mapping, &found) {
        Standing::Bound
    } else if gone && found.epoch.is_some() {
        Standing::Paused(Pause::ServiceStopped)
    } else if !proven {
        Standing::Paused(Pause::IdentityUnknown)
    } else {
        Standing::Paused(Pause::ServiceChanged)
    };
    pause(
        state,
        id,
        match &standing {
            Standing::Paused(reason) => Some(*reason),
            _ => None,
        },
    );
    Ok(standing)
}

/// Records a pause or its end. Starting one closes every open connection: they
/// may lead to a process nobody confirmed.
fn pause(state: &Supervisor, id: &str, reason: Option<Pause>) {
    let started = {
        let mut all = watches().lock().unwrap();
        let watch = all.entry(key(state, id)).or_default();
        let before = watch.paused.map(|(pause, _)| pause);
        if before == reason {
            return;
        }
        watch.paused = reason.map(|pause| (pause, crate::owner_trust::now()));
        reason.is_some()
    };
    if started {
        close_connections(state, id, false);
    }
    changed(state);
}

/// Binds the mapping to `found` when it has no listener yet. True when `found`
/// is the listener it is bound to, now or already.
fn bind_first(state: &Supervisor, id: &str, found: &ListenerIdentity) -> Result<bool> {
    edit(state, id, |_, entry| {
        if entry.listener.is_none() {
            entry.listener = Some(found.ids.clone());
            entry.listener_epoch = found.epoch.clone();
            return Ok(true);
        }
        let same = same_listener(entry, found);
        // A record from before epochs were kept.
        if same && entry.listener_epoch.is_none() {
            entry.listener_epoch = found.epoch.clone();
        }
        Ok(same)
    })
}

/// Binds a service that already runs. A temporary mapping whose port changed
/// hands ends here; a kept one comes back paused.
pub(crate) async fn pin_if_running(state: &Supervisor, mapping: &Mapping) -> Result<Mapping> {
    if let Standing::Stopped = settle(state, &mapping.id, false).await? {
        return Err(Refusal::MappingStopped.into());
    }
    current(state, &mapping.id)
}

/// The check each connection passes after it reached the port and before it
/// carries a byte.
pub(super) async fn verify_listener(state: &Supervisor, mapping: &Mapping) -> Result<()> {
    match settle(state, &mapping.id, true).await? {
        Standing::Bound => Ok(()),
        Standing::Stopped => Err(Refusal::MappingStopped.into()),
        Standing::Paused(reason) => Err(reason.refusal().into()),
        Standing::Waiting => Err(Refusal::ServiceNotRunning.into()),
    }
}

pub(super) async fn reachable(port: u16) -> bool {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()
    else {
        return false;
    };
    for host in ["127.0.0.1", "[::1]"] {
        match client
            .head(format!("http://{host}:{port}/"))
            .header("host", format!("127.0.0.1:{port}"))
            .send()
            .await
        {
            Ok(_) => return true,
            Err(error) if error.is_connect() => continue,
            Err(_) => break,
        }
    }
    false
}

pub(crate) async fn probe(state: &Supervisor, mapping: &Mapping) -> Result<Option<Mapping>> {
    ensure!(mapping.environment_id.is_none(), "Unavailable environment");
    match settle(state, &mapping.id, false).await? {
        Standing::Stopped => return Ok(None),
        Standing::Paused(Pause::ServiceChanged) if vouched(state, &mapping.id).await? => {}
        // Nobody confirmed what listens there: not even a probe goes to it.
        Standing::Paused(_) => return record_probe(state, mapping, false).await,
        _ => {}
    }
    let up = reachable(mapping.port).await;
    record_probe(state, mapping, up).await
}

/// Resumes a paused mapping when the service manager confirms that the new
/// listener is the service it was bound to, and the service answers.
async fn vouched(state: &Supervisor, id: &str) -> Result<bool> {
    let mapping = current(state, id)?;
    let (Some(service), Some(_)) = (&mapping.service, &mapping.listener) else {
        return Ok(false);
    };
    let found = identity(mapping.port).await?;
    let now = crate::owner_trust::now();
    if found.ids.is_empty()
        || found.epoch.is_none()
        || watches()
            .lock()
            .unwrap()
            .get(&key(state, id))
            .and_then(|watch| watch.rejected.as_ref())
            .is_some_and(|(other, at)| *other == found && (0..FRESH_MS).contains(&(now - at)))
    {
        return Ok(false);
    }
    if long_term::service(mapping.port).await.as_ref() != Some(service) {
        if let Some(watch) = watches().lock().unwrap().get_mut(&key(state, id)) {
            watch.rejected = Some((found, now));
        }
        return Ok(false);
    }
    // The listener that was vouched for must be the one that answered.
    if !reachable(mapping.port).await || identity(mapping.port).await? != found {
        return Ok(false);
    }
    long_term::bind_to(state, &mapping, &found, None)?;
    pause(state, id, None);
    Ok(true)
}

pub(crate) async fn record_probe(
    state: &Supervisor,
    mapping: &Mapping,
    up: bool,
) -> Result<Option<Mapping>> {
    let id = &mapping.id;
    let started = current(state, id)?.listener.is_some();
    // A successful answer must have come from the bound listener.
    if up && matches!(settle(state, id, true).await?, Standing::Stopped) {
        return Ok(None);
    }
    let paused = paused(state, id).is_some();
    let now = crate::owner_trust::now();
    let mapping = current(state, id)?;
    let expired = chrono::DateTime::parse_from_rfc3339(&mapping.created_at)
        .map_or(true, |created| {
            now - created.timestamp_millis() >= STARTUP_MS
        });
    let (stop, news) = {
        let mut all = watches().lock().unwrap();
        let watch = all.entry(key(state, id)).or_default();
        watch.checked = Some(now);
        watch.failures = if up || !started || paused {
            0
        } else {
            watch.failures.saturating_add(1)
        };
        let stop = !kept(&mapping)
            && !up
            && (if started {
                watch.failures >= 3
            } else {
                expired
            });
        let shown = forwarding(&mapping, Some(watch));
        (stop, watch.announced.replace(shown) != Some(shown))
    };
    if stop {
        remove_mapping(state, id)?;
        return Ok(None);
    }
    if news {
        // Viewers read the list again, and with it the count.
        changed(state);
    }
    Ok(Some(mapping))
}

pub(crate) async fn monitor(state: Arc<Supervisor>) {
    if !state.host_capabilities.previews {
        return;
    }
    loop {
        guests::drop_ended(&state);
        let items = snapshot(&state);
        watches().lock().unwrap().retain(|(database, id), _| {
            database != &state.config.database_url || items.iter().any(|mapping| mapping.id == *id)
        });
        let supervisor = state.as_ref();
        futures_util::stream::iter(items)
            .for_each_concurrent(8, |mapping| async move {
                let _ = probe(supervisor, &mapping).await;
            })
            .await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}

pub(super) fn answer(result: Result<Value>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"message":error.to_string()})),
        )
            .into_response(),
    }
}

pub(crate) async fn check_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Response {
    let Ok(mapping) = current(&state, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    answer(probe(&state, &mapping).await.map(|found| match found {
        Some(mapping) => view(&state, &mapping),
        None => json!({"stopped":true}),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reservation_survives_startup_but_failed_service_is_removed() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mapping =
            create_local_mapping(&state, socket.local_addr().unwrap().port(), "example", None)
                .unwrap();
        for _attempt in 0..4 {
            assert!(record_probe(&state, &mapping, false)
                .await
                .unwrap()
                .is_some());
        }
        let started = record_probe(&state, &mapping, true).await.unwrap().unwrap();
        assert_eq!(view(&state, &started)["health"], "online");
        drop(socket);
        for _attempt in 0..2 {
            let failed = probe(&state, &started).await.unwrap().unwrap();
            assert_eq!(view(&state, &failed)["health"], "unreachable");
        }
        assert!(probe(&state, &started).await.unwrap().is_none());
        assert!(snapshot(&state).is_empty());
    }

    #[tokio::test]
    async fn guests_require_verified_services_and_revoke_independently_of_private_access() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://preview.example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state
            .relay_connected
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let mapping = create_local_mapping(&state, port, "example", Some("thread")).unwrap();
        let service =
            tokio::spawn(async move { axum::serve(socket, axum::Router::new()).await.unwrap() });
        let authority = MappingAuthority::Local;
        let public = json!({"mode":"public"});
        assert!(share(
            &state,
            &mapping,
            &public,
            Terms::Legacy,
            MappingAuthority::Tunnel(None)
        )
        .await
        .is_err());
        let other_thread = json!({"operation":"previewShare","mode":"public","target":mapping.id});
        assert!(
            crate::preview_cli::run(&state, &other_thread, Some("different"))
                .await
                .is_err()
        );
        let info = share(&state, &mapping, &public, Terms::Legacy, authority)
            .await
            .unwrap();
        assert_eq!(info["sharing"]["mode"], "public");
        let guest = || guests::of(&state, &current(&state, &mapping.id).unwrap());
        let first = guest().unwrap();
        assert!(guests::admits(&state, &mapping.id, &first.id));
        assert_ne!(first.id, mapping.id);
        let secret = json!({"mode":"password","password":"test password"});
        let protected = share(&state, &mapping, &secret, Terms::Legacy, authority)
            .await
            .unwrap();
        assert!(!guests::admits(&state, &mapping.id, &first.id));
        assert!(!protected.to_string().contains("test password"));
        assert!(!protected.to_string().contains("verifier"));
        assert!(catalog(&state)[0]["guest"]["verifier"].is_string());
        let private = share(
            &state,
            &mapping,
            &json!({"mode":"private"}),
            Terms::Legacy,
            authority,
        )
        .await
        .unwrap();
        assert_eq!(private["sharing"]["mode"], "private");
        assert!(catalog(&state)[0]["guest"].is_null());
        assert!(local_lease(&state, &mapping.id).unwrap().is_some());
        let panel = create_panel_mapping(&state, port, "panel", authority).unwrap();
        assert!(share(&state, &panel, &public, Terms::Legacy, authority)
            .await
            .is_err());
        service.abort();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn rapid_port_reuse_stops_mapping_before_forwarding() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let mapping = create_local_mapping(&state, address.port(), "first", None).unwrap();
        pin_if_running(&state, &mapping).await.unwrap();
        drop(socket);
        let _other = tokio::net::TcpListener::bind(address).await.unwrap();
        assert!(verify_listener(&state, &mapping).await.is_err());
        assert!(snapshot(&state).is_empty());
    }
}
