//! A slow peer must reconnect, never retain an unlimited backlog or silently lose events.
//! The bound is loose: a burst of streamed output or a large response must not
//! tear a healthy connection down (a 64-message bound did, several times an hour).
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, OnceLock,
};
use tokio::sync::{mpsc, Notify, OwnedSemaphorePermit, Semaphore};

const CAPACITY: usize = 8192;
/// Allow a large base64 response plus a burst of smaller messages.
const TUNNEL_BYTES: usize = 128 * 1024 * 1024;

#[derive(Default)]
struct State {
    overflow: OnceLock<String>,
    wake: Notify,
}
impl State {
    fn fail(&self, reason: String) {
        if self.overflow.set(reason).is_ok() {
            self.wake.notify_one();
        }
    }
}

struct Budget<T> {
    remaining: Arc<Semaphore>,
    limit: usize,
    measure: fn(&T) -> usize,
    warned: AtomicBool,
}

// The permit moves with the message. Both receive paths, a failed send and
// dropping an unread queue all return the reservation automatically.
struct Queued<T> {
    value: T,
    _bytes: Option<OwnedSemaphorePermit>,
}
#[derive(Clone)]
pub(crate) struct Sender<T> {
    tx: mpsc::Sender<Queued<T>>,
    state: Arc<State>,
    budget: Option<Arc<Budget<T>>>,
}
pub(crate) struct Receiver<T> {
    rx: mpsc::Receiver<Queued<T>>,
    state: Arc<State>,
}

pub(crate) fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let (tx, rx) = mpsc::channel(CAPACITY);
    let state = Arc::new(State::default());
    (
        Sender {
            tx,
            state: state.clone(),
            budget: None,
        },
        Receiver { rx, state },
    )
}

/// Charge retained JSON storage before the writer filters and stamps frames.
/// Count string and array capacities and map keys/values, excluding allocator
/// and map node overhead. Large base64 bodies cost O(1) to measure.
fn frame_bytes(value: &Value) -> usize {
    fn heap(value: &Value) -> usize {
        match value {
            Value::String(s) => s.capacity(),
            Value::Array(items) => {
                items.capacity() * size_of::<Value>() + items.iter().map(heap).sum::<usize>()
            }
            Value::Object(fields) => fields
                .iter()
                .map(|(key, value)| size_of::<(String, Value)>() + key.capacity() + heap(value))
                .sum(),
            _ => 0,
        }
    }
    size_of::<Value>() + heap(value)
}

pub(crate) fn tunnel_channel() -> (Sender<Value>, Receiver<Value>) {
    tunnel_with_limit(TUNNEL_BYTES)
}

fn tunnel_with_limit(limit: usize) -> (Sender<Value>, Receiver<Value>) {
    let (mut tx, rx) = channel();
    tx.budget = Some(Arc::new(Budget {
        remaining: Arc::new(Semaphore::new(limit)),
        limit,
        measure: frame_bytes,
        warned: AtomicBool::new(false),
    }));
    (tx, rx)
}

impl<T> Sender<T> {
    pub fn send(&self, value: T) -> Result<(), ()> {
        if self.state.overflow.get().is_some() || self.tx.is_closed() {
            return Err(());
        }
        let reservation = if let Some(budget) = &self.budget {
            let bytes = (budget.measure)(&value);
            let remaining = &budget.remaining;
            let permit = u32::try_from(bytes)
                .ok()
                .and_then(|n| remaining.clone().try_acquire_many_owned(n).ok())
                .ok_or_else(|| {
                    self.state.fail(format!(
                        "{} bytes queued, {} incoming, limit {} bytes",
                        budget.limit - remaining.available_permits(),
                        bytes,
                        budget.limit
                    ));
                })?;
            let queued = budget.limit - remaining.available_permits();
            if queued < budget.limit / 2 {
                budget.warned.store(false, Ordering::Relaxed);
            } else if queued >= budget.limit * 3 / 4 && !budget.warned.swap(true, Ordering::Relaxed)
            {
                tracing::warn!(
                    queued_bytes = queued,
                    limit_bytes = budget.limit,
                    "relay tunnel queue nearing capacity"
                );
            }
            Some(permit)
        } else {
            None
        };
        self.tx
            .try_send(Queued {
                value,
                _bytes: reservation,
            })
            .map_err(|err| {
                if matches!(err, mpsc::error::TrySendError::Full(_)) {
                    self.state.fail(format!("{CAPACITY} messages waiting"));
                }
            })
    }
}
impl<T> Receiver<T> {
    pub fn overflow(&self) -> Option<&str> {
        self.state.overflow.get().map(String::as_str)
    }
    /// A message already waiting, without blocking; none after an overflow.
    pub fn try_recv(&mut self) -> Option<T> {
        if self.overflow().is_some() {
            return None;
        }
        self.rx.try_recv().ok().map(|item| item.value)
    }
    pub async fn recv(&mut self) -> Option<T> {
        if self.overflow().is_some() {
            return None;
        }
        tokio::select! {
            biased;
            _ = self.state.wake.notified() => None,
            item = self.rx.recv() => item.map(|item| item.value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn overflow_disconnects_instead_of_dropping_a_message() {
        let (sender, mut receiver) = channel();
        for n in 0..CAPACITY {
            sender.send(n).unwrap();
        }
        assert!(sender.send(CAPACITY).is_err());
        assert!(receiver.overflow().unwrap().contains("messages"));
        assert_eq!(receiver.recv().await, None);
    }

    #[tokio::test]
    async fn tunnel_budget_is_shared_and_recovered_on_receive_and_disconnect() {
        let frame = json!({"payload":[{"body":"a".repeat(1024)}]});
        let bytes = frame_bytes(&frame);
        assert!(bytes > 1024);
        let (sender, mut receiver) = tunnel_with_limit(2 * bytes);
        let other = sender.clone();
        let budget = sender.budget.as_ref().unwrap();
        sender.send(frame.clone()).unwrap();
        other.send(frame.clone()).unwrap();
        assert_eq!(budget.remaining.available_permits(), 0);
        assert!(budget.warned.load(Ordering::Relaxed));
        assert_eq!(receiver.try_recv().unwrap(), frame);
        assert_eq!(budget.remaining.available_permits(), bytes);
        assert_eq!(receiver.recv().await.unwrap(), frame);
        assert_eq!(budget.remaining.available_permits(), 2 * bytes);
        sender.send(frame.clone()).unwrap();
        other.send(frame.clone()).unwrap();
        assert!(sender.send(Value::Null).is_err());
        assert!(receiver.overflow().unwrap().contains("bytes"));
        assert!(other.send(Value::Null).is_err());
        assert!(receiver.try_recv().is_none());
        assert!(receiver.recv().await.is_none());
        drop(receiver);
        assert_eq!(budget.remaining.available_permits(), 2 * bytes);
        assert!(sender.send(frame).is_err());
    }

    #[test]
    fn hitting_the_message_limit_refunds_the_failed_reservation() {
        let cost = frame_bytes(&Value::Null);
        let (sender, receiver) = tunnel_with_limit((CAPACITY + 1) * cost);
        for _ in 0..CAPACITY {
            sender.send(Value::Null).unwrap();
        }
        assert!(sender.send(Value::Null).is_err());
        assert!(receiver.overflow().unwrap().contains("messages"));
        let budget = sender.budget.as_ref().unwrap();
        assert_eq!(budget.remaining.available_permits(), cost);
        drop(receiver);
        assert_eq!(budget.remaining.available_permits(), budget.limit);
    }

    #[tokio::test]
    async fn oversized_frame_wakes_idle_receiver() {
        let (sender, mut receiver) = tunnel_with_limit(128);
        let mut pending = Box::pin(receiver.recv());
        assert!(futures_util::poll!(&mut pending).is_pending());
        assert!(sender.send(json!({"body":"x".repeat(129)})).is_err());
        assert!(pending.await.is_none());
        assert!(receiver.overflow().unwrap().contains("128 bytes"));
    }
}
