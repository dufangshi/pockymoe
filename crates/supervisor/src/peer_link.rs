//! Requests from this device to other devices of the same relay owner. Each one
//! travels through this device's relay tunnel and, except for the key handshake,
//! is end-to-end encrypted to the target. Contract: docs/cross-device-peer.zh.md.
use crate::{bounded_channel, secure_transport::client::Client};
use anyhow::{anyhow, Result};
use pockymoe_runtime::Supervisor;
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::oneshot;
use uuid::Uuid;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_PENDING: usize = 32;

/// This device as the relay knows it, learned from `relay.connected`.
#[derive(Clone, Debug)]
pub(crate) struct RelayIdentity {
    pub device_id: String,
    pub device_name: String,
    pub port_preview_base_url: Option<String>,
    pub preview_sharing: bool,
    /// The Relay keeps guest links of any length, or without an end
    /// (`previewGrants` in its greeting; docs/port-previews.md).
    pub preview_grants: bool,
    pub public_base_url: Option<String>,
    /// The owner's name on the relay (its username), for text that says whose
    /// device this is. Older relays do not send it.
    pub owner_name: Option<String>,
}

/// A decrypted reply from another device's `/api/peer/...` handler.
#[derive(Debug)]
pub(crate) struct PeerResponse {
    pub status: u16,
    pub headers: Map<String, Value>,
    pub body: Vec<u8>,
}

/// Failures before the target's handler answered. Only `retryable()` ones may be
/// kept in the outbox; everything else is reported to the caller.
#[derive(Debug, thiserror::Error)]
pub(crate) enum PeerError {
    #[error("relay tunnel is not connected")]
    RelayUnavailable,
    #[error("device {0} is offline")]
    Offline(String),
    #[error("device {0} did not respond in time")]
    Timeout(String),
    #[error("device identity changed for {0}; check `pockymoe relay-fingerprint` on that device, then run `pockymoe device trust {0} --reset`")]
    IdentityChanged(String),
    #[error("peer_target_unverified: cannot verify device {0}; bind the target device to the same account key")]
    TargetUnverified(String),
    #[error("{code}: {message}")]
    Remote {
        status: u16,
        code: String,
        message: String,
    },
    /// 403 `peer_source_shared`: this device is shared with people who can
    /// control its agents. `shares` are the relay's reasons; `peer_shared`
    /// turns them into the message an agent reads.
    #[error("peer_source_shared: {message}")]
    SourceShared { message: String, shares: Vec<Value> },
}

impl PeerError {
    /// A non-2xx `{code, message}` answer, from the relay or the target's handler.
    pub(crate) fn from_reply(status: u16, body: &[u8], fallback: &str) -> Self {
        let value: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let message = value["message"].as_str().unwrap_or(fallback).to_owned();
        match value["code"].as_str().unwrap_or("peer_error") {
            "peer_source_shared" if status == 403 => Self::SourceShared {
                message,
                shares: value["shares"].as_array().cloned().unwrap_or_default(),
            },
            code => Self::Remote {
                status,
                code: code.into(),
                message,
            },
        }
    }

    pub(crate) fn retryable(&self) -> bool {
        matches!(
            self,
            Self::RelayUnavailable | Self::Offline(_) | Self::Timeout(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ReplyKind {
    Request,
    Directory,
    Upstreams,
    ProjectDirectory,
}
struct Pending {
    kind: ReplyKind,
    reply: oneshot::Sender<Result<Value, PeerError>>,
}
struct Connection {
    id: Uuid,
    outgoing: bounded_channel::Sender<Value>,
}
#[derive(Default)]
struct LinkState {
    identity: Option<RelayIdentity>,
    connection: Option<Connection>,
    pending: HashMap<String, Pending>,
}
#[derive(Default)]
struct Link {
    state: Mutex<LinkState>,
    client: Client,
}
static LINKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Link>>>> = OnceLock::new();
fn link(state: &Supervisor) -> Arc<Link> {
    LINKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap()
        .entry(state.config.database_url.clone())
        .or_default()
        .clone()
}
fn fail_pending(state: &mut LinkState) {
    for (_, pending) in state.pending.drain() {
        let _ = pending.reply.send(Err(PeerError::RelayUnavailable));
    }
}

/// The guard also fails waiters when the tunnel task is cancelled.
pub(crate) struct TunnelConnection {
    link: Arc<Link>,
    id: Uuid,
    outgoing: bounded_channel::Sender<Value>,
}
impl TunnelConnection {
    pub(crate) fn new(state: &Supervisor, outgoing: bounded_channel::Sender<Value>) -> Self {
        Self {
            link: link(state),
            id: Uuid::new_v4(),
            outgoing,
        }
    }
    pub(crate) fn connected(&self, identity: Option<RelayIdentity>) {
        let mut state = self.link.state.lock().unwrap();
        if state.connection.as_ref().is_none_or(|c| c.id != self.id) {
            fail_pending(&mut state);
        }
        if let Some(identity) = identity {
            state.identity = Some(identity);
        }
        state.connection = Some(Connection {
            id: self.id,
            outgoing: self.outgoing.clone(),
        });
    }
    pub(crate) fn receive(&self, message: &Value) {
        let (kind, value) = match message["type"].as_str() {
            Some("peer.response" | "project-peer.response") => {
                (ReplyKind::Request, &message["payload"])
            }
            Some("project-peer.directory.result") => (ReplyKind::ProjectDirectory, message),
            Some("peer.directory.result") => (ReplyKind::Directory, &message["devices"]),
            Some("upstream.directory.result") => (ReplyKind::Upstreams, &message["connections"]),
            _ => return,
        };
        let Some(id) = message["requestId"].as_str() else {
            return;
        };
        let mut state = self.link.state.lock().unwrap();
        if state.connection.as_ref().is_none_or(|c| c.id != self.id)
            || state.pending.get(id).is_none_or(|p| {
                p.kind != kind
                    && !(p.kind != ReplyKind::Request
                        && kind == ReplyKind::Request
                        && value["statusCode"]
                            .as_u64()
                            .is_some_and(|status| status >= 400))
            })
        {
            return;
        }
        if let Some(pending) = state.pending.remove(id) {
            let _ = pending.reply.send(Ok(value.clone()));
        }
    }
}
impl Drop for TunnelConnection {
    fn drop(&mut self) {
        let mut state = self.link.state.lock().unwrap();
        if state.connection.as_ref().is_some_and(|c| c.id == self.id) {
            state.connection = None;
            fail_pending(&mut state);
        }
    }
}
struct PendingGuard {
    link: Arc<Link>,
    id: String,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.link.state.lock().unwrap().pending.remove(&self.id);
    }
}
async fn exchange(
    state: &Supervisor,
    mut frame: Value,
    kind: ReplyKind,
    target: &str,
) -> Result<Value> {
    // Requests out of this device need no opt-in here: isolation and peer
    // access only close the way in; the target applies its own.
    let link = link(state);
    let id = Uuid::new_v4().to_string();
    frame["requestId"] = json!(id);
    let (reply, receiver) = oneshot::channel();
    let _guard = PendingGuard {
        link: link.clone(),
        id: id.clone(),
    };
    {
        let mut state = link.state.lock().unwrap();
        let connection = state
            .connection
            .as_ref()
            .ok_or(PeerError::RelayUnavailable)?;
        if state.pending.len() >= MAX_PENDING {
            return Err(PeerError::Remote {
                status: 429,
                code: "busy".into(),
                message: "Too many peer requests are in flight.".into(),
            }
            .into());
        }
        let outgoing = connection.outgoing.clone();
        state.pending.insert(id, Pending { kind, reply });
        if outgoing.send(frame).is_err() {
            state.connection = None;
            fail_pending(&mut state);
            return Err(PeerError::RelayUnavailable.into());
        }
    }
    tokio::time::timeout(REQUEST_TIMEOUT, receiver)
        .await
        .map_err(|_| PeerError::Timeout(target.into()))?
        .map_err(|_| PeerError::RelayUnavailable)?
        .map_err(Into::into)
}

/// A sandbox never calls its assignee's other devices (docs/sandboxes.md,
/// "Peers and the device list"); project messaging is separate.
fn not_a_sandbox(state: &Supervisor) -> Result<()> {
    if crate::sandboxes::sandbox_mode(state) {
        anyhow::bail!(
            "This device is an org sandbox: it does not reach its assignee's other devices."
        );
    }
    Ok(())
}

/// None until the tunnel has connected once in this process.
pub(crate) fn relay_identity(state: &Supervisor) -> Option<RelayIdentity> {
    link(state).state.lock().unwrap().identity.clone()
}

/// Devices owned by this device's relay owner, including this one (`self: true`):
/// `[{deviceId, name, online, self}]`.
pub(crate) async fn directory(state: &Supervisor) -> Result<Vec<Value>> {
    not_a_sandbox(state)?;
    pockymoe_runtime::host_mode::require_feature(
        state.host_capabilities.device_peer,
        "devicePeer",
    )?;
    let response = exchange(
        state,
        json!({"type":"peer.directory"}),
        ReplyKind::Directory,
        "directory",
    )
    .await?;
    if response.is_object() {
        return Err(crate::secure_transport::client::relay_error("directory", &response)?.into());
    }
    response
        .as_array()
        .cloned()
        .ok_or_else(|| anyhow!("invalid peer directory response"))
}
pub(crate) async fn relay_request(
    state: &Supervisor,
    device_id: &str,
    payload: Value,
) -> Result<Value> {
    not_a_sandbox(state)?;
    pockymoe_runtime::host_mode::require_feature(
        state.host_capabilities.device_peer,
        "devicePeer",
    )?;
    exchange(
        state,
        json!({"type":"peer.request","targetDeviceId":device_id,"payload":payload}),
        ReplyKind::Request,
        device_id,
    )
    .await
}

/// One encrypted request to `/api/peer/...` on `device_id`. Ok carries any status
/// the target's handler returned; Err is a `PeerError` (or a local failure).
pub(crate) async fn request(
    state: &Supervisor,
    device_id: &str,
    method: &str,
    path_and_query: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> Result<PeerResponse> {
    not_a_sandbox(state)?;
    pockymoe_runtime::host_mode::require_feature(
        state.host_capabilities.device_peer,
        "devicePeer",
    )?;
    link(state)
        .client
        .request(
            state,
            device_id,
            method,
            path_and_query,
            content_type,
            &body,
        )
        .await
}

/// POST JSON and decode the JSON reply. A non-2xx reply becomes `PeerError::Remote`
/// with the target's `{code, message}`.
pub(crate) async fn request_json(
    state: &Supervisor,
    device_id: &str,
    path: &str,
    body: &Value,
) -> Result<Value> {
    #[cfg(test)]
    if let Some(reply) = loopback::request(state, device_id, path, body).await {
        return reply;
    }
    let response = request(
        state,
        device_id,
        "POST",
        path,
        Some("application/json"),
        serde_json::to_vec(body)?,
    )
    .await?;
    if !(200..300).contains(&response.status) {
        return Err(
            PeerError::from_reply(response.status, &response.body, "request failed").into(),
        );
    }
    Ok(serde_json::from_slice(&response.body)?)
}

/// One project messaging frame (`project-peer.request`), sent as project
/// `from`; the relay routes it only within that project or over a channel.
pub(crate) async fn project_relay_request(
    state: &Supervisor,
    device_id: &str,
    from: &str,
    payload: Value,
) -> Result<Value> {
    pockymoe_runtime::host_mode::require_feature(
        state.host_capabilities.device_peer,
        "devicePeer",
    )?;
    exchange(
        state,
        json!({"type":"project-peer.request","targetDeviceId":device_id,"fromProjectId":from,"payload":payload}),
        ReplyKind::Request,
        device_id,
    )
    .await
}

/// The relay's project messaging directory for this device:
/// `{projects, routes, sourceShared}` (docs/orgs-and-projects.md, "Directory").
pub(crate) async fn project_directory(state: &Supervisor) -> Result<Value> {
    pockymoe_runtime::host_mode::require_feature(
        state.host_capabilities.device_peer,
        "devicePeer",
    )?;
    let response = exchange(
        state,
        json!({"type":"project-peer.directory"}),
        ReplyKind::ProjectDirectory,
        "project directory",
    )
    .await?;
    if response.get("statusCode").is_some() {
        return Err(
            crate::secure_transport::client::relay_error("project directory", &response)?.into(),
        );
    }
    Ok(response)
}

/// One encrypted project messaging request (POST JSON) to `device_id` as
/// project `from`. A non-2xx reply becomes `PeerError::Remote`.
pub(crate) async fn project_request(
    state: &Supervisor,
    device_id: &str,
    from: &str,
    path: &str,
    body: &Value,
) -> Result<Value> {
    pockymoe_runtime::host_mode::require_feature(
        state.host_capabilities.device_peer,
        "devicePeer",
    )?;
    let route = crate::secure_transport::client::Route::Project { from: from.into() };
    let response = link(state)
        .client
        .request_via(
            state,
            &route,
            device_id,
            "POST",
            path,
            Some("application/json"),
            &serde_json::to_vec(body)?,
        )
        .await?;
    if !(200..300).contains(&response.status) {
        return Err(
            PeerError::from_reply(response.status, &response.body, "request failed").into(),
        );
    }
    Ok(serde_json::from_slice(&response.body)?)
}

/// Forget a device's pinned identity after the user verified its new fingerprint.
pub(crate) fn reset_pin(state: &Supervisor, device_id: &str) -> Result<()> {
    link(state).client.reset_pin(state, device_id)
}

/// Devices of one owner inside a test process: requests go straight to the
/// other Supervisor's peer handler, with the identity the relay would prove.
#[cfg(test)]
pub(crate) mod loopback {
    use super::*;
    use axum::{extract::State, Extension, Json};

    #[derive(Clone, Copy, PartialEq)]
    pub(crate) enum Line {
        Up,
        /// The relay says the device is offline: nothing arrives.
        Offline,
        /// Requests arrive and take effect; their replies are lost.
        RepliesLost,
        /// The device runs a version without cross-device delegates.
        Old,
    }
    struct Device {
        state: std::sync::Weak<Supervisor>,
        line: Line,
    }
    static DEVICES: OnceLock<Mutex<HashMap<String, Device>>> = OnceLock::new();
    fn devices() -> std::sync::MutexGuard<'static, HashMap<String, Device>> {
        DEVICES.get_or_init(Default::default).lock().unwrap()
    }

    pub(crate) fn join(state: &std::sync::Arc<Supervisor>, device_id: &str, name: &str) {
        link(state).state.lock().unwrap().identity = Some(RelayIdentity {
            device_id: device_id.into(),
            device_name: name.into(),
            port_preview_base_url: None,
            preview_sharing: false,
            preview_grants: false,
            public_base_url: None,
            owner_name: None,
        });
        let state = std::sync::Arc::downgrade(state);
        devices().insert(
            device_id.into(),
            Device {
                state,
                line: Line::Up,
            },
        );
    }

    pub(crate) fn set_line(device_id: &str, line: Line) {
        devices().get_mut(device_id).unwrap().line = line;
    }

    pub(super) fn request<'a>(
        source: &'a Supervisor,
        device_id: &'a str,
        path: &'a str,
        body: &'a Value,
    ) -> futures_util::future::BoxFuture<'a, Option<Result<Value>>> {
        Box::pin(carry(source, device_id, path, body))
    }

    async fn carry(
        source: &Supervisor,
        device_id: &str,
        path: &str,
        body: &Value,
    ) -> Option<Result<Value>> {
        let (target, line) = {
            let devices = devices();
            let device = devices.get(device_id)?;
            (device.state.upgrade()?, device.line)
        };
        assert_eq!(path, "/api/peer/cli");
        let operation = body["operation"].as_str().unwrap_or("");
        if line == Line::Offline {
            return Some(Err(PeerError::Offline(device_id.into()).into()));
        }
        if line == Line::Old
            && (operation.starts_with("delegate") || operation.starts_with("lineage"))
        {
            return Some(Err(PeerError::Remote {
                status: 403,
                code: "peer_operation_forbidden".into(),
                message: "This operation is not available across devices.".into(),
            }
            .into()));
        }
        let identity = relay_identity(source).unwrap();
        let caller = crate::auth::PeerCaller {
            device_id: identity.device_id,
            device_name: identity.device_name,
            user_id: "owner".into(),
            shared_control: None,
        };
        let reply = Box::pin(crate::peer_api::cli(
            State(target),
            Some(Extension(caller)),
            Json(body.clone()),
        ))
        .await;
        if line == Line::RepliesLost {
            return Some(Err(PeerError::Timeout(device_id.into()).into()));
        }
        Some(match reply {
            Ok(Json(reply)) => Ok(reply),
            Err(error) => {
                let response = axum::response::IntoResponse::into_response(error);
                let status = response.status().as_u16();
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .unwrap();
                Err(PeerError::from_reply(status, &body, "request failed").into())
            }
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tunnel::tests::state_with_relay_url;

    pub(crate) fn connected(
        state: &Supervisor,
        device_id: &str,
    ) -> (TunnelConnection, bounded_channel::Receiver<Value>) {
        let (outgoing, outbound) = bounded_channel::channel();
        let connection = TunnelConnection::new(state, outgoing);
        connection.connected(Some(RelayIdentity {
            device_id: device_id.into(),
            device_name: format!("Device {device_id}"),
            port_preview_base_url: None,
            preview_sharing: false,
            preview_grants: false,
            public_base_url: None,
            owner_name: None,
        }));
        (connection, outbound)
    }
    async fn frame(outbound: &mut bounded_channel::Receiver<Value>) -> Value {
        tokio::time::timeout(Duration::from_secs(2), outbound.recv())
            .await
            .unwrap()
            .unwrap()
    }
    #[tokio::test]
    async fn peer_pending_correlates_kind_and_id_and_fails_on_disconnect() {
        let (_dir, state) = state_with_relay_url("http://127.0.0.1:1");
        let (_other_dir, other) = state_with_relay_url("http://127.0.0.1:1");
        state.set_peer_access(true).unwrap();
        other.set_peer_access(true).unwrap();
        let (connection, mut outbound) = connected(&state, "local");
        assert!(relay_identity(&other).is_none());
        assert_eq!(relay_identity(&state).unwrap().device_name, "Device local");
        assert!(matches!(
            directory(&other).await.unwrap_err().downcast_ref(),
            Some(PeerError::RelayUnavailable)
        ));
        let first = tokio::spawn({
            let state = state.clone();
            async move { relay_request(&state, "remote", json!({"path":"first"})).await }
        });
        let first_frame = frame(&mut outbound).await;
        let second = tokio::spawn({
            let state = state.clone();
            async move { directory(&state).await }
        });
        let second_frame = frame(&mut outbound).await;
        assert_eq!(first_frame["type"], "peer.request");
        assert_eq!(first_frame["targetDeviceId"], "remote");
        assert_eq!(second_frame["type"], "peer.directory");
        connection.receive(&json!({"type":"peer.directory.result","requestId":first_frame["requestId"],"devices":[]}));
        connection.receive(&json!({"type":"peer.response","requestId":"unknown","payload":{}}));
        assert_eq!(link(&state).state.lock().unwrap().pending.len(), 2);
        let devices =
            json!([{ "deviceId":"local", "name":"Device local", "online":true, "self":true }]);
        connection.receive(&json!({"type":"peer.directory.result","requestId":second_frame["requestId"],"devices":devices}));
        assert_eq!(
            second.await.unwrap().unwrap(),
            devices.as_array().unwrap().clone()
        );
        assert!(!first.is_finished());
        connection.receive(&json!({"type":"peer.response","requestId":first_frame["requestId"],"payload":{"statusCode":204}}));
        assert_eq!(first.await.unwrap().unwrap()["statusCode"], 204);
        let pending = tokio::spawn({
            let state = state.clone();
            async move { directory(&state).await }
        });
        frame(&mut outbound).await;
        drop(connection);
        assert!(matches!(
            pending.await.unwrap().unwrap_err().downcast_ref(),
            Some(PeerError::RelayUnavailable)
        ));
        assert_eq!(relay_identity(&state).unwrap().device_id, "local");
        assert!(link(&state).state.lock().unwrap().pending.is_empty());
    }
    #[tokio::test]
    async fn peer_pending_cancellation_limit_and_reconnect_are_isolated() {
        let (_dir, state) = state_with_relay_url("http://127.0.0.1:1");
        state.set_peer_access(true).unwrap();
        let (old, mut outbound) = connected(&state, "old");
        let cancelled = tokio::spawn({
            let state = state.clone();
            async move { directory(&state).await }
        });
        frame(&mut outbound).await;
        cancelled.abort();
        let _ = cancelled.await;
        assert!(link(&state).state.lock().unwrap().pending.is_empty());
        let mut tasks = Vec::new();
        for _ in 0..MAX_PENDING {
            tasks.push(tokio::spawn({
                let state = state.clone();
                async move { directory(&state).await }
            }));
            frame(&mut outbound).await;
        }
        assert!(
            matches!(directory(&state).await.unwrap_err().downcast_ref(), Some(PeerError::Remote { status:429, code, .. }) if code == "busy")
        );
        let (replacement, mut outbound) = connected(&state, "new");
        for task in tasks {
            assert!(matches!(
                task.await.unwrap().unwrap_err().downcast_ref(),
                Some(PeerError::RelayUnavailable)
            ));
        }
        let current = tokio::spawn({
            let state = state.clone();
            async move { directory(&state).await }
        });
        let frame = frame(&mut outbound).await;
        old.receive(&json!({"type":"peer.directory.result","requestId":frame["requestId"],"devices":["stale"]}));
        drop(old);
        assert_eq!(link(&state).state.lock().unwrap().pending.len(), 1);
        replacement.receive(
            &json!({"type":"peer.directory.result","requestId":frame["requestId"],"devices":[]}),
        );
        assert!(current.await.unwrap().unwrap().is_empty());
    }
    #[tokio::test]
    async fn an_isolated_device_still_sends_requests_to_other_devices() {
        // Peer access off and isolation only close the way in.
        let (_dir, state) = state_with_relay_url("http://127.0.0.1:1");
        state.set_peer_access(false).unwrap();
        state.set_device_isolation(true).unwrap();
        let (_connection, mut outbound) = connected(&state, "local");
        let sent = tokio::spawn({
            let state = state.clone();
            async move { request(&state, "remote", "POST", "/api/peer/cli", None, vec![]).await }
        });
        // The request enters the tunnel; the target applies its own isolation.
        assert!(
            tokio::time::timeout(Duration::from_secs(2), outbound.recv())
                .await
                .expect("the request enters the tunnel")
                .is_some()
        );
        sent.abort();
        let listing = tokio::spawn({
            let state = state.clone();
            async move { directory(&state).await }
        });
        assert_eq!(outbound.recv().await.unwrap()["type"], "peer.directory");
        listing.abort();
    }
    #[tokio::test]
    async fn peer_directory_correlates_relay_error_responses() {
        let (_dir, state) = state_with_relay_url("http://127.0.0.1:1");
        state.set_peer_access(true).unwrap();
        let (connection, mut outbound) = connected(&state, "local");
        let pending = tokio::spawn({
            let state = state.clone();
            async move { directory(&state).await }
        });
        let request = frame(&mut outbound).await;
        connection.receive(&json!({"type":"peer.response","requestId":request["requestId"],"payload":{"statusCode":403,"headers":{"content-type":"application/json"},"body":r#"{"code":"peer_forbidden","message":"Owner access is disabled"}"#}}));
        assert!(
            matches!(pending.await.unwrap().unwrap_err().downcast_ref(), Some(PeerError::Remote { status:403, code, message }) if code == "peer_forbidden" && message == "Owner access is disabled")
        );
        assert!(link(&state).state.lock().unwrap().pending.is_empty());
    }
    #[test]
    fn peer_retryable_errors_are_only_connection_offline_and_timeout() {
        assert!(PeerError::RelayUnavailable.retryable());
        assert!(PeerError::Offline("remote".into()).retryable());
        assert!(PeerError::Timeout("remote".into()).retryable());
        assert!(!PeerError::IdentityChanged("remote".into()).retryable());
        assert!(!PeerError::Remote {
            status: 503,
            code: "peer_error".into(),
            message: "failed".into()
        }
        .retryable());
    }
}

/// Public metadata only; does not authorize credential transfers.
pub(crate) async fn upstream_directory(state: &Supervisor) -> Result<Vec<Value>> {
    not_a_sandbox(state)?;
    let result = exchange(
        state,
        json!({"type":"upstream.directory"}),
        ReplyKind::Upstreams,
        "upstream directory",
    )
    .await?;
    result
        .as_array()
        .cloned()
        .ok_or_else(|| anyhow!("Upstream catalog unavailable"))
}
pub(crate) fn announce_upstreams(state: &Supervisor, rows: Value) {
    send_to_relay(
        state,
        json!({"type":"relay.heartbeat","upstreamConnections":rows}),
    );
}
/// Sends a frame on the current relay tunnel, if one is connected. Nothing
/// waits for an answer.
pub(crate) fn send_to_relay(state: &Supervisor, frame: Value) {
    let l = link(state);
    let guard = l.state.lock().unwrap();
    if let Some(c) = &guard.connection {
        let _ = c.outgoing.send(frame);
    }
}
