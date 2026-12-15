//! Whether a device is online, from the relay's own view of its tunnel.
//!
//! A device's tunnel sends a WebSocket ping every 3 seconds, besides its other
//! frames. The relay counts a device as online while its tunnel is connected and
//! a frame arrived on it within [`FRESH_FOR`]. Reading presence (the presence
//! route, `/relay/portal`, `/relay/devices`) therefore never reaches the device,
//! and a sleeping device reads offline after [`FRESH_FOR`] instead of after the
//! 90-second tunnel timeout. No periodic probe is needed to keep this fresh.
//!
//! A browser that goes to a device may ask for one real check (`?probe=1`): the
//! relay forwards `/healthz` once, lets concurrent askers share that check, runs
//! at most one per device every [`PROBE_INTERVAL`] (a caller inside the interval
//! gets the cached answer), and keeps a failed answer for [`FAILED_FOR`] on that
//! connection, so the cached reads that follow agree with it. A successful check
//! or a new connection clears it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::watch;
use uuid::Uuid;

use super::{AppState, DeviceForwardError, DeviceSocket};

/// A tunnel without a frame for this long reads offline: five missed pings,
/// the same window in which the device itself gives up on a silent relay.
pub(super) const FRESH_FOR: Duration = Duration::from_secs(15);
/// At most one real check per device this often, whoever asks.
pub(super) const PROBE_INTERVAL: Duration = Duration::from_secs(10);
/// How long one check waits for the device's `/healthz`.
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a failed check keeps its connection offline in the cached view.
pub(super) const FAILED_FOR: Duration = Duration::from_secs(60);

fn lock<T>(mutex: &StdMutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Default)]
pub(super) struct Presence {
    /// The frame clock of each device's current tunnel connection.
    tunnels: StdMutex<HashMap<String, Tunnel>>,
    probes: StdMutex<HashMap<String, Probe>>,
}

struct Tunnel {
    connection_id: Uuid,
    last_frame: Arc<FrameClock>,
}

/// When the relay last received any frame (text, ping, pong) on one tunnel
/// connection. The socket loop keeps its own handle, so a frame costs one
/// uncontended lock instead of the socket map's write lock.
pub(super) struct FrameClock(StdMutex<Instant>);

impl FrameClock {
    fn new() -> Self {
        Self(StdMutex::new(Instant::now()))
    }

    pub(super) fn touch(&self) {
        *lock(&self.0) = Instant::now();
    }

    fn age(&self) -> Duration {
        lock(&self.0).elapsed()
    }
}

#[derive(Default)]
struct Probe {
    started: Option<Instant>,
    running: Option<watch::Receiver<Option<Outcome>>>,
    /// A check on this connection found the device unreachable, at this time.
    failed: Option<(Uuid, Instant)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Reachable,
    Unreachable,
    /// The relay had no room to ask (too many requests in flight).
    Unknown,
}

impl Presence {
    /// Starts the frame clock of a tunnel connection that was just registered;
    /// its socket loop touches the clock on every frame it receives.
    pub(super) fn connected(&self, device_id: &str, connection_id: Uuid) -> Arc<FrameClock> {
        let last_frame = Arc::new(FrameClock::new());
        lock(&self.tunnels).insert(
            device_id.to_string(),
            Tunnel {
                connection_id,
                last_frame: last_frame.clone(),
            },
        );
        last_frame
    }

    /// Forgets the clock of a connection that ended, unless a newer one replaced it.
    pub(super) fn disconnected(&self, device_id: &str, connection_id: Uuid) {
        let mut tunnels = lock(&self.tunnels);
        if tunnels
            .get(device_id)
            .is_some_and(|tunnel| tunnel.connection_id == connection_id)
        {
            tunnels.remove(device_id);
        }
    }

    /// The cached answer: a connected tunnel that sent a frame within
    /// [`FRESH_FOR`] and that no recent check found unreachable. A socket the
    /// relay registered without a clock (tests) counts as fresh.
    pub(super) fn online(&self, sockets: &HashMap<String, DeviceSocket>, device_id: &str) -> bool {
        let Some(socket) = sockets.get(device_id) else {
            return false;
        };
        let silent = lock(&self.tunnels).get(device_id).is_some_and(|tunnel| {
            tunnel.connection_id == socket.connection_id && tunnel.last_frame.age() > FRESH_FOR
        });
        if silent {
            return false;
        }
        !lock(&self.probes)
            .get(device_id)
            .and_then(|probe| probe.failed)
            .is_some_and(|(connection_id, at)| {
                connection_id == socket.connection_id && at.elapsed() < FAILED_FOR
            })
    }
}

/// One real check of a device a browser went to; see the module docs. `None`
/// when no check ran for this caller (rate limited, offline, or no room), so
/// the caller answers from the cache instead.
pub(super) async fn probe(state: &Arc<AppState>, device_id: &str) -> Option<bool> {
    let connection_id = state.sockets.read().await.get(device_id)?.connection_id;
    let mut waiting = {
        let mut probes = lock(&state.presence.probes);
        let now = Instant::now();
        // Only a running check, the rate limit or a held failure needs an entry.
        probes.retain(|_, probe| {
            probe.running.is_some()
                || probe
                    .started
                    .is_some_and(|at| now.duration_since(at) < PROBE_INTERVAL)
                || probe
                    .failed
                    .is_some_and(|(_, at)| now.duration_since(at) < FAILED_FOR)
        });
        let probe = probes.entry(device_id.to_string()).or_default();
        match &probe.running {
            Some(running) => running.clone(),
            None if probe
                .started
                .is_some_and(|at| now.duration_since(at) < PROBE_INTERVAL) =>
            {
                return None;
            }
            None => {
                let (done, running) = watch::channel(None);
                probe.started = Some(now);
                probe.running = Some(running.clone());
                // Detached: a browser that stops waiting does not cancel the
                // check the others share, and its entry is always settled.
                tokio::spawn(check(
                    state.clone(),
                    device_id.to_string(),
                    connection_id,
                    done,
                ));
                running
            }
        }
    };
    let outcome = waiting
        .wait_for(Option::is_some)
        .await
        .ok()
        .and_then(|outcome| *outcome);
    match outcome {
        Some(Outcome::Reachable) => Some(true),
        Some(Outcome::Unreachable) => Some(false),
        Some(Outcome::Unknown) | None => None,
    }
}

async fn check(
    state: Arc<AppState>,
    device_id: String,
    connection_id: Uuid,
    done: watch::Sender<Option<Outcome>>,
) {
    let request = json!({ "method": "GET", "path": "/healthz", "headers": {}, "body": null });
    let outcome = match super::forward_device_payload_with_timeout(
        state.clone(),
        device_id.clone(),
        request,
        None,
        PROBE_TIMEOUT,
    )
    .await
    {
        // Any answer, even the device's own "busy", shows that its tunnel and
        // request loop work.
        Ok(_) => Outcome::Reachable,
        Err(DeviceForwardError::Offline | DeviceForwardError::Timeout) => Outcome::Unreachable,
        Err(DeviceForwardError::Busy) => Outcome::Unknown,
    };
    if let Some(probe) = lock(&state.presence.probes).get_mut(&device_id) {
        probe.running = None;
        match outcome {
            Outcome::Reachable => probe.failed = None,
            Outcome::Unreachable => probe.failed = Some((connection_id, Instant::now())),
            Outcome::Unknown => {}
        }
    }
    let _ = done.send(Some(outcome));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::test_app_state;
    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode};
    use serde_json::Value;

    struct Fixture {
        state: Arc<AppState>,
        data_dir: std::path::PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.data_dir);
        }
    }

    async fn fixture(name: &str) -> Fixture {
        let (state, data_dir) = test_app_state(name);
        {
            let conn = state.store.conn.lock().await;
            for user in ["owner", "stranger"] {
                conn.execute(
                    "INSERT INTO relay_users (id,email,username,role,enabled,created_at,password_salt,password_hash)
                     VALUES (?1,?2,?1,'user',1,'now','salt','hash')",
                    rusqlite::params![user, format!("{user}@example.test")],
                )
                .unwrap();
            }
            conn.execute(
                "INSERT INTO relay_devices (id,owner_user_id,name,token_hash,token_preview,created_at)
                 VALUES ('device','owner','Test device','hash','test','now')",
                [],
            )
            .unwrap();
        }
        Fixture { state, data_dir }
    }

    async fn headers(state: &AppState, user: &str) -> HeaderMap {
        let conn = state.store.conn.lock().await;
        let token = crate::create_session(&conn, &state.store.session_secret, user).unwrap();
        crate::account::mark_session(&conn, &token, crate::account::FULL).unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
        headers
    }

    /// A registered tunnel: its connection, its frame clock and the queue the
    /// relay writes to it.
    async fn connect(
        state: &AppState,
    ) -> (Uuid, Arc<FrameClock>, crate::socket_queue::TestReceiver) {
        let (tx, rx) = crate::socket_queue::test_channel(16);
        let connection_id = Uuid::new_v4();
        state.sockets.write().await.insert(
            "device".into(),
            DeviceSocket {
                tx,
                connection_id,
                connected_at: "now".into(),
                last_seen_at: "now".into(),
                clock_skew_ms: None,
            },
        );
        let clock = state.presence.connected("device", connection_id);
        (connection_id, clock, rx)
    }

    fn backdate(clock: &FrameClock, by: Duration) {
        *lock(&clock.0) = Instant::now().checked_sub(by).unwrap();
    }

    async fn ask(state: &Arc<AppState>, headers: &HeaderMap, probe: bool) -> (StatusCode, Value) {
        let response = crate::device_presence(
            Path("device".into()),
            headers.clone(),
            Query(crate::PresenceQuery {
                auth: Default::default(),
                thread_id: None,
                workspace_id: None,
                probe: probe.then(|| "1".into()),
            }),
            State(state.clone()),
        )
        .await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// Takes the next `/healthz` the relay sent to the tunnel and answers it,
    /// or (with `None`) lets the device vanish before it answers.
    async fn reply(
        state: &AppState,
        rx: &mut crate::socket_queue::TestReceiver,
        answer: Option<Value>,
    ) {
        let frame: Value = serde_json::from_str(
            &tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .expect("a healthz request")
                .unwrap(),
        )
        .unwrap();
        assert_eq!(frame["payload"]["path"], "/healthz");
        let pending = state
            .pending
            .lock()
            .unwrap()
            .remove(frame["requestId"].as_str().unwrap())
            .unwrap();
        if let Some(answer) = answer {
            pending.tx.send(answer).unwrap();
        }
    }

    #[tokio::test]
    async fn cached_presence_follows_the_tunnel_and_its_last_frame_without_asking_the_device() {
        let f = fixture("presence-cached").await;
        let owner = headers(&f.state, "owner").await;
        let offline = json!({"connected": false, "probed": false});
        assert_eq!(ask(&f.state, &owner, false).await.1, offline);
        // Nothing to probe without a tunnel.
        assert_eq!(ask(&f.state, &owner, true).await.1, offline);
        let (_, clock, mut rx) = connect(&f.state).await;
        let online = json!({"connected": true, "probed": false});
        assert_eq!(ask(&f.state, &owner, false).await.1, online);
        // A tunnel that went silent (a sleeping laptop) reads offline long
        // before the relay drops it.
        backdate(&clock, FRESH_FOR + Duration::from_secs(1));
        assert_eq!(ask(&f.state, &owner, false).await.1, offline);
        assert_eq!(
            crate::list_user_devices(&f.state, "owner").await[0]["connected"],
            false
        );
        // Any frame, a ping included, makes it fresh again.
        clock.touch();
        assert_eq!(ask(&f.state, &owner, false).await.1, online);
        assert_eq!(
            crate::list_user_devices(&f.state, "owner").await[0]["connected"],
            true
        );
        assert!(
            rx.try_recv().is_err(),
            "a cached read must not reach the device"
        );
    }

    #[tokio::test]
    async fn a_forced_probe_is_shared_rate_limited_and_updates_the_cache() {
        let f = fixture("presence-probe").await;
        let owner = headers(&f.state, "owner").await;
        let (connection_id, _clock, mut rx) = connect(&f.state).await;
        // Two browsers ask at once: one /healthz reaches the device.
        let asks = [(); 2].map(|_| {
            let (state, owner) = (f.state.clone(), owner.clone());
            tokio::spawn(async move { ask(&state, &owner, true).await.1 })
        });
        // Even a busy answer from the device shows it is reachable.
        reply(
            &f.state,
            &mut rx,
            Some(json!({"statusCode": 429, "body": "{}"})),
        )
        .await;
        for task in asks {
            assert_eq!(
                task.await.unwrap(),
                json!({"connected": true, "probed": true})
            );
        }
        assert!(rx.try_recv().is_err(), "concurrent probes share one check");
        // Within the interval a forced probe answers from the cache.
        assert_eq!(
            ask(&f.state, &owner, true).await.1,
            json!({"connected": true, "probed": false})
        );
        assert!(rx.try_recv().is_err());

        // After the interval the next probe asks again. A device that does not
        // answer reads offline, and the cached reads that follow agree.
        lock(&f.state.presence.probes)
            .get_mut("device")
            .unwrap()
            .started = Instant::now().checked_sub(PROBE_INTERVAL);
        let unanswered = tokio::spawn({
            let (state, owner) = (f.state.clone(), owner.clone());
            async move { ask(&state, &owner, true).await.1 }
        });
        reply(&f.state, &mut rx, None).await;
        assert_eq!(
            unanswered.await.unwrap(),
            json!({"connected": false, "probed": true})
        );
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], false);
        assert!(
            !crate::list_user_devices(&f.state, "owner").await[0]["connected"]
                .as_bool()
                .unwrap()
        );

        // A new connection is new evidence: the old failure no longer applies.
        let (replaced, _clock, _rx) = connect(&f.state).await;
        assert_ne!(replaced, connection_id);
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], true);
    }

    #[tokio::test]
    async fn a_failure_is_held_only_for_its_window_and_a_success_clears_it() {
        let f = fixture("presence-failure-window").await;
        let owner = headers(&f.state, "owner").await;
        let (connection_id, _clock, mut rx) = connect(&f.state).await;
        let fail = |at: Instant| {
            lock(&f.state.presence.probes).insert(
                "device".into(),
                Probe {
                    started: Instant::now().checked_sub(PROBE_INTERVAL),
                    running: None,
                    failed: Some((connection_id, at)),
                },
            );
        };
        fail(Instant::now());
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], false);
        // The held failure expires on its own.
        fail(Instant::now().checked_sub(FAILED_FOR).unwrap());
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], true);
        // Or a successful check clears it at once.
        fail(Instant::now());
        let probed = tokio::spawn({
            let (state, owner) = (f.state.clone(), owner.clone());
            async move { ask(&state, &owner, true).await.1 }
        });
        reply(
            &f.state,
            &mut rx,
            Some(json!({"statusCode": 200, "body": "{}"})),
        )
        .await;
        assert_eq!(
            probed.await.unwrap(),
            json!({"connected": true, "probed": true})
        );
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], true);
    }

    #[tokio::test]
    async fn every_tunnel_frame_keeps_the_device_fresh() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::{connect_async, tungstenite::Message};
        let f = fixture("presence-frames").await;
        let owner = headers(&f.state, "owner").await;
        let app_state = f.state.clone();
        let app = axum::Router::new().route(
            "/tunnel",
            axum::routing::get(move |ws: axum::extract::WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| {
                    crate::handle_supervisor_with_timeout(
                        socket,
                        app_state,
                        "device".into(),
                        Duration::from_secs(90),
                    )
                })
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (mut socket, _) = connect_async(format!("ws://{address}/tunnel"))
            .await
            .unwrap();
        // relay.connected and the initial revocation list
        socket.next().await.unwrap().unwrap();
        socket.next().await.unwrap().unwrap();
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], true);
        let clock = lock(&f.state.presence.tunnels)["device"].last_frame.clone();
        backdate(&clock, FRESH_FOR + Duration::from_secs(1));
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], false);
        // A plain WebSocket ping, the device's 3-second keepalive, is enough.
        socket.send(Message::Ping(Vec::new().into())).await.unwrap();
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            Message::Pong(_)
        ));
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], true);
        socket.close(None).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while lock(&f.state.presence.tunnels).contains_key("device") {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the ended connection forgets its clock");
        assert_eq!(ask(&f.state, &owner, false).await.1["connected"], false);
        server.abort();
    }

    #[tokio::test]
    async fn presence_and_its_probe_keep_the_route_authorization() {
        let f = fixture("presence-authorization").await;
        let (_, _clock, mut rx) = connect(&f.state).await;
        let stranger = headers(&f.state, "stranger").await;
        for probe in [false, true] {
            assert_eq!(
                ask(&f.state, &stranger, probe).await.0,
                StatusCode::UNAUTHORIZED
            );
        }
        assert!(rx.try_recv().is_err());
        assert!(lock(&f.state.presence.probes).is_empty());
    }
}
