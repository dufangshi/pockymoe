use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::auth::PeerCaller;
use crate::bounded_channel as mpsc;
use crate::http::HttpApp;
use anyhow::{anyhow, Result};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use pockymoe_protocol::now_rfc3339;
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::{
    client::IntoClientRequest, protocol::WebSocketConfig, Message,
};
use tower::ServiceExt;
use url::Url;

#[cfg(test)]
mod lifecycle_tests;
mod mirror;

use mirror::{may_write_notice, stamp, Fields, Mirror, Outbox};

// Local duties: port and client authorization, the notification outbox, the
// pricing check and the wake-from-sleep check. Nothing here reads the thread
// list or sends device state.
const RELAY_TICK_INTERVAL: Duration = Duration::from_secs(3);
// Liveness both ways: the relay answers with a pong, and any device frame
// keeps the device online at the relay. Three per receive timeout.
const RELAY_PING_INTERVAL: Duration = Duration::from_secs(5);
// Device state goes out when an event marks it changed, a moment later so a
// burst of events makes one frame; this rescan catches changes no event marks.
const RELAY_STATE_DEBOUNCE: Duration = Duration::from_millis(250);
const RELAY_STATE_RESCAN: Duration = Duration::from_secs(60);
// Retry quickly when no Relay price catalog has been cached or the snapshot is
// older than 24 h; once fresh, re-check periodically in case a push was dropped.
const RELAY_PRICING_RETRY_INTERVAL: Duration = Duration::from_secs(30);
const RELAY_PRICING_CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);
// A busy relay (a burst of traffic, a slow database moment) may be quiet for a few
// seconds; 5 seconds turned those moments into reconnects and "offline" pages.
const RELAY_RECEIVE_TIMEOUT: Duration = Duration::from_secs(15);
// Writes waiting in the queue go out together, then one flush.
const RELAY_WRITE_BATCH: usize = 256;
const RELAY_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RELAY_RECONNECT_INITIAL_DELAY: Duration = Duration::from_secs(1);
const RELAY_RECONNECT_MAX_DELAY: Duration = Duration::from_secs(3);
// A removed device's token stays refused: retry, but not every few seconds forever.
const RELAY_REFUSED_MAX_DELAY: Duration = Duration::from_secs(60);
// A connection that ends sooner than this counts as flapping (another Supervisor
// using the same token replaces it, or the relay closes right after the greeting).
const RELAY_STABLE_CONNECTION: Duration = Duration::from_secs(30);
const RELAY_FLAP_MAX_DELAY: Duration = Duration::from_secs(30);
const TUNNEL_MESSAGE_LIMIT: usize = 128 * 1024 * 1024;

pub(crate) struct RelayClientSession {
    socket: crate::socket::SocketSession,
    bridge: tokio::task::JoinHandle<()>,
    crypto: Option<(
        Arc<crate::secure_transport::Transport>,
        Arc<crate::secure_transport::Session>,
    )>,
}

// Reset readiness on every exit, including timeout, errors and task cancellation.
struct RelayReadiness(Arc<Supervisor>);
impl Drop for RelayReadiness {
    fn drop(&mut self) {
        self.0
            .relay_connected
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for RelayClientSession {
    fn drop(&mut self) {
        self.bridge.abort();
        if let Some((transport, session)) = &self.crypto {
            transport.remove_session(session.id());
        }
    }
}

/// The tunnel's silence limit, first retry delay and device state rescan.
/// Tests run the same reconnect, back-off and rescan paths with shorter values.
#[derive(Clone, Copy)]
pub(crate) struct RelayTimers {
    pub(crate) receive_timeout: Duration,
    pub(crate) retry_delay: Duration,
    pub(crate) state_rescan: Duration,
}

impl RelayTimers {
    pub(crate) const PRODUCTION: Self = Self {
        receive_timeout: RELAY_RECEIVE_TIMEOUT,
        retry_delay: RELAY_RECONNECT_INITIAL_DELAY,
        state_rescan: RELAY_STATE_RESCAN,
    };
}

type RelaySocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect_tunnel(
    handshake: tokio_tungstenite::tungstenite::handshake::client::Request,
) -> Result<RelaySocket, tokio_tungstenite::tungstenite::Error> {
    let config = WebSocketConfig::default()
        .max_message_size(Some(TUNNEL_MESSAGE_LIMIT))
        .max_frame_size(Some(TUNNEL_MESSAGE_LIMIT));
    // Send small request/response frames without waiting for a TCP ACK.
    let (socket, _) = connect_async_with_config(handshake, Some(config), true).await?;
    Ok(socket)
}

pub async fn run_relay_tunnel(state: Arc<Supervisor>) -> Result<()> {
    run_relay_tunnel_with(state, RelayTimers::PRODUCTION).await
}

pub(crate) async fn run_relay_tunnel_with(
    state: Arc<Supervisor>,
    timers: RelayTimers,
) -> Result<()> {
    pockymoe_runtime::host_mode::require_feature(state.host_capabilities.relay, "relay")?;
    let port = state.config.port;
    run_with_app(HttpApp::new(state, port)?, timers).await
}

pub(crate) async fn run_with_app(app: HttpApp, timers: RelayTimers) -> Result<()> {
    let state = app.state();
    let server_url = state
        .config
        .relay_server_url
        .as_deref()
        .ok_or_else(|| anyhow!("POCKYMOE_RELAY_SERVER_URL is required"))?;
    let token = state
        .config
        .relay_agent_token
        .as_deref()
        .ok_or_else(|| anyhow!("POCKYMOE_RELAY_AGENT_TOKEN is required"))?;
    let tunnel_url = relay_tunnel_url(server_url)?;
    let mut reconnect_delay = timers.retry_delay;
    let mut mismatch_delay = timers.retry_delay;
    // Zero until connections start ending early; one early end reconnects at once.
    let mut flap_delay = Duration::ZERO;

    loop {
        let mut handshake = tunnel_url.as_str().into_client_request()?;
        handshake
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse()?);
        let mut refused = false;
        match tokio::time::timeout(RELAY_CONNECT_TIMEOUT, connect_tunnel(handshake)).await {
            Ok(Ok(socket)) => {
                tracing::info!(relay_origin = %tunnel_url.origin().ascii_serialization(), "relay tunnel connected");
                reconnect_delay = timers.retry_delay;
                let connected_at = tokio::time::Instant::now();
                if let Err(error) = run_connected_tunnel_with_deadline(&app, socket, timers).await {
                    tracing::warn!(%error, "relay tunnel connection ended");
                    if error.is::<crate::owner_trust::DeviceIdMismatch>() {
                        if let Err(error) =
                            crate::owner_trust::mismatch_retry(state, mismatch_delay)
                        {
                            tracing::warn!(%error, "could not persist device-id mismatch retry status");
                        }
                        tokio::time::sleep(mismatch_delay).await;
                        mismatch_delay = (mismatch_delay * 2).min(Duration::from_secs(300));
                        continue;
                    }
                }
                mismatch_delay = timers.retry_delay;
                // Reconnect an established tunnel immediately. Connections that
                // keep ending early back off instead of becoming a tight loop.
                if connected_at.elapsed() >= RELAY_STABLE_CONNECTION {
                    flap_delay = Duration::ZERO;
                    continue;
                }
                tokio::time::sleep(flap_delay).await;
                flap_delay = if flap_delay.is_zero() {
                    timers.retry_delay
                } else {
                    flap_delay.saturating_mul(2).min(RELAY_FLAP_MAX_DELAY)
                };
                continue;
            }
            Ok(Err(error)) => {
                // Do not log the websocket error verbatim: some implementations
                // include the credential-bearing URL in connection errors.
                refused = matches!(
                    &error,
                    tokio_tungstenite::tungstenite::Error::Http(response)
                        if matches!(response.status().as_u16(), 401 | 403)
                );
                if refused {
                    // The device was removed at the relay, or its token replaced.
                    tracing::warn!("relay refused this device's token");
                    if let Err(error) = crate::owner_trust::relay_refused(state) {
                        tracing::warn!(%error, "could not persist the relay's refusal");
                    }
                } else {
                    tracing::warn!("relay tunnel connect failed");
                }
            }
            Err(_) => {
                tracing::warn!("relay tunnel connection attempt timed out");
            }
        }
        tokio::time::sleep(reconnect_delay).await;
        let max = if refused {
            RELAY_REFUSED_MAX_DELAY
        } else {
            RELAY_RECONNECT_MAX_DELAY
        };
        reconnect_delay = reconnect_delay.checked_mul(2).unwrap_or(max).min(max);
    }
}

fn relay_tunnel_url(server_url: &str) -> Result<Url> {
    let mut url = Url::parse(server_url)?;
    match url.scheme() {
        "http" => url
            .set_scheme("ws")
            .map_err(|_| anyhow!("invalid relay server URL scheme"))?,
        "https" => url
            .set_scheme("wss")
            .map_err(|_| anyhow!("invalid relay server URL scheme"))?,
        "ws" | "wss" => {}
        scheme => return Err(anyhow!("unsupported relay server URL scheme: {scheme}")),
    }
    url.set_path("/supervisor/tunnel");
    url.set_query(None);
    Ok(url)
}

async fn run_connected_tunnel_with_deadline(
    app: &HttpApp,
    socket: RelaySocket,
    timers: RelayTimers,
) -> Result<()> {
    let state = app.state().clone();
    let receive_timeout = timers.receive_timeout;
    let (mut sink, mut stream) = socket.split();
    let _readiness = RelayReadiness(state.clone());
    let mut last_received = tokio::time::Instant::now();
    let mut last_pricing_sync = tokio::time::Instant::now();
    let mut relay_ready = false;
    let mut last_tick = (SystemTime::now(), std::time::Instant::now());
    let (outgoing, mut outbound) = mpsc::tunnel_channel();
    let peer_connection = crate::peer_link::TunnelConnection::new(&state, outgoing.clone());
    let mut clients = HashMap::<String, RelayClientSession>::new();
    let mut tick = tokio::time::interval(RELAY_TICK_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut ping = tokio::time::interval(RELAY_PING_INTERVAL);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut rescan = tokio::time::interval(timers.state_rescan);
    rescan.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut activity = state.bus.subscribe();
    // The device state this connection sent; empty, so the first frame is a
    // full snapshot (docs/auth-and-connectivity-modes.md, "Device state frames").
    let mut mirror = Mirror::default();
    // Fields an event marked changed, collected at `flush_at`.
    let mut dirty = Fields::NONE;
    let mut flush_at: Option<tokio::time::Instant> = None;
    let mut outbox = Outbox::new();

    let first = mirror.collect(&state, Fields::ALL, true).await;
    outgoing.send(first).map_err(|_| writer_closed(&outbound))?;
    // Consume the intervals' immediate first ticks: the snapshot went above.
    tick.tick().await;
    ping.tick().await;
    rescan.tick().await;

    let ended: Result<()> = async { loop {
        tokio::select! {
            message = outbound.recv() => {
                let Some(message) = message else {
                    return Err(writer_closed(&outbound));
                };
                tokio::time::timeout(RELAY_RECEIVE_TIMEOUT, async {
                    let mut next = Some(message);
                    for _ in 0..RELAY_WRITE_BATCH {
                        let Some(mut message) = next.take().or_else(|| outbound.try_recv()) else { break };
                        // Device state already sent on this connection stays home.
                        if mirror.filter(&mut message) {
                            stamp(&mut message);
                            sink.feed(Message::Text(message.to_string().into())).await?;
                        }
                    }
                    sink.flush().await
                }).await??;
            }
            _ = tokio::time::sleep_until(last_received + receive_timeout) => {
                return Err(anyhow!("relay stopped responding; reconnecting"));
            }
            incoming = stream.next() => {
                last_received = tokio::time::Instant::now();
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let Ok(message) = serde_json::from_str::<Value>(&text) else {
                            continue;
                        };
                        if message["type"] == "pricing.changed" {
                            match state.model_pricing_sync(false, None) {
                                Ok(frame) => {
                                    last_pricing_sync = tokio::time::Instant::now();
                                    let _ = outgoing.send(frame);
                                }
                                Err(error) => tracing::warn!(%error, "could not build relay pricing sync frame"),
                            }
                            continue;
                        }
                        if message["type"] == "pricing.snapshot" {
                            match state.accept_relay_model_pricing(&message["catalog"]) {
                                Ok(_) => {
                                    last_pricing_sync = tokio::time::Instant::now();
                                }
                                Err(error) => {
                                    tracing::warn!(%error,"could not cache reference prices");
                                }
                            }
                            continue;
                        }
                        if message["type"] == "relay.notification.ack" {
                            if let Some(turn) = message["turnId"].as_str() { let _ = state.acknowledge_relay_notification(turn); }
                            continue;
                        }
                        // The relay could not apply what it names: send it whole.
                        if message["type"] == "relay.heartbeat.resync" {
                            let fields = Fields::named(&message["fields"]);
                            mirror.forget(fields);
                            dirty |= fields;
                            flush_at = Some(tokio::time::Instant::now());
                            continue;
                        }
                        if message["type"] == "relay.connected" {
                            if let Some(id) = message["deviceId"].as_str() {
                                crate::owner_trust::remember_device(&state, id)?;
                            }
                            relay_ready = true;
                            last_pricing_sync = tokio::time::Instant::now();
                            state.relay_connected.store(true, std::sync::atomic::Ordering::SeqCst);
                            let identity = message["deviceId"].as_str().map(|id| crate::peer_link::RelayIdentity {
                                device_id: id.into(),
                                device_name: message["deviceName"].as_str().unwrap_or("").into(),
                                port_preview_base_url: message["portPreviewBaseUrl"].as_str().map(str::to_owned),
                                preview_sharing: message["previewSharing"] == true,
                                preview_grants: message["previewGrants"] == true,
                                public_base_url: message["publicBaseUrl"].as_str().map(str::to_owned),
                                owner_name: message["ownerName"].as_str().map(|n| n.chars().take(100).collect()),
                            });
                            peer_connection.connected(identity);
                            // Org state for the provisioner's or the sandbox's
                            // org, and any close or delete a tombstone left.
                            crate::sandboxes::request_org_state(&state);
                            crate::sandboxes::spawn(&state, Some(crate::sandboxes::Job::Reconcile));
                            let sync_state = state.clone();
                            let sync_out = outgoing.clone();
                            tokio::task::spawn_blocking(move || {
                                let force = sync_state.model_pricing_is_stale();
                                let frame = sync_state
                                    .model_pricing_sync_with_force(true, None, force)
                                    .or_else(|error| {
                                        tracing::warn!(%error, "model scan failed during pricing sync; retrying without model list");
                                        sync_state.model_pricing_sync_with_force(false, None, force)
                                    });
                                match frame {
                                    Ok(frame) => { let _ = sync_out.send(frame); }
                                    Err(error) => tracing::warn!(%error, "could not send relay pricing sync"),
                                }
                            });
                        }
                        if matches!(message["type"].as_str(), Some("peer.response" | "peer.directory.result" | "upstream.directory.result" | "project-peer.response" | "project-peer.directory.result")) {
                            peer_connection.receive(&message);
                            continue;
                        }
                        handle_message(
                            app,
                            &mut clients,
                            &outgoing,
                            message,
                        );
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        tokio::time::timeout(RELAY_RECEIVE_TIMEOUT, sink.send(Message::Pong(payload))).await??;
                    }
                    Some(Ok(Message::Close(frame))) => {
                        return Err(anyhow!("relay tunnel closed: {frame:?}"));
                    }
                    Some(Err(error)) => return Err(error.into()),
                    None => return Err(anyhow!("relay tunnel closed")),
                    _ => {}
                }
            }
            _ = tick.tick() => {
                if relay_ready {
                    let stale = state.model_pricing_is_stale();
                    let interval = if stale {
                        RELAY_PRICING_RETRY_INTERVAL
                    } else {
                        RELAY_PRICING_CHECK_INTERVAL
                    };
                    if last_pricing_sync.elapsed() >= interval {
                        match state.model_pricing_sync_with_force(false, None, stale) {
                            Ok(frame) => {
                                last_pricing_sync = tokio::time::Instant::now();
                                let _ = outgoing.send(frame);
                            }
                            Err(error) => tracing::warn!(%error, "could not build periodic relay pricing sync"),
                        }
                    }
                }
                crate::ports::close_unauthorized(&state);
                clients.retain(|id, client| {
                    if channel_authorized(&state, client.crypto.as_ref().map(|(_, s)| s.as_ref())) {
                        true
                    } else {
                        let _ = outgoing.send(json!({"type":"relay.client.close","clientId":id}));
                        false
                    }
                });
                for payload in outbox.poll(&state) {
                    let _ = outgoing.send(json!({"type":"relay.notification","payload":payload}));
                }
                let now = (SystemTime::now(), std::time::Instant::now());
                if resumed_after_pause(last_tick, now) {
                    return Err(anyhow!("supervisor resumed after a pause; reconnecting relay"));
                }
                last_tick = now;
            }
            _ = ping.tick() => {
                // TCP writes can succeed after a network change even though the
                // peer is unreachable. A WebSocket ping requires a return path.
                tokio::time::timeout(RELAY_RECEIVE_TIMEOUT, sink.send(Message::Ping(Vec::new().into()))).await??;
            }
            _ = rescan.tick() => {
                // Heals changes no event marked (another process, a hidden
                // thread, a lagged event bus): only differences go out.
                dirty = Fields::ALL;
                flush_at = Some(tokio::time::Instant::now());
                outbox.wake();
            }
            _ = tokio::time::sleep_until(flush_at.unwrap_or_else(tokio::time::Instant::now)), if flush_at.is_some() => {
                flush_at = None;
                let fields = std::mem::take(&mut dirty);
                let frame = mirror.collect(&state, fields, false).await;
                if outgoing.send(frame).is_err() {
                    return Err(writer_closed(&outbound));
                }
            }
            event = activity.recv() => {
                match event {
                    Ok(event) => {
                        if matches!(event.event_type.as_str(), "thread.turn.completed" | "thread.turn.failed") {
                            let sync_state = state.clone();
                            let sync_out = outgoing.clone();
                            let thread = event.thread_id.clone();
                            tokio::task::spawn_blocking(move || {
                                match sync_state.model_pricing_sync(true, Some(&thread)) {
                                    Ok(frame) => { let _ = sync_out.send(frame); }
                                    Err(error) => tracing::warn!(%error, "could not send turn-end pricing sync"),
                                }
                            });
                        }
                        let fields = Fields::changed_by(&event);
                        if !fields.is_empty() {
                            dirty |= fields;
                            flush_at.get_or_insert_with(|| tokio::time::Instant::now() + RELAY_STATE_DEBOUNCE);
                        }
                        // A turn's end or a request writes a notice before the
                        // event is broadcast; a waiting request goes out at once.
                        if may_write_notice(&event) {
                            outbox.wake();
                        }
                        if event.event_type.as_str() == "thread.request.created" {
                            for payload in outbox.poll(&state) {
                                let _ = outgoing.send(json!({"type":"relay.notification","payload":payload}));
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        // Missed events may have changed anything: compare all.
                        tracing::warn!(skipped, "relay tunnel lagged turn lifecycle activity");
                        dirty = Fields::ALL;
                        flush_at = Some(tokio::time::Instant::now());
                        outbox.wake();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {}
                }
            }
        }
    } }.await;
    // Tell the relay at once, so it drops this connection's clients now rather
    // than after its own timeout.
    let _ = tokio::time::timeout(Duration::from_secs(1), sink.send(Message::Close(None))).await;
    ended
}

/// Why the outgoing queue ended: its bound reached, or every sender gone.
fn writer_closed(outbound: &mpsc::Receiver<Value>) -> anyhow::Error {
    if let Some(reason) = outbound.overflow() {
        anyhow!("relay tunnel queue overflowed ({reason})")
    } else {
        anyhow!("relay tunnel writer closed")
    }
}

/// A tick that follows a suspend: the wall clock moved further than the
/// monotonic clock, which stops while the machine sleeps (Linux, and macOS
/// where it may otherwise hide the sleep from the receive timeout). A busy but
/// awake process advances both alike and keeps its connection; a sleep the
/// monotonic clock counts (Windows) trips the receive timeout instead.
fn resumed_after_pause(
    (wall_before, mono_before): (SystemTime, std::time::Instant),
    (wall_now, mono_now): (SystemTime, std::time::Instant),
) -> bool {
    let Ok(wall) = wall_now.duration_since(wall_before) else {
        return false;
    };
    let awake = mono_now.saturating_duration_since(mono_before);
    wall.saturating_sub(awake) > RELAY_TICK_INTERVAL + RELAY_RECEIVE_TIMEOUT
}

fn handle_message(
    app: &HttpApp,
    clients: &mut HashMap<String, RelayClientSession>,
    outgoing: &mpsc::Sender<Value>,
    message: Value,
) {
    let state = app.state().clone();
    match message.get("type").and_then(Value::as_str) {
        Some("relay.revocations") => {
            if let Ok(entries) = serde_json::from_value::<crate::owner_trust::Revocations>(message)
            {
                if crate::owner_trust::apply_revocation_values(&state, &entries.revocations).is_ok()
                {
                    close_unauthorized_clients(&state, clients, outgoing);
                }
            }
        }
        // Self-verifying org state for this device's attachments; a revocation
        // in it ends the member's connections at once, like `relay.revocations`.
        Some("relay.org-state") => {
            if let Ok(input) = serde_json::from_value::<crate::projects::OrgStateInput>(message) {
                match crate::projects::apply(&state, &input) {
                    Ok(report) if report.changed => {
                        if report.sandbox_actions {
                            crate::sandboxes::spawn(&state, Some(crate::sandboxes::Job::Reconcile));
                        }
                        close_unauthorized_clients(&state, clients, outgoing)
                    }
                    Ok(_) => {}
                    Err(error) => tracing::info!(%error, "relay org state refused"),
                }
            }
        }
        // The device token of a sandbox this provisioner deploys
        // (docs/sandboxes.md, "Device tokens").
        Some("relay.sandbox-token") => {
            crate::sandboxes::accept_token(&state, &message);
        }
        Some("preview.open") => crate::ports::open(state, &message, outgoing),
        Some("relay.request") => {
            let Some(request_id) = message
                .get("requestId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
            else {
                return;
            };
            let payload = message.get("payload").cloned().unwrap_or_else(|| json!({}));
            let peer = if let Some(value) = message.get("peer") {
                let Some(peer) = peer_caller(value) else {
                    let _ = outgoing.send(json!({"type":"relay.response","requestId":request_id,"payload":relay_error_response(403,"Invalid peer identity")}));
                    return;
                };
                // A sandbox is outside its assignee's same-owner peer mesh
                // (docs/sandboxes.md, "Peers and the device list").
                if crate::sandboxes::sandbox_mode(&state) {
                    let _ = outgoing.send(json!({"type":"relay.response","requestId":request_id,"payload":crate::owner_trust::error(403,"sandbox_peer_refused")}));
                    return;
                }
                Some(peer)
            } else {
                None
            };
            // Project messaging has its own identity, never a same-owner peer's,
            // and never reaches the router (`project_peer::forward`).
            let project = match message.get("projectPeer") {
                Some(value) => match crate::project_peer::caller(value) {
                    Some(caller) if peer.is_none() => Some(caller),
                    _ => {
                        let _ = outgoing.send(json!({"type":"relay.response","requestId":request_id,"payload":relay_error_response(403,"Invalid project peer identity")}));
                        return;
                    }
                },
                None => None,
            };
            static REQUESTS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
                std::sync::OnceLock::new();
            static HANDSHAKES: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
                std::sync::OnceLock::new();
            static HEALTH: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> =
                std::sync::OnceLock::new();
            // Reserve handshake capacity so slow application requests cannot make
            // an online device appear to have broken encryption.
            let handshake = payload["path"].as_str().is_some_and(|path| {
                let path = path.split('?').next().unwrap_or("");
                path.ends_with("/transport/key") || path.ends_with("/transport/session")
            });
            let health = payload["path"] == "/healthz";
            let pool = if health {
                &HEALTH
            } else if handshake {
                &HANDSHAKES
            } else {
                &REQUESTS
            };
            let permit = pool
                .get_or_init(|| {
                    Arc::new(tokio::sync::Semaphore::new(if handshake || health {
                        4
                    } else {
                        32
                    }))
                })
                .clone()
                .try_acquire_owned();
            let Ok(permit) = permit else {
                let _=outgoing.send(json!({"type":"relay.response","requestId":request_id,"payload":relay_error_response(429,"Device is busy; retry shortly")}));
                return;
            };
            let outgoing = outgoing.clone();
            let app = app.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let mappings_changed = payload["path"]
                    .as_str()
                    .is_some_and(|p| p.starts_with("/api/port-mappings"));
                let payload = match project {
                    Some(project) => {
                        bounded_forward(
                            crate::project_peer::forward(&state, payload, project),
                            Duration::from_secs(60),
                        )
                        .await
                    }
                    None => {
                        bounded_forward(
                            forward_request(&app, payload, peer),
                            Duration::from_secs(60),
                        )
                        .await
                    }
                };
                if mappings_changed {
                    // Announce the committed permission before returning the API
                    // result, so the owner's immediate Open request can resolve it.
                    let _ = outgoing.send(json!({"type":"relay.heartbeat","portMappings":crate::ports::catalog(&state), "previewStreamLimit":crate::ports::PREVIEW_STREAMS_PER_MAPPING, "upstreamConnections":crate::connections::snapshot(&state)}));
                }
                let _ = outgoing.send(json!({
                    "type": "relay.response",
                    "timestamp": now_rfc3339(),
                    "requestId": request_id,
                    "payload": payload
                }));
            });
        }
        Some("relay.client.connected") => {
            if let Some(client_id) = message
                .get("clientId")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                connect_relay_client(
                    state,
                    clients,
                    outgoing,
                    client_id.to_string(),
                    message.get("secureChannelId").and_then(Value::as_str),
                );
            }
        }
        Some("relay.client.message") => {
            if let (Some(client_id), Some(payload)) = (
                message.get("clientId").and_then(Value::as_str),
                message.get("payload"),
            ) {
                if let Some(client) = clients.get(client_id) {
                    if !channel_authorized(&state, client.crypto.as_ref().map(|(_, s)| s.as_ref()))
                    {
                        let _ = outgoing
                            .send(json!({"type":"relay.client.close","clientId":client_id}));
                        clients.remove(client_id);
                        return;
                    }
                    let clear = match &client.crypto {
                        Some((_, crypto)) => crypto.open(payload),
                        None if payload.get("encrypted").is_none() => Ok(payload.clone()),
                        None => Err(anyhow!("encrypted channel unavailable")),
                    };
                    match clear {
                        Ok(payload) => {
                            if !client.socket.send(payload) {
                                let _ = outgoing.send(
                                    json!({"type":"relay.client.close","clientId":client_id}),
                                );
                                clients.remove(client_id);
                            }
                        }
                        Err(_) => {
                            let _ = outgoing
                                .send(json!({"type":"relay.client.close","clientId":client_id}));
                            clients.remove(client_id);
                        }
                    }
                }
            }
        }
        Some("relay.client.disconnected") => {
            if let Some(client_id) = message.get("clientId").and_then(Value::as_str) {
                clients.remove(client_id);
            }
        }
        _ => {}
    }
}

fn peer_caller(value: &Value) -> Option<PeerCaller> {
    Some(PeerCaller {
        device_id: value["deviceId"]
            .as_str()
            .filter(|id| !id.is_empty())?
            .into(),
        device_name: value["deviceName"].as_str()?.into(),
        user_id: value["userId"].as_str().filter(|id| !id.is_empty())?.into(),
        // Older relays send nothing: unknown, as before the rule existed.
        shared_control: match value.get("sharedControl") {
            None | Some(Value::Null) => None,
            Some(flag) => Some(flag.as_bool()?),
        },
    })
}

fn connect_relay_client(
    state: Arc<Supervisor>,
    clients: &mut HashMap<String, RelayClientSession>,
    outgoing: &mpsc::Sender<Value>,
    client_id: String,
    secure_channel_id: Option<&str>,
) {
    clients.remove(&client_id);
    if clients.len() >= 128 {
        let _ = outgoing.send(json!({"type":"relay.client.close","clientId":client_id}));
        return;
    }
    let crypto = if let Some(id) = secure_channel_id {
        let Ok(transport) = crate::secure_transport::transport(&state) else {
            return;
        };
        let Some(session) = transport.session(id) else {
            let _ = outgoing.send(json!({"type":"relay.client.close","clientId":client_id}));
            return;
        };
        Some((transport, session))
    } else {
        None
    };
    if !channel_authorized(&state, crypto.as_ref().map(|(_, s)| s.as_ref())) {
        let _ = outgoing.send(json!({"type":"relay.client.close","clientId":client_id}));
        return;
    }
    let output_crypto = crypto.as_ref().map(|(_, session)| session.clone());
    let (session_output, mut output) = mpsc::channel::<Value>();
    // Checked here for every message from the client (`relay.client.message`)
    // and every 5 seconds below; the session checks it for every event.
    let socket = crate::socket::SocketSession::spawn_relayed(
        state.clone(),
        session_output,
        output_crypto.as_ref().and_then(|s| s.principal.clone()),
        output_crypto.as_ref().and_then(|s| s.thread_id.clone()),
    );
    let relay_output = outgoing.clone();
    let output_client_id = client_id.clone();
    let bridge = tokio::spawn(async move {
        let mut auth_tick = tokio::time::interval(Duration::from_secs(5));
        loop {
            let payload = tokio::select! {
                _ = auth_tick.tick() => {
                    if !channel_authorized(&state,output_crypto.as_deref()) {
                        let _=relay_output.send(json!({"type":"relay.client.close","clientId":output_client_id}));
                        break;
                    }
                    continue;
                }
                payload=output.recv() => { let Some(payload)=payload else {
                    let _=relay_output.send(json!({"type":"relay.client.close","clientId":output_client_id}));
                    break;
                }; payload }
            };
            // A signed channel's browser was checked for this payload already:
            // by the session for an event, here for the message it answers. An
            // unsigned channel has no browser, only the device's strict mode.
            let authorized = match output_crypto.as_deref() {
                Some(channel) if channel.principal.is_some() => channel.alive(),
                channel => channel_authorized(&state, channel),
            };
            if !authorized {
                let _ = relay_output
                    .send(json!({"type":"relay.client.close","clientId":output_client_id}));
                break;
            }
            let payload = if let Some(crypto) = &output_crypto {
                match crypto.seal(&payload) {
                    Ok(payload) => payload,
                    Err(_) => {
                        let _ = relay_output
                            .send(json!({"type":"relay.client.close","clientId":output_client_id}));
                        break;
                    }
                }
            } else {
                payload
            };
            if relay_output
                .send(json!({
                    "type": "relay.server.message",
                    "timestamp": now_rfc3339(),
                    "clientId": output_client_id,
                    "payload": payload
                }))
                .is_err()
            {
                break;
            }
        }
    });
    clients.insert(
        client_id,
        RelayClientSession {
            socket,
            bridge,
            crypto,
        },
    );
}

fn close_unauthorized_clients(
    state: &Supervisor,
    clients: &mut HashMap<String, RelayClientSession>,
    outgoing: &mpsc::Sender<Value>,
) {
    clients.retain(|id, client| {
        if channel_authorized(state, client.crypto.as_ref().map(|(_, s)| s.as_ref())) {
            true
        } else {
            let _ = outgoing.send(json!({"type":"relay.client.close","clientId":id}));
            false
        }
    });
    let _ = outgoing.send(json!({"type":"relay.heartbeat","portMappings":crate::ports::catalog(state), "previewStreamLimit":crate::ports::PREVIEW_STREAMS_PER_MAPPING, "upstreamConnections":crate::connections::snapshot(state)}));
}

#[cfg(test)]
#[path = "tunnel_ping_tests.rs"]
mod ping_tests;

fn channel_authorized(
    state: &Supervisor,
    channel: Option<&crate::secure_transport::Session>,
) -> bool {
    if channel.is_some_and(|c| !c.alive()) {
        return false;
    }
    match channel.and_then(|c| c.principal.as_ref()) {
        Some(p) => {
            p.valid(state)
                && (p.is_owner()
                    || channel.is_some_and(|c| {
                        crate::grants::effective_access(state, p, c.thread_id.as_deref(), None)
                            .ok()
                            .flatten()
                            .is_some()
                    }))
        }
        None => !crate::owner_trust::strict(state),
    }
}

async fn bounded_forward(
    future: impl std::future::Future<Output = Value>,
    timeout: Duration,
) -> Value {
    tokio::time::timeout(timeout, future)
        .await
        .unwrap_or_else(|_| {
            relay_error_response(
                504,
                "Device request timed out; check its status before retrying",
            )
        })
}

pub(crate) async fn forward_request(
    app: &HttpApp,
    payload: Value,
    peer: Option<PeerCaller>,
) -> Value {
    let state = app.state();
    let path = payload["path"]
        .as_str()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("");
    let strict = crate::owner_trust::strict(state);
    let bound = crate::owner_trust::bound(state);
    let method = payload["method"].as_str().unwrap_or("GET");
    let encrypted = payload["headers"]["x-rcd-key"].is_string();
    let bootstrap = crate::owner_trust::bootstrap(method, path);
    let public = method == "GET"
        && (path == "/healthz"
            || path.ends_with("/transport/key")
            || path
                .strip_prefix("/api/publications/")
                .is_some_and(|token| !token.is_empty() && !token.contains('/')));
    if strict && peer.is_none() && path.starts_with("/api/peer/") {
        return crate::owner_trust::error(403, "device_strict_mode");
    }
    if strict && peer.is_none() && !encrypted && !public {
        return crate::owner_trust::error(403, "device_strict_mode");
    }
    if bootstrap && !encrypted {
        return crate::owner_trust::error(403, "device_strict_mode");
    }
    if peer.is_some() && method == "POST" && path == "/api/transport/bind" {
        return crate::owner_trust::error(403, "owner_required");
    }
    if peer.is_some() != path.starts_with("/api/peer/") {
        return relay_error_response(403, "Peer credentials only allow /api/peer/ requests");
    }
    // Peer routes are literal; mirror the relay so neither side depends on the other
    // normalizing dot segments or encodings into a different route.
    if peer.is_some()
        && (path.contains(['%', '\\'])
            || path
                .split('/')
                .skip(1)
                .any(|segment| matches!(segment, "" | "." | "..")))
    {
        return relay_error_response(403, "Peer requests must use literal /api/peer/ paths");
    }
    // Answers to this device's own threads still enter; their handlers decide.
    if peer.is_some() && !state.peer_access_enabled() && !crate::peer_api::answer_path(path) {
        return json!({"statusCode":403,"headers":{"content-type":"application/json"},"body":json!({"code":"peer_access_disabled","message":"The target device is isolated: it accepts no requests from other devices."}).to_string()});
    }
    let key_path = path.ends_with("/transport/key");
    let session_path = peer.is_none() && path.ends_with("/transport/session");
    if peer.is_some()
        && !encrypted
        && !(key_path && payload["method"] == "GET")
        && !path.starts_with("/api/peer/transport/stream/")
    {
        return relay_error_response(400, "An encrypted peer request is required");
    }
    if !strict
        && !encrypted
        && path.ends_with("/transport/shell-scope")
        && payload["method"] == "GET"
    {
        let thread = path
            .strip_prefix("/api/threads/")
            .and_then(|p| p.strip_suffix("/transport/shell-scope"));
        return match thread.and_then(|id| state.get_thread(id).ok()) {
            Some(thread) => json_response(
                json!({"shells":crate::shells::hub().list_for_thread(&thread.id).iter().map(|shell|json!({"id":shell["id"]})).collect::<Vec<_>>() }),
            ),
            None => relay_error_response(404, "Thread not found"),
        };
    }
    if path.starts_with("/api/threads/") && path.ends_with("/publications") && !encrypted {
        return relay_error_response(
            400,
            "Publication consent requires an encrypted owner request",
        );
    }
    if key_path || encrypted || session_path {
        let transport = match crate::secure_transport::transport(state) {
            Ok(t) => t,
            Err(_) => return relay_error_response(503, "Device encryption is unavailable"),
        };
        if key_path && payload["method"] == "GET" {
            let query = payload["path"]
                .as_str()
                .unwrap_or("")
                .split_once('?')
                .map(|(_, q)| q)
                .unwrap_or("");
            let challenge = url::form_urlencoded::parse(query.as_bytes())
                .find(|(key, _)| key == "challenge")
                .map(|(_, v)| v.into_owned());
            if challenge.as_ref().is_some_and(|value| {
                !(8..=128).contains(&value.len())
                    || !value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            }) {
                return relay_error_response(400, "Invalid key challenge");
            }
            let challenge = challenge.unwrap_or_default();
            return match transport.descriptor(&challenge) {
                Ok(mut value) => {
                    value["trust"] = crate::owner_trust::hint(state)
                        .unwrap_or(json!({"bound":true,"strict":true,"accountKeyId":null}));
                    value["certificate"] = match crate::owner_trust::device_certificate(state) {
                        Ok(certificate) => json!(certificate),
                        Err(_) => {
                            return relay_error_response(503, "Device certificate is unavailable")
                        }
                    };
                    json_response(value)
                }
                Err(_) => relay_error_response(503, "Device encryption is unavailable"),
            };
        }
        if !encrypted {
            return relay_error_response(400, "An encrypted request is required");
        }
        if !transport.has_key(payload["headers"]["x-rcd-key"].as_str().unwrap_or("")) {
            return json!({"statusCode":409,"headers":{"content-type":"application/json","cache-control":"no-store"},"body":json!({"code":"transport_reconnect_required","message":"The device reconnected. Retry this action to use its new encryption key."}).to_string()});
        }
        // A request the device cannot open was never dispatched. Its own code lets a client
        // whose clock jumped (request time outside the ±120 s window) or whose key expired drop
        // its cached key and retry, as for transport_reconnect_required.
        let opened = match transport.open(&payload) {
            Ok(o) => o,
            Err(_) => {
                return json!({"statusCode":400,"headers":{"content-type":"application/json","cache-control":"no-store"},"body":json!({"code":"transport_request_rejected","message":"Encrypted request is invalid, expired, or replayed. Reconnect to the device."}).to_string()})
            }
        };
        let mut opened = opened;
        let peer_bootstrap =
            peer.is_some() && method == "POST" && path == "/api/peer/transport/certificate";
        let peer_principal = if strict && !peer_bootstrap {
            if let Some(caller) = &peer {
                match crate::owner_trust::authorize_peer(
                    state,
                    caller,
                    &payload,
                    &opened.aad,
                    &opened.sealed,
                ) {
                    Ok(proof) => Some(proof),
                    Err(_) => {
                        return opened
                            .response(crate::owner_trust::error(401, "peer_certificate_required"))
                            .unwrap_or_else(|_| {
                                relay_error_response(502, "Device response encryption failed")
                            })
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        let authorization = if bound
            && peer.is_none()
            && (!bootstrap || (method == "POST" && path == "/api/transport/bind"))
        {
            Some(crate::owner_trust::authorize(
                state,
                &payload,
                &opened.aad,
                &opened.sealed,
            ))
        } else {
            None
        };
        let principal = authorization
            .as_ref()
            .and_then(|r| r.as_ref().ok())
            .cloned();
        let owner_endpoint = crate::owner_trust::owner_endpoint(path);
        let signature_supplied = payload["headers"]["x-rcd-session"].is_string()
            || payload["headers"]["x-rcd-signature"].is_string();
        if peer.is_none()
            && principal.is_none()
            && ((!public && !bootstrap && (strict || (bound && signature_supplied)))
                || owner_endpoint)
        {
            return opened
                .response({
                    let (status, code) = authorization
                        .as_ref()
                        .and_then(|r| r.as_ref().err())
                        .map(crate::owner_trust::rejection_code)
                        .unwrap_or((401, "browser_registration_required"));
                    crate::owner_trust::error(status, code)
                })
                .unwrap_or_else(|_| {
                    relay_error_response(502, "Device response encryption failed")
                });
        }
        if let Some(p) = principal.as_ref().filter(|_| !bootstrap) {
            if let Err(error) = crate::grants::authorize_path(
                state,
                p,
                method,
                opened.request["path"].as_str().unwrap_or(path),
            ) {
                let response = crate::owner_trust::response(Err(error));
                let status = response.status().as_u16();
                let body = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap_or_default();
                return opened.response(json!({"statusCode":status,"headers":{"content-type":"application/json"},"body":String::from_utf8_lossy(&body)})).unwrap_or_else(|_|relay_error_response(502,"Device response encryption failed"));
            }
        }
        opened.principal = principal.clone();
        if principal.is_none() {
            opened.request["fileActor"] = payload["headers"]["x-rcd-file-actor"].clone();
            opened.request["relayActor"] = relay_actor_headers(&payload["headers"]);
        }
        let response = if path.ends_with("/transport/shell-scope") && method == "GET" {
            let thread = path
                .strip_prefix("/api/threads/")
                .and_then(|p| p.strip_suffix("/transport/shell-scope"));
            match thread.and_then(|id| state.get_thread(id).ok()) {
                Some(thread) => json_response(
                    json!({"shells":crate::shells::hub().list_for_thread(&thread.id).iter().map(|shell|json!({"id":shell["id"]})).collect::<Vec<_>>()}),
                ),
                None => relay_error_response(404, "Thread not found"),
            }
        } else if path.contains("/transport/stream/") {
            match transport
                .streams
                .read(
                    opened.request["path"].as_str().unwrap_or(""),
                    &crate::secure_transport::StreamPrincipal::new(
                        principal.as_ref(),
                        peer_principal.as_ref(),
                    ),
                )
                .await
            {
                Ok(value) => value,
                Err(_) => relay_error_response(410, "Download expired; start it again"),
            }
        } else if session_path {
            match transport.create_session(&opened) {
                Ok(value) => json_response(value),
                Err(_) => relay_error_response(429, "Too many encrypted connections"),
            }
        } else {
            dispatch_streaming(
                app.router(),
                opened.request.clone(),
                &transport,
                peer.clone(),
                principal,
                peer_principal,
            )
            .await
        };
        return opened
            .response(response)
            .unwrap_or_else(|_| relay_error_response(502, "Device response encryption failed"));
    }
    let mut payload = payload;
    payload["fileActor"] = payload["headers"]["x-rcd-file-actor"].clone();
    payload["relayActor"] = relay_actor_headers(&payload["headers"]);
    dispatch_local(app.router(), payload, peer).await
}
/// The relay's account headers, kept apart from the request's own headers.
fn relay_actor_headers(headers: &Value) -> Value {
    let mut actor = serde_json::Map::new();
    for name in ["x-rcd-file-actor", "x-rcd-actor-owner", "x-rcd-actor-name"] {
        if let Some(value) = headers[name].as_str() {
            actor.insert(name.into(), json!(value));
        }
    }
    Value::Object(actor)
}
fn json_response(value: Value) -> Value {
    json!({"statusCode":200,"headers":{"content-type":"application/json","cache-control":"no-store"},"body":value.to_string()})
}
async fn dispatch_raw(
    router: axum::Router,
    payload: Value,
    peer: Option<PeerCaller>,
    encrypted: bool,
    principal: Option<crate::owner_trust::BrowserPrincipal>,
    peer_principal: Option<crate::owner_trust::PeerPrincipal>,
) -> Result<axum::response::Response, Value> {
    let method = payload
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET");
    let path = payload.get("path").and_then(Value::as_str).unwrap_or("/");
    if !path.starts_with('/') || !(path == "/healthz" || path.starts_with("/api/")) {
        return Err(relay_error_response(403, "This relay path is not allowed."));
    }
    let Ok(method) = reqwest::Method::from_bytes(method.as_bytes()) else {
        return Err(relay_error_response(400, "Invalid relay request method."));
    };
    let mut request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .extension(crate::auth::TrustedRelayForward);
    if let Some(peer) = peer {
        request = request.extension(peer);
    }
    if let Some(proof) = peer_principal {
        request = request.extension(proof);
    }
    if encrypted {
        request = request.extension(crate::owner_trust::EncryptedOwnerRequest);
    }
    if let Some(principal) = principal {
        request = request
            .extension(crate::file_documents::FileActor(principal.actor()))
            .extension(principal);
    } else if let Some(actor) = payload["fileActor"].as_str().filter(|s| !s.is_empty()) {
        request = request.extension(crate::file_documents::FileActor(format!("relay:{actor}")));
        if let Some(actor) = crate::message_sender::RelayActor::from_headers(&payload["relayActor"])
        {
            request = request.extension(actor);
        }
    }
    if let Some(headers) = payload.get("headers").and_then(Value::as_object) {
        for name in ["content-type", "accept", "if-none-match", "range"] {
            if let Some(value) = headers.get(name).and_then(Value::as_str) {
                request = request.header(name, value);
            }
        }
    }
    let body = match decode_relay_request_body(&payload) {
        Ok(body) => body,
        Err(message) => return Err(relay_error_response(400, message)),
    };
    let request = match request.body(axum::body::Body::from(body.unwrap_or_default())) {
        Ok(request) => request,
        Err(_) => return Err(relay_error_response(400, "Invalid relay request headers.")),
    };
    // In-process dispatch avoids both a forgeable authorization header and a loopback hop.
    router
        .oneshot(request)
        .await
        .map_err(|_| relay_error_response(502, "Device request failed"))
}
async fn dispatch_streaming(
    router: axum::Router,
    payload: Value,
    transport: &crate::secure_transport::Transport,
    peer: Option<PeerCaller>,
    principal: Option<crate::owner_trust::BrowserPrincipal>,
    peer_principal: Option<crate::owner_trust::PeerPrincipal>,
) -> Value {
    let path = payload["path"].as_str().unwrap_or("").to_string();
    let stream_principal =
        crate::secure_transport::StreamPrincipal::new(principal.as_ref(), peer_principal.as_ref());
    let response = match dispatch_raw(router, payload, peer, true, principal, peer_principal).await
    {
        Ok(response) => response,
        Err(error) => return error,
    };
    let status = response.status().as_u16();
    let headers = response
        .headers()
        .iter()
        .filter(|(key, _)| {
            matches!(
                key.as_str(),
                "content-type"
                    | "content-length"
                    | "content-disposition"
                    | "content-range"
                    | "accept-ranges"
                    | "cache-control"
                    | "etag"
                    | "content-security-policy"
                    | "referrer-policy"
                    | "x-content-type-options"
            )
        })
        .filter_map(|(key, value)| value.to_str().ok().map(|v| (key.to_string(), json!(v))))
        .collect::<serde_json::Map<_, _>>();
    match transport
        .streams
        .begin(&path, response.into_body(), stream_principal)
        .await
    {
        Ok((bytes, next)) => {
            json!({"statusCode":status,"headers":headers,"body":base64::engine::general_purpose::STANDARD.encode(bytes),"bodyEncoding":"base64","streamNext":next})
        }
        Err(_) => relay_error_response(502, "Device download could not continue"),
    }
}
async fn dispatch_local(router: axum::Router, payload: Value, peer: Option<PeerCaller>) -> Value {
    match dispatch_raw(router, payload, peer, false, None, None).await {
        Ok(response) => {
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    matches!(
                        name.as_str(),
                        "content-type"
                            | "content-disposition"
                            | "cache-control"
                            | "etag"
                            | "x-content-type-options"
                            | "content-security-policy"
                            | "referrer-policy"
                    )
                    .then(|| {
                        value.to_str().ok().map(|value| {
                            (name.as_str().to_string(), Value::String(value.to_string()))
                        })
                    })
                    .flatten()
                })
                .collect::<serde_json::Map<String, Value>>();
            let content_type = headers
                .get("content-type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let bytes = match axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return relay_error_response(502, "Relay response exceeds the size limit.")
                }
            };
            let text_response = content_type.starts_with("text/")
                || content_type.contains("application/json")
                || content_type.contains("+json")
                || content_type.contains("application/javascript")
                || content_type.contains("application/xml")
                || content_type.contains("+xml")
                || content_type.contains("image/svg+xml");
            if text_response {
                json!({
                    "statusCode": status,
                    "headers": headers,
                    "body": String::from_utf8_lossy(&bytes)
                })
            } else {
                json!({
                    "statusCode": status,
                    "headers": headers,
                    "body": base64::engine::general_purpose::STANDARD.encode(bytes),
                    "bodyEncoding": "base64"
                })
            }
        }
        Err(error) => error,
    }
}

pub(crate) fn decode_relay_request_body(payload: &Value) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(body) = payload.get("body") else {
        return Ok(None);
    };
    if body.is_null() {
        return Ok(None);
    }
    let Some(body) = body.as_str() else {
        return Err("Invalid relay request body.");
    };
    if payload.get("bodyEncoding").and_then(Value::as_str) == Some("base64") {
        base64::engine::general_purpose::STANDARD
            .decode(body)
            .map(Some)
            .map_err(|_| "Invalid base64 relay request body.")
    } else {
        Ok(Some(body.as_bytes().to_vec()))
    }
}

fn relay_error_response(status_code: u16, message: &str) -> Value {
    json!({
        "statusCode": status_code,
        "headers": { "content-type": "application/json" },
        "body": json!({
            "code": "gateway_unavailable",
            "message": message
        }).to_string()
    })
}

// Single-message fixtures outside this module have no running listener or tunnel.
#[cfg(test)]
pub(crate) async fn forward_local(
    state: &Arc<Supervisor>,
    payload: Value,
    peer: Option<PeerCaller>,
) -> Value {
    let app = HttpApp::new(state.clone(), state.config.port).unwrap();
    forward_request(&app, payload, peer).await
}

#[cfg(test)]
pub(crate) fn handle_relay_message(
    state: Arc<Supervisor>,
    clients: &mut HashMap<String, RelayClientSession>,
    outgoing: &mpsc::Sender<Value>,
    message: Value,
) {
    let app = HttpApp::new(state.clone(), state.config.port).unwrap();
    handle_message(&app, clients, outgoing, message);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use pockymoe_protocol::{Mode, Provider};
    use pockymoe_runtime::actor::SharedRuntime;
    use pockymoe_runtime::config::RuntimeConfig;
    use pockymoe_runtime::db::Database;
    use pockymoe_runtime::fake::FakeRuntime;
    use tempfile::TempDir;

    /// Account and device commands in these tests open the database beside the
    /// test's own Supervisor; confirm that owner in about 100 ms, not a second.
    pub(crate) fn quick_owner_probes() {
        pockymoe_runtime::db::set_owned_lock_probes_for_tests(3);
    }

    pub(crate) fn state_with_relay_url(relay_url: &str) -> (TempDir, Arc<Supervisor>) {
        state_with_plugins(relay_url, Vec::new())
    }

    pub(crate) fn state_with_plugins(
        relay_url: &str,
        plugins: Vec<Arc<dyn pockymoe_runtime::plugins::BuiltinPlugin>>,
    ) -> (TempDir, Arc<Supervisor>) {
        quick_owner_probes();
        let directory = tempfile::tempdir().unwrap();
        let config = RuntimeConfig {
            treer_enabled: false,
            host_mode: Default::default(),
            mode: Mode::Relay,
            host: "127.0.0.1".into(),
            port: 0,
            workspace_root: directory.path().join("workspaces"),
            database_url: directory.path().join("supervisor.sqlite"),
            app_name: "test".into(),
            app_version: "0.12.0".into(),
            environment: "test".into(),
            auth_required: true,
            admin_username: Some("admin".into()),
            admin_password: Some("secret123".into()),
            session_secret: Some("0123456789abcdef".into()),
            relay_server_url: Some(relay_url.into()),
            web_origin: None,
            relay_agent_token: Some("agent token/+".into()),
            enabled_providers: vec![Provider::Codex],
            acp_command: None,
            acp_startup_timeout_ms: 1_000,
            fake_runtime: true,
            supervisor_restart_strategy: Default::default(),
        };
        std::fs::create_dir_all(&config.workspace_root).unwrap();
        let database = Database::open(&config.database_url).unwrap();
        let runtime = Arc::new(FakeRuntime::new(Provider::Codex)) as SharedRuntime;
        (
            directory,
            Arc::new(
                Supervisor::new(config, database, vec![runtime])
                    .with_builtin_plugins(plugins)
                    .unwrap(),
            ),
        )
    }

    fn peer() -> PeerCaller {
        PeerCaller {
            device_id: "source".into(),
            device_name: "Source device".into(),
            user_id: "owner".into(),
            shared_control: None,
        }
    }
    async fn relay_frame(
        socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
        kind: &str,
    ) -> Value {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                match socket.next().await.unwrap().unwrap() {
                    Message::Text(text) => {
                        let value: Value = serde_json::from_str(&text).unwrap();
                        if value["type"] == kind {
                            return value;
                        }
                    }
                    Message::Ping(data) => socket.send(Message::Pong(data)).await.unwrap(),
                    other => panic!("unexpected frame: {other:?}"),
                }
            }
        })
        .await
        .unwrap()
    }

    /// The `relay.heartbeat` frames that arrive within `wait`, answering pings.
    async fn heartbeats_within(
        socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
        wait: Duration,
    ) -> Vec<Value> {
        let deadline = tokio::time::Instant::now() + wait;
        let mut frames = Vec::new();
        loop {
            match tokio::time::timeout_at(deadline, socket.next()).await {
                Err(_) => return frames,
                Ok(Some(Ok(Message::Text(text)))) => {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == "relay.heartbeat" {
                        frames.push(value);
                    }
                }
                Ok(Some(Ok(Message::Ping(data)))) => {
                    socket.send(Message::Pong(data)).await.unwrap()
                }
                Ok(Some(Ok(_))) => {}
                other => panic!("tunnel ended: {other:?}"),
            }
        }
    }

    fn keys(frame: &Value) -> Vec<&str> {
        frame
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect()
    }

    #[tokio::test]
    async fn device_state_goes_whole_on_connect_then_only_what_changed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) =
            state_with_relay_url(&format!("ws://{}", listener.local_addr().unwrap()));
        let workspace = state
            .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("w".into()),
            })
            .unwrap();
        // The production rescan is a minute; the same path runs faster here.
        let timers = RelayTimers {
            retry_delay: Duration::from_millis(50),
            state_rescan: Duration::from_millis(200),
            ..RelayTimers::PRODUCTION
        };
        let tunnel = tokio::spawn(run_relay_tunnel_with(state.clone(), timers));
        let connected =
            json!({"type":"relay.connected","deviceId":"local-device","deviceName":"Local"});
        let (tcp, _) = listener.accept().await.unwrap();
        let mut relay = tokio_tungstenite::accept_async(tcp).await.unwrap();
        relay
            .send(Message::Text(connected.to_string().into()))
            .await
            .unwrap();
        let first = relay_frame(&mut relay, "relay.heartbeat").await;
        for key in [
            "capabilities",
            "timestamp",
            "threadLineage",
            "portMappings",
            "previewStreamLimit",
            "upstreamConnections",
        ] {
            assert!(first.get(key).is_some(), "the connect snapshot has {key}");
        }
        assert!(first.get("threadActivity").is_none());
        // Nothing changed across several rescans: nothing is sent.
        let window = Duration::from_millis(700);
        assert_eq!(
            heartbeats_within(&mut relay, window).await,
            Vec::<Value>::new()
        );
        // A thread written without any event: the rescan sends its row only.
        let thread = uuid::Uuid::new_v4().to_string();
        state
            .db
            .with(|c| {
                c.execute("INSERT INTO threads(id,workspace_id,provider,title,source,status,created_at,updated_at) VALUES (?1,?2,'codex','t','web','idle',?3,?3)", rusqlite::params![thread, workspace.id, now_rfc3339()])?;
                Ok(())
            })
            .unwrap();
        let frames = heartbeats_within(&mut relay, window).await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(
            keys(&frames[0]),
            ["threadLineageChanges", "timestamp", "type"]
        );
        assert_eq!(
            frames[0]["threadLineageChanges"],
            json!({"upsert":[{"id":thread,"parentThreadId":null,"workspaceId":workspace.id}],"remove":[]})
        );
        // An event sends only the field it changed.
        crate::ports::create_local_mapping(&state, 3009, "web", None).unwrap();
        let frames = heartbeats_within(&mut relay, window).await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(
            keys(&frames[0]),
            ["portMappings", "previewStreamLimit", "timestamp", "type"]
        );
        // The relay asks for the lineage again: it goes out whole.
        relay
            .send(Message::Text(
                json!({"type":"relay.heartbeat.resync","fields":["threadLineage"]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let frames = heartbeats_within(&mut relay, window).await;
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(keys(&frames[0]), ["threadLineage", "timestamp", "type"]);
        assert_eq!(frames[0]["threadLineage"][0]["id"], thread);
        // A new connection starts over with a full snapshot.
        relay.close(None).await.unwrap();
        drop(relay);
        let (tcp, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut relay = tokio_tungstenite::accept_async(tcp).await.unwrap();
        relay
            .send(Message::Text(connected.to_string().into()))
            .await
            .unwrap();
        let again = relay_frame(&mut relay, "relay.heartbeat").await;
        assert!(again["capabilities"].is_array());
        assert_eq!(again["threadLineage"][0]["id"], thread);
        assert_eq!(again["portMappings"].as_array().unwrap().len(), 1);
        tunnel.abort();
        let _ = tunnel.await;
    }

    #[tokio::test]
    async fn peer_forwarding_requires_identity_opt_in_and_ciphertext() {
        let (_dir, state) = state_with_relay_url("http://127.0.0.1:1");
        let key = json!({"method":"GET","path":"/api/peer/transport/key?challenge=fresh_nonce"});
        assert_eq!(
            forward_local(&state, key.clone(), None).await["statusCode"],
            403
        );
        // With peer access off only routes that can carry answers pass; their
        // handlers decide.
        let disabled = forward_local(
            &state,
            json!({"method":"POST","path":"/api/peer/files/list"}),
            Some(peer()),
        )
        .await;
        assert_eq!(disabled["statusCode"], 403);
        assert!(disabled["body"]
            .as_str()
            .unwrap()
            .contains("peer_access_disabled"));
        let response = forward_local(&state, key, Some(peer())).await;
        assert_eq!(response["statusCode"], 200);
        let descriptor: Value = serde_json::from_str(response["body"].as_str().unwrap()).unwrap();
        assert_eq!(descriptor["challenge"], "fresh_nonce");
        for path in [
            "/api/cli",
            "/api/config/peer-access",
            "/api/transport/key",
            "/healthz",
            "/api/peer/../cli",
            "/api/peer/./cli",
            "/api/peer//cli",
            "/api/peer/%2e%2e/cli",
        ] {
            assert_eq!(
                forward_local(&state, json!({"method":"GET","path":path}), Some(peer())).await
                    ["statusCode"],
                403,
                "{path}"
            );
        }
        assert_eq!(
            forward_local(
                &state,
                json!({"method":"POST","path":"/api/peer/cli","body":"{}"}),
                Some(peer())
            )
            .await["statusCode"],
            400
        );
        assert_eq!(
            forward_local(
                &state,
                json!({"method":"GET","path":"/api/peer/transport/key?challenge=bad%2Fchallenge"}),
                Some(peer())
            )
            .await["statusCode"],
            400
        );
        assert!(
            peer_caller(&json!({"deviceId":"source","deviceName":"Source","userId":"owner"}))
                .is_some()
        );
        assert!(peer_caller(&json!({"deviceId":"source","deviceName":"Source"})).is_none());
        let identity = json!({"deviceId":"source","deviceName":"Source","userId":"owner"});
        assert_eq!(peer_caller(&identity).unwrap().shared_control, None);
        for (flag, expected) in [
            (json!(true), Some(Some(true))),
            (json!(false), Some(Some(false))),
            (Value::Null, Some(None)),
            (json!("true"), None),
        ] {
            let mut value = identity.clone();
            value["sharedControl"] = flag;
            assert_eq!(
                peer_caller(&value).map(|caller| caller.shared_control),
                expected
            );
        }
    }

    #[tokio::test]
    async fn model_pricing_tunnel_syncs_on_connect_and_change_and_caches_snapshot() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) =
            state_with_relay_url(&format!("ws://{}", listener.local_addr().unwrap()));
        let tunnel = tokio::spawn(run_relay_tunnel(state.clone()));
        let (tcp, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut relay = tokio_tungstenite::accept_async(tcp).await.unwrap();
        relay
            .send(Message::Text(
                json!({"type":"relay.connected","deviceId":"local-device","deviceName":"Local"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let request = relay_frame(&mut relay, "pricing.sync").await;
        assert!(request["version"].is_null());
        assert_eq!(request["models"], json!([]));
        relay.send(Message::Text(json!({"type":"pricing.snapshot","catalog":{"version":"one","models":{"future-model":{"inputUsdPerMillion":2,"cachedInputUsdPerMillion":0.2,"outputUsdPerMillion":8}}}}).to_string().into())).await.unwrap();
        relay
            .send(Message::Text(
                json!({"type":"pricing.changed"}).to_string().into(),
            ))
            .await
            .unwrap();
        let request = relay_frame(&mut relay, "pricing.sync").await;
        assert_eq!(request["version"], "one");
        assert_eq!(
            state.model_pricing()["models"]["future-model"]["inputUsdPerMillion"],
            2
        );
        tunnel.abort();
        let _ = tunnel.await;
        // Reading the price cache remains available after the connection ends.
        assert_eq!(state.model_pricing()["version"], "one");
    }

    #[tokio::test]
    async fn model_pricing_tunnel_forces_refresh_when_stale_and_syncs_after_reconnect() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) =
            state_with_relay_url(&format!("ws://{}", listener.local_addr().unwrap()));
        // Seed a 48h-old cached Relay snapshot directly in kv before connecting.
        let stale_at = (chrono::Utc::now() - chrono::Duration::hours(48)).to_rfc3339();
        let stale_catalog = json!({
            "version": "stale-v1",
            "syncedAt": stale_at,
            "models": {}
        });
        state.accept_relay_model_pricing(&stale_catalog).unwrap();
        state
            .db
            .with(|c| {
                c.execute(
                    "UPDATE kv SET value=?1 WHERE key LIKE 'relay_model_pricing:%'",
                    [stale_catalog.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        // Rebuild Supervisor over the same DB so in-memory cache loads the 48h-old snapshot.
        let config = state.config.clone();
        drop(state);
        let reopened = Arc::new(Supervisor::new(
            config.clone(),
            pockymoe_runtime::Database::open(&config.database_url).unwrap(),
            vec![],
        ));
        assert!(reopened.model_pricing_is_stale());

        let tunnel = tokio::spawn(run_relay_tunnel_with(
            reopened.clone(),
            RelayTimers {
                receive_timeout: Duration::from_secs(5),
                retry_delay: Duration::from_millis(50),
                ..RelayTimers::PRODUCTION
            },
        ));

        // Connection 1: stale cache forces version=null so Relay sends fresh-v2.
        let (tcp1, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut relay1 = tokio_tungstenite::accept_async(tcp1).await.unwrap();
        relay1
            .send(Message::Text(
                json!({"type":"relay.connected","deviceId":"local-device","deviceName":"Local"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let req1 = relay_frame(&mut relay1, "pricing.sync").await;
        assert!(
            req1["version"].is_null(),
            "stale snapshot must force version=null on connect"
        );
        relay1
            .send(Message::Text(
                json!({
                    "type": "pricing.snapshot",
                    "catalog": {
                        "version": "fresh-v2",
                        "models": {
                            "future-model": {
                                "inputUsdPerMillion": 2,
                                "cachedInputUsdPerMillion": 0.2,
                                "outputUsdPerMillion": 8
                            }
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while reopened.model_pricing()["version"] != "fresh-v2" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        // Drop connection 1 to trigger reconnect.
        let _ = relay1.close(None).await;
        drop(relay1);

        // Connection 2 (reconnect): device immediately syncs with version="fresh-v2" and accepts "fresh-v3".
        let (tcp2, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut relay2 = tokio_tungstenite::accept_async(tcp2).await.unwrap();
        relay2
            .send(Message::Text(
                json!({"type":"relay.connected","deviceId":"local-device","deviceName":"Local"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let req2 = relay_frame(&mut relay2, "pricing.sync").await;
        assert_eq!(req2["version"], "fresh-v2");
        relay2
            .send(Message::Text(
                json!({
                    "type": "pricing.snapshot",
                    "catalog": {
                        "version": "fresh-v3",
                        "models": {
                            "future-model": {
                                "inputUsdPerMillion": 4,
                                "cachedInputUsdPerMillion": 0.4,
                                "outputUsdPerMillion": 16
                            }
                        }
                    }
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while reopened.model_pricing()["version"] != "fresh-v3" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            reopened.model_pricing()["models"]["future-model"]["inputUsdPerMillion"],
            4
        );
        tunnel.abort();
        let _ = tunnel.await;
    }

    #[tokio::test]
    async fn peer_tunnel_routes_frames_accepts_large_messages_and_fails_pending_on_close() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) =
            state_with_relay_url(&format!("ws://{}", listener.local_addr().unwrap()));
        state.set_peer_access(true).unwrap();
        let tunnel = tokio::spawn(run_relay_tunnel(state.clone()));
        let (tcp, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut relay = tokio_tungstenite::accept_async(tcp).await.unwrap();
        relay.send(Message::Text(json!({"type":"relay.connected","deviceId":"local-device","deviceName":"Local device"}).to_string().into())).await.unwrap();
        // A single relay frame over the old 16 MiB limit must survive decoding.
        relay.send(Message::Text(json!({"type":"relay.request","requestId":"large","payload":{"method":"GET","path":"/healthz","body":"x".repeat(20*1024*1024)}}).to_string().into())).await.unwrap();
        let response = relay_frame(&mut relay, "relay.response").await;
        assert_eq!(response["requestId"], "large");
        assert_eq!(response["payload"]["statusCode"], 200);
        let identity = crate::peer_link::relay_identity(&state).unwrap();
        assert_eq!(identity.device_id, "local-device");
        assert_eq!(identity.device_name, "Local device");
        state
            .db
            .with(|conn| {
                assert_eq!(
                    conn.query_row(
                        "SELECT relay_device_id FROM device_owner_trust WHERE singleton=1",
                        [],
                        |row| row.get::<_, String>(0)
                    )?,
                    "local-device"
                );
                Ok(())
            })
            .unwrap();
        relay.send(Message::Text(json!({"type":"relay.request","requestId":"peer-key","peer":{"deviceId":"source","deviceName":"Source device","userId":"owner"},"payload":{"method":"GET","path":"/api/peer/transport/key?challenge=from-relay-frame"}}).to_string().into())).await.unwrap();
        let response = relay_frame(&mut relay, "relay.response").await;
        assert_eq!(response["requestId"], "peer-key");
        assert_eq!(response["payload"]["statusCode"], 200);
        relay.send(Message::Text(json!({"type":"relay.request","requestId":"invalid-peer","peer":{"deviceId":"source"},"payload":{"method":"GET","path":"/api/peer/transport/key"}}).to_string().into())).await.unwrap();
        let response = relay_frame(&mut relay, "relay.response").await;
        assert_eq!(response["requestId"], "invalid-peer");
        assert_eq!(response["payload"]["statusCode"], 403);
        let directory = tokio::spawn({
            let state = state.clone();
            async move { crate::peer_link::directory(&state).await }
        });
        let request = relay_frame(&mut relay, "peer.directory").await;
        relay.send(Message::Text(json!({"type":"peer.directory.result","requestId":request["requestId"],"devices":[{"deviceId":"local-device","name":"Local device","online":true,"self":true}]}).to_string().into())).await.unwrap();
        assert_eq!(directory.await.unwrap().unwrap()[0]["self"], true);
        let pending = tokio::spawn({
            let state = state.clone();
            async move {
                crate::peer_link::relay_request(
                    &state,
                    "remote-device",
                    json!({"method":"GET","path":"/api/peer/transport/key"}),
                )
                .await
            }
        });
        let request = relay_frame(&mut relay, "peer.request").await;
        assert_eq!(request["targetDeviceId"], "remote-device");
        relay.send(Message::Text(json!({"type":"peer.response","requestId":request["requestId"],"payload":{"statusCode":503,"headers":{},"body":"offline"}}).to_string().into())).await.unwrap();
        assert_eq!(pending.await.unwrap().unwrap()["statusCode"], 503);
        // Project messaging frames and answers take the same tunnel.
        let projects = tokio::spawn({
            let state = state.clone();
            async move { crate::peer_link::project_directory(&state).await }
        });
        let request = relay_frame(&mut relay, "project-peer.directory").await;
        relay.send(Message::Text(json!({"type":"project-peer.directory.result","requestId":request["requestId"],"projects":[],"routes":[{"deviceId":"remote-device"}]}).to_string().into())).await.unwrap();
        assert_eq!(
            projects.await.unwrap().unwrap()["routes"][0]["deviceId"],
            "remote-device"
        );
        let pending = tokio::spawn({
            let state = state.clone();
            async move {
                crate::peer_link::project_relay_request(
                    &state,
                    "remote-device",
                    "project-web",
                    json!({"method":"GET","path":"/api/project-peer/transport/key"}),
                )
                .await
            }
        });
        let request = relay_frame(&mut relay, "project-peer.request").await;
        assert_eq!(request["fromProjectId"], "project-web");
        relay.send(Message::Text(json!({"type":"project-peer.response","requestId":request["requestId"],"payload":{"statusCode":404,"headers":{},"body":"unreachable"}}).to_string().into())).await.unwrap();
        assert_eq!(pending.await.unwrap().unwrap()["statusCode"], 404);
        // A request carrying both identities is refused.
        relay.send(Message::Text(json!({"type":"relay.request","requestId":"both","peer":{"deviceId":"source","deviceName":"Source","userId":"owner"},
            "projectPeer":{"deviceId":"source","deviceName":"Source","userId":"u","ownerUsername":"a","orgId":"o","fromProjectId":"p","targets":[]},
            "payload":{"method":"GET","path":"/api/project-peer/transport/key?challenge=abcdefgh"}}).to_string().into())).await.unwrap();
        let response = relay_frame(&mut relay, "relay.response").await;
        assert_eq!(response["requestId"], "both");
        assert_eq!(response["payload"]["statusCode"], 403);
        let pending = tokio::spawn({
            let state = state.clone();
            async move { crate::peer_link::directory(&state).await }
        });
        relay_frame(&mut relay, "peer.directory").await;
        relay.close(None).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), pending)
                .await
                .unwrap()
                .unwrap()
                .unwrap_err()
                .downcast_ref(),
            Some(crate::peer_link::PeerError::RelayUnavailable)
        ));
        tunnel.abort();
        let _ = tunnel.await;
    }

    #[tokio::test]
    async fn publication_consent_cannot_be_forged_by_plaintext_relay_forwarding() {
        let (_dir, state) = state_with_relay_url("http://localhost:8788");
        let response = forward_local(&state, json!({"method":"POST","path":format!("/api/threads/{}/publications", uuid::Uuid::new_v4()),"body":"{}"}), None).await;
        assert_eq!(response["statusCode"], 400);
        assert!(response["body"]
            .as_str()
            .unwrap()
            .contains("encrypted owner request"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn file_receipts_bind_to_trusted_relay_actor_and_ignore_inner_actor_forgery() {
        let (_dir, state) = state_with_relay_url("http://localhost:8788");
        let workspace = state
            .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("files".into()),
            })
            .unwrap();
        std::fs::write(state.config.workspace_root.join("a.txt"), "base").unwrap();
        let doc = state.file_document(&workspace.id, "a.txt").unwrap();
        let operation = uuid::Uuid::new_v4().to_string();
        let saved = state
            .file_save(
                "relay:alice",
                &workspace.id,
                pockymoe_runtime::file_documents::SaveDocument {
                    path: doc.path,
                    workspace_revision: doc.workspace_revision,
                    file_identity: doc.file_identity,
                    expected_hash: doc.content_hash.unwrap(),
                    content: "mine".into(),
                    draft_revision: 1,
                    operation_id: operation.clone(),
                    operation_created_at: chrono::Utc::now().timestamp_millis() as u64,
                },
            )
            .unwrap();
        assert_eq!(saved["status"], "saved");
        let path = format!(
            "/api/workspaces/{}/files/operations/{operation}",
            workspace.id
        );
        let own = forward_local(
            &state,
            json!({"method":"GET","path":path,"headers":{"x-rcd-file-actor":"alice"}}),
            None,
        )
        .await;
        assert_eq!(own["statusCode"], 200);
        let forged=forward_local(&state,json!({"method":"GET","path":path,"fileActor":"alice","headers":{"x-rcd-file-actor":"bob"}}),None).await;
        assert_eq!(forged["statusCode"], 410);
        let unbound = forward_local(
            &state,
            json!({"method":"GET","path":path,"fileActor":"alice"}),
            None,
        )
        .await;
        assert_eq!(unbound["statusCode"], 403);
    }

    #[tokio::test]
    async fn forged_forward_header_is_denied_but_tunnel_dispatch_is_authorized() {
        let (_dir, state) = state_with_relay_url("http://localhost:8788");
        let response = crate::http::router(state.clone())
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/workspaces")
                    .header("x-pockymoe-relay-forwarded", "1")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        let forwarded = forward_local(
            &state,
            json!({"method":"GET","path":"/api/workspaces"}),
            None,
        )
        .await;
        assert_eq!(forwarded["statusCode"], 200);
    }

    #[tokio::test]
    async fn half_open_tunnel_reconnects_automatically_with_the_same_supervisor() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_url = format!("ws://{}", listener.local_addr().unwrap());
        let (_directory, state) = state_with_relay_url(&relay_url);
        // The production silence limit is 15 seconds; the same reconnect path
        // runs with a shorter one.
        let timers = RelayTimers {
            receive_timeout: Duration::from_millis(500),
            ..RelayTimers::PRODUCTION
        };
        let mut app = HttpApp::new(state.clone(), 0).unwrap();
        let requests = app.track_requests();
        let tunnel = tokio::spawn(run_with_app(app, timers));
        let (tcp, _) = listener.accept().await.unwrap();
        let _silent = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let silent_since = tokio::time::Instant::now();
        // TCP remains open and writable. No return frames reach the supervisor.
        let (tcp, _) = tokio::time::timeout(
            timers.receive_timeout + Duration::from_secs(2),
            listener.accept(),
        )
        .await
        .expect("reconnect without user intervention or process restart")
        .unwrap();
        assert!(
            silent_since.elapsed() >= timers.receive_timeout,
            "a quiet relay is given its full silence limit"
        );
        let mut replacement = tokio_tungstenite::accept_async(tcp).await.unwrap();
        assert!(!state
            .relay_connected
            .load(std::sync::atomic::Ordering::SeqCst));
        replacement
            .send(Message::Text(
                json!({"type":"relay.connected"}).to_string().into(),
            ))
            .await
            .unwrap();
        replacement.send(Message::Text(json!({
            "type":"relay.request", "requestId":"health", "payload":{"method":"GET","path":"/healthz"}
        }).to_string().into())).await.unwrap();
        let response = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(Ok(message)) = replacement.next().await {
                if let Message::Text(text) = message {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == "relay.response" {
                        return value;
                    }
                }
            }
            panic!("replacement tunnel closed");
        })
        .await
        .unwrap();
        assert_eq!(response["requestId"], "health");
        assert_eq!(response["payload"]["statusCode"], 200);
        let body: Value =
            serde_json::from_str(response["payload"]["body"].as_str().unwrap()).unwrap();
        assert_eq!(body["processId"], std::process::id());
        assert_eq!(body["relayConnected"], true);
        assert_eq!(requests.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(state.source_control_worker_metrics().starts, 1);
        assert!(!tunnel.is_finished());
        tunnel.abort();
        let _ = tunnel.await;
        assert!(!state
            .relay_connected
            .load(std::sync::atomic::Ordering::SeqCst));
    }
}

#[cfg(test)]
mod owner_channel_tests {
    use super::*;
    use crate::owner_trust::tests::{decoded, encrypted, live_owner};
    #[tokio::test]
    async fn relay_org_state_revocation_closes_a_project_members_channels() {
        use crate::projects::tests as project;
        use pockymoe_protocol::org::{ProjectRole, RevocationKind};
        let env = project::env().await;
        let state = env.state.clone();
        let chain = project::chain_records();
        let attachment = project::attachment_with(|_| {});
        assert_eq!(
            project::attach(&env, &attachment, &chain, false).await.0,
            200
        );
        let membership = project::membership(
            "member",
            ProjectRole::Contributor,
            "admin2",
            3,
            1_760_000_003_000,
        );
        let (certificate, browser) = project::member_browser("member");
        assert_eq!(
            project::register(&env, &certificate, &[membership]).await.0,
            200
        );
        let member = project::principal("member", &certificate);
        let (r, key, aad) = crate::owner_trust::tests::encrypted_with_key(
            &state,
            "POST",
            "/api/threads/in-project/transport/session",
            Value::Null,
            Some(&member),
            &browser,
        );
        let (status, body) = decoded(forward_local(&state, r, None).await, &key, &aad);
        assert_eq!(status, 200, "{body}");
        let channel = crate::secure_transport::transport(&state)
            .unwrap()
            .session(body["channelId"].as_str().unwrap())
            .unwrap();
        assert_eq!(
            channel.principal.as_ref().unwrap().actor(),
            "grantee:user-member"
        );
        assert!(channel_authorized(&state, Some(&channel)));
        let (outgoing, mut output) = mpsc::channel();
        let mut clients = HashMap::new();
        connect_relay_client(
            state.clone(),
            &mut clients,
            &outgoing,
            "member".into(),
            Some(channel.id()),
        );
        assert!(clients.contains_key("member"));
        // Known state changes nothing.
        handle_relay_message(
            state.clone(),
            &mut clients,
            &outgoing,
            json!({"type":"relay.org-state","rosters":chain}),
        );
        assert!(clients.contains_key("member") && channel.alive());
        let removal = project::revocation(
            RevocationKind::Membership,
            &project::membership_subject("member"),
            1_760_000_006_000,
            "admin2",
            3,
        );
        handle_relay_message(
            state.clone(),
            &mut clients,
            &outgoing,
            json!({"type":"relay.org-state","revocations":[removal]}),
        );
        assert!(!clients.contains_key("member"));
        assert!(!channel.alive());
        assert!(!channel_authorized(&state, Some(&channel)));
        let mut closed = false;
        while let Ok(Some(value)) =
            tokio::time::timeout(Duration::from_millis(10), output.recv()).await
        {
            closed |= value["type"] == "relay.client.close" && value["clientId"] == "member";
        }
        assert!(closed);
    }
    #[tokio::test]
    async fn relay_device_revocation_drops_peer_registrations_on_every_bound_device() {
        use crate::owner_trust::{
            self,
            tests::{bound_peer, device_revocation, vectors},
        };
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};

        let (_first_dir, first) = super::tests::state_with_relay_url("http://127.0.0.1:1");
        let (_second_dir, second) = super::tests::state_with_relay_url("http://127.0.0.1:1");
        let v = vectors();
        let certificate = v["deviceCertificate"]["certificate"].clone();
        let peer = &v["peerSignature"];
        let device = peer["callerDeviceId"].as_str().unwrap();
        let caller = crate::auth::PeerCaller {
            device_id: device.into(),
            device_name: "Peer".into(),
            user_id: "owner".into(),
            shared_control: None,
        };
        let headers = json!({"headers":{"x-rcd-peer-device":device,"x-rcd-peer-signature":peer["signature"]}});
        let aad = peer["aad"].as_str().unwrap();
        let sealed = B64.decode(peer["sealed"].as_str().unwrap()).unwrap();
        let revocation = device_revocation(device);
        for (state, id) in [(first, "first"), (second, "second")] {
            bound_peer(&state, id);
            state.set_peer_access(true).unwrap();
            let (request, key, request_aad) = encrypted(
                &state,
                "POST",
                "/api/peer/transport/certificate",
                certificate.clone(),
                None,
            );
            assert_eq!(
                decoded(
                    forward_local(&state, request, Some(caller.clone())).await,
                    &key,
                    &request_aad
                )
                .0,
                200
            );
            let principal =
                owner_trust::authorize_peer(&state, &caller, &headers, aad, &sealed).unwrap();
            let (outgoing, _output) = mpsc::channel();
            handle_relay_message(
                state.clone(),
                &mut HashMap::new(),
                &outgoing,
                json!({"type":"relay.revocations","revocations":[revocation]}),
            );
            assert!(owner_trust::device_revoked(&state, device).unwrap());
            assert!(!principal.valid(&state, device));
            assert!(owner_trust::authorize_peer(&state, &caller, &headers, aad, &sealed).is_err());
            assert_eq!(
                state
                    .db
                    .with(|c| Ok(c.query_row(
                        "SELECT count(*) FROM peer_certificates",
                        [],
                        |r| r.get::<_, i64>(0)
                    )?))
                    .unwrap(),
                0
            );
            let (request, key, request_aad) = encrypted(
                &state,
                "POST",
                "/api/peer/transport/certificate",
                certificate.clone(),
                None,
            );
            let (status, body) = decoded(
                forward_local(&state, request, Some(caller.clone())).await,
                &key,
                &request_aad,
            );
            assert_eq!(status, 401);
            assert_eq!(body["code"], "peer_certificate_required");
        }
    }
    #[tokio::test]
    async fn grantee_open_channels_recheck_deletion_expiry_and_scope_changes() {
        for mutation in ["delete", "expire", "scope"] {
            let (_dir, state, owner, mut grant, _registration, key, p) =
                crate::grants::tests::fixture().await;
            let path = "/api/threads/root/transport/session";
            let (r, response_key, aad) = crate::owner_trust::tests::encrypted_with_key(
                &state,
                "POST",
                path,
                Value::Null,
                Some(&p),
                &key,
            );
            let (status, body) = decoded(forward_local(&state, r, None).await, &response_key, &aad);
            assert_eq!(status, 200);
            let transport = crate::secure_transport::transport(&state).unwrap();
            let channel = transport
                .session(body["channelId"].as_str().unwrap())
                .unwrap();
            assert_eq!(
                channel.principal.as_ref().unwrap().actor(),
                "grantee:recipient"
            );
            assert!(channel_authorized(&state, Some(&channel)));
            let (outgoing, mut output) = mpsc::channel();
            let mut clients = HashMap::new();
            connect_relay_client(
                state.clone(),
                &mut clients,
                &outgoing,
                "grantee".into(),
                Some(channel.id()),
            );
            let connected = tokio::time::timeout(Duration::from_secs(1), output.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(connected["type"], "relay.server.message");
            match mutation {
                "delete" => {
                    let (r, k, aad) = encrypted(
                        &state,
                        "DELETE",
                        &format!("/api/transport/grants/{}", grant.grant_id),
                        Value::Null,
                        Some(&owner),
                    );
                    assert_eq!(
                        decoded(forward_local(&state, r, None).await, &k, &aad).0,
                        200
                    );
                }
                "expire" => {
                    grant.expires_at = Some(crate::owner_trust::now() - 1);
                    state
                        .db
                        .with(|c| {
                            c.execute(
                                "UPDATE device_grants SET grant_json=?1 WHERE grant_id=?2",
                                rusqlite::params![serde_json::to_string(&grant)?, grant.grant_id],
                            )?;
                            Ok(())
                        })
                        .unwrap();
                }
                _ => {
                    grant.thread_id = Some("other".into());
                    state
                        .db
                        .with(|c| {
                            c.execute(
                                "UPDATE device_grants SET grant_json=?1 WHERE grant_id=?2",
                                rusqlite::params![serde_json::to_string(&grant)?, grant.grant_id],
                            )?;
                            Ok(())
                        })
                        .unwrap();
                }
            }
            assert!(!channel_authorized(&state, Some(&channel)), "{mutation}");
            let closed = tokio::time::timeout(Duration::from_secs(6), output.recv())
                .await
                .unwrap()
                .expect("idle channel closed");
            assert_eq!(closed["type"], "relay.client.close", "{mutation}");
        }
    }
    #[tokio::test]
    async fn strict_channels_inherit_owner_principal_and_reject_legacy_or_revoked_channels() {
        let (_dir, state) = super::tests::state_with_relay_url("http://127.0.0.1:1");
        let (outgoing, mut output) = mpsc::channel();
        let mut clients = HashMap::new();
        connect_relay_client(
            state.clone(),
            &mut clients,
            &outgoing,
            "legacy".into(),
            None,
        );
        assert!(clients.contains_key("legacy"));
        let (r, key, aad) = encrypted(&state, "POST", "/api/transport/session", Value::Null, None);
        let (status, body) = decoded(forward_local(&state, r, None).await, &key, &aad);
        assert_eq!(status, 200);
        let unsigned_id = body["channelId"].as_str().unwrap();
        let transport = crate::secure_transport::transport(&state).unwrap();
        assert!(transport.session(unsigned_id).unwrap().principal.is_none());
        let owner = live_owner(&state);
        assert!(!channel_authorized(&state, None));
        connect_relay_client(state.clone(), &mut clients, &outgoing, "plain".into(), None);
        assert!(!clients.contains_key("plain"));
        connect_relay_client(
            state.clone(),
            &mut clients,
            &outgoing,
            "unsigned".into(),
            Some(unsigned_id),
        );
        assert!(!clients.contains_key("unsigned"));
        let (r, key, aad) = encrypted(
            &state,
            "POST",
            "/api/transport/session",
            Value::Null,
            Some(&owner),
        );
        let (status, body) = decoded(forward_local(&state, r, None).await, &key, &aad);
        assert_eq!(status, 200);
        let signed_id = body["channelId"].as_str().unwrap();
        let channel = transport.session(signed_id).unwrap();
        assert_eq!(channel.principal.as_ref().unwrap().actor(), owner.actor());
        connect_relay_client(
            state.clone(),
            &mut clients,
            &outgoing,
            "signed".into(),
            Some(signed_id),
        );
        assert!(clients.contains_key("signed"));
        let (request, key, aad) = encrypted(
            &state,
            "POST",
            "/api/port-mappings",
            json!({"port":3009}),
            Some(&owner),
        );
        assert_eq!(
            decoded(forward_local(&state, request, None).await, &key, &aad).0,
            200
        );
        assert_eq!(crate::ports::snapshot(&state).len(), 1);
        let mut invalid = crate::owner_trust::tests::browser_revocation(&owner);
        invalid.kind = "device".into();
        handle_relay_message(
            state.clone(),
            &mut clients,
            &outgoing,
            json!({"type":"relay.revocations","revocations":[invalid]}),
        );
        assert!(channel.alive());
        assert!(clients.contains_key("signed"));
        // Even a legacy client connected before binding cannot send plaintext input.
        handle_relay_message(
            state.clone(),
            &mut clients,
            &outgoing,
            json!({"type":"relay.client.message","clientId":"legacy","payload":{"type":"shell.input","shellId":"unused","data":"x"}}),
        );
        assert!(!clients.contains_key("legacy"));
        handle_relay_message(
            state.clone(),
            &mut clients,
            &outgoing,
            json!({"type":"relay.revocations","revocations":[{"malformed":true},crate::owner_trust::tests::browser_revocation(&owner)]}),
        );
        assert!(!channel.alive());
        assert!(!clients.contains_key("signed"));
        assert!(crate::ports::snapshot(&state).is_empty());
        assert!(!channel_authorized(&state, Some(&channel)));
        handle_relay_message(
            state.clone(),
            &mut clients,
            &outgoing,
            json!({"type":"relay.client.message","clientId":"signed","payload":{}}),
        );
        assert!(!clients.contains_key("signed"));
        let mut closes = Vec::new();
        while let Ok(Some(value)) =
            tokio::time::timeout(Duration::from_millis(10), output.recv()).await
        {
            if value["type"] == "relay.client.close" {
                closes.push(value["clientId"].as_str().unwrap().to_owned());
            }
        }
        for id in ["plain", "unsigned", "legacy", "signed"] {
            assert!(closes.iter().any(|closed| closed == id));
        }
    }
}

#[cfg(test)]
mod pause_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_busy_process_is_not_a_suspend() {
        // Three minutes without a tick, both clocks moving: busy, not asleep.
        let wall = SystemTime::now();
        let mono = Instant::now();
        let later = Duration::from_secs(185);
        assert!(!resumed_after_pause(
            (wall, mono),
            (wall + later, mono + later)
        ));
    }

    #[test]
    fn a_sleep_the_monotonic_clock_skipped_is_a_suspend() {
        let wall = SystemTime::now();
        let mono = Instant::now();
        assert!(resumed_after_pause(
            (wall, mono),
            (wall + Duration::from_secs(600), mono + RELAY_TICK_INTERVAL)
        ));
        // A short gap or a wall clock set back is not.
        assert!(!resumed_after_pause(
            (wall, mono),
            (wall + Duration::from_secs(10), mono + RELAY_TICK_INTERVAL)
        ));
        assert!(!resumed_after_pause(
            (wall, mono),
            (wall - Duration::from_secs(600), mono + RELAY_TICK_INTERVAL)
        ));
    }
}
