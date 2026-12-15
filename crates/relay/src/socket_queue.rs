//! Bounded output for one WebSocket. Producers never wait with an uncharged
//! frame. The byte reservation follows the text through the sink write, so
//! cancellation, send failure and dropping a receiver all release it.
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
    Arc,
};
use tokio::sync::mpsc;

pub(super) const ITEMS: usize = 8192;
pub(super) const MESSAGE_LIMIT: usize = 128 * 1024 * 1024;
// Allow one full tunnel message even during a burst of smaller events.
// No buffer of this size is allocated when a socket connects.
pub(super) const BYTES: usize = MESSAGE_LIMIT + 32 * 1024 * 1024;

/// One per direction, shared across connections. A short burst on a socket
/// that disappears before sampling must still be observable.
#[derive(Default)]
pub(super) struct Counters {
    peak: AtomicUsize,
    full: AtomicU64,
}

#[derive(Default, Debug, Clone, Copy)]
pub(super) struct Sample {
    pub bytes: usize,
    pub max_bytes: usize,
    pub peak: usize,
    pub full: u64,
}

impl Counters {
    pub fn sample<'a>(&self, sockets: impl Iterator<Item = &'a Arc<Sender>>) -> Sample {
        let mut sample = Sample::default();
        for socket in sockets {
            let bytes = socket.used.load(Relaxed);
            sample.bytes = sample.bytes.saturating_add(bytes);
            sample.max_bytes = sample.max_bytes.max(bytes);
        }
        sample.peak = self.peak.swap(0, Relaxed).max(sample.max_bytes);
        sample.full = self.full.swap(0, Relaxed);
        sample
    }
}

pub(super) struct Sender {
    tx: mpsc::Sender<Frame>,
    used: Arc<AtomicUsize>,
    limit: usize,
    counters: Arc<Counters>,
}

pub(super) struct Frame {
    pub text: String,
    pub scope: Option<super::EventScope>,
    _charge: Charge,
}

struct Charge {
    used: Arc<AtomicUsize>,
    bytes: usize,
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.used.fetch_sub(self.bytes, Relaxed);
    }
}

pub(super) fn channel(counters: &Arc<Counters>) -> (Arc<Sender>, mpsc::Receiver<Frame>) {
    bounded(ITEMS, BYTES, counters.clone())
}

pub(super) fn bounded(
    items: usize,
    limit: usize,
    counters: Arc<Counters>,
) -> (Arc<Sender>, mpsc::Receiver<Frame>) {
    let (tx, rx) = mpsc::channel(items);
    (
        Arc::new(Sender {
            tx,
            used: Arc::default(),
            limit,
            counters,
        }),
        rx,
    )
}

pub(super) type SendError = mpsc::error::TrySendError<()>;

impl Sender {
    pub fn queued(&self) -> usize {
        self.tx.max_capacity() - self.tx.capacity()
    }

    pub fn try_send(&self, text: String) -> Result<(), SendError> {
        self.enqueue(text, None)
    }

    pub fn try_send_event(&self, text: String, scope: super::EventScope) -> Result<(), SendError> {
        self.enqueue(text, Some(scope))
    }

    fn enqueue(&self, text: String, scope: Option<super::EventScope>) -> Result<(), SendError> {
        let full = || {
            self.counters.full.fetch_add(1, Relaxed);
            SendError::Full(())
        };
        let slot = self.tx.try_reserve().map_err(|e| match e {
            SendError::Full(()) => full(),
            closed => closed,
        })?;
        let bytes = text.len().saturating_add(
            scope
                .as_ref()
                .and_then(|s| s.thread.as_ref())
                .map_or(0, String::len),
        );
        let before = self
            .used
            .fetch_update(Relaxed, Relaxed, |used| {
                used.checked_add(bytes).filter(|n| *n <= self.limit)
            })
            .map_err(|_| full())?;
        let charge = Charge {
            used: self.used.clone(),
            bytes,
        };
        self.counters.peak.fetch_max(before + bytes, Relaxed);
        // Discard excess serialization capacity so the queue holds only
        // the bytes it charged (plus fixed per-item bookkeeping).
        slot.send(Frame {
            text: text.into_boxed_str().into_string(),
            scope,
            _charge: charge,
        });
        Ok(())
    }
}

#[cfg(test)]
pub(super) struct TestReceiver(mpsc::Receiver<Frame>);

#[cfg(test)]
pub(super) fn test_channel(items: usize) -> (Arc<Sender>, TestReceiver) {
    let (tx, rx) = bounded(items, BYTES, Arc::default());
    (tx, TestReceiver(rx))
}

#[cfg(test)]
impl TestReceiver {
    pub async fn recv(&mut self) -> Option<String> {
        self.0.recv().await.map(|frame| frame.text)
    }

    pub fn try_recv(&mut self) -> Result<String, mpsc::error::TryRecvError> {
        self.0.try_recv().map(|frame| frame.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn byte_and_item_limits_rollback_reservations_and_count_short_bursts() {
        let counters = Arc::new(Counters::default());
        let (tx, mut rx) = bounded(2, 5, counters.clone());
        tx.try_send("你好".into()).unwrap_err();
        tx.try_send("你".into()).unwrap();
        assert_eq!(tx.try_send("abc".into()), Err(SendError::Full(())));
        assert_eq!(tx.queued(), 1);
        tx.try_send("!".into()).unwrap();
        assert_eq!(tx.try_send("!".into()), Err(SendError::Full(())));
        let writing = rx.recv().await.unwrap();
        assert_eq!(writing.text, "你");
        assert_eq!(tx.try_send("ab".into()), Err(SendError::Full(())));
        drop(writing);
        tx.try_send("abcd".into()).unwrap();
        drop(rx);
        assert_eq!(tx.used.load(Relaxed), 0);
        assert_eq!(tx.try_send("!".into()), Err(SendError::Closed(())));
        drop(tx);
        let sample = counters.sample(std::iter::empty());
        assert_eq!((sample.bytes, sample.peak, sample.full), (0, 5, 4));
        let next = counters.sample(std::iter::empty());
        assert_eq!((next.peak, next.full), (0, 0));
    }

    #[tokio::test]
    async fn cancelling_a_writer_frees_the_in_flight_frame_and_backlog() {
        let (tx, mut rx) = bounded(4, 12, Arc::default());
        tx.try_send("first".into()).unwrap();
        tx.try_send("second".into()).unwrap();
        let (ready, started) = tokio::sync::oneshot::channel();
        let writer = tokio::spawn(async move {
            let frame = rx.recv().await.unwrap();
            ready.send(frame.text).unwrap();
            std::future::pending::<()>().await;
        });
        assert_eq!(started.await.unwrap(), "first");
        assert_eq!(tx.used.load(Relaxed), 11);
        writer.abort();
        assert!(writer.await.unwrap_err().is_cancelled());
        assert_eq!(tx.used.load(Relaxed), 0);
    }

    #[test]
    fn concurrent_producers_share_a_single_byte_limit() {
        let (tx, rx) = bounded(1024, 1000, Arc::default());
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..100 {
                        let _ = tx.try_send("abcd".into());
                    }
                });
            }
        });
        assert_eq!(tx.queued(), 250);
        assert_eq!(tx.used.load(Relaxed), 1000);
        drop(rx);
        assert_eq!(tx.used.load(Relaxed), 0);
    }

    #[test]
    fn a_full_size_tunnel_frame_fits_alongside_a_small_backlog() {
        let (tx, mut rx) = channel(&Arc::default());
        tx.try_send("{}".into()).unwrap();
        let mut payload = " ".repeat(MESSAGE_LIMIT - 2);
        payload.push_str("{}");
        tx.try_send(payload).unwrap();
        assert_eq!(rx.try_recv().unwrap().text, "{}");
        assert_eq!(rx.try_recv().unwrap().text.len(), MESSAGE_LIMIT);
        assert_eq!(tx.used.load(Relaxed), 0);
    }

    #[tokio::test]
    async fn full_device_refuses_http_but_lost_revocation_forces_resync_and_fails_pending() {
        use crate::*;
        let (state, dir) = crate::tests::test_app_state("socket-overload");
        let id = Uuid::new_v4();
        let (tx, rx) = bounded(8, 512, state.metrics.tunnel_queues.clone());
        state.sockets.write().await.insert(
            "d".into(),
            DeviceSocket {
                tx: tx.clone(),
                connection_id: id,
                connected_at: now_rfc3339(),
                last_seen_at: now_rfc3339(),
                clock_skew_ms: None,
            },
        );
        let request = |body| {
            forward_device_with_timeout(
                state.clone(),
                "d".into(),
                "POST".into(),
                "/api/test".into(),
                body,
                None,
                json!({}),
                Duration::from_secs(2),
            )
        };
        assert_eq!(
            request(Some("x".repeat(512))).await.status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert!(state.pending.lock().unwrap().is_empty());
        let mut pending = std::pin::pin!(request(None));
        assert!(futures_util::poll!(&mut pending).is_pending());
        assert_eq!(state.pending.lock().unwrap().len(), 1);
        tx.try_send("x".repeat(512 - tx.used.load(Relaxed)))
            .unwrap();
        let frame = json!({"type":"relay.revocations","revocations":[]}).to_string();
        send_required(&state, "d", Uuid::new_v4(), frame.clone()).await;
        assert!(state.sockets.read().await.contains_key("d"));
        send_required(&state, "d", id, frame).await;
        assert!(!state.sockets.read().await.contains_key("d"));
        assert!(state.pending.lock().unwrap().is_empty());
        assert_eq!(pending.await.status(), StatusCode::SERVICE_UNAVAILABLE);
        drop(rx);
        assert_eq!(tx.used.load(Relaxed), 0);
        assert_eq!(tx.counters.full.load(Relaxed), 2);
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
