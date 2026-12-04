//! Device state frames (`relay.heartbeat`) and tunnel liveness
//! (docs/auth-and-connectivity-modes.md, "Device state frames"). Successful
//! durable snapshots are compared before taking the SQLite lock.
use super::*;
use device_clock::DeviceClock;

/// A device frame of any kind refreshes the device's liveness timestamps
/// (`last_seen_at`, the snapshot cache's `last_seen`) at most this often.
pub(super) const LIVENESS_REFRESH: Duration = Duration::from_secs(5);
/// The first wait before asking a device to send state the relay could not
/// apply; it doubles while applying keeps failing.
const RESYNC_FIRST: Duration = Duration::from_secs(10);
const RESYNC_MAX: Duration = Duration::from_secs(30 * 60);

/// The durable snapshots last applied for a device, kept across reconnects so
/// an unchanged one takes no SQLite lock.
#[derive(Default)]
pub(super) struct Snapshots {
    /// When the device last sent a frame; entries of devices gone longer
    /// than 90 seconds may be dropped when the cache is full.
    last_seen: Option<std::time::Instant>,
    upstreams: Option<Value>,
    lineage: Option<Value>,
}

impl RelayStore {
    /// A frame from a device of any kind keeps its cache entry (`last_seen`).
    pub(super) async fn touch(&self, device: &str) {
        if let Some(snapshots) = self.heartbeats.lock().await.get_mut(device) {
            snapshots.last_seen = Some(std::time::Instant::now());
        }
    }

    /// Persists the durable fields of a `relay.heartbeat` frame and answers
    /// those it could not apply. A field the frame leaves out keeps its value;
    /// `threadActivity` from older devices is ignored (its only reader, the
    /// iOS Live Activity, was removed).
    pub(super) async fn persist_heartbeat(&self, device: &str, frame: &Value) -> Vec<&'static str> {
        let mut failed = Vec::new();
        let mut cache = self.heartbeats.lock().await;
        // Prune disconnected entries under pressure; never evict active devices.
        // A returning evicted device simply performs a cold write.
        if cache.len() >= 1024 && !cache.contains_key(device) {
            cache.retain(|_, s| {
                s.last_seen
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(90))
            });
        }
        let snapshots = cache.entry(device.to_owned()).or_default();
        snapshots.last_seen = Some(std::time::Instant::now());
        for (key, previous, persist) in [
            (
                "upstreamConnections",
                &mut snapshots.upstreams,
                upstream_catalog::replace as fn(&Connection, &str, &Value) -> Result<()>,
            ),
            (
                "threadLineage",
                &mut snapshots.lineage,
                thread_groups::replace,
            ),
        ] {
            let value = &frame[key];
            if !value.is_array() || previous.as_ref() == Some(value) {
                continue;
            }
            let conn = self.conn.lock().await;
            // The in-memory lineage follows the committed snapshot.
            let applied = persist(&conn, device, value).and_then(|()| match key {
                "threadLineage" => self.lineage.replace_json(device, value),
                _ => Ok(()),
            });
            match applied {
                Ok(()) => *previous = Some(value.clone()),
                Err(error) => {
                    tracing::warn!(%error, snapshot=key, "invalid device snapshot");
                    failed.push(key);
                }
            }
        }
        // Applied after a full lineage in the same frame. The cached snapshot
        // no longer describes the table, so the next full one is written.
        let changes = &frame["threadLineageChanges"];
        if changes.is_object() {
            let conn = self.conn.lock().await;
            match thread_groups::apply_changes(&conn, &self.lineage, device, changes) {
                Ok(()) => snapshots.lineage = None,
                Err(error) => {
                    tracing::warn!(%error, "invalid device lineage change");
                    failed.push("threadLineage");
                }
            }
        }
        failed
    }
}

/// What one tunnel connection has applied of its device's `relay.heartbeat`
/// frames, when it last refreshed the device's liveness, and what it learned
/// of the device's clock. A new connection starts empty: its device sends a
/// full snapshot first.
pub(super) struct TunnelState {
    capabilities_recorded: bool,
    /// The preview catalog is rebuilt only when the mappings change.
    ports: Option<(Value, Option<u64>)>,
    /// `relay_org_sandboxes.status_json` is written only when it changes.
    /// Reassigning a sandbox clears it and closes the tunnel, so the new
    /// connection writes it again.
    sandbox: Option<Value>,
    refresh: Duration,
    refreshed: std::time::Instant,
    /// Fields this connection could not apply, to ask the device for again.
    resync: std::collections::BTreeSet<&'static str>,
    resync_at: Option<std::time::Instant>,
    resync_wait: Duration,
    /// The device's clock, from the times its frames carry.
    clock: DeviceClock,
    /// The skew last written to the device's socket.
    skew: Option<i64>,
}

impl TunnelState {
    /// `refresh` bounds how often a frame refreshes liveness; it stays well
    /// under the tunnel's silence limit.
    pub(super) fn new(refresh: Duration) -> Self {
        Self {
            capabilities_recorded: false,
            ports: None,
            sandbox: None,
            refresh,
            refreshed: std::time::Instant::now(),
            resync: Default::default(),
            resync_at: None,
            resync_wait: RESYNC_FIRST,
            clock: DeviceClock::default(),
            skew: None,
        }
    }

    /// The device's clock as this connection has seen it.
    pub(super) fn clock(&self) -> &DeviceClock {
        &self.clock
    }

    /// Takes a clock sample from a frame stamped with the device's time and
    /// shows a changed skew on the device's socket (`clockSkewMs`).
    pub(super) async fn observe_clock(
        &mut self,
        state: &AppState,
        device: &str,
        connection: Uuid,
        frame: &Value,
    ) {
        self.clock.sample(frame);
        let skew = self.clock.skew_ms();
        if skew == self.skew {
            return;
        }
        if let Some(skew_ms) = skew.filter(|_| self.skew.is_none()) {
            tracing::info!(%device, skew_ms, "device clock is off; correcting its times");
        }
        self.skew = skew;
        if let Some(socket) = state
            .sockets
            .write()
            .await
            .get_mut(device)
            .filter(|socket| socket.connection_id == connection)
        {
            socket.clock_skew_ms = skew;
        }
    }

    /// Any frame from the device, a WebSocket ping included: the device is
    /// alive. Answers a `relay.heartbeat.resync` request once one is due.
    pub(super) async fn seen(
        &mut self,
        state: &AppState,
        device: &str,
        connection: Uuid,
    ) -> Option<String> {
        let now = std::time::Instant::now();
        if now.duration_since(self.refreshed) >= self.refresh {
            self.refreshed = now;
            state.store.touch(device).await;
            // Relay receipt time: a sleeping or clock-skewed device cannot
            // extend its own online lease.
            let timestamp = now_rfc3339();
            if let Some(socket) = state
                .sockets
                .write()
                .await
                .get_mut(device)
                .filter(|socket| socket.connection_id == connection)
            {
                socket.last_seen_at = timestamp;
            }
        }
        if self.resync.is_empty() || self.resync_at.is_none_or(|at| now < at) {
            return None;
        }
        self.resync_at = None;
        self.resync_wait = (self.resync_wait * 2).min(RESYNC_MAX);
        let fields = std::mem::take(&mut self.resync);
        Some(json!({"type":"relay.heartbeat.resync","fields":fields}).to_string())
    }

    /// Applies one `relay.heartbeat` frame from this connection's device.
    pub(super) async fn apply(
        &mut self,
        state: &AppState,
        device: &str,
        connection: Uuid,
        frame: &Value,
    ) {
        self.observe_clock(state, device, connection, frame).await;
        if !self.capabilities_recorded {
            self.capabilities_recorded = true;
            org_access::record_capabilities(state, device, &frame["capabilities"]).await;
        }
        let mut failed = state.store.persist_heartbeat(device, frame).await;
        let status = &frame["sandboxStatus"];
        if status.is_object() && self.sandbox.as_ref() != Some(status) {
            if sandboxes::record_status(state, device, status).await {
                self.sandbox = Some(status.clone());
            } else {
                failed.push("sandboxStatus");
            }
        }
        if frame["portMappings"].is_array() {
            let ports = (
                frame["portMappings"].clone(),
                frame["previewStreamLimit"].as_u64(),
            );
            if self.ports.as_ref() != Some(&ports) {
                preview::update(state, device, connection, &ports.0, ports.1);
                self.ports = Some(ports);
            }
        }
        if failed.is_empty() {
            if self.resync.is_empty() {
                self.resync_wait = RESYNC_FIRST;
            }
            return;
        }
        // Ask again later rather than at once: a frame that fails its checks
        // would fail the same way.
        self.resync.extend(failed);
        self.resync_at
            .get_or_insert_with(|| std::time::Instant::now() + self.resync_wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn activity_from_older_devices_is_ignored() {
        let (state, dir) = with_device("heartbeat-old-activity").await;
        state.store.conn.take_sample();
        // A row the removed Live Activity refused (ahead of the relay's
        // clock) no longer fails a frame or asks for a resync.
        let frame = json!({"threadActivity":[{"threadId":"bad","state":"running","since":"2999-01-01T00:00:00Z"}]});
        assert!(state
            .store
            .persist_heartbeat("device", &frame)
            .await
            .is_empty());
        assert_eq!(state.store.conn.take_sample().acquired, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn unchanged_heartbeat_never_takes_sqlite_lock() {
        let (state, dir) = crate::tests::test_app_state("heartbeat-cache");
        {
            let c = state.store.conn.lock().await;
            c.execute(
                "INSERT INTO relay_users VALUES ('u','u','u','user',1,NULL,'now','salt','hash')",
                [],
            )
            .unwrap();
            c.execute("INSERT INTO relay_devices VALUES ('device','u','device',NULL,'hash','preview','now')", []).unwrap();
        }
        // `threadActivity`, from an older device, is ignored.
        let frame = json!({"threadLineage":[{"id":Uuid::new_v4().to_string()}],"upstreamConnections":[],"threadActivity":[]});
        state.store.persist_heartbeat("device", &frame).await;
        state.store.conn.take_sample();
        let before = state.store.conn.lock().await.total_changes();
        state.store.conn.take_sample();
        for _ in 0..100 {
            state.store.persist_heartbeat("device", &frame).await;
        }
        assert_eq!(
            state.store.conn.take_sample().acquired,
            0,
            "no connection lock means no write transaction"
        );
        assert_eq!(state.store.conn.lock().await.total_changes(), before);
        // Missing fields preserve the last snapshot; an explicit empty list clears it.
        state.store.persist_heartbeat("device", &json!({})).await;
        state
            .store
            .persist_heartbeat("device", &json!({"threadLineage":[]}))
            .await;
        assert_eq!(state.store.conn.take_sample().acquired, 2); // inspection + changed lineage
        std::fs::remove_dir_all(dir).unwrap();
    }

    async fn with_device(name: &str) -> (Arc<AppState>, PathBuf) {
        let (state, dir) = crate::tests::test_app_state(name);
        {
            let c = state.store.conn.lock().await;
            c.execute(
                "INSERT INTO relay_users VALUES ('u','u','u','user',1,NULL,'now','salt','hash')",
                [],
            )
            .unwrap();
            c.execute("INSERT INTO relay_devices VALUES ('device','u','device',NULL,'hash','preview','now')", []).unwrap();
        }
        (state, dir)
    }

    async fn lineage(state: &AppState) -> Vec<(String, Option<String>)> {
        let c = state.store.conn.lock().await;
        let mut stmt = c
            .prepare("SELECT thread_id,parent_thread_id FROM relay_thread_lineage WHERE device_id='device' ORDER BY thread_id")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows
    }

    #[tokio::test]
    async fn lineage_increments_apply_between_full_snapshots() {
        let (state, dir) = with_device("heartbeat-lineage-changes").await;
        let mut ids = [(); 3].map(|_| Uuid::new_v4().to_string());
        ids.sort();
        let [a, b, c] = ids;
        let full = json!({"threadLineage":[{"id":a},{"id":b}]});
        assert!(state
            .store
            .persist_heartbeat("device", &full)
            .await
            .is_empty());
        let changes =
            json!({"threadLineageChanges":{"upsert":[{"id":c,"parentThreadId":a}],"remove":[b]}});
        assert!(state
            .store
            .persist_heartbeat("device", &changes)
            .await
            .is_empty());
        assert_eq!(
            lineage(&state).await,
            [(a.clone(), None), (c.clone(), Some(a.clone()))]
        );
        // The same full snapshot as before the increment is written again:
        // the table no longer holds it.
        assert!(state
            .store
            .persist_heartbeat("device", &full)
            .await
            .is_empty());
        assert_eq!(
            lineage(&state).await,
            [(a.clone(), None), (b.clone(), None)]
        );
        // A change that fails its checks leaves the table and names the field
        // to ask the device for again.
        let bad = json!({"threadLineageChanges":{"upsert":[{"id":"bad"}],"remove":[a]}});
        assert_eq!(
            state.store.persist_heartbeat("device", &bad).await,
            ["threadLineage"]
        );
        assert_eq!(lineage(&state).await, [(a, None), (b, None)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn tunnel_state_applies_only_changes_and_asks_again_for_what_failed() {
        let (state, dir) = with_device("heartbeat-tunnel-state").await;
        let connection = Uuid::new_v4();
        let mut tunnel = TunnelState::new(Duration::from_secs(3600));
        let mapping = "0123456789abcdef0123456789abcdef";
        let ports = json!({"portMappings":[{"id":mapping,"port":3000}],"previewStreamLimit":128,"sandboxStatus":{"enrolled":true}});
        tunnel.apply(&state, "device", connection, &ports).await;
        assert_eq!(preview::mapping_stream_limit(&state, mapping), Some(128));
        // The same mappings and status again: no catalog rebuild, no SQLite.
        preview::disconnected(&state, "device", connection);
        state.store.conn.take_sample();
        tunnel.apply(&state, "device", connection, &ports).await;
        assert_eq!(preview::mapping_stream_limit(&state, mapping), None);
        assert_eq!(state.store.conn.take_sample().acquired, 0);
        // A changed limit rebuilds it.
        let mut changed = ports.clone();
        changed["previewStreamLimit"] = json!(64);
        tunnel.apply(&state, "device", connection, &changed).await;
        assert_eq!(preview::mapping_stream_limit(&state, mapping), Some(64));
        // A rejected snapshot is asked for again, once the wait has passed.
        let bad = json!({"upstreamConnections":[{"id":"bad"}]});
        tunnel.apply(&state, "device", connection, &bad).await;
        assert!(tunnel.seen(&state, "device", connection).await.is_none());
        tunnel.resync_at = Some(std::time::Instant::now());
        let frame: Value =
            serde_json::from_str(&tunnel.seen(&state, "device", connection).await.unwrap())
                .unwrap();
        assert_eq!(
            frame,
            json!({"type":"relay.heartbeat.resync","fields":["upstreamConnections"]})
        );
        assert!(tunnel.seen(&state, "device", connection).await.is_none());
        // Failing again waits twice as long; a clean frame resets the wait.
        tunnel.apply(&state, "device", connection, &bad).await;
        assert_eq!(tunnel.resync_wait, RESYNC_FIRST * 2);
        assert!(tunnel.resync_at.unwrap() > std::time::Instant::now() + RESYNC_FIRST);
        std::fs::remove_dir_all(dir).unwrap();
    }

    type Device = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    /// A tunnel to the relay as device `device`, whose liveness refreshes at
    /// most every 100 ms here (5 s in production).
    async fn tunnel(state: &Arc<AppState>) -> (Device, tokio::task::JoinHandle<()>) {
        let app_state = state.clone();
        let app = Router::new().route(
            "/tunnel",
            get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| {
                    crate::handle_supervisor_with_timeout(
                        socket,
                        app_state,
                        "device".into(),
                        Duration::from_millis(400),
                    )
                })
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://{address}/tunnel"))
            .await
            .unwrap();
        (socket, server)
    }

    /// Sends a ping and waits for its pong: every frame sent before it has
    /// been handled.
    async fn pong(socket: &mut Device) {
        use tokio_tungstenite::tungstenite::Message as ClientMessage;
        socket
            .send(ClientMessage::Ping(Vec::new().into()))
            .await
            .unwrap();
        loop {
            if let ClientMessage::Pong(_) = socket.next().await.unwrap().unwrap() {
                return;
            }
        }
    }

    async fn send(socket: &mut Device, frame: Value) {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                frame.to_string().into(),
            ))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn any_device_frame_refreshes_liveness() {
        let (state, dir) = with_device("heartbeat-liveness").await;
        let (mut socket, server) = tunnel(&state).await;
        // The connect snapshot; then only pings, after the stored times aged.
        send(
            &mut socket,
            json!({"type":"relay.heartbeat","upstreamConnections":[]}),
        )
        .await;
        pong(&mut socket).await;
        state
            .store
            .heartbeats
            .lock()
            .await
            .get_mut("device")
            .unwrap()
            .last_seen = Some(std::time::Instant::now() - Duration::from_secs(120));
        let stale = "2000-01-01T00:00:00.000Z";
        state
            .sockets
            .write()
            .await
            .get_mut("device")
            .unwrap()
            .last_seen_at = stale.into();
        tokio::time::sleep(Duration::from_millis(150)).await;
        pong(&mut socket).await;
        assert_ne!(state.sockets.read().await["device"].last_seen_at, stale);
        assert!(state.store.heartbeats.lock().await["device"]
            .last_seen
            .is_some_and(|t| t.elapsed() < Duration::from_secs(5)));
        server.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Notifications for every thread, and one browser subscribed three
    /// minutes ago.
    async fn subscribed(state: &AppState) {
        let conn = state.store.conn.lock().await;
        let session = create_session(&conn, &state.store.session_secret, "u").unwrap();
        conn.execute(
            "INSERT INTO relay_push_subscriptions VALUES ('sub','u',?1,'{}',?2)",
            params![
                security::token_hash(&session),
                chrono::Utc::now().timestamp_millis() - 180_000
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO relay_notification_preferences VALUES ('u',?1)",
            [json!({"scope":"all"}).to_string()],
        )
        .unwrap();
    }

    /// A completed-turn notice that happened `ago` before `device_now`, on
    /// the device's clock.
    fn notice(device_now: chrono::DateTime<chrono::Utc>, ago: chrono::Duration) -> Value {
        json!({"type":"relay.notification","timestamp":device_now.to_rfc3339(),"payload":{
            "threadId":Uuid::new_v4(),"turnId":Uuid::new_v4(),"status":"completed",
            "occurredAt":(device_now - ago).to_rfc3339()}})
    }

    /// Waits for the relay to acknowledge a notice (it answers through the
    /// connection's queue, so after a pong sent meanwhile).
    async fn acked(socket: &mut Device) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let tokio_tungstenite::tungstenite::Message::Text(text) =
                    socket.next().await.unwrap().unwrap()
                {
                    if serde_json::from_str::<Value>(&text).unwrap()["type"]
                        == "relay.notification.ack"
                    {
                        return;
                    }
                }
            }
        })
        .await
        .expect("the notice was acknowledged");
    }

    /// When the relay stored the notice, and whether it went to the browser.
    async fn stored(state: &AppState) -> (i64, i64) {
        let conn = state.store.conn.lock().await;
        let at = conn
            .query_row("SELECT created_at FROM relay_push_events", [], |r| r.get(0))
            .unwrap();
        let deliveries = conn
            .query_row("SELECT COUNT(*) FROM relay_push_deliveries", [], |r| {
                r.get(0)
            })
            .unwrap();
        conn.execute("DELETE FROM relay_push_events", []).unwrap();
        (at, deliveries)
    }

    #[tokio::test]
    async fn a_skewed_device_is_corrected_and_its_skew_shown() {
        for minutes in [5, -5] {
            let (state, dir) = with_device("heartbeat-clock").await;
            subscribed(&state).await;
            let (mut socket, server) = tunnel(&state).await;
            let skew = chrono::Duration::minutes(minutes);
            let device_now = || chrono::Utc::now() + skew;
            send(
                &mut socket,
                json!({"type":"relay.heartbeat","timestamp":device_now().to_rfc3339()}),
            )
            .await;
            pong(&mut socket).await;
            let shown = state.sockets.read().await["device"].clock_skew_ms.unwrap();
            assert!((shown - skew.num_milliseconds()).abs() <= 1000, "{shown}");
            // A turn that ended a minute ago on the device's clock: accepted
            // (ahead, it read as the future), stored a minute ago on the relay's
            // and delivered to the browser subscribed before it (behind, it
            // read as older than the subscription).
            let before = chrono::Utc::now().timestamp_millis();
            send(
                &mut socket,
                notice(device_now(), chrono::Duration::minutes(1)),
            )
            .await;
            acked(&mut socket).await;
            let (at, deliveries) = stored(&state).await;
            assert!(
                (before - 61_000..=before - 59_000).contains(&at),
                "{minutes}: {at} vs {before}"
            );
            assert_eq!(deliveries, 1);
            // The device page shows the skew (the notice's own time may
            // have been a closer sample).
            let devices = crate::list_user_devices(&state, "u").await;
            let listed = devices[0]["clockSkewMs"].as_i64().unwrap();
            assert!((listed - skew.num_milliseconds()).abs() <= 1000, "{listed}");
            server.abort();
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test]
    async fn an_older_device_without_times_is_clamped_never_refused() {
        let (state, dir) = with_device("heartbeat-clock-old").await;
        subscribed(&state).await;
        let (mut socket, server) = tunnel(&state).await;
        // An older device: no time on its notices; its clock 5 minutes ahead.
        send(&mut socket, json!({"type":"relay.heartbeat"})).await;
        let mut frame = notice(
            chrono::Utc::now() + chrono::Duration::minutes(5),
            chrono::Duration::zero(),
        );
        frame.as_object_mut().unwrap().remove("timestamp");
        let before = chrono::Utc::now().timestamp_millis();
        send(&mut socket, frame).await;
        acked(&mut socket).await;
        let (at, deliveries) = stored(&state).await;
        assert!(
            at >= before && at <= chrono::Utc::now().timestamp_millis(),
            "taken as now"
        );
        assert_eq!(deliveries, 1);
        assert_eq!(state.sockets.read().await["device"].clock_skew_ms, None);
        server.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
