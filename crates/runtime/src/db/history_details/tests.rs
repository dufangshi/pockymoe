use super::*;
use crate::db::Database;

#[test]
fn codec_keeps_non_tools_small_details_and_unknown_json_exact() -> Result<()> {
    let text = "α\\u0000\\n😀".repeat(9000);
    let raw = format!(
        r#"{{"extra":{{"detailText":"nested"}},"detailText" : "{text}", "kind":"fileChange", "n":1.00}}"#
    );
    let encoded = StoredItem::encode(raw.clone())?;
    assert!(encoded.frame.is_some());
    assert_eq!(encoded.restore()?, raw);
    for item in [
        raw.replace("fileChange", "toolCall"),
        raw.replace(&text, "small"),
    ] {
        let encoded = StoredItem::encode(item.clone())?;
        assert!(encoded.frame.is_none());
        assert_eq!(encoded.restore()?, item);
    }
    let mut damaged = StoredItem::encode(raw)?;
    *damaged.frame.as_mut().unwrap().last_mut().unwrap() ^= 1;
    assert!(damaged.restore().is_err());
    Ok(())
}

#[test]
fn upgrade_preserves_wal_commits_once_and_requires_a_verified_backup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("device.sqlite");
    let backups = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("device.sqlite.pre-history-")
            })
            .collect::<Vec<_>>()
    };
    let db = Database::open(&path)?;
    assert!(backups().is_empty());
    db.with(|conn| {
        super::rollback::restore_search_v42(conn)?;
        conn.execute_batch(
            "ALTER TABLE thread_history_items DROP COLUMN detail_zstd;
                            DELETE FROM __remote_codex_runtime_migrations WHERE version>=43;",
        )?;
        Ok(())
    })?;
    drop(db);
    let mut old = Connection::open(&path)?;
    crate::db::register_search_functions(&old)?;
    old.execute_batch(
        "PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE);
        INSERT INTO kv(key,value) VALUES('wal-test','saved');",
    )?;
    assert!(dir.path().join("device.sqlite-wal").metadata()?.len() > 0);
    // A binding client must not migrate the history of a running older owner.
    crate::db::ensure_device_owner_trust(&old)?;
    let version = |c: &Connection| {
        c.query_row(
            "SELECT max(version) FROM __remote_codex_runtime_migrations",
            [],
            |r| r.get::<_, i64>(0),
        )
    };
    assert_eq!(version(&old)?, 42);
    let missing = dir.path().join("missing/device.sqlite");
    let error = crate::db::run_migrations(&mut old, &missing).unwrap_err();
    assert!(error.is::<crate::db::HistoryBackupError>());
    assert_eq!(version(&old)?, 42);
    assert!(!crate::db::table_columns(&old, "thread_history_items")?.contains("detail_zstd"));
    assert!(backups().is_empty());
    let db = Database::open(&path)?;
    db.set_kv("wal-test", "changed")?;
    drop(db);
    drop(old);
    drop(Database::open(&path)?);
    let files = backups();
    assert_eq!(files.len(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(files[0].metadata()?.permissions().mode() & 0o777, 0o600);
    }
    let copy = Connection::open_with_flags(&files[0], rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    assert_eq!(version(&copy)?, 42);
    assert_eq!(
        copy.query_row("SELECT value FROM kv WHERE key='wal-test'", [], |r| r
            .get::<_, String>(0))?,
        "saved"
    );
    Ok(())
}

#[test]
fn migration_resumes_and_exports_a_v42_snapshot_without_modifying_the_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test.sqlite");
    let old = dir.path().join("old.sqlite");
    let db = Database::open(&path)?;
    let detail =
        "Result:\nFile: file.txt\n\nBefore:\nold\n\nAfter:\n".to_owned() + &"new".repeat(30000);
    let raw = serde_json::to_string_pretty(&serde_json::json!({
        "kind":"fileChange", "id":"legacy", "text":"file", "detailText":detail,
    }))?;
    db.with(|conn| {
        super::rollback::restore_search_v42(conn)?;
        conn.execute_batch("ALTER TABLE thread_history_items DROP COLUMN detail_zstd;
                            DELETE FROM __remote_codex_runtime_migrations WHERE version>=43;")?;
        for id in ["a","b"] {
            conn.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                          VALUES(?1,'thread','turn',?1,?2,'then','then')",params![id,raw])?;
        }
        Ok(())
    })?;
    drop(db);
    let db = Database::open(&path)?;
    let reader = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let count = || {
        reader.query_row(
            "SELECT count(detail_zstd) FROM thread_history_items",
            [],
            |r| r.get::<_, i64>(0),
        )
    };
    assert_eq!(count()?, 0);
    assert!(!backfill_slice(&db, &reader)?);
    assert_eq!(count()?, 1);
    drop(db);
    let db = Database::open(&path)?;
    assert!(!backfill_slice(&db, &reader)?);
    assert!(backfill_slice(&db, &reader)?);
    assert_eq!(count()?, 2);
    let legacy = reader
        .query_row(
            "SELECT item_json, detail_zstd FROM thread_history_items LIMIT 1",
            [],
            StoredItem::read,
        )?
        .item()?
        .unwrap();
    assert_eq!(legacy.text, "file.txt");
    assert_eq!(legacy.extra["addedLines"], 1);
    Database::export_history_v42(&path, &old)?;
    assert_eq!(count()?, 2);
    assert!(Database::export_history_v42(&path, &old).is_err());
    {
        let copy = Connection::open(&old)?;
        assert!(!crate::db::table_columns(&copy, "thread_history_items")?.contains("detail_zstd"));
        assert_eq!(copy.query_row("SELECT count(*) FROM thread_history_items WHERE item_json=?1 AND updated_at='then'",[raw],|r|r.get::<_,i64>(0))?,2);
        assert_eq!(
            copy.query_row(
                "SELECT max(version) FROM __remote_codex_runtime_migrations",
                [],
                |r| r.get::<_, i64>(0)
            )?,
            42
        );
    }
    let upgraded = Database::open(&old)?;
    assert!(upgraded.get_kv(CURSOR)?.is_none());
    db.with(|conn| {
        conn.execute(
            "UPDATE thread_history_items SET detail_zstd=x'01' WHERE id='b'",
            [],
        )?;
        Ok(())
    })?;
    let failed = dir.path().join("failed.sqlite");
    assert!(Database::export_history_v42(&path, &failed).is_err());
    assert!(!failed.exists());
    Ok(())
}
