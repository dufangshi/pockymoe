//! Downgrade only a private snapshot. The original database is never opened
//! for writing. Keep the migration guard until every frame has been decoded.
use super::{StoredItem, CURSOR};
use crate::db::{self, Database};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;
use std::time::Duration;

/// Preserve the pre-migration database once. The random suffix keeps a
/// restored older database from replacing or reusing a previous snapshot.
pub(in crate::db) fn backup_before_upgrade(source: &Path) -> Result<()> {
    let dir = source.parent().context("database directory missing")?;
    let mut name = source
        .file_name()
        .context("database filename missing")?
        .to_owned();
    name.push(format!(
        ".pre-history-{}.sqlite",
        uuid::Uuid::new_v4().simple()
    ));
    let original = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let file = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut copy = Connection::open(file.path())?;
        // The owner holds the write transaction. A locked or partial backup
        // must fail promptly instead of blocking service startup indefinitely.
        let step = rusqlite::backup::Backup::new(&original, &mut copy)?.step(-1)?;
        ensure!(
            matches!(step, rusqlite::backup::StepResult::Done),
            "incomplete history backup"
        );
        copy.execute_batch("PRAGMA journal_mode=DELETE;")?;
        db::register_search_functions(&copy)?;
        db::validate_database_before_migration(&copy)?;
    }
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join(name))?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

impl Database {
    pub fn export_history_v42(source: &Path, destination: &Path) -> Result<()> {
        db::validate_database_path(source)?;
        db::validate_database_path(destination)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let mut path = destination.as_os_str().to_owned();
            path.push(suffix);
            ensure!(
                !Path::new(&path).try_exists()?,
                "destination or journal already exists"
            );
        }
        let original = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let dir = destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let file = tempfile::NamedTempFile::new_in(dir)?;
        {
            let mut copy = Connection::open(file.path())?;
            rusqlite::backup::Backup::new(&original, &mut copy)?.run_to_completion(
                256,
                Duration::from_millis(5),
                None,
            )?;
            db::register_search_functions(&copy)?;
            db::validate_database_before_migration(&copy)?;
            let version: i64 = copy.query_row(
                "SELECT max(version) FROM __remote_codex_runtime_migrations",
                [],
                |r| r.get(0),
            )?;
            ensure!(
                matches!(version, 44..=46),
                "history rollback requires schema 44 to 46"
            );
            copy.execute_batch("PRAGMA journal_mode=DELETE;")?;
            let tx = copy.transaction()?;
            if version >= 46 {
                tx.execute_batch("DROP TABLE thread_answered_requests; DELETE FROM __remote_codex_runtime_migrations WHERE version=46;")?;
            }
            if version >= 45 {
                tx.execute_batch("DROP TABLE thread_deliveries; DELETE FROM __remote_codex_runtime_migrations WHERE version=45;")?;
            }
            let mut last = None;
            loop {
                let next = tx
                    .query_row(
                        "SELECT rowid, item_json, detail_zstd FROM thread_history_items
                     WHERE rowid>=?1 AND detail_zstd IS NOT NULL ORDER BY rowid LIMIT 1",
                        [last.unwrap_or(i64::MIN)],
                        |r| Ok((r.get::<_, i64>(0)?, StoredItem::read(r)?)),
                    )
                    .optional()?;
                let Some((id, stored)) = next else { break };
                tx.execute(
                    "UPDATE thread_history_items SET item_json=?1, detail_zstd=NULL WHERE rowid=?2",
                    params![stored.restore()?, id],
                )?;
                last = Some(id);
            }
            // Rebuild the v42 external-content index on the private copy.
            // A v44 streaming document has no trigrams until it settles.
            restore_search_v42(&tx)?;
            tx.execute_batch(
                "ALTER TABLE thread_history_items DROP COLUMN detail_zstd;
                 DELETE FROM __remote_codex_runtime_migrations WHERE version=43;",
            )?;
            tx.execute("DELETE FROM kv WHERE key=?1", [CURSOR])?;
            tx.commit()?;
            db::validate_database_before_migration(&copy)?;
        }
        file.as_file().sync_all()?;
        file.persist_noclobber(destination)?;
        Ok(())
    }
}

pub(super) fn restore_search_v42(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "DROP TRIGGER search_turn_settle;
         DROP TRIGGER search_history_insert;
         DROP TRIGGER search_history_update;
         DROP TRIGGER search_history_delete;
         DROP TRIGGER search_turn_delete;
         DROP TRIGGER search_thread_delete;
         DROP TRIGGER search_thread_insert;
         DROP TRIGGER search_thread_title;
         DROP TRIGGER search_thread_source;
         DROP VIEW search_history_projection;
         DROP TABLE search_documents_fts;
         DROP TABLE search_documents;
         DELETE FROM __remote_codex_runtime_migrations WHERE version=44;",
    )?;
    conn.execute_batch(include_str!("../../search_index.sql"))?;
    Ok(())
}
