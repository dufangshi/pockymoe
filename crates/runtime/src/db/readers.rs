//! Snapshot reads for expensive history pages. The writer stays available to
//! commit streamed output while sqlite scans the requested turns.
use super::{register_search_functions, Database};
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::Mutex as AsyncMutex;

pub(crate) enum HistoryRead {
    Summary,
    Full,
}

pub(super) struct Connections {
    // Drop in this order so the final writer can checkpoint the WAL. A read
    // already executing on the blocking pool can outlive its HTTP request.
    readers: [Arc<AsyncMutex<Connection>>; 2],
    pub(super) writer: Mutex<Connection>,
    reader_stats: Usage,
    pub(super) writer_stats: Usage,
    // Keep the OS lock until all SQLite use has ended; never unlink its inode.
    _owner: crate::owner_lock::OwnerLock,
}

impl Connections {
    pub(super) fn open(
        path: &Path,
        writer: Connection,
        owner: crate::owner_lock::OwnerLock,
    ) -> Result<Self> {
        let open = |cache_kib: i32| -> Result<_> {
            let reader = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            reader.pragma_update(None, "query_only", true)?;
            reader.pragma_update(None, "cache_size", -cache_kib)?;
            register_search_functions(&reader)?;
            Ok(Arc::new(AsyncMutex::new(reader)))
        };
        Ok(Self {
            // Cache targets grow on demand. A separate working set keeps a
            // full export from evicting the pages used for short summaries.
            readers: [open(4 * 1024)?, open(16 * 1024)?],
            writer: Mutex::new(writer),
            reader_stats: Usage::default(),
            writer_stats: Usage::default(),
            _owner: owner,
        })
    }
}

impl Database {
    /// One committed snapshot for the entire page, including its cursor and
    /// count. Wait asynchronously *before* scheduling CPU or I/O work. Never
    /// pin a WAL snapshot across an await or queue unbounded blocking jobs.
    pub(crate) async fn read_snapshot<T: Send + 'static>(
        &self,
        view: HistoryRead,
        query: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let pool = self.connections.clone();
        let start = Instant::now();
        // Full turns and exports may expand very large frames. Allow only
        // one such job at a time. Summaries can use either connection.
        let reader = match view {
            HistoryRead::Full => pool.readers[1].clone().lock_owned().await,
            HistoryRead::Summary => tokio::select! {
                biased;
                first = pool.readers[0].clone().lock_owned() => first,
                second = pool.readers[1].clone().lock_owned() => second,
            },
        };
        tokio::task::spawn_blocking(move || {
            let _usage = pool.reader_stats.acquired(start);
            let mut reader = reader;
            let tx = reader.transaction()?;
            let result = query(&tx)?;
            tx.commit()?;
            Ok(result)
        })
        .await
        .context("history reader task failed")?
    }

    /// Cumulative, per Supervisor. Contains no query text, paths or IDs.
    pub fn access_metrics(&self) -> Value {
        json!({
            "readerCount": self.connections.readers.len(),
            "readers": self.connections.reader_stats.snapshot(),
            "writer": self.connections.writer_stats.snapshot(),
        })
    }
}

#[derive(Default)]
pub(super) struct Usage {
    calls: AtomicU64,
    active: AtomicU64,
    wait_us: AtomicU64,
    max_wait_us: AtomicU64,
    hold_us: AtomicU64,
    max_hold_us: AtomicU64,
}

impl Usage {
    pub(super) fn acquired(&self, start: Instant) -> Holding<'_> {
        let now = Instant::now();
        let wait = now.duration_since(start).as_micros() as u64;
        self.calls.fetch_add(1, Relaxed);
        self.active.fetch_add(1, Relaxed);
        self.wait_us.fetch_add(wait, Relaxed);
        self.max_wait_us.fetch_max(wait, Relaxed);
        Holding(self, now)
    }

    fn snapshot(&self) -> Value {
        json!({
            "calls": self.calls.load(Relaxed),
            "active": self.active.load(Relaxed),
            "waitUs": self.wait_us.load(Relaxed),
            "maxWaitUs": self.max_wait_us.load(Relaxed),
            "holdUs": self.hold_us.load(Relaxed),
            "maxHoldUs": self.max_hold_us.load(Relaxed),
        })
    }
}

pub(super) struct Holding<'a>(&'a Usage, Instant);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        let elapsed = self.1.elapsed().as_micros() as u64;
        self.0.active.fetch_sub(1, Relaxed);
        self.0.hold_us.fetch_add(elapsed, Relaxed);
        self.0.max_hold_us.fetch_max(elapsed, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::sync::oneshot;
    use HistoryRead::{Full, Summary};

    fn value(conn: &Connection) -> Result<String> {
        Ok(conn.query_row("SELECT value FROM kv WHERE key='probe'", [], |r| r.get(0))?)
    }

    #[tokio::test]
    async fn an_active_reader_sees_one_snapshot_while_a_writer_and_reader_make_progress() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Database::open(&dir.path().join("db.sqlite")).unwrap());
        db.set_kv("probe", "before").unwrap();
        let (ready, start) = oneshot::channel();
        let (done, proceed) = std::sync::mpsc::channel();
        let other = db.clone();
        let read = tokio::spawn(async move {
            other
                .read_snapshot(Summary, move |c| {
                    assert_eq!(value(c)?, "before");
                    ready.send(()).unwrap();
                    proceed.recv_timeout(Duration::from_secs(10))?;
                    value(c)
                })
                .await
        });
        start.await.unwrap();
        db.set_kv("probe", "after").unwrap();
        assert_eq!(db.read_snapshot(Summary, value).await.unwrap(), "after");
        done.send(()).unwrap();
        assert_eq!(read.await.unwrap().unwrap(), "before");
        assert!(db
            .read_snapshot(Summary, |c| Ok(c.execute("DELETE FROM kv", [])?))
            .await
            .is_err());
        assert_eq!(db.read_snapshot(Summary, value).await.unwrap(), "after");
        let stats = db.access_metrics();
        assert_eq!(stats["readers"]["calls"], 4);
        assert_eq!(stats["readers"]["active"], 0);
        assert_eq!(stats["writer"]["active"], 0);
    }

    #[tokio::test]
    async fn full_history_reads_leave_a_reader_available_for_summaries() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
        db.set_kv("probe", "live").unwrap();
        let busy = db.connections.readers[1].lock().await;
        let queued = db.read_snapshot(Full, value);
        tokio::pin!(queued);
        tokio::select! {
            biased;
            _ = &mut queued => panic!("full read took the summary reader"),
            result = db.read_snapshot(Summary, value) => assert_eq!(result.unwrap(), "live"),
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("summary blocked by export"),
        }
        drop(busy);
        assert_eq!(queued.await.unwrap(), "live");
    }

    #[tokio::test]
    async fn cancellation_cannot_release_database_ownership_under_live_readers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let db = Arc::new(Database::open(&path).unwrap());
        let mut release = Vec::new();
        for _ in 0..2 {
            let other = db.clone();
            let (ready, start) = oneshot::channel();
            let (done, proceed) = std::sync::mpsc::channel();
            let read = tokio::spawn(async move {
                other
                    .read_snapshot(Summary, move |c| {
                        c.query_row("SELECT count(*) FROM kv", [], |_| Ok(()))?;
                        ready.send(()).unwrap();
                        proceed.recv_timeout(Duration::from_secs(10))?;
                        Ok(())
                    })
                    .await
            });
            start.await.unwrap();
            read.abort();
            assert!(read.await.unwrap_err().is_cancelled());
            release.push(done);
        }
        assert_eq!(db.access_metrics()["readers"]["active"], 2);
        let queued = db.read_snapshot(Summary, |_| -> Result<()> { panic!("pool saturation") });
        assert!(tokio::time::timeout(Duration::from_millis(30), queued)
            .await
            .is_err());
        let held = Arc::downgrade(&db.connections);
        drop(db);
        assert!(Database::open(&path).is_err());
        for done in release {
            done.send(()).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while held.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        // OwnerLock::drop may still be releasing the file after the final Arc
        // gave up its strong reference. prepare_unowned handles that overlap.
        assert!(Database::prepare_unowned(&path).unwrap());
    }
}
