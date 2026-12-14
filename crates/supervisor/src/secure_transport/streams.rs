//! Pull-based, bounded encrypted downloads. Each continuation is bound to the
//! authenticated principal that started it and retains its original route scope.
use super::*;
use axum::body::{Body, BodyDataStream, Bytes};
use futures_util::StreamExt;
use std::time::{Duration, Instant};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::task::AbortOnDropHandle;

const CHUNK: usize = 1024 * 1024;
const MAX_STREAMS: usize = 16;
const IDLE: Duration = Duration::from_secs(120);
// Every stream can make progress at 1 MiB. Share the extra retry buffer
// space for four concurrent 4 MiB reads without blocking other downloads.
const EXTRA_MIB: usize = 12;

type Entries = HashMap<String, Arc<tokio::sync::Mutex<Entry>>>;
pub(crate) struct Streams {
    entries: Arc<Mutex<Entries>>,
    extra: Arc<Semaphore>,
}
impl Default for Streams {
    fn default() -> Self {
        Self {
            entries: Arc::default(),
            extra: Arc::new(Semaphore::new(EXTRA_MIB)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamPrincipal {
    Browser(crate::owner_trust::BrowserPrincipal),
    Peer(crate::owner_trust::PeerPrincipal),
    Unauthenticated,
}
impl StreamPrincipal {
    pub fn new(
        browser: Option<&crate::owner_trust::BrowserPrincipal>,
        peer: Option<&crate::owner_trust::PeerPrincipal>,
    ) -> Self {
        match (browser, peer) {
            (Some(browser), _) => Self::Browser(browser.clone()),
            (_, Some(peer)) => Self::Peer(peer.clone()),
            _ => Self::Unauthenticated,
        }
    }
}
struct Entry {
    body: BodyDataStream,
    pending: Bytes,
    last: Bytes,
    extra: Option<OwnedSemaphorePermit>,
    expiry: Option<AbortOnDropHandle<()>>,
    next: u64,
    path: String,
    principal: StreamPrincipal,
    used: Instant,
}
/// Continuations have an exact shape. A malformed scoped ID must never become
/// the generic /api scope used by legitimate device-level downloads.
fn continuation_scope(path: &str) -> Result<String> {
    let parts: Vec<_> = path.split('?').next().unwrap_or("").split('/').collect();
    match parts.as_slice() {
        ["", "api", "transport", "stream", id] if !id.is_empty() => Ok("/api".into()),
        ["", "api", "peer", "transport", "stream", id] if !id.is_empty() => Ok("/api/peer".into()),
        ["", "api", resource @ ("threads" | "workspaces"), id, "transport", "stream", stream]
            if Uuid::parse_str(id).is_ok() && !stream.is_empty() =>
        {
            Ok(format!("/api/{resource}/{id}"))
        }
        _ => bail!("invalid download scope"),
    }
}
fn scope(path: &str) -> String {
    let parts: Vec<_> = path.split('?').next().unwrap_or("").split('/').collect();
    if parts.get(2) == Some(&"peer") {
        "/api/peer".into()
    } else if parts.len() > 3
        && matches!(parts[2], "threads" | "workspaces")
        && Uuid::parse_str(parts[3]).is_ok()
    {
        format!("/api/{}/{}", parts[2], parts[3])
    } else {
        "/api".into()
    }
}
impl Entry {
    // Probe through empty data frames so an exact multiple ends on its
    // last nonempty chunk, even with an empty frame before EOF.
    async fn has_data(&mut self) -> Result<bool> {
        while self.pending.is_empty() {
            match tokio::time::timeout(Duration::from_secs(30), self.body.next()).await? {
                Some(bytes) => self.pending = bytes?,
                None => return Ok(false),
            }
        }
        Ok(true)
    }

    async fn advance(&mut self, pool: &Arc<Semaphore>) -> Result<bool> {
        // Drop the previous retry buffer before reserving the next. Ramp up
        // only as the client pulls. No speculative reads across requests.
        self.last = Bytes::new();
        drop(self.extra.take());
        self.extra = match self.next {
            0 => None,
            1 => pool.clone().try_acquire_owned().ok(),
            _ => pool
                .clone()
                .try_acquire_many_owned(3)
                .ok()
                .or_else(|| pool.clone().try_acquire_owned().ok()),
        };
        let target = CHUNK
            * (1 + self
                .extra
                .as_ref()
                .map_or(0, OwnedSemaphorePermit::num_permits));
        let more = self.fill(target).await?;
        self.next += 1;
        self.used = Instant::now();
        Ok(more)
    }

    async fn fill(&mut self, target: usize) -> Result<bool> {
        if !self.has_data().await? {
            return Ok(false);
        }
        if self.pending.len() >= target {
            self.last = self.pending.split_to(target);
        } else {
            let first = std::mem::take(&mut self.pending);
            // Most small responses fit in one frame. Return it without
            // allocating a full download buffer.
            if !self.has_data().await? {
                self.last = first;
                return Ok(false);
            }
            let mut out = Vec::with_capacity(target);
            out.extend_from_slice(&first);
            while out.len() < target && self.has_data().await? {
                let count = (target - out.len()).min(self.pending.len());
                out.extend_from_slice(&self.pending.split_to(count));
            }
            self.last = Bytes::from(out);
            if self.last.len() < target {
                return Ok(false);
            }
        }
        self.has_data().await
    }
}

// A cancelled read can already have consumed part of a frame. Retire the
// continuation before unlocking it so a retry cannot silently skip bytes.
struct ReadGuard<'a> {
    streams: &'a Streams,
    id: &'a str,
    keep: bool,
}
impl Drop for ReadGuard<'_> {
    fn drop(&mut self) {
        if !self.keep {
            if let Ok(mut entries) = self.streams.entries.lock() {
                entries.remove(self.id);
            }
        }
    }
}

impl Streams {
    pub async fn begin(
        &self,
        path: &str,
        body: Body,
        principal: StreamPrincipal,
    ) -> Result<(Bytes, Option<String>)> {
        let mut entry = Entry {
            body: body.into_data_stream(),
            pending: Bytes::new(),
            last: Bytes::new(),
            extra: None,
            expiry: None,
            next: 0,
            path: scope(path),
            principal,
            used: Instant::now(),
        };
        if !entry.advance(&self.extra).await? {
            return Ok((entry.last, None));
        }
        let bytes = entry.last.clone();
        let mut entries = self
            .entries
            .lock()
            .map_err(|_| anyhow!("download lock failed"))?;
        Self::remove_idle(&mut entries);
        if entries.len() >= MAX_STREAMS {
            bail!("too many active downloads");
        }
        let id = B64.encode(random());
        let next = format!("{}/transport/stream/{id}?chunk=1", entry.path);
        let weak = Arc::downgrade(&self.entries);
        let key = id.clone();
        entry.expiry = Some(AbortOnDropHandle::new(tokio::spawn(async move {
            let mut delay = IDLE;
            loop {
                tokio::time::sleep(delay).await;
                let Some(map) = weak.upgrade() else { break };
                let Ok(mut entries) = map.lock() else { break };
                let Some(entry) = entries.get(&key) else {
                    break;
                };
                delay = entry
                    .try_lock()
                    .map_or(IDLE, |e| IDLE.saturating_sub(e.used.elapsed()));
                if delay.is_zero() {
                    entries.remove(&key);
                    break;
                }
            }
        })));
        entries.insert(id, Arc::new(tokio::sync::Mutex::new(entry)));
        Ok((bytes, Some(next)))
    }
    pub async fn read(&self, path: &str, principal: &StreamPrincipal) -> Result<Value> {
        let scope = continuation_scope(path)?;
        let url = url::Url::parse(&format!("http://device{path}"))?;
        let id = url.path().rsplit('/').next().unwrap_or("");
        let index = url
            .query_pairs()
            .find(|(key, _)| key == "chunk")
            .ok_or_else(|| anyhow!("missing chunk"))?
            .1
            .parse::<u64>()?;
        let entry = {
            let entries = self
                .entries
                .lock()
                .map_err(|_| anyhow!("download lock failed"))?;
            entries
                .get(id)
                .cloned()
                .ok_or_else(|| anyhow!("download expired"))?
        };
        let mut entry = entry.lock().await;
        // Another read may have finished or aborted while we waited.
        if !self
            .entries
            .lock()
            .map_err(|_| anyhow!("download lock failed"))?
            .contains_key(id)
        {
            bail!("download expired");
        }
        if entry.used.elapsed() >= IDLE || entry.path != scope || &entry.principal != principal {
            bail!("download expired or wrong scope or principal");
        }
        let more = if index == entry.next {
            let mut guard = ReadGuard {
                streams: self,
                id,
                keep: false,
            };
            guard.keep = entry.advance(&self.extra).await?;
            guard.keep
        } else if index == entry.next - 1 {
            entry.used = Instant::now();
            true
        } else {
            bail!("invalid download sequence");
        };
        let bytes = entry.last.clone();
        let next =
            more.then(|| format!("{}/transport/stream/{id}?chunk={}", entry.path, index + 1));
        drop(entry);
        // Intermediate reads are idempotent; after EOF the stream releases its file.
        Ok(
            json!({"statusCode":200,"headers":{"content-type":"application/octet-stream"},"body":base64::engine::general_purpose::STANDARD.encode(bytes),"bodyEncoding":"base64","streamNext":next}),
        )
    }
    fn remove_idle(entries: &mut Entries) {
        entries.retain(|_, entry| entry.try_lock().map_or(true, |e| e.used.elapsed() < IDLE));
    }
    pub fn expire(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            Self::remove_idle(&mut entries);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD;
    use futures_util::stream;

    fn decode(response: &Value) -> Vec<u8> {
        STANDARD.decode(response["body"].as_str().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn exact_final_chunk_has_no_empty_followup_even_with_empty_frames() {
        let streams = Streams::default();
        let principal = StreamPrincipal::Unauthenticated;
        let chunks = (0..7).flat_map(|i| {
            [
                Ok::<_, std::io::Error>(Bytes::from(vec![i; CHUNK])),
                Ok(Bytes::new()),
            ]
        });
        let (first, next) = streams
            .begin(
                "/api/files",
                Body::from_stream(stream::iter(chunks)),
                principal.clone(),
            )
            .await
            .unwrap();
        assert_eq!(first.len(), CHUNK);
        let second = streams.read(&next.unwrap(), &principal).await.unwrap();
        assert_eq!(decode(&second).len(), 2 * CHUNK);
        let next = second["streamNext"].as_str().unwrap();
        let last = streams.read(next, &principal).await.unwrap();
        let bytes = decode(&last);
        assert_eq!(bytes.len(), 4 * CHUNK);
        for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
            assert!(chunk.iter().all(|b| *b == i as u8 + 3));
        }
        assert!(last["streamNext"].is_null());
        assert!(streams.entries.lock().unwrap().is_empty());
        assert_eq!(streams.extra.available_permits(), EXTRA_MIB);
        assert!(streams.read(next, &principal).await.is_err());
    }

    #[tokio::test]
    async fn interrupted_partial_read_releases_stream_and_rejects_waiting_retry() {
        let streams = Streams::default();
        let principal = StreamPrincipal::Unauthenticated;
        let (closed, mut dropped) = tokio::sync::oneshot::channel::<()>();
        let body = stream::iter([Ok::<_, std::io::Error>(Bytes::from(vec![7; CHUNK + 3]))]).chain(
            stream::once(async move {
                let _hold = closed;
                std::future::pending().await
            }),
        );
        let (_, next) = streams
            .begin("/api/files", Body::from_stream(body), principal.clone())
            .await
            .unwrap();
        let next = next.unwrap();
        let mut read = Box::pin(streams.read(&next, &principal));
        let mut retry = Box::pin(streams.read(&next, &principal));
        assert!(futures_util::poll!(&mut read).is_pending());
        assert!(futures_util::poll!(&mut retry).is_pending());
        assert_eq!(streams.extra.available_permits(), EXTRA_MIB - 1);
        drop(read);
        assert!(streams.entries.lock().unwrap().is_empty());
        assert!(retry.await.is_err());
        assert!(matches!(
            dropped.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert_eq!(streams.extra.available_permits(), EXTRA_MIB);
        assert!(streams.read(&next, &principal).await.is_err());
    }

    #[tokio::test]
    async fn source_failure_removes_partial_continuation() {
        let streams = Streams::default();
        let principal = StreamPrincipal::Unauthenticated;
        let body = Body::from_stream(stream::iter([
            Ok(Bytes::from(vec![7; CHUNK + 5])),
            Err(std::io::Error::other("interrupted")),
            Ok(Bytes::from_static(b"tail")),
        ]));
        let (_, next) = streams
            .begin("/api/files", body, principal.clone())
            .await
            .unwrap();
        let next = next.unwrap();
        assert!(streams.read(&next, &principal).await.is_err());
        assert!(streams.read(&next, &principal).await.is_err());
        assert!(streams.entries.lock().unwrap().is_empty());
        assert_eq!(streams.extra.available_permits(), EXTRA_MIB);
    }

    #[tokio::test]
    async fn growth_pressure_falls_back_to_one_mib_and_idle_streams_are_reclaimed() {
        let streams = Streams::default();
        let principal = StreamPrincipal::Unauthenticated;
        let frame = Bytes::from(vec![42; 4 * CHUNK]);
        let mut paths = Vec::new();
        for _ in 0..MAX_STREAMS {
            let (_, next) = streams
                .begin("/api/files", Body::from(frame.clone()), principal.clone())
                .await
                .unwrap();
            paths.push(next.unwrap());
        }
        assert!(streams
            .begin("/api/files", Body::from(frame), principal.clone())
            .await
            .is_err());
        for (i, path) in paths.iter().enumerate() {
            let response = streams.read(path, &principal).await.unwrap();
            let expected = if i < EXTRA_MIB { 2 * CHUNK } else { CHUNK };
            assert_eq!(decode(&response).len(), expected);
        }
        assert_eq!(streams.extra.available_permits(), 0);
        for entry in streams.entries.lock().unwrap().values() {
            entry.try_lock().unwrap().used -= IDLE;
        }
        assert!(streams.read(&paths[0], &principal).await.is_err());
        streams.expire();
        assert!(streams.entries.lock().unwrap().is_empty());
        assert_eq!(streams.extra.available_permits(), EXTRA_MIB);
    }

    #[tokio::test]
    async fn continuations_require_the_starting_browser_and_literal_scope() {
        let browser = |id: &str, grantee: Option<&str>| {
            StreamPrincipal::Browser(crate::owner_trust::BrowserPrincipal {
                browser_id: id.into(),
                account_key_id: "account".into(),
                grantee_user_id: grantee.map(Into::into),
            })
        };
        let streams = Streams::default();
        let owner = browser("owner-browser", None);
        let (_, next) = streams
            .begin(
                "/api/threads/import-candidates",
                Body::from(vec![17u8; CHUNK + 7]),
                owner.clone(),
            )
            .await
            .unwrap();
        let next = next.unwrap();
        for other in [
            browser("grantee-browser", Some("grantee")),
            browser("owner-browser", Some("grantee")),
            browser("another-owner-browser", None),
            StreamPrincipal::Unauthenticated,
        ] {
            assert!(streams.read(&next, &other).await.is_err());
        }
        for prefix in [
            "/api/threads/zzz".into(),
            "/api/workspaces/zzz".into(),
            format!("/api/threads/{}", Uuid::new_v4()),
            "/api/threads/zzz/../..".into(),
        ] {
            assert!(streams
                .read(&next.replacen("/api", &prefix, 1), &owner)
                .await
                .is_err());
        }
        let last = streams.read(&next, &owner).await.unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(last["body"].as_str().unwrap())
                .unwrap(),
            vec![17u8; 7]
        );
    }
    #[tokio::test]
    async fn peer_download_scope_stays_under_peer_and_cannot_cross_owner_scope() {
        let streams = Streams::default();
        let (_, next) = streams
            .begin(
                "/api/peer/files/read?workspaceId=secret",
                Body::from(vec![3u8; CHUNK + 7]),
                StreamPrincipal::Unauthenticated,
            )
            .await
            .unwrap();
        let next = next.unwrap();
        assert!(next.starts_with("/api/peer/transport/stream/"));
        assert!(streams
            .read(
                &next.replacen("/api/peer", "/api", 1),
                &StreamPrincipal::Unauthenticated
            )
            .await
            .is_err());
        let last = streams
            .read(&next, &StreamPrincipal::Unauthenticated)
            .await
            .unwrap();
        assert!(last["streamNext"].is_null());
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(last["body"].as_str().unwrap())
                .unwrap(),
            vec![3u8; 7]
        );
        let (_, next) = streams
            .begin(
                "/api/config/runtime",
                Body::from(vec![4u8; CHUNK + 1]),
                StreamPrincipal::Unauthenticated,
            )
            .await
            .unwrap();
        assert!(streams
            .read(
                &next.unwrap().replacen("/api", "/api/peer", 1),
                &StreamPrincipal::Unauthenticated
            )
            .await
            .is_err());
    }
    #[tokio::test]
    async fn bounded_chunks_keep_scope_sequence_and_binary_bytes() {
        let streams = Streams::default();
        let scope = format!("/api/workspaces/{}", Uuid::new_v4());
        let bytes = (0..CHUNK * 4 + 9)
            .map(|n| (n % 251) as u8)
            .collect::<Vec<_>>();
        let (first, next) = streams
            .begin(
                &format!("{scope}/files/download"),
                Body::from(bytes.clone()),
                StreamPrincipal::Unauthenticated,
            )
            .await
            .unwrap();
        assert_eq!(first.len(), CHUNK);
        let next = next.unwrap();
        assert!(streams
            .read(
                &next.replace(&scope, "/api"),
                &StreamPrincipal::Unauthenticated
            )
            .await
            .is_err());
        assert!(streams
            .read(
                &next.replace("chunk=1", "chunk=2"),
                &StreamPrincipal::Unauthenticated
            )
            .await
            .is_err());
        let second = streams
            .read(&next, &StreamPrincipal::Unauthenticated)
            .await
            .unwrap();
        assert_eq!(
            streams
                .read(&next, &StreamPrincipal::Unauthenticated)
                .await
                .unwrap(),
            second
        );
        let third = streams
            .read(
                second["streamNext"].as_str().unwrap(),
                &StreamPrincipal::Unauthenticated,
            )
            .await
            .unwrap();
        assert!(third["streamNext"].is_null());
        let mut all = first.to_vec();
        all.extend(
            base64::engine::general_purpose::STANDARD
                .decode(second["body"].as_str().unwrap())
                .unwrap(),
        );
        all.extend(
            base64::engine::general_purpose::STANDARD
                .decode(third["body"].as_str().unwrap())
                .unwrap(),
        );
        assert_eq!(all, bytes);
        assert!(streams.entries.lock().unwrap().is_empty());
        let (_, next) = streams
            .begin(
                &scope,
                Body::from(vec![0u8; CHUNK]),
                StreamPrincipal::Unauthenticated,
            )
            .await
            .unwrap();
        assert!(next.is_none());
    }
}
