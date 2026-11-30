//! Private state in the plugin's data directory (`<database>.plugin-data/pockymoe.plane/`),
//! a port of `store.py`. Files are 0600 and the directory 0700:
//!
//! * `state.json`: cursor, epoch, counters, pending retries, recent errors;
//! * `journal.jsonl`: append-only and fsynced, one line per accepted (or given
//!   up) delivery and per `once` record. It is read before every delivery and
//!   written before the cursor moves: this is what prevents a second send;
//! * `recent.jsonl`: the last events seen, for the dry run;
//! * `salt`: random bytes for the message delimiters.
//!
//! The feed credential is not here: it is a saved upstream connection.
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{json, Value};

pub const RECENT_EVENTS: usize = 200;
pub const JOURNAL_COMPACT_LINES: usize = 5000;
pub const JOURNAL_KEEP_SECONDS: f64 = 30.0 * 86400.0;
pub const MAX_ERRORS: usize = 20;

pub fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().context("no parent directory")?;
    let mut tmp = tempfile::Builder::new().prefix(".tmp-").tempfile_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

pub fn read_json(path: &Path) -> Result<Option<Value>> {
    match std::fs::read(path) {
        Ok(data) => Ok(Some(serde_json::from_slice(&data).with_context(|| {
            format!(
                "{} is corrupt",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })?)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Lines of a JSON Lines file; torn lines (a crash mid-write) are skipped.
pub fn read_lines(path: &Path) -> Vec<Value> {
    std::fs::read(path)
        .map(|data| {
            data.split(|b| *b == b'\n')
                .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Append lines and fsync. A torn previous line must not swallow these.
pub fn append_lines(path: &Path, records: &[Value]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let mut data = Vec::new();
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > 0 {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = std::fs::File::open(path)?;
            f.seek(SeekFrom::End(-1))?;
            let mut last = [0u8; 1];
            f.read_exact(&mut last)?;
            if last[0] != b'\n' {
                data.push(b'\n');
            }
        }
    }
    for r in records {
        data.extend(serde_json::to_vec(r)?);
        data.push(b'\n');
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(path)?;
    f.write_all(&data)?;
    f.sync_all()?;
    Ok(())
}

pub fn default_state() -> Value {
    json!({
        "cursor": null,
        "epoch": null,
        "lastPollAt": null,
        "lastPollOk": null,
        "lastFeedStatus": null,
        "lastFeedError": null,
        "lastEventAt": null,
        "lastEventId": null,
        "head": null,
        "rules": {},
        "pending": {},
        "errors": [],
    })
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(Self { dir: dir.into() })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn state(&self) -> Result<Value> {
        let mut base = default_state();
        if let Some(Value::Object(saved)) = read_json(&self.path("state.json"))? {
            for (k, v) in saved {
                base[k] = v;
            }
        }
        Ok(base)
    }

    pub fn save_state(&self, state: &Value) -> Result<()> {
        atomic_write(&self.path("state.json"), &serde_json::to_vec(state)?)
    }

    pub fn salt(&self) -> Result<Vec<u8>> {
        let path = self.path("salt");
        if let Ok(data) = std::fs::read(&path) {
            if data.len() >= 16 {
                return Ok(data);
            }
        }
        let data: [u8; 32] = rand::random();
        atomic_write(&path, &data)?;
        Ok(data.to_vec())
    }

    /// key -> record.
    pub fn journal(&self) -> HashMap<String, Value> {
        read_lines(&self.path("journal.jsonl"))
            .into_iter()
            .filter_map(|r| Some((r.get("k")?.as_str()?.to_string(), r)))
            .collect()
    }

    pub fn append_journal(&self, records: &[Value]) -> Result<()> {
        append_lines(&self.path("journal.jsonl"), records)
    }

    /// Drop delivery records older than 30 days and behind the cursor once the
    /// journal is long; `once` records are kept forever.
    pub fn compact_journal(&self, cursor: Option<i64>, now: f64) -> Result<()> {
        let path = self.path("journal.jsonl");
        let lines = std::fs::read(&path)
            .map(|d| d.split(|b| *b == b'\n').filter(|l| !l.is_empty()).count())
            .unwrap_or(0);
        if lines < JOURNAL_COMPACT_LINES {
            return Ok(());
        }
        let mut keep: Vec<Value> = self
            .journal()
            .into_values()
            .filter(|r| {
                let old = now - r.get("ts").and_then(Value::as_f64).unwrap_or(0.0)
                    > JOURNAL_KEEP_SECONDS;
                let behind = matches!((cursor, r.get("eventId").and_then(Value::as_i64)), (Some(c), Some(e)) if e <= c);
                r.get("t").and_then(Value::as_str) == Some("once") || !(old && behind)
            })
            .collect();
        keep.sort_by(|a, b| {
            a["ts"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&b["ts"].as_f64().unwrap_or(0.0))
        });
        let mut data = Vec::new();
        for r in keep {
            data.extend(serde_json::to_vec(&r)?);
            data.push(b'\n');
        }
        atomic_write(&path, &data)
    }

    pub fn recent(&self) -> Vec<Value> {
        read_lines(&self.path("recent.jsonl"))
    }

    pub fn remember(&self, events: &[Value]) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let mut all = self.recent();
        all.extend(events.iter().cloned());
        let skip = all.len().saturating_sub(RECENT_EVENTS);
        let mut data = Vec::new();
        for e in &all[skip..] {
            data.extend(serde_json::to_vec(e)?);
            data.push(b'\n');
        }
        atomic_write(&self.path("recent.jsonl"), &data)
    }
}

pub fn now_iso(ts: f64) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

pub fn add_error(state: &mut Value, now: f64, place: &str, message: &str) {
    if !state["errors"].is_array() {
        state["errors"] = json!([]);
    }
    let errors = state["errors"].as_array_mut().unwrap();
    errors.insert(
        0,
        json!({"at": now_iso(now), "where": place, "message": message.chars().take(500).collect::<String>()}),
    );
    errors.truncate(MAX_ERRORS);
}
