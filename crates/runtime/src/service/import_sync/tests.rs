use super::*;
use std::fs;

fn meta(home: &Path, id: &str, base: Value) -> String {
    format!(
        "{}\n",
        json!({"type":"session_meta","payload":{"id":id,"cwd":home,"history_mode":"paginated","history_base":base}})
    )
}

fn turn(id: &str) -> String {
    [
        json!({"type":"task_started","turn_id":id}),
        json!({"type":"user_message","message":format!("用户 {id}")}),
        json!({"type":"agent_message","message":format!("answer {id}")}),
        json!({"type":"task_complete"}),
    ]
    .into_iter()
    .map(|payload| format!("{}\n", json!({"type":"event_msg","payload":payload})))
    .collect()
}

fn boundary(parent: &str, prefix: &str) -> Value {
    json!({"thread_id":parent,"end_ordinal_exclusive":prefix.lines().count(),"end_byte_offset":prefix.len()})
}

#[tokio::test]
async fn deeplink_and_resume_reconcile_reverted_rollouts_and_all_five_new_turns() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let fixture = automation::tests::supervisor(home);
    let state = Arc::new(
        Supervisor::new(
            fixture.config.clone(),
            Database::open(&home.join("imports.sqlite")).unwrap(),
            vec![Arc::new(crate::fake::FakeRuntime::new(Provider::Codex))],
        )
        .with_local_session_homes(LocalSessionHomes {
            codex_home: home.into(),
            claude_home: home.into(),
            grok_home: home.into(),
        }),
    );
    let sessions = home.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let old = sessions.join("rollout-root.jsonl");
    let head = sessions.join("rollout-next.jsonl");
    let prefix = meta(home, "root", Value::Null) + &turn("kept");
    fs::write(&old, format!("{prefix}{}", turn("discarded"))).unwrap();
    let db = Connection::open(home.join("state_5.sqlite")).unwrap();
    db.execute_batch("CREATE TABLE threads(id TEXT, rollout_path TEXT)")
        .unwrap();
    db.execute(
        "INSERT INTO threads VALUES('root',?1)",
        [old.to_str().unwrap()],
    )
    .unwrap();
    let link = || ImportThreadInput {
        provider: None,
        agent_id: None,
        session_id: "codex://threads/root".into(),
    };
    let initial = state.import_thread(link()).await.unwrap();
    assert_eq!(initial.turns.len(), 2);
    let id = initial.thread.id;
    let mut next = meta(home, "root", boundary("root", &prefix));
    for index in 1..=5 {
        next += &turn(&format!("new-{index}"));
    }
    fs::write(&head, &next).unwrap();
    let projection = Connection::open(home.join("thread_history_1.sqlite")).unwrap();
    projection.execute_batch("CREATE TABLE thread_turns(thread_id TEXT, turn_id TEXT, status TEXT, error_json TEXT, started_at INTEGER, rollout_ordinal INTEGER);
        CREATE TABLE thread_items(thread_id TEXT, turn_id TEXT, item_type TEXT, item_json TEXT, created_at_ms INTEGER, rollout_ordinal INTEGER);
        INSERT INTO thread_turns VALUES('root','discarded','completed',NULL,NULL,6),('root','kept','completed',NULL,NULL,1),('next','new-5','completed',NULL,NULL,22);
        INSERT INTO thread_items VALUES('root','kept','agentMessage','{\"text\":\"discarded late item\"}',1,6),('next','new-5','agentMessage','{\"text\":\"from projection\"}',1,23);").unwrap();
    db.execute(
        "UPDATE threads SET rollout_path=?1",
        [head.to_str().unwrap()],
    )
    .unwrap();
    for _ in 0..2 {
        let latest = state.import_thread(link()).await.unwrap();
        assert_eq!(latest.thread.id, id);
        assert_eq!(latest.total_turn_count, Some(6));
        assert_eq!(latest.turns.last().unwrap().id, "new-5");
        let full = state
            .get_thread_detail_page(&id, Some(1), None, false)
            .await
            .unwrap();
        assert!(full.turns[0]
            .items
            .iter()
            .any(|item| item.text == "from projection"));
        let early = state
            .get_thread_detail_page(&id, Some(3), Some("new-3"), false)
            .await
            .unwrap();
        assert_eq!(
            early
                .turns
                .iter()
                .map(|turn| turn.id.as_str())
                .collect::<Vec<_>>(),
            ["kept", "new-1", "new-2"]
        );
        assert!(!early.turns[0]
            .items
            .iter()
            .any(|item| item.text == "discarded late item"));
    }
    fs::write(&head, next.clone() + &turn("later")).unwrap();
    let resumed = state.resume_thread(&id).await.unwrap();
    assert_eq!(
        resumed.thread.provider_session_id.as_deref(),
        Some("codex::root")
    );
    assert_eq!(resumed.turns.last().unwrap().id, "later");
    fs::write(&head, next).unwrap();
    let preserved = state.import_thread(link()).await.unwrap();
    assert_eq!(preserved.total_turn_count, Some(7));
    fs::remove_file(old).unwrap();
    assert!(state.import_thread(link()).await.is_err());
    assert_eq!(state.load_turns_meta(&id).unwrap().len(), 7);
}

#[tokio::test]
async fn sync_retains_supervisor_turns_and_shared_fork_ids_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let fixture = automation::tests::supervisor(home);
    let state = Arc::new(
        Supervisor::new(
            fixture.config.clone(),
            Database::open(&home.join("imports.sqlite")).unwrap(),
            vec![Arc::new(crate::fake::FakeRuntime::new(Provider::Codex))],
        )
        .with_local_session_homes(LocalSessionHomes {
            codex_home: home.into(),
            claude_home: home.into(),
            grok_home: home.into(),
        }),
    );
    let sessions = home.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let path = sessions.join("rollout-parent.jsonl");
    let prefix = meta(home, "parent", Value::Null) + &turn("ancestor");
    fs::write(&path, prefix.clone() + &turn("local")).unwrap();
    let link = |name: &str| ImportThreadInput {
        provider: None,
        agent_id: None,
        session_id: format!("codex://threads/{name}"),
    };
    let parent = state.import_thread(link("parent")).await.unwrap().thread.id;
    state
        .db
        .with(|conn| {
            conn.execute(
                "UPDATE thread_turns SET origin='owner',model='local-model' WHERE id='local'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    fs::write(
        &path,
        prefix.clone() + &turn("missing") + &turn("local") + &turn("new"),
    )
    .unwrap();
    state.import_thread(link("parent")).await.unwrap();
    let records = state.load_turns_meta(&parent).unwrap();
    assert_eq!(records.len(), 4);
    assert_eq!(records[2].model.as_deref(), Some("local-model"));
    fs::write(&path, &prefix).unwrap();
    state.import_thread(link("parent")).await.unwrap();
    assert_eq!(state.load_turns_meta(&parent).unwrap().len(), 4);
    let fork = sessions.join("rollout-fork.jsonl");
    let mut child = meta(home, "fork", boundary("parent", &prefix)) + &turn("other");
    for _ in 0..2 {
        fs::write(&fork, &child).unwrap();
        let imported = state.import_thread(link("fork")).await.unwrap();
        assert_ne!(imported.turns[0].id, "ancestor");
        assert_eq!(imported.turns[0].items[0].text, "用户 ancestor");
        let original: String = state
            .db
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT history_copy_of FROM thread_turns WHERE id=?1",
                    [&imported.turns[0].id],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(original, "ancestor");
        child += &turn("extra");
    }
}

#[test]
fn rollback_can_remove_every_turn_and_invalid_ordinals_fail() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    fs::create_dir(home.join("sessions")).unwrap();
    let path = home.join("sessions/rollout-root.jsonl");
    let content = meta(home, "root", Value::Null) + &turn("removed");
    let rollback = json!({"type":"event_msg","ordinal":5,"payload":{"type":"thread_rolled_back","num_turns":1}});
    fs::write(&path, format!("{content}{rollback}\n")).unwrap();
    let session = crate::local_sessions::find_codex_session(home, "root")
        .unwrap()
        .unwrap();
    assert!(session.turns.is_empty() && session.history_branch.is_some());
    fs::write(
        &path,
        format!("{content}{}\n", json!({"ordinal":100,"type":"event_msg"})),
    )
    .unwrap();
    assert!(crate::local_sessions::find_codex_session(home, "root").is_err());
}

#[test]
fn nested_fork_uses_absolute_ordinals_and_archived_parent_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let archived = home.join("archived_sessions");
    let sessions = home.join("sessions");
    fs::create_dir_all(&archived).unwrap();
    fs::create_dir_all(&sessions).unwrap();
    let first = meta(home, "parent", Value::Null) + &turn("first");
    fs::write(
        archived.join("rollout-parent.jsonl.zst"),
        zstd::encode_all((first.clone() + &turn("discarded")).as_bytes(), 1).unwrap(),
    )
    .unwrap();
    let middle = meta(home, "middle", boundary("parent", &first)) + &turn("second");
    fs::write(sessions.join("rollout-middle.jsonl"), &middle).unwrap();
    let mut base = boundary("middle", &middle);
    base["end_ordinal_exclusive"] = json!(first.lines().count() + middle.lines().count());
    let head = sessions.join("rollout-child.jsonl");
    fs::write(&head, meta(home, "child", base.clone()) + &turn("third")).unwrap();
    let imported = crate::local_sessions::find_codex_session(home, "child")
        .unwrap()
        .unwrap();
    assert_eq!(
        imported
            .turns
            .iter()
            .map(|turn| turn.id.as_str())
            .collect::<Vec<_>>(),
        ["first", "second", "third"]
    );
    base["end_byte_offset"] = json!(middle.len() - 1);
    fs::write(&head, meta(home, "child", base)).unwrap();
    assert!(crate::local_sessions::find_codex_session(home, "child").is_err());
    fs::write(&head, meta(home, "child", boundary("child", &middle))).unwrap();
    assert!(crate::local_sessions::find_codex_session(home, "child").is_err());
}
