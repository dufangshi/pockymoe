//! The device state the relay mirrors, and what this tunnel connection has
//! sent of it (docs/auth-and-connectivity-modes.md, "Device state frames").
//! The first `relay.heartbeat` of a connection is a full snapshot; later ones
//! carry only what changed. Every `relay.heartbeat` leaves through
//! [`Mirror::filter`], so a field equal to what the connection already sent
//! never goes out again, whichever task queued it, and through [`stamp`],
//! which gives it the device's time as it leaves.
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::ops::{BitOr, BitOrAssign};
use std::time::Duration;

use pockymoe_protocol::{now_rfc3339, ThreadDto, ThreadEventEnvelope};
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};
use tokio::time::Instant;

/// A set of device state fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Fields(u8);

impl Fields {
    pub(super) const NONE: Self = Self(0);
    pub(super) const LINEAGE: Self = Self(1);
    pub(super) const PORTS: Self = Self(1 << 1);
    pub(super) const UPSTREAMS: Self = Self(1 << 2);
    pub(super) const SANDBOX: Self = Self(1 << 3);
    pub(super) const ALL: Self = Self(0b1111);

    pub(super) fn has(self, field: Self) -> bool {
        self.0 & field.0 != 0
    }

    pub(super) fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The fields a relay's `relay.heartbeat.resync` names; all of them when
    /// it names none. Names this device does not know (`threadActivity`, from
    /// an older relay) are ignored.
    pub(super) fn named(names: &Value) -> Self {
        let Some(names) = names.as_array().filter(|names| !names.is_empty()) else {
            return Self::ALL;
        };
        names
            .iter()
            .filter_map(Value::as_str)
            .fold(Self::NONE, |set, name| {
                set | match name {
                    "threadLineage" => Self::LINEAGE,
                    "portMappings" => Self::PORTS,
                    "upstreamConnections" => Self::UPSTREAMS,
                    "sandboxStatus" => Self::SANDBOX,
                    _ => Self::NONE,
                }
            })
    }

    /// The fields an event may have changed. Threads created, deleted or
    /// hidden without such an event are found by the periodic rescan.
    pub(super) fn changed_by(event: &ThreadEventEnvelope) -> Self {
        if event.payload["reason"] == "port_mappings_changed" {
            return Self::PORTS;
        }
        match event.event_type.as_str() {
            "thread.turn.started"
            | "thread.turn.completed"
            | "thread.turn.failed"
            | "thread.request.created"
            | "thread.request.resolved"
            | "thread.updated"
            | "thread.subagents.updated"
            | "thread.harness.ready" => Self::LINEAGE,
            _ => Self::NONE,
        }
    }
}

impl BitOr for Fields {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for Fields {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// Fields sent whole whenever they change, with a key that travels with them:
/// a relay that gets mappings without `previewStreamLimit` assumes the legacy
/// limit. All are small (at most 32 mappings, the saved connections, a few
/// status keys).
const WHOLE: [(&str, Option<&str>, Fields); 3] = [
    ("portMappings", Some("previewStreamLimit"), Fields::PORTS),
    ("upstreamConnections", None, Fields::UPSTREAMS),
    ("sandboxStatus", None, Fields::SANDBOX),
];

/// One thread's lineage row: its parent and its workspace.
type Lineage = BTreeMap<String, (Option<String>, String)>;

/// What this connection has sent of the device state. A new connection
/// starts empty, so its first frame is a full snapshot.
#[derive(Default)]
pub(super) struct Mirror {
    /// Content hashes of the whole fields sent, in `WHOLE`'s order.
    sent: [Option<u64>; 3],
    /// The lineage sent, as the relay holds it.
    lineage: Option<Lineage>,
}

impl Mirror {
    /// Forgets fields the relay asked for again: they go out whole next.
    pub(super) fn forget(&mut self, fields: Fields) {
        for (sent, (_, _, field)) in self.sent.iter_mut().zip(WHOLE) {
            if fields.has(field) {
                *sent = None;
            }
        }
        if fields.has(Fields::LINEAGE) {
            self.lineage = None;
        }
    }

    /// Drops the whole fields of a `relay.heartbeat` frame that equal what
    /// this connection already sent, and records the others as sent. False
    /// when nothing is left to send. Other frames pass unchanged.
    pub(super) fn filter(&mut self, frame: &mut Value) -> bool {
        if frame["type"] != "relay.heartbeat" {
            return true;
        }
        let Some(object) = frame.as_object_mut() else {
            return true;
        };
        for (sent, (key, companion, _)) in self.sent.iter_mut().zip(WHOLE) {
            let Some(value) = object.get(key) else {
                continue;
            };
            // A field the device could not read (null) stays out: the relay
            // keeps what it has, and the next change or rescan sends it.
            let hash = (value.is_array() || value.is_object()).then(|| content_hash(value));
            if hash.is_none() || hash == *sent {
                object.remove(key);
                if let Some(companion) = companion {
                    object.remove(companion);
                }
            } else {
                *sent = hash;
            }
        }
        object
            .keys()
            .any(|key| !matches!(key.as_str(), "type" | "timestamp" | "previewStreamLimit"))
    }

    /// A `relay.heartbeat` with the current value of `fields`. The first
    /// frame of a connection also carries `capabilities`. Whole fields are
    /// compared when the frame leaves ([`Mirror::filter`]); lineage here.
    pub(super) async fn collect(
        &mut self,
        state: &Supervisor,
        fields: Fields,
        first: bool,
    ) -> Value {
        let mut frame = json!({"type":"relay.heartbeat"});
        // `capabilities` tells the relay this device verifies project records
        // itself and accepts `relay.org-state` (docs/orgs-and-projects.md), and
        // whether it can provision sandboxes or is one (docs/sandboxes.md).
        if first {
            frame["capabilities"] = crate::sandboxes::capabilities(state);
        }
        if fields.has(Fields::LINEAGE) {
            match state.list_threads(None, true) {
                Ok(threads) => {
                    if let Some((key, value)) = self.lineage(&threads) {
                        frame[key] = value;
                    }
                }
                Err(error) => tracing::warn!(%error, "could not list threads for the relay"),
            }
        }
        if fields.has(Fields::PORTS) {
            frame["portMappings"] = json!(crate::ports::snapshot(state));
            frame["previewStreamLimit"] = json!(crate::ports::PREVIEW_STREAMS_PER_MAPPING);
        }
        if fields.has(Fields::UPSTREAMS) {
            frame["upstreamConnections"] = crate::connections::snapshot(state);
        }
        if fields.has(Fields::SANDBOX) {
            if let Some(status) = crate::sandboxes::heartbeat_status(state).await {
                frame["sandboxStatus"] = status;
            }
        }
        frame
    }

    /// The lineage to send: the whole list (`threadLineage`) when this
    /// connection has sent none; otherwise the rows added or changed and the
    /// threads gone (`threadLineageChanges`), or nothing when it is the same.
    fn lineage(&mut self, threads: &[ThreadDto]) -> Option<(&'static str, Value)> {
        let current: Lineage = threads
            .iter()
            .map(|t| {
                (
                    t.id.clone(),
                    (t.parent_thread_id.clone(), t.workspace_id.clone()),
                )
            })
            .collect();
        // The workspace lets the relay apply workspace grants to threads.
        let row = |(id, (parent, workspace)): (&String, &(Option<String>, String))| json!({"id":id,"parentThreadId":parent,"workspaceId":workspace});
        let update = match &self.lineage {
            None => ("threadLineage", current.iter().map(row).collect()),
            Some(sent) => {
                let upsert = current
                    .iter()
                    .filter(|(id, value)| sent.get(*id) != Some(*value))
                    .map(row)
                    .collect::<Vec<_>>();
                let remove = sent
                    .keys()
                    .filter(|id| !current.contains_key(*id))
                    .collect::<Vec<_>>();
                if upsert.is_empty() && remove.is_empty() {
                    return None;
                }
                (
                    "threadLineageChanges",
                    json!({"upsert":upsert,"remove":remove}),
                )
            }
        };
        self.lineage = Some(current);
        Some(update)
    }
}

fn content_hash(value: &Value) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    hasher.finish()
}

/// Gives a frame whose times the relay reads the device's time as it leaves:
/// the relay estimates the device's clock offset from it and corrects the
/// times the device reports (docs/auth-and-connectivity-modes.md, "Device
/// clocks"). Stamped here rather than when built, so time spent queued does
/// not count against the estimate.
pub(super) fn stamp(frame: &mut Value) {
    if matches!(
        frame["type"].as_str(),
        Some("relay.heartbeat" | "relay.notification")
    ) {
        frame["timestamp"] = json!(now_rfc3339());
    }
}

/// Whether an event may have written a notice to the relay notification
/// outbox: a turn's end or a request is written before it is broadcast.
pub(super) fn may_write_notice(event: &ThreadEventEnvelope) -> bool {
    matches!(
        event.event_type.as_str(),
        "thread.turn.started"
            | "thread.turn.completed"
            | "thread.turn.failed"
            | "thread.request.created"
            | "thread.request.resolved"
            | "thread.updated"
            | "thread.subagents.updated"
            | "thread.harness.ready"
    )
}

/// The first wait before reading the notification outbox again while sent
/// notices wait for the relay's acknowledgement; it doubles up to a minute.
const OUTBOX_RETRY_FIRST: Duration = Duration::from_secs(3);
const OUTBOX_RETRY_MAX: Duration = Duration::from_secs(60);

/// When to read the relay notification outbox (docs/thread-notifications.md):
/// on connect, after an event that may have written to it, at every rescan,
/// and while what it sent waits for the relay's acknowledgement. An empty
/// outbox is not read again until one of those.
pub(super) struct Outbox {
    due: Option<Instant>,
    retry: Duration,
}

impl Outbox {
    pub(super) fn new() -> Self {
        Self {
            due: Some(Instant::now()),
            retry: OUTBOX_RETRY_FIRST,
        }
    }

    pub(super) fn wake(&mut self) {
        self.due = Some(Instant::now());
        self.retry = OUTBOX_RETRY_FIRST;
    }

    /// The notices to send now, when the outbox is due.
    pub(super) fn poll(&mut self, state: &Supervisor) -> Vec<Value> {
        let now = Instant::now();
        if self.due.is_none_or(|due| now < due) {
            return Vec::new();
        }
        match state.pending_relay_notifications() {
            Ok(notices) if notices.is_empty() => {
                self.due = None;
                self.retry = OUTBOX_RETRY_FIRST;
                notices
            }
            result => {
                if let Err(error) = &result {
                    tracing::warn!(%error, "could not read the relay notification outbox");
                }
                self.due = Some(now + self.retry);
                self.retry = (self.retry * 2).min(OUTBOX_RETRY_MAX);
                result.unwrap_or_default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::tests::state_with_relay_url;

    fn thread(id: &str, parent: Option<&str>, workspace: &str) -> ThreadDto {
        let mut thread: ThreadDto = serde_json::from_value(json!({
            "id": id, "workspaceId": workspace, "provider": "codex", "title": "t",
            "source": "web", "status": "idle", "createdAt": now_rfc3339(), "updatedAt": now_rfc3339(),
            "collaborationMode": "default", "approvalMode": "never", "isLoaded": false, "isPinned": false,
        }))
        .unwrap();
        thread.parent_thread_id = parent.map(Into::into);
        thread
    }

    #[test]
    fn unchanged_fields_are_never_sent_twice_and_a_change_sends_only_that_field() {
        let mut mirror = Mirror::default();
        let full = json!({"type":"relay.heartbeat","timestamp":"t","capabilities":["projects"],
            "portMappings":[],"previewStreamLimit":128,"upstreamConnections":[],"sandboxStatus":{"enrolled":true}});
        let mut first = full.clone();
        assert!(mirror.filter(&mut first));
        assert_eq!(first, full, "the first frame goes out whole");
        let mut later = full;
        later.as_object_mut().unwrap().remove("capabilities");
        assert!(
            !mirror.filter(&mut later.clone()),
            "nothing changed: no frame"
        );
        let mut changed = later.clone();
        changed["portMappings"] = json!([{"id":"m","port":3000}]);
        assert!(mirror.filter(&mut changed));
        let keys = changed
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            ["portMappings", "previewStreamLimit", "timestamp", "type"]
        );
        // A field the device could not read is left out, not sent as null.
        let mut unreadable = json!({"type":"relay.heartbeat","upstreamConnections":null});
        assert!(!mirror.filter(&mut unreadable));
        // Other frames pass untouched; a forgotten field goes out again.
        let mut other = json!({"type":"relay.response","payload":{}});
        assert!(mirror.filter(&mut other));
        mirror.forget(Fields::named(&json!(["sandboxStatus"])));
        let mut resync = later.clone();
        assert!(mirror.filter(&mut resync));
        assert_eq!(resync["sandboxStatus"], json!({"enrolled":true}));
        assert!(resync.get("upstreamConnections").is_none());
    }

    #[test]
    fn frames_the_relay_reads_times_from_carry_the_device_time_as_they_leave() {
        let before = chrono::Utc::now();
        for kind in ["relay.heartbeat", "relay.notification"] {
            let mut frame = json!({"type":kind,"timestamp":"2000-01-01T00:00:00Z"});
            stamp(&mut frame);
            let at =
                chrono::DateTime::parse_from_rfc3339(frame["timestamp"].as_str().unwrap()).unwrap();
            assert!(at >= before - chrono::TimeDelta::milliseconds(1), "{kind}");
        }
        let mut other = json!({"type":"relay.response","payload":{}});
        stamp(&mut other);
        assert!(other.get("timestamp").is_none());
    }

    #[test]
    fn lineage_goes_whole_first_then_as_changes() {
        let [a, b, c] = [(); 3].map(|_| uuid::Uuid::new_v4().to_string());
        let mut mirror = Mirror::default();
        let (key, full) = mirror
            .lineage(&[thread(&a, None, "w"), thread(&b, None, "w")])
            .unwrap();
        assert_eq!(key, "threadLineage");
        assert_eq!(full.as_array().unwrap().len(), 2);
        assert!(mirror
            .lineage(&[thread(&b, None, "w"), thread(&a, None, "w")])
            .is_none());
        let (key, changes) = mirror
            .lineage(&[thread(&a, None, "w"), thread(&c, Some(&a), "w")])
            .unwrap();
        assert_eq!(key, "threadLineageChanges");
        assert_eq!(
            changes,
            json!({"upsert":[{"id":c,"parentThreadId":a,"workspaceId":"w"}],"remove":[b]})
        );
        mirror.forget(Fields::LINEAGE);
        assert_eq!(
            mirror.lineage(&[thread(&a, None, "w")]).unwrap().0,
            "threadLineage"
        );
    }

    #[test]
    fn resync_names_select_fields_and_events_mark_what_they_change() {
        assert_eq!(Fields::named(&Value::Null), Fields::ALL);
        assert_eq!(Fields::named(&json!([])), Fields::ALL);
        assert_eq!(
            Fields::named(&json!([
                "threadLineage",
                "portMappings",
                "threadActivity",
                "future"
            ])),
            Fields::LINEAGE | Fields::PORTS
        );
        let event = |kind: &str, payload: Value| ThreadEventEnvelope {
            event_type: kind.into(),
            thread_id: String::new(),
            timestamp: now_rfc3339(),
            payload,
        };
        assert_eq!(
            Fields::changed_by(&event(
                "device.ports.changed",
                json!({"reason":"port_mappings_changed"})
            )),
            Fields::PORTS
        );
        let updated = event("thread.updated", json!({"status":"interrupted"}));
        assert_eq!(Fields::changed_by(&updated), Fields::LINEAGE);
        assert!(may_write_notice(&updated));
        let delta = event("thread.output.delta", json!({}));
        assert!(Fields::changed_by(&delta).is_empty());
        assert!(!may_write_notice(&delta));
    }

    #[tokio::test]
    async fn the_outbox_is_read_only_when_something_may_have_written_to_it() {
        let (_dir, state) = state_with_relay_url("http://localhost:8788");
        let mut outbox = Outbox::new();
        assert!(outbox.poll(&state).is_empty(), "read once on connect");
        let notice =
            json!({"threadId":"t","turnId":"turn","status":"completed","occurredAt":now_rfc3339()});
        state
            .db
            .with(|c| {
                c.execute(
                    "INSERT INTO kv(key,value) VALUES ('relay:notice:turn',?1)",
                    [notice.to_string()],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(outbox.poll(&state).is_empty(), "an empty outbox rests");
        outbox.wake();
        assert_eq!(outbox.poll(&state), [notice]);
        assert!(
            outbox.poll(&state).is_empty(),
            "a sent notice waits for its acknowledgement before it is sent again"
        );
    }
}
