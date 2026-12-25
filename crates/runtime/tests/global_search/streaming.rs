use super::*;
use pockymoe_protocol::{ThreadEventEnvelope, ThreadEventType};
use serde_json::Value;

const TIME: &str = "2030-01-01T00:00:00Z";

fn start(s: &Arc<Supervisor>, thread: &str) {
    s.spawn_live_item_persister();
    s.db.with(|c| {
        c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('active',?1,'inProgress',2)", [thread])?;
        Ok(())
    }).unwrap();
}

fn emit(s: &Supervisor, thread: &str, event_type: ThreadEventType, mut payload: Value) {
    payload["turnId"] = json!("active");
    s.bus.emit(ThreadEventEnvelope {
        event_type,
        thread_id: thread.into(),
        timestamp: TIME.into(),
        payload,
    });
}

fn append(s: &Supervisor, thread: &str, delta: &str) {
    emit(
        s,
        thread,
        ThreadEventType::ThreadOutputDelta,
        json!({"itemId":"reply","delta":delta}),
    );
    // Flush the coalescer without sleeping so each delta really commits.
    emit(s, thread, ThreadEventType::ThreadUpdated, json!({}));
}

fn snapshot(s: &Supervisor, thread: &str, status: &str, text: &str) {
    let event = if status == "running" {
        ThreadEventType::ThreadItemStarted
    } else {
        ThreadEventType::ThreadItemCompleted
    };
    emit(
        s,
        thread,
        event,
        json!({"item":{
            "id":"reply","kind":"agentMessage","phase":"commentary",
            "text":text,"status":status,"createdAt":TIME
        }}),
    );
}

fn count(s: &Supervisor, sql: &str) -> i64 {
    s.db.with(|c| Ok(c.query_row(sql, [], |r| r.get(0))?))
        .unwrap()
}

fn indexed(s: &Supervisor, needle: &str) -> i64 {
    s.db.with(|c| {
        Ok(c.query_row(
            "SELECT count(*) FROM search_documents_fts WHERE search_documents_fts MATCH ?1",
            [needle],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}

fn check_index(s: &Supervisor) {
    s.db.with(|c| {
        c.execute("INSERT INTO search_documents_fts(search_documents_fts,rank) VALUES('integrity-check',1)", [])?;
        Ok(())
    }).unwrap();
}

#[tokio::test]
async fn durable_deltas_only_tokenize_the_final_text() {
    let (_dir, s) = setup();
    let thread = spawn(&s, &workspace(&s), None).await.id;
    start(&s, &thread);
    measure_writes(&s);
    let reader = rusqlite::Connection::open_with_flags(
        &s.config.database_url,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let chunk = "provisional ".repeat(10) + "endpiece";
    let mut prefix = String::new();
    for _ in 0..256 {
        append(&s, &thread, &chunk);
        prefix.push_str(&chunk);
        let saved: String = reader.query_row(
            "SELECT json_extract(item_json,'$.text') FROM thread_history_items WHERE item_id='reply'",
            [], |r| r.get(0),
        ).unwrap();
        assert_eq!(saved, prefix);
    }
    assert_eq!(count(&s, "SELECT count(*) FROM writes"), 1);
    assert_eq!(indexed(&s, "provisional"), 0);
    assert_eq!(
        s.search_thread_messages(&thread, "endpieceprovisional", 10)
            .unwrap()["matches"][0]["itemId"],
        "reply"
    );
    check_index(&s);
    snapshot(&s, &thread, "completed", "replacement");
    append(&s, &thread, "duplicate");
    snapshot(&s, &thread, "completed", "replacement");
    emit(
        &s,
        &thread,
        ThreadEventType::ThreadTurnCompleted,
        json!({"status":"completed"}),
    );
    append(&s, &thread, "duplicate");
    assert_eq!(count(&s, "SELECT count(*) FROM writes"), 2);
    assert_eq!(indexed(&s, "replacement"), 1);
    assert_eq!(
        s.search_conversations("replacement", None, 10, 0).unwrap()["matches"][0]["text"],
        "replacement"
    );
    assert_eq!(
        s.search_conversations("provisional", None, 10, 0).unwrap()["matches"],
        json!([])
    );
    check_index(&s);
}

#[tokio::test]
async fn rollback_indexes_incomplete_replies_without_settling_the_original() {
    let (dir, s) = setup();
    let thread = spawn(&s, &workspace(&s), None).await.id;
    start(&s, &thread);
    append(&s, &thread, "persisted");
    append(&s, &thread, "prefix");
    assert_eq!(indexed(&s, "persistedprefix"), 0);
    let path = dir.path().join("rollback.sqlite");
    Database::export_history_v42(&s.config.database_url, &path).unwrap();
    let copy =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    // A v42 reader searches exclusively via FTS, including unfinished replies.
    let text: String = copy
        .query_row(
            "SELECT d.text FROM search_documents_fts f JOIN search_documents d ON d.id=f.rowid
             WHERE search_documents_fts MATCH 'persistedprefix' AND d.item_id='reply'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(text, "persistedprefix");
    assert_eq!(indexed(&s, "persistedprefix"), 0);
    append(&s, &thread, "afterexport");
    assert_eq!(
        s.search_thread_messages(&thread, "prefixafterexport", 1)
            .unwrap()["matches"][0]["text"],
        "persistedprefixafterexport"
    );
    check_index(&s);
}

#[tokio::test]
async fn live_and_indexed_hits_share_scope_order_and_pages() {
    let (dir, s) = setup();
    let ws = workspace(&s);
    let thread = spawn(&s, &ws, None).await.id;
    let other = dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let other_ws = s
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(other.to_string_lossy().into()),
            git_url: None,
            label: None,
        })
        .unwrap();
    start(&s, &thread);
    let body = "🙂中文 İSTANBUL %_ \"OR\"";
    insert_message(&s, &thread, "older", "old", "agentMessage", body);
    append(&s, &thread, body);
    insert_message(&s, &thread, "active", "steer", "userMessage", body);
    // All three timestamps tie. Updating and finalizing the middle hit must
    // keep its document id, even if the next page is fetched after the change.
    for status in ["running", "completed"] {
        snapshot(&s, &thread, status, &format!("{body} {status}"));
        for q in ["🙂", "中文", "🙂中文", "i\u{307}stanbul", "%_ \"OR\""] {
            let page = s.search_conversations(q, Some(&ws), 1, 0).unwrap();
            assert_eq!(page["matches"][0]["itemId"], "steer");
            assert_eq!(page["nextOffset"], 1);
            let next = s.search_conversations(q, None, 2, 1).unwrap();
            assert_eq!(next["matches"][0]["text"], format!("{body} {status}"));
            assert_eq!(next["matches"][1]["itemId"], "old");
            assert_eq!(next["hasMore"], false);
            assert_eq!(next["nextOffset"], Value::Null);
            assert_eq!(
                s.search_conversations(q, Some(&other_ws.id), 10, 0)
                    .unwrap()["matches"],
                json!([])
            );
            let local = s.search_thread_messages(&thread, q, 2).unwrap();
            assert_eq!(local["matches"][0]["itemId"], "reply");
            assert_eq!(local["matches"][1]["itemId"], "steer");
            assert_eq!(local["hasMore"], true);
        }
        check_index(&s);
    }
}

#[tokio::test]
async fn interrupted_failed_and_recovered_streams_index_the_last_commit() {
    for status in ["interrupted", "failed", "recovering"] {
        let (_dir, s) = setup();
        let thread = spawn(&s, &workspace(&s), None).await.id;
        start(&s, &thread);
        append(&s, &thread, "durableprefix");
        assert_eq!(indexed(&s, "durableprefix"), 0);
        let s = match status {
            "recovering" => {
                let config = s.config.clone();
                drop(s);
                let s = open(config);
                s.spawn_live_item_persister();
                s
            }
            "interrupted" => {
                s.interrupt(&thread).await.unwrap();
                s
            }
            _ => {
                emit(
                    &s,
                    &thread,
                    ThreadEventType::ThreadTurnCompleted,
                    json!({"status":status}),
                );
                s
            }
        };
        assert_eq!(
            s.db.with(|c| Ok(c.query_row(
                "SELECT status FROM thread_turns WHERE id='active'",
                [],
                |r| r.get::<_, String>(0)
            )?))
            .unwrap(),
            status
        );
        assert_eq!(indexed(&s, "durableprefix"), 1);
        append(&s, &thread, "staledelta");
        snapshot(&s, &thread, "running", "stalesnapshot");
        assert_eq!(
            s.search_thread_messages(&thread, "durableprefix", 5)
                .unwrap()["matches"][0]["text"],
            "durableprefix"
        );
        // A terminal replacement is authoritative even after turn settlement.
        snapshot(&s, &thread, "completed", "newtext");
        assert_eq!(indexed(&s, "durableprefix"), 0);
        assert_eq!(indexed(&s, "newtext"), 1);
        check_index(&s);
    }
}

#[tokio::test]
async fn imported_live_duplicates_and_deletes_leave_no_ghosts() {
    let (_dir, s) = setup();
    let thread = spawn(&s, &workspace(&s), None).await.id;
    start(&s, &thread);
    append(&s, &thread, "twintext");
    s.db.with(|c| {
        c.execute(
            "UPDATE threads SET source='local_codex_import' WHERE id=?1",
            [&thread],
        )?;
        Ok(())
    })
    .unwrap();
    insert_message(&s, &thread, "active", "twin", "agentMessage", "twintext");
    s.db.with(|c| {
        c.execute("UPDATE thread_history_items SET item_json=json_set(item_json,'$.status','completed') WHERE item_id='twin'", [])?;
        Ok(())
    }).unwrap();
    assert_eq!(indexed(&s, "twintext"), 1);
    for page in [
        s.search_conversations("twintext", None, 1, 0).unwrap(),
        s.search_thread_messages(&thread, "twintext", 1).unwrap(),
    ] {
        assert_eq!(page["matches"][0]["itemId"], "reply");
        assert_eq!(page["hasMore"], false);
    }
    s.db.with(|c| {
        c.execute("DELETE FROM thread_history_items WHERE item_id='reply'", [])?;
        Ok(())
    })
    .unwrap();
    assert_eq!(
        s.search_conversations("twintext", None, 1, 0).unwrap()["matches"][0]["itemId"],
        "twin"
    );
    append(&s, &thread, "pendingdelete");
    s.db.with(|c| {
        c.execute("DELETE FROM thread_turns WHERE id='active'", [])?;
        Ok(())
    })
    .unwrap();
    snapshot(&s, &thread, "completed", "latedeleted");
    assert_eq!(
        count(
            &s,
            "SELECT count(*) FROM search_documents WHERE turn_id='active'"
        ),
        0
    );
    assert_eq!(indexed(&s, "twintext"), 0);
    assert_eq!(
        s.search_conversations("pendingdelete", None, 1, 0).unwrap()["matches"],
        json!([])
    );
    check_index(&s);
}

fn measure_writes(s: &Supervisor) {
    // Count actual FTS5 document writes, including empty placeholders.
    s.db.with(|c| {
        c.execute_batch(
            "CREATE TEMP TABLE writes(id INTEGER);
            CREATE TEMP TRIGGER count_fts_writes AFTER INSERT ON search_documents_fts_docsize
            BEGIN INSERT INTO writes VALUES(NEW.id); END;",
        )?;
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn upgrade_preserves_existing_index_and_defers_resumed_reply() {
    let (_dir, s) = setup();
    let thread = spawn(&s, &workspace(&s), None).await.id;
    // Restore the original schema and triggers on a disposable database.
    s.db.with(|c| {
        c.execute_batch(
            "DELETE FROM __remote_codex_runtime_migrations WHERE version>=44;
            DROP TRIGGER search_turn_settle;
            DROP TRIGGER search_history_insert; DROP TRIGGER search_history_update;
            DROP TRIGGER search_history_delete; DROP TRIGGER search_turn_delete;
            DROP TRIGGER search_thread_delete; DROP TRIGGER search_thread_insert;
            DROP TRIGGER search_thread_title; DROP TRIGGER search_thread_source;
            DROP VIEW search_history_projection;
            DROP TABLE search_documents_fts; DROP TABLE search_documents;",
        )?;
        c.execute_batch(include_str!("../../src/search_index.sql"))?;
        Ok(())
    })
    .unwrap();
    start(&s, &thread);
    insert_message(&s, &thread, "old", "archive", "agentMessage", "archived");
    measure_writes(&s);
    for _ in 0..16 {
        append(&s, &thread, "legacy");
    }
    assert_eq!(count(&s, "SELECT count(*) FROM writes"), 16);
    let id = count(&s, "SELECT id FROM search_documents WHERE item_id='reply'");
    let config = s.config.clone();
    drop(s);
    let s = open(config);
    assert_eq!(indexed(&s, "archived"), 1);
    assert_eq!(indexed(&s, "legacy"), 1);
    assert_eq!(
        count(&s, "SELECT id FROM search_documents WHERE item_id='reply'"),
        id
    );
    s.spawn_live_item_persister();
    s.db.with(|c| {
        c.execute(
            "UPDATE thread_turns SET status='inProgress' WHERE id='active'",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    measure_writes(&s);
    for _ in 0..16 {
        append(&s, &thread, "resumed");
    }
    assert_eq!(count(&s, "SELECT count(*) FROM writes"), 1);
    assert_eq!(indexed(&s, "legacy"), 0);
    assert_eq!(
        s.search_conversations("legacyresumed", None, 1, 0).unwrap()["matches"][0]["itemId"],
        "reply"
    );
    check_index(&s);
    emit(
        &s,
        &thread,
        ThreadEventType::ThreadItemCompleted,
        json!({"item":{"id":"reply","kind":"agentMessage","text":"finished"}}),
    );
    assert_eq!(indexed(&s, "finished"), 1);
    assert_eq!(count(&s, "SELECT count(*) FROM writes"), 2);
    check_index(&s);
}
