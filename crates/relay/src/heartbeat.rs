//! Device state frames (`relay.heartbeat`) and tunnel liveness
//! (docs/auth-and-connectivity-modes.md, "Device state frames"). Successful
//! durable snapshots are compared before taking the SQLite lock.
use super::*;

/// A device frame of any kind refreshes the device's liveness timestamps
/// (`last_heartbeat_at`, `last_seen`) at most this often.
pub(super) const LIVENESS_REFRESH: Duration = Duration::from_secs(5);
/// The first wait before asking a device to send state the relay could not
/// apply; it doubles while applying keeps failing.
const RESYNC_FIRST: Duration = Duration::from_secs(10);
const RESYNC_MAX: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub(super) struct Snapshots {
    activity: Option<Value>,
    last_seen: Option<std::time::Instant>,
    renewed: Option<std::time::Instant>,
    upstreams: Option<Value>,
    lineage: Option<Value>,
}

impl RelayStore {
    // Activity snapshots expire after a day. Renew online devices in the
    // background every 12 hours, independently of heartbeat persistence.
    pub(super) async fn renew_activity(&self) -> Result<()> {
        let mut cache = self.heartbeats.lock().await;
        for (device, snapshot) in cache.iter_mut() {
            if snapshot.activity.is_some()
                && snapshot
                    .last_seen
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(90))
                && snapshot
                    .renewed
                    .is_some_and(|t| t.elapsed() >= Duration::from_secs(12 * 3600))
            {
                live_activity::replace(
                    &*self.conn.lock().await,
                    device,
                    snapshot.activity.as_ref().unwrap(),
                )?;
                snapshot.renewed = Some(std::time::Instant::now());
            }
        }
        Ok(())
    }

    /// A frame from a device of any kind keeps its Live Activity renewal and
    /// cache entry alive (`last_seen`).
    pub(super) async fn touch(&self, device: &str) {
        if let Some(snapshots) = self.heartbeats.lock().await.get_mut(device) {
            snapshots.last_seen = Some(std::time::Instant::now());
        }
    }

    /// Persists the durable fields of a `relay.heartbeat` frame and answers
    /// those it could not apply. A field the frame leaves out keeps its value.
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
                "threadActivity",
                &mut snapshots.activity,
                live_activity::replace as fn(&Connection, &str, &Value) -> Result<()>,
            ),
            (
                "upstreamConnections",
                &mut snapshots.upstreams,
                upstream_catalog::replace,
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
                Ok(()) => {
                    *previous = Some(value.clone());
                    if key == "threadActivity" {
                        snapshots.renewed = Some(std::time::Instant::now());
                    }
                }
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
/// frames, and when it last refreshed the device's liveness. A new
/// connection starts empty: its device sends a full snapshot first.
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
                socket.last_heartbeat_at = timestamp;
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
    async fn rejected_snapshot_is_retried_and_activity_expiry_is_renewed_off_heartbeat() {
        let (state, dir) = crate::tests::test_app_state("heartbeat-retry");
        let frame = json!({"threadActivity":[]});
        state.store.persist_heartbeat("device", &frame).await; // no owner: must fail
        assert!(state.store.heartbeats.lock().await["device"]
            .activity
            .is_none());
        {
            let c = state.store.conn.lock().await;
            c.execute(
                "INSERT INTO relay_users VALUES ('u','u','u','user',1,NULL,'now','salt','hash')",
                [],
            )
            .unwrap();
            c.execute("INSERT INTO relay_devices VALUES ('device','u','device',NULL,'hash','preview','now')", []).unwrap();
        }
        state.store.persist_heartbeat("device", &frame).await;
        assert!(state.store.heartbeats.lock().await["device"]
            .activity
            .is_some());
        state
            .store
            .conn
            .lock()
            .await
            .execute("DELETE FROM relay_live_activity_devices", [])
            .unwrap();
        state
            .store
            .heartbeats
            .lock()
            .await
            .get_mut("device")
            .unwrap()
            .renewed = Some(std::time::Instant::now() - Duration::from_secs(13 * 3600));
        state.store.renew_activity().await.unwrap();
        assert_eq!(
            state
                .store
                .conn
                .lock()
                .await
                .query_row(
                    "SELECT COUNT(*) FROM relay_live_activity_devices",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            1
        );
        state.store.conn.take_sample();
        state.store.persist_heartbeat("device", &frame).await;
        state.store.renew_activity().await.unwrap();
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
        // Rejected activity is asked for again, once the wait has passed.
        let bad =
            json!({"threadActivity":[{"threadId":"bad","state":"running","since":now_rfc3339()}]});
        tunnel.apply(&state, "device", connection, &bad).await;
        assert!(tunnel.seen(&state, "device", connection).await.is_none());
        tunnel.resync_at = Some(std::time::Instant::now());
        let frame: Value =
            serde_json::from_str(&tunnel.seen(&state, "device", connection).await.unwrap())
                .unwrap();
        assert_eq!(
            frame,
            json!({"type":"relay.heartbeat.resync","fields":["threadActivity"]})
        );
        assert!(tunnel.seen(&state, "device", connection).await.is_none());
        // Failing again waits twice as long; a clean frame resets the wait.
        tunnel.apply(&state, "device", connection, &bad).await;
        assert_eq!(tunnel.resync_wait, RESYNC_FIRST * 2);
        assert!(tunnel.resync_at.unwrap() > std::time::Instant::now() + RESYNC_FIRST);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn any_device_frame_refreshes_liveness_and_keeps_live_activity_renewed() {
        use tokio_tungstenite::{connect_async, tungstenite::Message as ClientMessage};
        let (state, dir) = with_device("heartbeat-liveness").await;
        let app_state = state.clone();
        let app = Router::new().route(
            "/tunnel",
            get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| {
                    // Liveness refreshes at most every 100 ms here (5 s in production).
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
        let (mut socket, _) = connect_async(format!("ws://{address}/tunnel"))
            .await
            .unwrap();
        async fn pong(
            socket: &mut tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
        ) {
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
        // The connect snapshot; then only pings for longer than the 90 s window
        // the renewal requires, simulated by ageing the timestamps.
        socket
            .send(ClientMessage::Text(
                json!({"type":"relay.heartbeat","threadActivity":[]})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        pong(&mut socket).await;
        assert!(state.store.heartbeats.lock().await["device"]
            .activity
            .is_some());
        {
            let mut cache = state.store.heartbeats.lock().await;
            let entry = cache.get_mut("device").unwrap();
            entry.last_seen = Some(std::time::Instant::now() - Duration::from_secs(120));
            entry.renewed = Some(std::time::Instant::now() - Duration::from_secs(13 * 3600));
        }
        let stale = "2000-01-01T00:00:00.000Z";
        state
            .sockets
            .write()
            .await
            .get_mut("device")
            .unwrap()
            .last_heartbeat_at = stale.into();
        state
            .store
            .conn
            .lock()
            .await
            .execute("UPDATE relay_live_activity_devices SET updated_at=0", [])
            .unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        pong(&mut socket).await;
        assert_ne!(
            state.sockets.read().await["device"].last_heartbeat_at,
            stale
        );
        assert!(state.store.heartbeats.lock().await["device"]
            .last_seen
            .is_some_and(|t| t.elapsed() < Duration::from_secs(5)));
        state.store.renew_activity().await.unwrap();
        let updated: i64 = state
            .store
            .conn
            .lock()
            .await
            .query_row(
                "SELECT updated_at FROM relay_live_activity_devices WHERE device_id='device'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(updated > 0, "renewed without an activity frame");
        server.abort();
        std::fs::remove_dir_all(dir).unwrap();
    }
}
