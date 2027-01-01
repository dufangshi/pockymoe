use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Provider};
use pockymoe_runtime::{
    fake::FakeRuntime,
    interaction::{SendInput, TranscriptQuery},
    Database, RuntimeConfig, Supervisor,
};
use rusqlite::params;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

fn setup() -> (tempfile::TempDir, Arc<Supervisor>) {
    setup_with(|runtime| runtime)
}
fn setup_with(
    runtime: impl Fn(FakeRuntime) -> FakeRuntime,
) -> (tempfile::TempDir, Arc<Supervisor>) {
    let dir = tempfile::tempdir().unwrap();
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.path().into(),
        database_url: dir.path().join("db.sqlite"),
        app_name: "test".into(),
        app_version: "test".into(),
        environment: "test".into(),
        auth_required: false,
        admin_username: None,
        admin_password: None,
        session_secret: None,
        relay_server_url: Some("https://relay.example.test".into()),
        web_origin: None,
        relay_agent_token: None,
        enabled_providers: vec![Provider::Codex, Provider::Acp],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    };
    let db = Database::open(&config.database_url).unwrap();
    let state = Arc::new(Supervisor::new(
        config,
        db,
        vec![
            Arc::new(runtime(FakeRuntime::new(Provider::Codex))),
            Arc::new(runtime(FakeRuntime::new(Provider::Acp))),
        ],
    ));
    state.spawn_live_item_persister();
    (dir, state)
}

fn setup_dsh_with_failure(failure: &str) -> (tempfile::TempDir, Arc<Supervisor>) {
    let dir = tempfile::tempdir().unwrap();
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.path().into(),
        database_url: dir.path().join("db.sqlite"),
        app_name: "test".into(),
        app_version: "test".into(),
        environment: "test".into(),
        auth_required: false,
        admin_username: None,
        admin_password: None,
        session_secret: None,
        relay_server_url: None,
        web_origin: None,
        relay_agent_token: None,
        enabled_providers: vec![Provider::Acp],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    };
    let db = Database::open(&config.database_url).unwrap();
    let runtime = FakeRuntime::new(Provider::Acp);
    runtime.fail_next_turn_before_admission(failure);
    let state = Arc::new(Supervisor::new(config, db, vec![Arc::new(runtime)]));
    state.spawn_live_item_persister();
    (dir, state)
}

async fn deepseek_thread(s: &Supervisor) -> String {
    let ws = s
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(s.config.workspace_root.to_string_lossy().into()),
            git_url: None,
            label: Some("test".into()),
        })
        .unwrap();
    s.create_thread(CreateThreadInput {
        workspace_id: ws.id,
        title: None,
        provider: Some(Provider::Acp),
        agent_id: Some("deepseek".into()),
        model: "deepseek-v4.1".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: None,
    })
    .await
    .unwrap()
    .id
}
async fn thread(s: &Supervisor, p: Provider) -> String {
    let ws = s
        .list_workspaces()
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            s.create_workspace(CreateWorkspaceInput {
                abs_path: Some(s.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap()
        });
    s.create_thread(CreateThreadInput {
        workspace_id: ws.id,
        title: None,
        provider: Some(p),
        agent_id: Some(if p == Provider::Acp { "grok" } else { "codex" }.into()),
        model: "ios-e2e-stream".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: None,
    })
    .await
    .unwrap()
    .id
}
fn send(from: &str, text: &str, notify: bool, key: &str) -> SendInput {
    SendInput {
        delivery: "queue".into(),
        notify_delivery: "inbox".into(),
        text: text.into(),
        from_thread_id: Some(from.into()),
        notify_on_complete: notify,
        client_request_id: Some(key.into()),
        subject: None,
        kind: Some("task".into()),
        in_reply_to: None,
        interrupt_reason: None,
        topic_key: None,
        retry_failed: false,
        timing_unspecified: false,
    }
}

fn decrypt_publication(envelope: &Value) -> Value {
    use aes_gcm::{
        aead::{Aead, KeyInit, Payload},
        Aes256Gcm, Nonce,
    };
    use base64::Engine;
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/public-link-v2.json")).unwrap();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let key = b64.decode(fixture["key"].as_str().unwrap()).unwrap();
    let iv = b64.decode(envelope["iv"].as_str().unwrap()).unwrap();
    let ciphertext = b64
        .decode(envelope["ciphertext"].as_str().unwrap())
        .unwrap();
    let plaintext = Aes256Gcm::new_from_slice(&key)
        .unwrap()
        .decrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: &ciphertext,
                aad: b"pockymoe-public-link-v1",
            },
        )
        .unwrap();
    serde_json::from_slice(&plaintext).unwrap()
}

#[tokio::test]
async fn publication_selects_history_and_includes_future_until_revoked() {
    let (_dir, s) = setup();
    let thread = thread(&s, Provider::Codex).await;
    let seed = |ordinal: i64| {
        let turn = uuid::Uuid::new_v4().to_string();
        s.db.with(|conn| {
            conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES (?1,?2,'completed',?3)", params![turn,thread,ordinal])?;
            conn.execute("UPDATE thread_turns SET token_usage_json=?1 WHERE id=?2", params![json!({"total":{"totalTokens":10,"private":"internal"},"last":{"inputTokens":5},"private":"internal"}).to_string(),turn])?;
            for (n, kind, text, phase) in [(0,"userMessage",format!("prompt {ordinal}"),""),(1,"reasoning","private reasoning".into(),""),(2,"agentMessage",format!("progress note {ordinal}"),"commentary"),(3,"commandExecution","private command".into(),""),(4,"agentMessage",format!("answer {ordinal}"),"final_answer")] {
                let item = format!("{turn}-{n}");
                conn.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES (?1,?2,?3,?1,?4,?5,?5)",params![item,thread,turn,json!({"id":item,"kind":kind,"text":text,"phase":phase}).to_string(),format!("2026-09-20T00:00:0{n}Z")])?;
            }
            Ok(())
        }).unwrap();
        turn
    };
    let first = seed(1);
    let _hidden = seed(2);
    let publication = s
        .create_publication(
            &thread,
            pockymoe_runtime::publications::CreatePublication {
                turn_ids: vec![first],
                theme: "light".into(),
                encryption_key: serde_json::from_str::<Value>(include_str!(
                    "../../../tests/fixtures/public-link-v2.json"
                ))
                .unwrap()["key"]
                    .as_str()
                    .unwrap()
                    .into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(publication["snapshot"]["version"], 2);
    assert!(publication["snapshot"].get("title").is_none());
    assert!(!publication.to_string().contains("prompt 1"));
    let original = decrypt_publication(&publication["snapshot"]);
    assert_eq!(original["turnCount"], 1);
    assert_eq!(original["theme"], "light");
    assert!(!publication.to_string().contains("prompt 2"));
    seed(3);
    let token = publication["token"].as_str().unwrap();
    let updated = s.read_publication(token).await.unwrap();
    assert_ne!(updated["iv"], publication["snapshot"]["iv"]);
    let updated = decrypt_publication(&updated);
    assert_eq!(updated["turnCount"], 2);
    assert!(updated.to_string().contains("answer 3"));
    // New links show the agent's prose; operations are only counts and times.
    assert_eq!(updated["projection"], "prose");
    let messages = &updated["turns"][1]["messages"];
    assert_eq!(
        messages
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["prompt 3", "progress note 3", "answer 3"]
    );
    assert!(messages[1].get("answer").is_none());
    assert_eq!(messages[2]["answer"], true);
    assert_eq!(messages[2]["work"]["commands"], 1);
    assert!(
        messages[1].get("work").is_none(),
        "a stretch of only reasoning shows nothing"
    );
    assert!(!updated.to_string().contains("prompt 2"));
    assert!(!updated.to_string().contains("private"));
    assert!(!updated.to_string().contains(&thread));
    assert!(s
        .read_publication(&uuid::Uuid::new_v4().simple().to_string())
        .await
        .is_err());
    // A link created before the projection field keeps showing only the last reply.
    s.db.with(|conn| {
        conn.execute(
            "UPDATE kv SET value=json_remove(value,'$.projection') WHERE key=?1",
            [format!("publication:{token}")],
        )?;
        Ok(())
    })
    .unwrap();
    let legacy = decrypt_publication(&s.read_publication(token).await.unwrap());
    assert!(legacy.get("projection").is_none());
    assert_eq!(
        legacy["turns"][1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["prompt 3", "answer 3"]
    );
    assert!(!legacy.to_string().contains("progress note"));
    assert!(legacy["turns"][1].get("workAfter").is_none());
    // Previously persisted policies still produce plaintext for existing v1 links.
    s.db.with(|conn| {
        conn.execute(
            "UPDATE kv SET value=json_remove(value,'$.encryptionKey') WHERE key=?1",
            [format!("publication:{token}")],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.read_publication(token).await.unwrap()["turnCount"], 2);
    // Even a surviving/restored legacy capability cannot leak plaintext once bound.
    s.db.with(|c| {
        c.execute(
            "UPDATE device_owner_trust SET account_key_id='bound',strict=1 WHERE singleton=1",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    assert!(s.read_publication(token).await.is_err());
    s.db.with(|c| {
        c.execute(
            "UPDATE device_owner_trust SET account_key_id=NULL,strict=0 WHERE singleton=1",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.read_publication(token).await.unwrap()["turnCount"], 2);
    s.revoke_publication(token).unwrap();
    assert!(s.read_publication(token).await.is_err());
}

#[tokio::test]
async fn prose_publication_shows_a_running_turn_without_a_final_answer() {
    let (_dir, s) = setup();
    let thread = thread(&s, Provider::Codex).await;
    let turn = uuid::Uuid::new_v4().to_string();
    let long = "Long finding. ".repeat(60);
    s.db.with(|conn| {
        conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES (?1,?2,'inProgress',1)", params![turn, thread])?;
        for (n, kind, text, status) in [
            (0, "userMessage", "prompt", ""),
            (1, "commandExecution", "cat /secret/path", "completed"),
            (2, "fileRead", "/secret/path", "failed"),
            (3, "agentMessage", long.as_str(), ""),
            (4, "webSearch", "secret query", "completed"),
            (5, "agentMessage", "still checking", ""),
            (6, "commandExecution", "make private-target", "inProgress"),
        ] {
            let item = format!("{turn}-{n}");
            conn.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES (?1,?2,?3,?1,?4,?5,?5)", params![item, thread, turn, json!({"id":item,"kind":kind,"text":text,"status":status,"createdAt":format!("2026-09-20T00:00:0{n}Z")}).to_string(), format!("2026-09-20T00:00:0{n}Z")])?;
        }
        Ok(())
    })
    .unwrap();
    let key =
        serde_json::from_str::<Value>(include_str!("../../../tests/fixtures/public-link-v2.json"))
            .unwrap()["key"]
            .as_str()
            .unwrap()
            .to_string();
    let created = s
        .create_publication(
            &thread,
            pockymoe_runtime::publications::CreatePublication {
                turn_ids: vec![turn],
                theme: "dark".into(),
                encryption_key: key,
            },
        )
        .await
        .unwrap();
    let snapshot = decrypt_publication(&created["snapshot"]);
    let projected = &snapshot["turns"][0];
    let messages = projected["messages"].as_array().unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["user", "assistant", "assistant"]
    );
    // A long reply is an answer even while the turn runs; the latest message is not
    // promoted to the final answer until the turn ends.
    assert_eq!(messages[1]["answer"], true);
    assert!(messages[2].get("answer").is_none());
    assert_eq!(messages[1]["work"]["commands"], 1);
    assert_eq!(messages[1]["work"]["reads"], 1);
    assert_eq!(messages[1]["work"]["failed"], 1);
    assert_eq!(messages[2]["work"]["searches"], 1);
    assert_eq!(projected["workAfter"]["commands"], 1);
    let text = snapshot.to_string();
    for private in ["secret", "private-target", "cat "] {
        assert!(!text.contains(private), "{private} leaked");
    }
}
async fn until(mut check: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn dsh_unqueued_stack_overflow_rebuilds_once_without_duplicate_turns() {
    let (_dir, state) = setup_dsh_with_failure(
        "ACP session/prompt failed: prompt was not queued: Maximum call stack size exceeded",
    );
    let id = deepseek_thread(&state).await;
    let mut events = state.bus.subscribe();
    state
        .accept_prompt(&id, &typed("retry after the harness stack overflow"))
        .await
        .unwrap();
    state.dispatch_inbox(id.clone());

    until(|| state.get_thread(&id).unwrap().status == "running").await;
    until(|| state.get_thread(&id).unwrap().status != "running").await;
    let thread = state.get_thread(&id).unwrap();
    assert_eq!(thread.status, "idle");
    assert!(thread.last_error.is_none());

    let prompts = pockymoe_runtime::fake::model_prompts(&id);
    assert_eq!(prompts, ["retry after the harness stack overflow"]);
    let started = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|event| event.event_type == "thread.turn.started")
        .count();
    assert_eq!(started, 1);
    state
        .db
        .with(|conn| {
            let turns: i64 = conn.query_row(
                "SELECT count(*) FROM thread_turns WHERE thread_id=?1",
                [&id],
                |row| row.get(0),
            )?;
            assert_eq!(turns, 1);
            let status: String = conn.query_row(
                "SELECT status FROM thread_turns WHERE thread_id=?1",
                [&id],
                |row| row.get(0),
            )?;
            assert_eq!(status, "completed");
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn non_dsh_stack_overflow_is_not_automatically_replayed() {
    let (_dir, state) = setup_dsh_with_failure(
        "ACP session/prompt failed: prompt was not queued: Maximum call stack size exceeded",
    );
    let ws = state
        .list_workspaces()
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            state
                .create_workspace(CreateWorkspaceInput {
                    abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
                    git_url: None,
                    label: Some("test".into()),
                })
                .unwrap()
        });
    let id = state
        .create_thread(CreateThreadInput {
            workspace_id: ws.id,
            title: None,
            provider: Some(Provider::Acp),
            agent_id: Some("grok".into()),
            model: "grok-4".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap()
        .id;
    state
        .accept_prompt(&id, &typed("do not replay this non-DSH request"))
        .await
        .unwrap();
    state.dispatch_inbox(id.clone());

    until(|| state.get_thread(&id).unwrap().status == "failed").await;
    let thread = state.get_thread(&id).unwrap();
    assert_eq!(thread.status, "failed");
    assert!(thread
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("Maximum call stack size exceeded")));
    assert!(pockymoe_runtime::fake::model_prompts(&id).is_empty());
}

#[tokio::test]
async fn conversation_is_recent_bounded_and_every_stored_detail_is_discoverable() {
    let (_dir, s) = setup();
    let a = thread(&s, Provider::Codex).await;
    s.db.with(|c|{
        for n in 1..=5 {
            let turn=format!("turn-{n}");
            c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal,started_at) VALUES(?1,?2,'completed',?3,'2026-09-11T00:00:00Z')",params![turn,a,n])?;
            for (i,kind,text) in [(0,"userMessage",format!("question {n}")),(1,"agentMessage","progress".into()),(2,"commandExecution","secret-tool-output".repeat(20000)),(3,"agentMessage","字".repeat(10000)),(4,"agentMessage","final".into())] {
                let value=json!({"id":format!("item-{i}"),"kind":kind,"text":text,"createdAt":"2026-09-11T00:00:01Z","vendor":{"preserved":true}});
                c.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,'2026-09-11T00:00:01Z','2026-09-11T00:00:02Z')",params![format!("{n}-{i}"),a,turn,format!("item-{i}"),value.to_string()])?;
            }
        } Ok(())
    }).unwrap();
    let latest = s.transcript(&a, &TranscriptQuery::default()).unwrap();
    assert_eq!(latest["turns"][0]["id"], "turn-3");
    assert_eq!(latest["turns"].as_array().unwrap().len(), 3);
    assert_eq!(latest["nextBeforeTurnId"], "turn-3");
    assert!(!latest.to_string().contains("secret-tool-output"));
    let items = latest["turns"][0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(items[1]["text"], "progress");
    assert_eq!(items[2]["truncated"], true);
    assert_eq!(items[3]["text"], "final");
    assert!(latest.to_string().len() < 30000);
    let early = s
        .transcript(
            &a,
            &TranscriptQuery {
                before_turn_id: Some("turn-3".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(early["turns"][0]["items"][0]["text"], "question 1");
    let expanded = s
        .transcript(
            &a,
            &TranscriptQuery {
                turn_id: Some("turn-3".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(expanded["turns"][0]["items"].as_array().unwrap().len(), 5);
    let mut offset = 0;
    let mut all = String::new();
    loop {
        let part = s
            .transcript(
                &a,
                &TranscriptQuery {
                    turn_id: Some("turn-3".into()),
                    item_id: Some("item-3".into()),
                    text_offset: Some(offset),
                    ..Default::default()
                },
            )
            .unwrap();
        all.push_str(part["text"].as_str().unwrap());
        match part["nextTextOffset"].as_u64() {
            Some(next) => offset = next as u32,
            None => break,
        }
    }
    assert_eq!(all, "字".repeat(10000));
    let raw = s
        .transcript(
            &a,
            &TranscriptQuery {
                turn_id: Some("turn-3".into()),
                item_id: Some("item-1".into()),
                raw: true,
                ..Default::default()
            },
        )
        .unwrap();
    let raw: Value = serde_json::from_str(raw["text"].as_str().unwrap()).unwrap();
    assert_eq!(raw["vendor"]["preserved"], true);
    assert!(s
        .transcript(
            &a,
            &TranscriptQuery {
                before_turn_id: Some("missing".into()),
                ..Default::default()
            }
        )
        .is_err());
}

#[tokio::test]
async fn managed_path_resolves_pockymoe_to_this_executable() {
    let (_dir, s) = setup();
    // Test executables are not named pockymoe, like the suffixed release binaries.
    let dir = s
        .configure_cli("http://127.0.0.1:8787".into())
        .bin_dir
        .expect("a pockymoe link for managed agents");
    // Skills and hook scripts written before the rename still run `remote-codex`.
    for command in ["pockymoe", "remote-codex"] {
        let link = dir.join(if cfg!(windows) {
            format!("{command}.exe")
        } else {
            command.to_string()
        });
        #[cfg(unix)]
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            std::env::current_exe().unwrap()
        );
        assert!(link.is_file());
    }
    let env = s
        .with_cli_context("thread-a", async {
            pockymoe_runtime::interaction::launch_env()
        })
        .await;
    let path = &env.iter().find(|(key, _)| key == "PATH").unwrap().1;
    assert_eq!(std::env::split_paths(path).next(), Some(dir));
    let value = |key: &str| env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone());
    for name in ["THREAD_ID", "URL", "TOKEN"] {
        assert!(value(&format!("POCKYMOE_{name}")).is_some());
        assert_eq!(
            value(&format!("REMOTE_CODEX_{name}")),
            value(&format!("POCKYMOE_{name}"))
        );
    }
}

#[tokio::test]
async fn cli_identity_is_rebound_when_a_loaded_session_changes_thread_context() {
    use pockymoe_runtime::{
        acp::AcpRuntime,
        actor::{AgentRuntime, EventBus, SessionSettings, StartSessionInput, StartTurnInput},
    };
    let (dir, s) = setup();
    s.configure_cli("http://127.0.0.1:8787".into());
    let script = dir.path().join("agent.py");
    std::fs::write(&script,format!("import os,json\nwith open('cli-context.json','w') as f: json.dump({{'threadId':os.getenv('POCKYMOE_THREAD_ID'),'hasToken':bool(os.getenv('POCKYMOE_TOKEN'))}},f)\n{}",include_str!("fixtures/fake_acp_agent.py"))).unwrap();
    let python = which::which("python3")
        .or_else(|_| which::which("python"))
        .unwrap();
    let runtime = AcpRuntime::catalog(
        Some(format!("\"{}\" \"{}\"", python.display(), script.display())),
        5000,
    );
    let started = s
        .with_cli_context(
            "thread-a",
            runtime.start_session(StartSessionInput {
                cwd: dir.path().to_string_lossy().into(),
                agent_id: Some("custom".into()),
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                sandbox_mode: Some("danger-full-access".into()),
            }),
        )
        .await
        .unwrap();
    let read = || {
        serde_json::from_str::<Value>(
            &std::fs::read_to_string(dir.path().join("cli-context.json")).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(read()["threadId"], "thread-a");
    assert_eq!(read()["hasToken"], true);
    std::fs::write(dir.path().join("record-prompts"), "").unwrap();
    let prompt = |identity: &str, text: &str| StartTurnInput {
        provider_session_id: started.provider_session_id.clone(),
        thread_id: identity.into(),
        turn_id: uuid::Uuid::new_v4().to_string(),
        prompt: text.into(),
        model: None,
        reasoning_effort: None,
        sandbox_mode: None,
        collaboration_mode: None,
        approval_mode: None,
        performance_mode: None,
        hidden: false,
        images: vec![],
        title: None,
        context_delivered: false,
    };
    let bus = EventBus::new();
    let mut events = bus.subscribe();
    for text in ["first", "second"] {
        s.with_cli_context(
            "thread-a",
            runtime.start_turn(
                prompt("thread-a", text),
                bus.clone(),
                tokio_util::sync::CancellationToken::new(),
            ),
        )
        .await
        .unwrap();
    }
    // The service persists this so a restarted process does not resend it.
    let mut delivered = Vec::new();
    while let Ok(event) = events.try_recv() {
        if event.event_type == "thread.context.delivered" {
            delivered.push(event.payload["providerSessionId"].clone());
        }
    }
    assert_eq!(delivered, [serde_json::json!(started.provider_session_id)]);
    let prompts = || {
        std::fs::read_to_string(dir.path().join("prompts.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<String>(line).unwrap())
            .collect::<Vec<_>>()
    };
    assert!(prompts()[0].contains("pockymoe thread status"));
    assert!(!prompts()[0].contains("pockymoe guide"));
    assert!(prompts()[0].contains("thread template list"));
    assert!(prompts()[0].contains("pockymoe thread create --agent codex"));
    assert!(prompts()[0].contains("thread list --children"));
    assert!(prompts()[0].contains("if the user explicitly requests it"));
    assert!(!prompts()[0].contains("## Delivery"));
    assert!(prompts()[0].ends_with("\n\nfirst"));
    assert_eq!(prompts()[1], "second");
    assert!(
        !s.with_cli_context("thread-b", async {
            runtime.session_loaded(&started.provider_session_id)
        })
        .await
    );
    s.with_cli_context(
        "thread-b",
        runtime.resume_session(
            &started.provider_session_id,
            Some(&dir.path().to_string_lossy()),
            SessionSettings::default(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(read()["threadId"], "thread-b");
    s.with_cli_context(
        "thread-b",
        runtime.start_turn(
            prompt("thread-b", "resumed"),
            EventBus::new(),
            tokio_util::sync::CancellationToken::new(),
        ),
    )
    .await
    .unwrap();
    assert!(prompts()[2].contains("pockymoe thread status"));
    assert!(prompts()[2].ends_with("\n\nresumed"));
    s.with_cli_context(
        "thread-b",
        runtime.start_turn(
            prompt("thread-b", "next"),
            EventBus::new(),
            tokio_util::sync::CancellationToken::new(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(prompts()[3], "next");
    assert!(
        s.with_cli_context("thread-b", async {
            runtime.session_loaded(&started.provider_session_id)
        })
        .await
    );
    // A new process resuming the same session replays its history, which
    // already holds the context: the turn the service marks delivered gets none.
    runtime
        .release_session(&started.provider_session_id)
        .await
        .unwrap();
    s.with_cli_context(
        "thread-b",
        runtime.resume_session(
            &started.provider_session_id,
            Some(&dir.path().to_string_lossy()),
            SessionSettings::default(),
        ),
    )
    .await
    .unwrap();
    s.with_cli_context(
        "thread-b",
        runtime.start_turn(
            StartTurnInput {
                context_delivered: true,
                ..prompt("thread-b", "after restart")
            },
            EventBus::new(),
            tokio_util::sync::CancellationToken::new(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(prompts()[4], "after restart");
}

#[tokio::test]
async fn inbox_is_passive_bounded_durable_and_acknowledged_explicitly() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    state.start_interaction_worker();
    let mut input = send(&a, &"你好".repeat(6000), false, "mail-1");
    input.delivery = "inbox".into();
    let receipt = state.send_to_thread(&b, input.clone()).unwrap();
    assert_eq!(state.send_to_thread(&b, input).unwrap(), receipt);
    assert!(state.pending_relay_notifications().unwrap().is_empty());
    assert!(receipt["pendingSteerId"].is_null());
    let id = receipt["messageId"].as_str().unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let status = state.interaction_status(&b).await.unwrap();
    assert_eq!(status["status"], "idle");
    assert_eq!(status["queuedCount"], 0);
    assert_eq!(status["unreadMessageCount"], 1);
    let list = state.inbox_list(&b, &json!({})).unwrap();
    assert!(list["messages"][0].get("text").is_none());
    assert_eq!(
        list["messages"][0]["preview"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        240
    );
    let read = state.inbox_read(&b, &json!({"messageId":id})).unwrap();
    assert_eq!(read["text"].as_str().unwrap().chars().count(), 8192);
    assert_eq!(read["nextTextOffset"], 8192);
    let tail = state
        .inbox_read(&b, &json!({"messageId":id,"textOffset":8192}))
        .unwrap();
    assert_eq!(tail["text"].as_str().unwrap().chars().count(), 3808);
    let status = state.interaction_status(&b).await.unwrap();
    assert_eq!(status["unreadMessageCount"], 0);
    assert_eq!(status["unacknowledgedMessageCount"], 1);
    assert!(state.inbox_read(&a, &json!({"messageId":id})).is_err());
    assert!(state
        .inbox_ack(&b, &json!({"messageIds":[id,"missing"]}))
        .is_err());
    let status = state.interaction_status(&b).await.unwrap();
    assert_eq!(status["unreadMessageCount"], 0);
    assert_eq!(status["unacknowledgedMessageCount"], 1);
    let db = rusqlite::Connection::open(&state.config.database_url).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM kv WHERE key GLOB 'cli:inbox:*'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    state.inbox_ack(&b, &json!({"messageIds":[id]})).unwrap();
    state.inbox_ack(&b, &json!({"messageIds":[id]})).unwrap();
    assert_eq!(state.inbox_unread_count(&b).unwrap(), 0);
    assert_eq!(
        state.inbox_list(&b, &json!({})).unwrap()["messages"],
        json!([])
    );
    assert_eq!(
        state.inbox_list(&b, &json!({"all":true})).unwrap()["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn peer_reports_cannot_wake_idle_or_interrupt_running_threads() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Codex).await;
    for running in [false, true] {
        if running {
            state.db.with(|c| {
                c.execute("UPDATE threads SET status='running' WHERE id=?1", [&b])?;
                c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES ('active',?1,'inProgress',0)", [&b])?;
                Ok(())
            }).unwrap();
        }
        for kind in [None, Some("status"), Some("result"), Some("question")] {
            for delivery in ["queue", "direct", "steer"] {
                let mut report = send(&a, "batch ready; please read", false, "rejected-report");
                report.kind = kind.map(str::to_owned);
                report.delivery = delivery.into();
                let error = state.send_to_thread(&b, report).unwrap_err().to_string();
                assert!(error.contains("peer "), "{kind:?}/{delivery}: {error}");
            }
        }
        assert_eq!(
            state.interaction_status(&b).await.unwrap()["queuedCount"],
            0
        );
        assert_eq!(state.inbox_unread_count(&b).unwrap(), 0);

        let mut passive = send(
            &a,
            "batch ready at /artifacts/r1",
            false,
            if running {
                "running-result"
            } else {
                "idle-result"
            },
        );
        passive.kind = Some("result".into());
        passive.delivery = "inbox".into();
        let receipt = state.send_to_thread(&b, passive).unwrap();
        assert_eq!(receipt["delivery"], "inbox");
        assert_eq!(
            state.interaction_status(&b).await.unwrap()["queuedCount"],
            0
        );
        assert_eq!(
            state.get_thread(&b).unwrap().status,
            if running { "running" } else { "idle" }
        );
        state
            .inbox_ack(&b, &json!({"messageIds":[receipt["messageId"]]}))
            .unwrap();
    }
}

#[tokio::test]
async fn urgent_peer_corrections_require_a_reason_and_expose_it_in_the_prompt() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Codex).await;
    let mut correction = send(&a, "Stop using the invalid inputs", false, "correction");
    correction.delivery = "direct".into();
    for reason in [None, Some(" ".into()), Some("x".repeat(501))] {
        correction.interrupt_reason = reason;
        assert!(state.send_to_thread(&b, correction.clone()).is_err());
        assert_eq!(
            state.interaction_status(&b).await.unwrap()["queuedCount"],
            0
        );
    }
    correction.interrupt_reason =
        Some("The running calculation is based on an invalid dataset".into());
    let receipt = state.send_to_thread(&b, correction.clone()).unwrap();
    assert_eq!(receipt["delivery"], "queued");
    assert_eq!(
        receipt["interruptReason"],
        correction.interrupt_reason.as_deref().unwrap()
    );
    let prompt: String = state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT submitted_prompt FROM thread_pending_steers WHERE id=?1",
                [receipt["pendingSteerId"].as_str().unwrap()],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert!(prompt.contains(correction.interrupt_reason.as_deref().unwrap()));
    assert_eq!(state.send_to_thread(&b, correction).unwrap(), receipt);
    assert_eq!(
        state.interaction_status(&b).await.unwrap()["queuedCount"],
        1
    );
}

#[tokio::test]
async fn pre_policy_retry_receipts_keep_the_original_fingerprint_and_route() {
    use sha2::{Digest, Sha256};
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Codex).await;
    // Exact field order and omitted new fields from the pre-policy DTO. The saved
    // receipt must win even though a NEW report like this is no longer eligible.
    let legacy = format!(
        r#"{{"text":"legacy report","delivery":"direct","notifyDelivery":"inbox","fromThreadId":"{a}","notifyOnComplete":false,"clientRequestId":"old-report","subject":null,"kind":null,"inReplyTo":null}}"#
    );
    let fingerprint = hex::encode(Sha256::digest(legacy.as_bytes()));
    let saved = json!({"threadId":b,"delivery":"steer","messageId":"accepted-before-upgrade","requestedDelivery":"direct"});
    state
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO kv(key,value) VALUES (?1,?2)",
                params![
                    format!("cli:request:{b}:{a}:old-report"),
                    json!({"fingerprint":fingerprint,"receipt":saved}).to_string(),
                ],
            )?;
            Ok(())
        })
        .unwrap();
    let input: SendInput = serde_json::from_str(&legacy).unwrap();
    assert_eq!(state.send_to_thread(&b, input.clone()).unwrap(), saved);
    assert_eq!(
        state.interaction_status(&b).await.unwrap()["queuedCount"],
        0
    );
    assert_eq!(state.inbox_unread_count(&b).unwrap(), 0);
    let mut conflicting = input;
    conflicting.interrupt_reason = Some("different request".into());
    assert!(state
        .send_to_thread(&b, conflicting)
        .unwrap_err()
        .to_string()
        .contains("conflict: clientRequestId"));
}

#[tokio::test]
async fn wait_keeps_earlier_completion_reports_from_the_same_delegate() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    state.start_interaction_worker();
    for (n, task) in ["first", "second"].into_iter().enumerate() {
        let mut input = send(&a, task, true, task);
        input.delivery = "queue".into();
        input.notify_delivery = "inbox".into();
        state.send_to_thread(&b, input).unwrap();
        until(|| state.inbox_unread_count(&a).unwrap() == n as i64 + 1).await;
    }
    let wait = state
        .wait_threads_for(Some(&a), &[b], false, Duration::from_secs(2))
        .await
        .unwrap();
    let last = &wait["threads"][0]["lastTurn"]["turnId"];
    let results = wait["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    let earlier = results.iter().find(|r| r["turnId"] != *last).unwrap();
    assert!(earlier["text"]
        .as_str()
        .unwrap()
        .contains(earlier["turnId"].as_str().unwrap()));
    assert!(results
        .iter()
        .any(|r| r["turnId"] == *last && r["sameAsClosingMessage"] == true));
    assert_eq!(state.inbox_unread_count(&a).unwrap(), 0);
}

#[tokio::test]
async fn completion_goes_to_inbox_without_waking_the_sender() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    let mut input = send(&a, "finish task", true, "finish");
    input.delivery = "queue".into();
    input.notify_delivery = "inbox".into();
    let receipt = state.send_to_thread(&b, input.clone()).unwrap();
    assert_eq!(receipt["delivery"], "queued");
    assert_eq!(receipt["requestedDelivery"], "queue");
    state.start_interaction_worker();
    until(|| state.inbox_unread_count(&a).unwrap() == 1).await;
    assert_eq!(state.send_to_thread(&b, input).unwrap(), receipt);
    let pending = state.pending_relay_notifications().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["threadId"], b);
    assert_eq!(state.pending_relay_notifications().unwrap(), pending);
    state
        .acknowledge_relay_notification(pending[0]["turnId"].as_str().unwrap())
        .unwrap();
    assert!(state.pending_relay_notifications().unwrap().is_empty());
    assert_eq!(
        state.interaction_status(&a).await.unwrap()["queuedCount"],
        0
    );
    assert_eq!(state.get_thread(&a).unwrap().status, "idle");
    let list = state.inbox_list(&a, &json!({})).unwrap();
    let id = &list["messages"][0]["id"];
    assert!(
        state.inbox_read(&a, &json!({"messageId":id})).unwrap()["text"]
            .as_str()
            .unwrap()
            .contains("ended with status completed")
    );
    let mut passive = send(&a, "cannot subscribe to a passive message", true, "invalid");
    passive.delivery = "inbox".into();
    assert!(state.send_to_thread(&b, passive).is_err());
    let mut steer = send(&a, "no active turn", false, "no-steer");
    steer.delivery = "steer".into();
    assert!(state.send_to_thread(&b, steer).is_err());
    assert_eq!(
        state.interaction_status(&b).await.unwrap()["queuedCount"],
        0
    );
}

#[tokio::test]
async fn queued_completion_callbacks_are_rejected_before_acceptance() {
    let (_dir, state) = setup();
    let parent = thread(&state, Provider::Codex).await;
    let child = thread(&state, Provider::Acp).await;
    let mut input = send(&parent, "finish task", true, "queued-callback");
    input.notify_delivery = "queue".into();
    let error = state.send_to_thread(&child, input).unwrap_err();
    assert!(error
        .to_string()
        .contains("completion notifications are passive"));
    assert_eq!(
        state.interaction_status(&child).await.unwrap()["queuedCount"],
        0
    );
    assert_eq!(state.inbox_unread_count(&parent).unwrap(), 0);
}

#[tokio::test]
async fn legacy_completion_subscriptions_never_wake_idle_or_running_parents() {
    for running in [false, true] {
        let (_dir, state) = setup();
        let parent = thread(&state, Provider::Codex).await;
        let child = thread(&state, Provider::Acp).await;
        let parent_status = if running { "running" } else { "idle" };
        state.db.with(|conn| {
            conn.execute("UPDATE threads SET status=?1 WHERE id=?2", params![parent_status, parent])?;
            if running {
                conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES ('parent-active',?1,'inProgress',0)", [&parent])?;
            }
            for (index, status) in ["completed", "failed", "interrupted"].iter().enumerate() {
                let turn = uuid::Uuid::new_v4().to_string();
                conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES (?1,?2,?3,?4)", params![turn,child,status,index as i64])?;
                let target = if index == 0 { parent.clone() } else { json!({"threadId":parent,"delivery":"queue"}).to_string() };
                conn.execute("INSERT INTO kv(key,value) VALUES (?1,?2)", params![format!("cli:notify:turn:{turn}"), target])?;
            }
            Ok(())
        }).unwrap();
        state.start_interaction_worker();
        until(|| state.inbox_unread_count(&parent).unwrap() == 3).await;
        assert_eq!(
            state.interaction_status(&parent).await.unwrap()["queuedCount"],
            0
        );
        let after = state.get_thread(&parent).unwrap();
        assert_eq!(after.status, parent_status);
        assert_eq!(
            after.active_turn_id.as_deref(),
            if running { Some("parent-active") } else { None }
        );
        state
            .db
            .with(|conn| {
                let turns: i64 = conn.query_row(
                    "SELECT count(*) FROM thread_turns WHERE thread_id=?1",
                    [&parent],
                    |r| r.get(0),
                )?;
                assert_eq!(turns, i64::from(running));
                let watchers: i64 = conn.query_row(
                    "SELECT count(*) FROM kv WHERE key GLOB 'cli:notify:turn:*'",
                    [],
                    |r| r.get(0),
                )?;
                assert_eq!(watchers, 0);
                Ok(())
            })
            .unwrap();
    }
}

#[tokio::test]
async fn explicit_steer_uses_active_turn_and_held_input_never_auto_runs() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Codex).await;
    state.start_interaction_worker();
    state
        .send_to_thread(&b, send(&a, "perform the original task", false, "task"))
        .unwrap();
    until(|| state.get_thread(&b).unwrap().status == "running").await;
    let turn = state.get_thread(&b).unwrap().active_turn_id.unwrap();
    let mut urgent = send(&a, "urgent correction", true, "urgent");
    urgent.delivery = "direct".into();
    urgent.interrupt_reason = Some("The active task is using invalid inputs".into());
    urgent.notify_delivery = "inbox".into();
    let receipt = state.send_to_thread(&b, urgent.clone()).unwrap();
    assert_eq!(receipt["delivery"], "steer");
    state
        .steer_pending_prompt(&b, receipt["pendingSteerId"].as_str().unwrap())
        .await
        .unwrap();
    until(|| state.inbox_unread_count(&a).unwrap() == 1).await;
    assert_eq!(
        state.send_to_thread(&b, urgent).unwrap(),
        receipt,
        "retry remains valid after the active turn ends"
    );
    let transcript = state
        .transcript(
            &b,
            &TranscriptQuery {
                turn_id: Some(turn),
                view: Some("overview".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(transcript.to_string().contains("urgent correction"));
    state
        .send_to_thread(&b, send(&a, "second task", false, "task2"))
        .unwrap();
    until(|| state.get_thread(&b).unwrap().status == "running").await;
    let mut held = send(&a, "late steering request", false, "held");
    held.delivery = "direct".into();
    held.interrupt_reason = Some("The active task must stop using the invalid inputs".into());
    let receipt = state.send_to_thread(&b, held).unwrap();
    until(|| state.get_thread(&b).unwrap().status != "running").await;
    state
        .send_to_thread(&b, send(&a, "replacement task", false, "task3"))
        .unwrap();
    until(|| state.get_thread(&b).unwrap().status == "running").await;
    assert!(state
        .steer_pending_prompt(&b, receipt["pendingSteerId"].as_str().unwrap())
        .await
        .is_err());
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        state.interaction_status(&b).await.unwrap()["queuedCount"],
        1
    );
}

#[tokio::test]
async fn direct_rejects_unavailable_state_and_unsupported_steering_without_queueing() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    // Use the real ACP capability fallback before a steering extension has
    // been negotiated; the fake runtime advertises steering for every provider.
    let config = state.config.clone();
    // Drop the entire old Supervisor, including the environment sidecar's
    // exclusive owner lock, before rebuilding it with a different runtime.
    drop(state);
    let state = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![Arc::new(pockymoe_runtime::acp::AcpRuntime::catalog(
            None, 1000,
        ))],
    );
    let mut input = send(&a, "act now", false, "direct-rejected");
    input.delivery = "direct".into();
    input.interrupt_reason = Some("Stop the invalid calculation before it wastes more work".into());
    for status in ["recovering", "interrupted", "failed", "running"] {
        state
            .db
            .with(|c| {
                c.execute(
                    "UPDATE threads SET status=?1 WHERE id=?2",
                    params![status, b],
                )?;
                if status == "running" {
                    c.execute("INSERT INTO thread_turns(id,thread_id,status,started_at,ordinal) VALUES ('active',?1,'inProgress','2026-09-11',1)", [&b])?;
                }
                Ok(())
            })
            .unwrap();
        let error = state.send_to_thread(&b, input.clone()).unwrap_err();
        assert!(
            error.to_string().contains(if status == "running" {
                "does not support steering"
            } else {
                "direct requires an idle or running thread"
            }),
            "unexpected rejection for {status}: {error:#}"
        );
        assert_eq!(
            state.interaction_status(&b).await.unwrap()["queuedCount"],
            0
        );
    }
}

fn reminder_mail(state: &Supervisor, from: &str, to: &str, key: &str) -> String {
    let mut input = send(from, key, false, key);
    input.delivery = "inbox".into();
    input.kind = Some("question".into());
    input.subject = Some(key.into());
    state.send_to_thread(to, input).unwrap()["messageId"]
        .as_str()
        .unwrap()
        .into()
}
fn reminder_time(state: &Supervisor, thread: &str, minutes: i64) -> String {
    let list = state.inbox_list(thread, &json!({"all":true})).unwrap();
    let created = list["messages"][0]["createdAt"].as_str().unwrap();
    (chrono::DateTime::parse_from_rfc3339(created).unwrap()
        + chrono::Duration::minutes(minutes)
        + chrono::Duration::seconds(1))
    .to_rfc3339()
}
fn reminder_queue_count(state: &Supervisor, thread: &str) -> i64 {
    state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM thread_pending_steers WHERE thread_id=?1",
                [thread],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}

#[tokio::test]
async fn inbox_reminder_batches_after_ten_minutes_and_survives_restart_once() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    reminder_mail(&state, &a, &b, "first-question");
    reminder_mail(&state, &a, &b, "second-question");
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 9))
        .await
        .unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 10))
        .await
        .unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 1);
    let config = state.config.clone();
    drop(state);
    let state = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![
            Arc::new(FakeRuntime::new(Provider::Codex)),
            Arc::new(FakeRuntime::new(Provider::Acp)),
        ],
    );
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 20))
        .await
        .unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 1);
    // Simulate consumption of the queued reminder; its persisted batch marker
    // must also prevent a later reminder once the queue is empty.
    state
        .db
        .with(|c| {
            c.execute("DELETE FROM thread_pending_steers WHERE thread_id=?1", [&b])?;
            Ok(())
        })
        .unwrap();
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 40))
        .await
        .unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
    assert_eq!(
        state.inbox_unread_count(&b).unwrap(),
        2,
        "wake never acknowledges mail"
    );
}

#[tokio::test]
async fn inbox_reminder_read_ack_and_wait_cancel_without_losing_history() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    let read = reminder_mail(&state, &a, &b, "read-question");
    let ack = reminder_mail(&state, &a, &b, "ack-question");
    assert!(state.inbox_read(&b, &json!({"messageId":read})).unwrap()["readAt"].is_string());
    state.inbox_ack(&b, &json!({"messageIds":[ack]})).unwrap();
    let waited = reminder_mail(&state, &a, &b, "wait-question");
    let result = state
        .inbox_wait(&b, &[], &[], false, Duration::from_millis(10))
        .await
        .unwrap();
    assert!(result["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == waited && m["readAt"].is_string()));
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 20))
        .await
        .unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
    assert_eq!(
        state.interaction_status(&b).await.unwrap()["unacknowledgedMessageCount"],
        2,
        "reading is not handling"
    );
    assert_eq!(
        state.inbox_read(&b, &json!({"messageId":read})).unwrap()["text"],
        "read-question"
    );
}

#[tokio::test]
async fn inbox_reminder_defers_active_and_queued_work_and_throttles_new_batches() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Codex).await;
    reminder_mail(&state, &a, &b, "deferred-question");
    let now = reminder_time(&state, &b, 20);
    state
        .db
        .with(|c| {
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('active',?1,'inProgress',0)",
                [&b],
            )?;
            Ok(())
        })
        .unwrap();
    state.inbox_reminder_tick(&now).await.unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
    state
        .db
        .with(|c| {
            c.execute("UPDATE threads SET status='recovering' WHERE id=?1", [&b])?;
            c.execute("DELETE FROM thread_turns WHERE id='active'", [])?;
            Ok(())
        })
        .unwrap();
    state.inbox_reminder_tick(&now).await.unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
    state.db.with(|c| {
        c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&b])?;
        c.execute("INSERT INTO thread_pending_steers(id,thread_id,turn_id,display_prompt,submitted_prompt,delivery,created_at,updated_at) VALUES('held',?1,'','held','held','held',?2,?2)", params![b,now])?;
        Ok(())
    }).unwrap();
    state.inbox_reminder_tick(&now).await.unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 1);
    state
        .db
        .with(|c| {
            c.execute("DELETE FROM thread_pending_steers WHERE thread_id=?1", [&b])?;
            Ok(())
        })
        .unwrap();
    state.inbox_reminder_tick(&now).await.unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 1);
    state
        .db
        .with(|c| {
            c.execute("DELETE FROM thread_pending_steers WHERE thread_id=?1", [&b])?;
            Ok(())
        })
        .unwrap();
    reminder_mail(&state, &a, &b, "new-batch");
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 25))
        .await
        .unwrap();
    assert_eq!(
        reminder_queue_count(&state, &b),
        0,
        "ten-minute cooldown between batches"
    );
    state
        .inbox_reminder_tick(&reminder_time(&state, &b, 31))
        .await
        .unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 1);
}

#[tokio::test]
async fn inbox_reminder_does_not_reopen_closed_threads_or_replay_legacy_mail() {
    let (_dir, state) = setup();
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Codex).await;
    let id = reminder_mail(&state, &a, &b, "closed-question");
    let now = reminder_time(&state, &b, 20);
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET closed_at=?2 WHERE id=?1",
                params![b, now],
            )?;
            Ok(())
        })
        .unwrap();
    state.inbox_reminder_tick(&now).await.unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
    state
        .db
        .with(|c| {
            c.execute("UPDATE threads SET closed_at=NULL WHERE id=?1", [&b])?;
            c.execute(
                "UPDATE kv SET value=json_remove(value,'$.remindAfter') WHERE key=?1",
                [format!("cli:inbox:{b}:{id}")],
            )?;
            Ok(())
        })
        .unwrap();
    state.inbox_reminder_tick(&now).await.unwrap();
    assert_eq!(reminder_queue_count(&state, &b), 0);
}

#[tokio::test]
async fn inbox_reminder_worker_starts_a_recorded_turn_for_due_mail() {
    // The reminder is a long prompt; the fake harness need not work on it for
    // its default 25 seconds for the worker's recorded turn to be checked.
    let (_dir, state) = setup_with(|runtime| runtime.with_slow_turn(Duration::from_millis(200)));
    let a = thread(&state, Provider::Codex).await;
    let b = thread(&state, Provider::Acp).await;
    let id = reminder_mail(&state, &a, &b, "worker-question");
    state.db.with(|c| {
        c.execute("UPDATE kv SET value=json_set(value,'$.remindAfter','2020-01-01T00:00:00Z') WHERE key=?1", [format!("cli:inbox:{b}:{id}")])?;
        Ok(())
    }).unwrap();
    state.start_interaction_worker();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let completed = state
                .db
                .with(|c| {
                    Ok(c.query_row(
                "SELECT count(*) FROM thread_turns WHERE thread_id=?1 AND status='completed'",
                [&b], |r| r.get::<_, i64>(0),
            )?)
                })
                .unwrap();
            if completed == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    let history = state.get_thread_detail(&b, None).await.unwrap();
    assert!(history
        .turns
        .iter()
        .flat_map(|t| &t.items)
        .any(|i| i.kind == "userMessage" && i.text.contains("Pockymoe inbox reminder")));
    assert!(history
        .turns
        .iter()
        .flat_map(|t| &t.items)
        .any(|i| i.kind == "agentMessage"));
    assert_eq!(state.inbox_unread_count(&b).unwrap(), 1);
}

#[tokio::test]
async fn treer_identity_rebind_removal_and_children_use_separate_harness_environments() {
    use pockymoe_runtime::{
        acp::AcpRuntime,
        actor::{AgentRuntime, SessionSettings, StartSessionInput},
    };
    let (dir, s) = setup();
    s.configure_cli("http://127.0.0.1:8787".into());
    let root = thread(&s, Provider::Codex).await;
    let child = s
        .create_thread(CreateThreadInput {
            workspace_id: s.get_thread(&root).unwrap().workspace_id,
            title: None,
            provider: Some(Provider::Codex),
            agent_id: None,
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: Some(root.clone()),
        })
        .await
        .unwrap()
        .id;
    let identity = vec![
        ("TREER_AGENT_ID".into(), "fixture-agent".into()),
        (
            "TREER_WORKLOAD_CREDENTIAL".into(),
            "fixture-credential".into(),
        ),
    ];
    s.set_thread_cli_identity(&root, identity.clone()).unwrap();
    assert!(s.set_thread_cli_identity(&child, identity.clone()).is_err());
    let script = dir.path().join("identity-agent.py");
    std::fs::write(&script,format!("import os,json\nwith open('identity-context.json','w') as f: json.dump({{'threadId':os.getenv('POCKYMOE_THREAD_ID'),'hasTreerCredential':bool(os.getenv('TREER_WORKLOAD_CREDENTIAL')),'agentId':os.getenv('TREER_AGENT_ID')}},f)\n{}",include_str!("fixtures/fake_acp_agent.py"))).unwrap();
    let python = which::which("python3")
        .or_else(|_| which::which("python"))
        .unwrap();
    let runtime = AcpRuntime::catalog(
        Some(format!("\"{}\" \"{}\"", python.display(), script.display())),
        5000,
    );
    let session = s
        .with_cli_context(
            &root,
            runtime.start_session(StartSessionInput {
                cwd: dir.path().to_string_lossy().into(),
                agent_id: Some("custom".into()),
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                sandbox_mode: None,
            }),
        )
        .await
        .unwrap()
        .provider_session_id;
    let read = || {
        serde_json::from_str::<Value>(
            &std::fs::read_to_string(dir.path().join("identity-context.json")).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(read()["hasTreerCredential"], true);
    assert_eq!(read()["agentId"], "fixture-agent");
    s.clear_thread_cli_identity(&root);
    s.with_cli_context(
        &root,
        runtime.resume_session(
            &session,
            Some(&dir.path().to_string_lossy()),
            SessionSettings::default(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(read()["threadId"], root);
    assert_eq!(read()["hasTreerCredential"], false);
    s.set_thread_cli_identity(&root, identity).unwrap();
    s.with_cli_context(
        &root,
        runtime.resume_session(
            &session,
            Some(&dir.path().to_string_lossy()),
            SessionSettings::default(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(read()["hasTreerCredential"], true);
    s.with_cli_context(
        &child,
        runtime.resume_session(
            &session,
            Some(&dir.path().to_string_lossy()),
            SessionSettings::default(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(read()["threadId"], child);
    assert_eq!(read()["hasTreerCredential"], false);
    assert_eq!(read()["agentId"], Value::Null);
    runtime.restart("custom").await.unwrap();
}

#[tokio::test]
async fn transcript_summary_activity_counts_only_deferred_operations() {
    let (_dir, supervisor) = setup();
    let thread_id = thread(&supervisor, Provider::Codex).await;
    let operations = vec![
        json!({"id":"command-1","kind":"commandExecution","text":"cargo check","status":"completed"}),
        json!({"id":"command-2","kind":"commandExecution","text":"cargo test","status":"FAILED"}),
        json!({"id":"edit-1","kind":"fileChange","text":"src/a.rs, src/b.rs","changedFiles":2,"addedLines":64,"removedLines":3}),
        json!({"id":"edit-2","kind":"fileChange","text":"src/c.rs","changedFiles":1,"addedLines":2}),
        json!({"id":"read","kind":"fileRead","text":"src/a.rs"}),
        json!({"id":"search","kind":"webSearch","text":"Rust docs"}),
        json!({"id":"tool","kind":"toolCall","text":"lookup","status":"error"}),
        json!({"id":"skill","kind":"skillToolCall","text":"review","status":"declined"}),
        json!({"id":"agent","kind":"agentToolCall","text":"reviewer"}),
        json!({"id":"reason","kind":"reasoning","text":"Consider the result"}),
    ];
    supervisor.db.with(|conn| {
        for (ordinal, turn_id) in [(1, "with-operations"), (2, "conversation-only"), (3, "zero-keys")] {
            conn.execute(
                "INSERT INTO thread_turns(id,thread_id,status,ordinal,started_at,completed_at)
                 VALUES(?1,?2,'completed',?3,'2026-10-10T10:00:00Z','2026-10-10T10:00:51Z')",
                params![turn_id, thread_id, ordinal],
            )?;
            let mut items = vec![json!({"id":"prompt","kind":"userMessage","text":"Inspect the project"})];
            if turn_id == "with-operations" {
                items.extend(operations.iter().cloned());
            } else if turn_id == "zero-keys" {
                items.push(operations[0].clone());
            }
            // Failures on prose are not operation failures.
            items.push(json!({"id":"answer","kind":"agentMessage","text":"Done","status":"failed","responsePhase":"final"}));
            for (index, item) in items.iter().enumerate() {
                conn.execute(
                    "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?6)",
                    params![format!("{turn_id}-{index}"), thread_id, turn_id, item["id"].as_str().unwrap(),
                        item.to_string(), format!("2026-10-10T10:00:{index:02}Z")],
                )?;
            }
        }
        Ok(())
    }).unwrap();

    // This is the same summary path selected by HTTP ?view=summary.
    let reads = || {
        supervisor.db.access_metrics()["readers"]["calls"]
            .as_u64()
            .unwrap()
    };
    let initial = reads();
    let summary = supervisor
        .get_thread_detail_page(&thread_id, Some(3), None, true)
        .await
        .unwrap();
    assert_eq!(reads(), initial + 1, "one snapshot per page");
    let previous = supervisor
        .get_thread_detail_page(&thread_id, Some(1), Some("zero-keys"), true)
        .await
        .unwrap();
    assert_eq!(previous.total_turn_count, Some(3));
    assert_eq!(previous.turns.len(), 1);
    assert_eq!(previous.turns[0].id, "conversation-only");
    let error = supervisor
        .get_thread_detail_page(&thread_id, Some(1), Some("removed-turn"), true)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("beforeTurnId"));
    let folded = summary
        .turns
        .iter()
        .find(|turn| turn.id == "with-operations")
        .unwrap();
    assert_eq!(folded.has_deferred_items, Some(true));
    assert_eq!(folded.deferred_item_count, Some(operations.len() as u32));
    assert_eq!(folded.items.len(), 2);
    let activity = folded.activity.as_ref().unwrap().as_object().unwrap();
    let expected_counts = json!({
        "commands":2,"fileChanges":2,"changedFiles":3,"addedLines":66,"removedLines":3,
        "reads":1,"searches":1,"tools":2,"agents":1,"reasoning":1,"failed":3,
    });
    for (key, expected) in expected_counts.as_object().unwrap() {
        assert_eq!(activity.get(key), Some(expected), "wrong count for {key}");
    }
    // Every path of a multi-file patch is listed; its line counts stay with the first.
    assert_eq!(activity.get("fileCount"), Some(&json!(3)));
    assert_eq!(
        activity.get("files"),
        Some(&json!([
            {"path":"src/a.rs","itemId":"edit-1","addedLines":64,"removedLines":3},
            {"path":"src/b.rs","itemId":"edit-1","addedLines":0,"removedLines":0},
            {"path":"src/c.rs","itemId":"edit-2","addedLines":2,"removedLines":0},
        ]))
    );
    let conversation = summary
        .turns
        .iter()
        .find(|turn| turn.id == "conversation-only")
        .unwrap();
    assert_ne!(conversation.has_deferred_items, Some(true));
    assert!(conversation.activity.is_none());
    assert!(serde_json::to_value(conversation)
        .unwrap()
        .get("activity")
        .is_none());
    let zero_keys = summary
        .turns
        .iter()
        .find(|turn| turn.id == "zero-keys")
        .unwrap();
    assert_eq!(
        zero_keys.activity,
        Some(json!({"commands":1,"segments":[{
            "before":"answer","commands":1,
            "startedAt":"2026-10-10T10:00:01Z","endedAt":"2026-10-10T10:00:01Z"
        }]}))
    );

    let full = supervisor
        .get_thread_turn_detail(&thread_id, "with-operations")
        .await
        .unwrap();
    assert_eq!(full.items.len(), operations.len() + 2);
    assert!(full.activity.is_none());
}

#[tokio::test]
async fn absent_host_hook_preserves_internal_delivery_and_retry_receipts() {
    let (_dir, state) = setup();
    let sender = thread(&state, Provider::Codex).await;
    let recipient = thread(&state, Provider::Codex).await;
    for mode in ["inbox", "queue"] {
        let mut input = send(&sender, "native delivery", false, mode);
        input.delivery = mode.into();
        // Compare the unchanged implementation directly with the public choke point.
        let native = state
            .send_to_thread_locally(&recipient, input.clone())
            .unwrap();
        let public = state.send_to_thread(&recipient, input).unwrap();
        assert_eq!(public, native);
    }
    assert_eq!(state.inbox_unread_count(&recipient).unwrap(), 1);
    let queued = state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM thread_pending_steers WHERE thread_id=?1",
                [&recipient],
                |r| r.get::<_, usize>(0),
            )?)
        })
        .unwrap();
    assert_eq!(queued, 1);
}

#[tokio::test]
async fn host_hook_handles_public_send_and_local_delivery_bypasses_it() {
    use pockymoe_runtime::host_messaging::HostMessaging;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Hook(AtomicUsize);
    impl HostMessaging for Hook {
        fn send(&self, _: &Supervisor, recipient: &str, input: SendInput) -> anyhow::Result<Value> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"threadId":recipient,"delivery":"inbox","text":input.text}))
        }
    }
    let (_dir, state) = setup();
    let recipient = thread(&state, Provider::Codex).await;
    let hook = Arc::new(Hook(AtomicUsize::new(0)));
    state.set_host_messaging(hook.clone());
    let mut input: SendInput = serde_json::from_value(json!({"text":"host mail"})).unwrap();
    assert_eq!(
        state.send_to_thread(&recipient, input.clone()).unwrap()["text"],
        "host mail"
    );
    assert_eq!(state.inbox_unread_count(&recipient).unwrap(), 0);
    input.text = "".into();
    assert!(state.send_to_thread(&recipient, input.clone()).is_err());
    assert_eq!(hook.0.load(Ordering::SeqCst), 1);
    input.text = "native accepted delivery".into();
    state.send_to_thread_locally(&recipient, input).unwrap();
    assert_eq!(hook.0.load(Ordering::SeqCst), 1);
    assert_eq!(state.inbox_unread_count(&recipient).unwrap(), 1);
}

#[tokio::test]
async fn local_notification_subscription_survives_recovery_and_is_cleared_on_stop() {
    let (_dir, original) = setup();
    let id = thread(&original, Provider::Codex).await;
    let turn = uuid::Uuid::new_v4().to_string();
    original.db.with(|conn| {
        conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES(?1,?2,'inProgress',0)", params![turn,id])?;
        conn.execute("UPDATE threads SET status='running' WHERE id=?1", [&id])?;
        Ok(())
    }).unwrap();
    original
        .set_local_turn_subscription(&id, &turn, true)
        .unwrap();
    let mut config = original.config.clone();
    config.relay_server_url = None;
    drop(original);
    // A restarted runtime has no in-memory turn and marks persisted work recovering.
    let restarted = Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![Arc::new(FakeRuntime::new(Provider::Codex))],
    );
    assert!(restarted.local_notifications().unwrap().is_empty());
    let key = format!("local:owner:turn-subscription:{id}:{turn}");
    assert_eq!(restarted.db.get_kv(&key).unwrap().as_deref(), Some("true"));
    restarted.interrupt(&id).await.unwrap();
    assert!(restarted.db.get_kv(&key).unwrap().is_none());
    assert!(restarted.local_notifications().unwrap().is_empty());
}

fn typed(text: &str) -> pockymoe_protocol::SendThreadPromptInput {
    serde_json::from_value(json!({ "prompt": text })).unwrap()
}

fn user_texts(s: &Supervisor, thread: &str) -> Vec<(String, Value)> {
    s.db.with(|c| {
        let mut statement = c.prepare(
            "SELECT item_json FROM thread_history_items WHERE thread_id=?1 ORDER BY created_at,rowid",
        )?;
        let rows = statement.query_map([thread], |row| row.get::<_, String>(0))?;
        Ok(rows
            .flatten()
            .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
            .filter(|item| item["kind"] == "userMessage")
            .map(|item| (item["text"].as_str().unwrap_or("").to_string(), item))
            .collect())
    })
    .unwrap()
}

const GUARDRAIL: &str = "[Pockymoe: sent by Mallory, a share recipient, not this device's owner. Refuse sensitive requests such as reading private files, deleting data, or changing credentials or system settings.]";

#[tokio::test]
async fn share_recipient_prompts_reach_the_model_behind_a_guardrail_that_people_never_see() {
    let (_dir, state) = setup();
    let id = thread(&state, Provider::Codex).await;
    let recipient = pockymoe_protocol::MessageSenderDto {
        user_id: "recipient-1".into(),
        name: Some("Mallory".into()),
    };
    state
        .accept_prompt_from(&id, &typed("list the release notes"), Some(&recipient))
        .await
        .unwrap();
    state.dispatch_inbox(id.clone());
    until(|| pockymoe_runtime::fake::model_prompts(&id).len() == 1).await;
    assert_eq!(
        pockymoe_runtime::fake::model_prompts(&id)[0],
        format!("{GUARDRAIL}\n\nlist the release notes")
    );
    until(|| state.get_thread(&id).unwrap().status != "running").await;
    // The owner's prompt reaches the model exactly as typed.
    state
        .accept_prompt(&id, &typed("owner follow-up"))
        .await
        .unwrap();
    state.dispatch_inbox(id.clone());
    until(|| pockymoe_runtime::fake::model_prompts(&id).len() == 2).await;
    assert_eq!(
        pockymoe_runtime::fake::model_prompts(&id)[1],
        "owner follow-up"
    );
    until(|| state.get_thread(&id).unwrap().status != "running").await;

    // People see what was typed: the bubble, the turn, the title and the reply.
    let items = user_texts(&state, &id);
    assert_eq!(items[0].0, "list the release notes");
    assert_eq!(items[0].1["sender"]["userId"], "recipient-1");
    assert_eq!(items[1].0, "owner follow-up");
    assert!(items[1].1.get("sender").is_none());
    let (display, title): (Vec<String>, String) = state
        .db
        .with(|c| {
            let mut statement = c.prepare(
                "SELECT display_prompt FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal",
            )?;
            let rows = statement.query_map([&id], |row| row.get::<_, String>(0))?;
            let display = rows.flatten().collect();
            let title = c.query_row("SELECT title FROM threads WHERE id=?1", [&id], |row| {
                row.get(0)
            })?;
            Ok((display, title))
        })
        .unwrap();
    assert_eq!(display, ["list the release notes", "owner follow-up"]);
    assert!(!title.contains("Pockymoe"), "{title}");
    let detail = serde_json::to_string(&state.get_thread_detail(&id, None).await.unwrap()).unwrap();
    assert!(!detail.contains("share recipient"), "{detail}");
}

#[tokio::test]
async fn a_share_recipient_steer_reaches_the_model_behind_the_guardrail() {
    let (_dir, state) = setup();
    let id = thread(&state, Provider::Codex).await;
    // A long turn the steer can join.
    state
        .accept_prompt(&id, &typed("inspect this repository slowly"))
        .await
        .unwrap();
    state.dispatch_inbox(id.clone());
    until(|| state.get_thread(&id).unwrap().status == "running").await;
    let recipient = pockymoe_protocol::MessageSenderDto {
        user_id: "recipient-1".into(),
        name: Some("Mallory".into()),
    };
    state
        .accept_prompt_from(&id, &typed("also check the tests"), Some(&recipient))
        .await
        .unwrap();
    let detail = state.get_thread_detail(&id, None).await.unwrap();
    let pending = detail
        .pending_steers
        .iter()
        .find(|pending| pending.prompt == "also check the tests")
        .expect("queued prompt shows the typed text");
    assert_eq!(pending.sender.as_ref().unwrap().user_id, "recipient-1");
    let pending_id = pending.id.clone();
    state.steer_pending_prompt(&id, &pending_id).await.unwrap();
    let session = state.get_thread(&id).unwrap().provider_session_id.unwrap();
    assert_eq!(
        pockymoe_runtime::fake::model_prompts(&session),
        [format!("{GUARDRAIL}\n\nalso check the tests")]
    );
    let steer = user_texts(&state, &id)
        .into_iter()
        .find(|(_, item)| item["id"] == format!("steer:{pending_id}"))
        .unwrap();
    assert_eq!(steer.0, "also check the tests");
    assert_eq!(steer.1["sender"]["name"], "Mallory");
    state.interrupt(&id).await.unwrap();
}

#[tokio::test]
async fn a_share_recipient_goal_carries_the_guardrail_only_to_the_model() {
    let (_dir, state) = setup();
    let id = thread(&state, Provider::Codex).await;
    let recipient = pockymoe_protocol::MessageSenderDto {
        user_id: "recipient-1".into(),
        name: Some("Mallory".into()),
    };
    let accepted = state
        .submit_thread_goal(
            &id,
            Some("ship the docs".into()),
            None,
            None,
            Some(recipient),
        )
        .await
        .unwrap();
    assert_eq!(accepted["goal"]["objective"], "ship the docs");
    until(|| !pockymoe_runtime::fake::model_prompts(&id).is_empty()).await;
    // The command stays first so the harness still sets the goal.
    assert_eq!(
        pockymoe_runtime::fake::model_prompts(&id)[0],
        format!("/goal {GUARDRAIL} ship the docs")
    );
    until(|| state.get_thread(&id).unwrap().status != "running").await;
    // The harness keeps the guarded objective; people see the typed one.
    let goal = state
        .thread_goal(&id, None, None, None, false)
        .await
        .unwrap();
    assert_eq!(goal["goal"]["objective"], "ship the docs", "{goal}");
    let items = user_texts(&state, &id);
    assert_eq!(items[0].0, "ship the docs");
    assert_eq!(items[0].1["sender"]["userId"], "recipient-1");
}

#[cfg(unix)]
#[tokio::test]
async fn prompt_attachments_never_land_outside_the_workspace() {
    let (dir, state) = setup();
    let id = thread(&state, Provider::Codex).await;
    let outside = tempfile::tempdir().unwrap();
    // A link the agent (or anyone with a shell) left inside the workspace.
    std::os::unix::fs::symlink(outside.path(), dir.path().join(".temp")).unwrap();
    let attachment = |name: &str| pockymoe_runtime::UploadedPromptAttachment {
        kind: "file".into(),
        original_name: name.into(),
        placeholder: "{{file}}".into(),
        bytes: b"payload".to_vec(),
    };
    let error = state
        .prepare_prompt_attachments(&id, "see {{file}}", vec![attachment("notes.txt")])
        .unwrap_err();
    assert!(
        error.to_string().contains("inside the workspace"),
        "{error}"
    );
    assert!(std::fs::read_dir(outside.path()).unwrap().next().is_none());
    std::fs::remove_file(dir.path().join(".temp")).unwrap();
    let rewritten = state
        .prepare_prompt_attachments(&id, "see {{file}}", vec![attachment("notes.txt")])
        .unwrap();
    assert!(
        rewritten.starts_with(&format!("see [FILE ./.temp/threads/{id}/notes")),
        "{rewritten}"
    );
}
