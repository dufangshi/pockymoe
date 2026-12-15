//! A history row owns both its queryable JSON and its optional Zstandard frame.
//! Keeping the frame last lets SQLite read the earlier columns without fetching
//! the rest of an overflow chain. Deletes, rewinds and replacements are atomic.
use anyhow::{ensure, Context, Result};
use pockymoe_protocol::ThreadHistoryItemDto;
use rusqlite::{params, Connection, Row};
use serde::Deserialize;
use serde_json::value::RawValue;
use uuid::Uuid;

const MIN_LITERAL: usize = 64 * 1024;
// Bound both compression work and allocation from an untrusted frame header.
// Larger literals remain readable in the original format.
const MAX_LITERAL: usize = 64 * 1024 * 1024;

pub(super) fn migrate(conn: &Connection) -> Result<()> {
    if !super::table_columns(conn, "thread_history_items")?.contains("detail_zstd") {
        conn.execute_batch("ALTER TABLE thread_history_items ADD COLUMN detail_zstd BLOB")?;
    }
    Ok(())
}

// Borrow the exact top-level JSON token, including quotes and escapes. A raw
// transcript must survive migration byte for byte, including its key order,
// nested fields, whitespace and any unknown fields added by other versions.
#[derive(Deserialize)]
struct Tool<'a> {
    kind: &'a str,
    #[serde(borrow, rename = "detailText")]
    detail: &'a RawValue,
}

impl Tool<'_> {
    fn offset(&self, json: &str) -> usize {
        self.detail.get().as_ptr() as usize - json.as_ptr() as usize
    }
}

pub(crate) struct StoredItem {
    pub json: String,
    pub frame: Option<Vec<u8>>,
}

impl StoredItem {
    pub fn encode(json: String) -> Result<Self> {
        Ok(Self::compress(&json)?.unwrap_or(Self { json, frame: None }))
    }

    fn compress(json: &str) -> Result<Option<Self>> {
        if json.len() < MIN_LITERAL {
            return Ok(None);
        }
        let Ok(tool) = serde_json::from_str::<Tool>(json) else {
            return Ok(None);
        };
        let literal = tool.detail.get();
        if !matches!(tool.kind, "commandExecution" | "fileChange")
            || !(MIN_LITERAL..=MAX_LITERAL).contains(&literal.len())
            || !literal.starts_with('"')
        {
            return Ok(None);
        }
        let mut compressor = zstd::bulk::Compressor::new(1)?;
        compressor.include_checksum(true)?;
        let frame = compressor.compress(literal.as_bytes())?;
        if frame.len() + 4 >= literal.len() {
            return Ok(None);
        }
        let start = tool.offset(json);
        let mut header = String::with_capacity(json.len() - literal.len() + 4);
        header.push_str(&json[..start]);
        header.push_str("null");
        header.push_str(&json[start + literal.len()..]);
        Ok(Some(Self {
            json: header,
            frame: Some(frame),
        }))
    }

    /// Select item_json and detail_zstd together from the same snapshot.
    pub fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            json: row.get("item_json")?,
            frame: row.get("detail_zstd")?,
        })
    }

    pub fn bytes(&self) -> u64 {
        (self.json.len() + self.frame.as_ref().map_or(0, Vec::len)) as u64
    }

    pub fn restore(mut self) -> Result<String> {
        let Some(frame) = self.frame else {
            return Ok(self.json);
        };
        let tool = serde_json::from_str::<Tool>(&self.json).context("invalid history header")?;
        ensure!(
            matches!(tool.kind, "commandExecution" | "fileChange") && tool.detail.get() == "null",
            "compressed history detail does not match its header"
        );
        let size = zstd::zstd_safe::get_frame_content_size(&frame)
            .ok()
            .flatten()
            .filter(|&n| n <= MAX_LITERAL as u64)
            .context("invalid history detail size")? as usize;
        let bytes =
            zstd::bulk::decompress(&frame, size).context("invalid compressed history detail")?;
        ensure!(
            bytes.len() == size && bytes.first() == Some(&b'"') && bytes.last() == Some(&b'"'),
            "invalid history detail literal"
        );
        let start = tool.offset(&self.json);
        self.json
            .replace_range(start..start + 4, std::str::from_utf8(&bytes)?);
        Ok(self.json)
    }

    pub fn item(self) -> Result<Option<ThreadHistoryItemDto>> {
        let compressed = self.frame.is_some();
        let raw = self.restore()?;
        let mut item = match serde_json::from_str(&raw) {
            Ok(item) => item,
            // Keep the existing tolerance for unsupported legacy item kinds.
            Err(_) if !compressed => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        crate::history::normalize_legacy_file_change(&mut item);
        Ok(Some(item))
    }
}

pub(crate) enum Write {
    Event,
    Final,
    Replace,
    Insert,
}

impl Write {
    pub fn save(
        &self,
        conn: &Connection,
        thread: &str,
        turn: &str,
        item: &ThreadHistoryItemDto,
        created: &str,
        updated: &str,
    ) -> Result<()> {
        let stored = StoredItem::encode(serde_json::to_string(item)?)?;
        self.save_encoded(conn, thread, turn, &item.id, &stored, (created, updated))
    }

    pub fn save_encoded(
        &self,
        conn: &Connection,
        thread: &str,
        turn: &str,
        item_id: &str,
        stored: &StoredItem,
        (created, updated): (&str, &str),
    ) -> Result<()> {
        if matches!(self, Self::Insert) {
            conn.prepare_cached(
                "INSERT INTO thread_history_items(id, thread_id, turn_id, item_id, item_json, created_at, updated_at, detail_zstd)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)"
            )?.execute(params![Uuid::new_v4().to_string(), thread, turn, item_id, stored.json, created, updated, stored.frame])?;
        } else {
            // Late nonterminal events cannot replace a completed snapshot.
            // Imports and deltas replace the full JSON. Streamed prose keeps its first
            // emission time, even if the final snapshot has a different one.
            conn.prepare_cached(
                "INSERT INTO thread_history_items(id, thread_id, turn_id, item_id, item_json, created_at, updated_at, detail_zstd)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(thread_id, turn_id, item_id) DO UPDATE SET
                    item_json=CASE WHEN NOT ?9 AND excluded.detail_zstd IS NULL
                      AND json_extract(thread_history_items.item_json,'$.kind') IN ('userMessage','agentMessage')
                      AND json_type(thread_history_items.item_json,'$.createdAt')='text'
                      THEN json_set(excluded.item_json,'$.createdAt',json_extract(thread_history_items.item_json,'$.createdAt'))
                      ELSE excluded.item_json END,
                    detail_zstd=excluded.detail_zstd, updated_at=excluded.updated_at
                 WHERE NOT ?10 OR COALESCE(json_extract(thread_history_items.item_json, '$.status'), '')
                           NOT IN ('completed', 'failed', 'interrupted')
                    OR json_extract(excluded.item_json, '$.status')
                           IN ('completed', 'failed', 'interrupted')"
            )?.execute(params![Uuid::new_v4().to_string(), thread, turn, item_id, stored.json, created, updated, stored.frame, matches!(self, Self::Replace), matches!(self, Self::Event)])?;
        }
        Ok(())
    }
}

const CURSOR: &str = "storage.historyDetailZstd.v1";

/// Scan on a separate connection and compress outside the writer lock. One
/// candidate or 1024 headers per slice. The CAS protects against a concurrent
/// update (including cleanup) or reuse of a deleted rowid.
pub(crate) fn backfill_slice(db: &super::Database, reader: &Connection) -> Result<bool> {
    let cursor = db.get_kv(CURSOR)?;
    if cursor.as_deref() == Some("done") {
        return Ok(true);
    }
    let from = cursor
        .as_deref()
        .map(str::parse::<i64>)
        .transpose()?
        .unwrap_or(i64::MIN);
    let mut last = None;
    let mut change = None;
    {
        let mut query = reader.prepare_cached(
            "SELECT rowid, CASE WHEN detail_zstd IS NULL AND octet_length(item_json) >= ?2
               THEN item_json END
             FROM thread_history_items WHERE rowid > ?1 ORDER BY rowid LIMIT 1024",
        )?;
        let mut rows = query.query(params![from, MIN_LITERAL])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            last = Some(id);
            if let Some(json) = row.get::<_, Option<String>>(1)? {
                if let Some(stored) = StoredItem::compress(&json)? {
                    change = Some((id, json, stored));
                }
                break;
            }
        }
    }
    db.with(|conn| {
        let tx = conn.unchecked_transaction()?;
        if let Some((id, original, stored)) = change {
            tx.execute("UPDATE thread_history_items SET item_json=?1, detail_zstd=?2
                        WHERE rowid=?3 AND detail_zstd IS NULL AND item_json=?4",
                       params![stored.json, stored.frame, id, original])?;
        }
        tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                   params![CURSOR, last.map(|n| n.to_string()).unwrap_or_else(|| "done".into())])?;
        tx.commit()?;
        Ok(last.is_none())
    })
}

mod rollback;
pub(super) use rollback::backup_before_upgrade;

#[cfg(test)]
mod tests;
