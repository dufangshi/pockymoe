use super::*;
use crate::fake::FakeRuntime;
use pockymoe_protocol::ThreadEventEnvelope;

#[test]
fn reply_threshold_counts_unicode_prose_without_code() {
    assert_eq!(reply_prose_chars("你好`command`世界"), 4);
    assert_eq!(reply_prose_chars("前``some ` command``后"), 2);
    assert_eq!(reply_prose_chars("前\n~~~~rust\nignored\n~~~~\n后"), 2);
    assert_eq!(reply_prose_chars("literal `unclosed"), 17);
    assert!(!condition_ok(
        &Condition::ReplyLengthAtLeast { chars: 0 },
        &json!({})
    ));
}

pub(crate) fn supervisor(dir: &Path) -> Arc<Supervisor> {
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.into(),
        database_url: dir.join("db.sqlite"),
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
        enabled_providers: vec![Provider::Codex],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    };
    // Tests restart on the same directory; wait out a forked child's copy of
    // the previous owner's lock.
    let db = Database::open(&config.database_url).unwrap();
    let s = Arc::new(Supervisor::new(
        config,
        db,
        vec![Arc::new(FakeRuntime::new(Provider::Codex))],
    ));
    s.spawn_live_item_persister();
    s
}
async fn setup() -> (tempfile::TempDir, Arc<Supervisor>, String) {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let w = s
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(dir.path().to_string_lossy().into()),
            git_url: None,
            label: None,
        })
        .unwrap();
    let t = s
        .create_thread(CreateThreadInput {
            workspace_id: w.id,
            title: None,
            provider: Some(Provider::Codex),
            agent_id: None,
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap();
    (dir, s, t.id)
}
fn def(trigger: Value, action: Value) -> Definition {
    serde_json::from_value(json!({"name":"fixture","trigger":trigger,"action":action})).unwrap()
}
async fn child(s: &Supervisor, parent: &str) -> String {
    s.create_thread(CreateThreadInput {
        workspace_id: s.get_thread(parent).unwrap().workspace_id,
        title: None,
        provider: Some(Provider::Codex),
        agent_id: None,
        model: "ios-e2e-stream".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: Some(parent.into()),
    })
    .await
    .unwrap()
    .id
}
fn hourly(action: Value) -> Definition {
    def(
        json!({"kind":"interval","everySeconds":3600,"anchorAt":"2030-01-01T01:00:00Z"}),
        action,
    )
}
fn prompt() -> Value {
    json!({"kind":"prompt","text":"hello automation"})
}
fn notice() -> Value {
    json!({"kind":"notifyInbox","subject":"fixture result","text":"done","includeClosingMessage":true})
}
fn runs(s: &Supervisor, t: &str, id: &str) -> Vec<Value> {
    s.automation_runs(t, id, 100).unwrap()["runs"]
        .as_array()
        .unwrap()
        .clone()
}
fn pending(s: &Supervisor, t: &str) -> i64 {
    s.db.with(|c| {
        Ok(c.query_row(
            "SELECT count(*) FROM thread_pending_steers WHERE thread_id=?1",
            [t],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}
fn mail(s: &Supervisor, t: &str) -> i64 {
    s.db.with(|c| {
        Ok(c.query_row(
            "SELECT count(*) FROM kv WHERE key GLOB ?1",
            [format!("cli:inbox:{t}:*")],
            |r| r.get(0),
        )?)
    })
    .unwrap()
}
fn turn(s: &Supervisor, t: &str, id: &str, status: &str) {
    s.db.with(|c|{c.execute("INSERT INTO thread_turns(id,thread_id,status,display_prompt,started_at,ordinal) VALUES(?1,?2,?3,'fixture','2030-01-01T00:00:00Z',(SELECT coalesce(max(ordinal),0)+1 FROM thread_turns WHERE thread_id=?2))",params![id,t,status])?;c.execute("UPDATE threads SET status='running' WHERE id=?1",[t])?;Ok(())}).unwrap();
}
fn finish(s: &Supervisor, t: &str, id: &str, status: &str) {
    s.persist_turn_result(t, id, status, None, &[], "2030-01-01T03:30:00Z")
        .unwrap();
}
async fn wait_command(s: &Supervisor, t: &str, run: &str) -> Value {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let r = runs(s, t, run);
            if r[0]["state"] != "running" {
                return r[0].clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn recovering_turn_does_not_advance_the_previous_completion() {
    let (_dir, state, thread) = setup().await;
    turn(&state, &thread, "lost", "inProgress");
    state.db.set_kv("turn-guardian:lost", "process").unwrap();
    finish(&state, &thread, "lost", "recovering");
    let pending = state.get_thread(&thread).unwrap();
    assert_eq!(pending.status, "recovering");
    assert!(pending.last_turn_completed_at.is_none());
    assert!(state.db.get_kv("turn-guardian:lost").unwrap().is_some());
    finish(&state, &thread, "lost", "interrupted");
    let settled = state.get_thread(&thread).unwrap();
    assert!(settled.last_turn_completed_at.is_some());
    assert!(state.db.get_kv("turn-guardian:lost").unwrap().is_none());
}

#[tokio::test]
async fn automation_busy_two_and_half_periods_coalesces_until_whole_turn_ends() {
    let (_dir, s, t) = setup().await;
    turn(&s, &t, "user-turn", "inProgress");
    let a = s
        .automation_create(&t, hourly(prompt()), Some("hourly"))
        .unwrap();
    let id = a["id"].as_str().unwrap();
    s.automation_tick("2030-01-01T01:00:00Z").await.unwrap();
    s.drain_steers(&t).await.unwrap();
    assert_eq!(pending(&s, &t), 1);
    // Tool/item progress is deliberately not a completion boundary.
    s.bus.emit(pockymoe_protocol::ThreadEventEnvelope{event_type:pockymoe_protocol::ThreadEventType::ThreadItemCompleted,thread_id:t.clone(),timestamp:"2030-01-01T02:00:00Z".into(),payload:json!({"turnId":"user-turn","item":{"id":"tool","kind":"toolCall","text":"batch finished","status":"completed"}})});
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    s.drain_steers(&t).await.unwrap();
    let r = runs(&s, &t, id);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["state"], "queued");
    assert_eq!(r[0]["missedCount"], 2);
    assert!(r[0]["turnId"].is_null());
    assert_eq!(pending(&s, &t), 1);
    assert_eq!(
        s.automation_show(&t, id).unwrap()["nextRunAt"],
        "2030-01-01T04:00:00.000Z"
    );
    finish(&s, &t, "user-turn", "completed");
    s.drain_steers(&t).await.unwrap();
    assert_eq!(pending(&s, &t), 0);
    assert!(runs(&s, &t, id)[0]["turnId"].is_string());
}

#[tokio::test]
async fn automation_restart_merges_downtime_and_lost_ack_does_not_repeat_acceptance() {
    let (dir, s, t) = setup().await;
    let d = hourly(prompt());
    let a = s.automation_create(&t, d.clone(), Some("stable")).unwrap();
    let id = a["id"].as_str().unwrap().to_owned();
    s.automation_tick("2030-01-01T01:00:00Z").await.unwrap();
    drop(s);
    let s = supervisor(dir.path());
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(pending(&s, &t), 1);
    assert_eq!(runs(&s, &t, &id)[0]["missedCount"], 2);
    assert_eq!(
        s.automation_create(&t, d, Some("stable")).unwrap()["id"],
        id
    );
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(pending(&s, &t), 1);
    assert!(s
        .automation_create(&t, hourly(notice()), Some("stable"))
        .unwrap_err()
        .to_string()
        .contains("conflict"));
    s.automation_control(&t, &id, "pause").unwrap();
    assert_eq!(pending(&s, &t), 0);
}

#[tokio::test]
async fn automation_repeated_resume_preserves_unconsumed_events_and_interval_schedule() {
    let (_dir, s, t) = setup().await;
    turn(&s, &t, "resume-source", "inProgress");
    let event = s
        .automation_create(
            &t,
            def(
                json!({"kind":"turnEnded","sourceThreadId":t,"turnId":"resume-source"}),
                notice(),
            ),
            None,
        )
        .unwrap();
    let event_id = event["id"].as_str().unwrap();
    let timer = s.automation_create(&t, hourly(notice()), None).unwrap();
    let timer_id = timer["id"].as_str().unwrap();
    // Advance nextRun beyond its original anchor so resetting it is observable.
    s.automation_tick("2030-01-01T02:30:00Z").await.unwrap();
    let timer_before = s.automation_show(&t, timer_id).unwrap();
    finish(&s, &t, "resume-source", "completed");
    let mail_before = mail(&s, &t);
    for _ in 0..2 {
        assert_eq!(s.automation_control(&t, event_id, "resume").unwrap(), event);
        assert_eq!(
            s.automation_control(&t, timer_id, "resume").unwrap(),
            timer_before
        );
    }
    s.automation_control(&t, timer_id, "pause").unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(runs(&s, &t, event_id).len(), 1);
    assert_eq!(runs(&s, &t, event_id)[0]["state"], "completed");
    assert_eq!(mail(&s, &t), mail_before + 1);
    assert_eq!(pending(&s, &t), 0);
}

#[tokio::test]
async fn automation_thread_ended_cross_thread_repeats_only_for_new_complete_source_turns() {
    let (_dir, s, a) = setup().await;
    let b = child(&s, &a).await;
    let c = child(&s, &a).await;
    turn(&s, &b, "historical-b", "inProgress");
    finish(&s, &b, "historical-b", "completed");
    let d = def(json!({"kind":"threadEnded","sourceThreadId":b}), notice());
    let mut replay = d.clone();
    replay.replay_existing = true;
    assert!(s
        .automation_preview(&a, replay)
        .unwrap_err()
        .to_string()
        .contains("replayUnsupported"));
    let hook = s.automation_create(&a, d.clone(), None).unwrap();
    let id = hook["id"].as_str().unwrap();
    let mut successful = d;
    successful.condition = Condition::StatusIn {
        values: vec!["completed".into()],
    };
    let filtered = s.automation_create(&a, successful, None).unwrap();
    let filtered_id = filtered["id"].as_str().unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert!(runs(&s, &a, id).is_empty()); // No historical or idle-state replay.
    turn(&s, &c, "unrelated-c", "inProgress");
    finish(&s, &c, "unrelated-c", "completed");
    turn(&s, &b, "first-b", "inProgress");
    s.bus.emit(ThreadEventEnvelope {
        event_type: pockymoe_protocol::ThreadEventType::ThreadItemCompleted, thread_id: b.clone(),
        timestamp: "2030-01-01T03:30:00Z".into(),
        payload: json!({"turnId":"first-b","item":{"id":"tool","kind":"toolCall","status":"completed"}}),
    });
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(mail(&s, &a), 0);
    finish(&s, &b, "first-b", "completed");
    finish(&s, &b, "first-b", "completed");
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(runs(&s, &a, id).len(), 1);
    assert_eq!(mail(&s, &a), 2); // One per matching hook, never per repeated event.
    turn(&s, &b, "second-b", "inProgress");
    finish(&s, &b, "second-b", "failed");
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(runs(&s, &a, id).len(), 2);
    assert_eq!(runs(&s, &a, filtered_id)[0]["state"], "conditionSkipped");
    assert_eq!(mail(&s, &a), 3);
    // Multiple complete turns in one event-journal batch must all be consumed.
    turn(&s, &b, "third-b", "inProgress");
    finish(&s, &b, "third-b", "interrupted");
    turn(&s, &b, "fourth-b", "inProgress");
    finish(&s, &b, "fourth-b", "completed");
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(runs(&s, &a, id).len(), 4);
    assert_eq!(runs(&s, &a, filtered_id).len(), 4);
    assert_eq!(mail(&s, &a), 6);
    assert_eq!(mail(&s, &b), 0);
    assert_eq!(pending(&s, &a), 0);
}

#[tokio::test]
async fn automation_thread_ended_prompt_waits_for_whole_target_turn() {
    let (_dir, s, a) = setup().await;
    let b = child(&s, &a).await;
    turn(&s, &a, "busy-a", "inProgress");
    let hook = s
        .automation_create(
            &a,
            def(json!({"kind":"threadEnded","sourceThreadId":b}), prompt()),
            None,
        )
        .unwrap();
    let id = hook["id"].as_str().unwrap();
    turn(&s, &b, "source-b", "inProgress");
    finish(&s, &b, "source-b", "completed");
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    s.drain_steers(&a).await.unwrap();
    assert_eq!(pending(&s, &a), 1);
    s.bus.emit(ThreadEventEnvelope {
        event_type: pockymoe_protocol::ThreadEventType::ThreadItemCompleted,
        thread_id: a.clone(),
        timestamp: "2030-01-01T03:30:00Z".into(),
        payload: json!({"turnId":"busy-a"}),
    });
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    s.drain_steers(&a).await.unwrap();
    assert_eq!(pending(&s, &a), 1);
    assert!(runs(&s, &a, id)[0]["turnId"].is_null());
    finish(&s, &a, "busy-a", "completed");
    s.drain_steers(&a).await.unwrap();
    assert_eq!(pending(&s, &a), 0);
    assert!(runs(&s, &a, id)[0]["turnId"].is_string());
    let executed = runs(&s, &a, id)[0]["turnId"].as_str().unwrap().to_owned();
    s.db.with(|c| {
        assert_eq!(
            c.query_row(
                "SELECT origin FROM thread_turns WHERE id=?1",
                [executed],
                |r| r.get::<_, String>(0)
            )?,
            "automation"
        );
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn automation_thread_ended_source_close_or_delete_pauses_without_a_completion() {
    let (_dir, s, a) = setup().await;
    let closed = child(&s, &a).await;
    let deleted = child(&s, &a).await;
    let close_hook = s
        .automation_create(
            &a,
            def(
                json!({"kind":"threadEnded","sourceThreadId":closed}),
                notice(),
            ),
            None,
        )
        .unwrap();
    let delete_hook = s
        .automation_create(
            &a,
            def(
                json!({"kind":"threadEnded","sourceThreadId":deleted}),
                prompt(),
            ),
            None,
        )
        .unwrap();
    turn(&s, &a, "busy-a", "inProgress");
    turn(&s, &deleted, "completed-before-delete", "inProgress");
    finish(&s, &deleted, "completed-before-delete", "completed");
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(pending(&s, &a), 1);
    s.close_agent_thread(Some(&a), &closed, false).unwrap();
    s.delete_thread(&deleted).unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    for h in [&close_hook, &delete_hook] {
        let id = h["id"].as_str().unwrap();
        let current = s.automation_show(&a, id).unwrap();
        assert_eq!(current["state"], "paused");
        assert_eq!(current["error"], "sourceUnavailable");
        assert!(s.automation_control(&a, id, "resume").is_err());
    }
    assert!(runs(&s, &a, close_hook["id"].as_str().unwrap()).is_empty());
    assert_eq!(runs(&s, &a, delete_hook["id"].as_str().unwrap()).len(), 1);
    assert_eq!(
        runs(&s, &a, delete_hook["id"].as_str().unwrap())[0]["state"],
        "cancelled"
    );
    assert_eq!(pending(&s, &a), 0);
    assert_eq!(mail(&s, &a), 0);
    assert!(s
        .automation_create(
            &a,
            def(
                json!({"kind":"threadEnded","sourceThreadId":closed}),
                notice()
            ),
            None
        )
        .unwrap_err()
        .to_string()
        .contains("sourceUnavailable"));
}

#[tokio::test]
async fn automation_exact_turn_conditions_and_repeated_terminal_events_are_passive() {
    let (_dir, s, t) = setup().await;
    turn(&s, &t, "source", "inProgress");
    turn(&s, &t, "other", "inProgress");
    let mut d = def(
        json!({"kind":"turnEnded","sourceThreadId":t,"turnId":"source"}),
        notice(),
    );
    d.condition = Condition::All {
        conditions: vec![
            Condition::StatusIn {
                values: vec!["completed".into()],
            },
            Condition::Not {
                condition: Box::new(Condition::StatusIn {
                    values: vec!["failed".into()],
                }),
            },
        ],
    };
    let a = s.automation_create(&t, d, None).unwrap();
    let id = a["id"].as_str().unwrap();
    finish(&s, &t, "other", "completed");
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert!(runs(&s, &t, id).is_empty());
    finish(&s, &t, "source", "completed");
    finish(&s, &t, "source", "completed");
    // Receiver can be running; ordinary result still never queues or prompts.
    s.db.with(|c| {
        c.execute("UPDATE threads SET status='running' WHERE id=?1", [&t])?;
        Ok(())
    })
    .unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
    assert_eq!(mail(&s, &t), 1);
    assert_eq!(pending(&s, &t), 0);
    assert_eq!(runs(&s, &t, id).len(), 1);
    assert!(s
        .automation_create(
            &t,
            def(
                json!({"kind":"turnEnded","sourceThreadId":t,"turnId":"source"}),
                notice()
            ),
            None
        )
        .unwrap_err()
        .to_string()
        .contains("sourceAlreadyEnded"));
    let mut d = def(
        json!({"kind":"turnEnded","sourceThreadId":t,"turnId":"source"}),
        notice(),
    );
    d.replay_existing = true;
    let b = s.automation_create(&t, d, None).unwrap();
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(
        runs(&s, &t, b["id"].as_str().unwrap())[0]["state"],
        "completed"
    );
    assert_eq!(mail(&s, &t), 2);
}

#[tokio::test]
async fn automation_task_failed_is_distinct_and_does_not_unblock_dependencies() {
    let (_dir, s, t) = setup().await;
    let task = s.task_add(&t, "build", None, &[], None).unwrap();
    let number = task["number"]
        .as_i64()
        .or_else(|| task["task"]["number"].as_i64())
        .unwrap();
    s.task_add(&t, "dependent", None, &[number], None).unwrap();
    let mut d = def(
        json!({"kind":"taskEnded","rootThreadId":t,"taskNumber":number}),
        notice(),
    );
    d.condition = Condition::StatusIn {
        values: vec!["completed".into()],
    };
    let a = s.automation_create(&t, d, None).unwrap();
    s.task_done(&t, number, Some("build failed"), true).unwrap();
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(
        runs(&s, &t, a["id"].as_str().unwrap())[0]["state"],
        "conditionSkipped"
    );
    assert_eq!(pending(&s, &t), 0);
    assert_eq!(mail(&s, &t), 0);
    let claimed = s.task_claim(&t, Some(number + 1)).unwrap_err().to_string();
    assert!(claimed.contains("waiting on"), "{claimed}");
}

#[tokio::test]
async fn automation_pause_cancel_and_user_stop_remove_only_owned_pending() {
    let (_dir, s, t) = setup().await;
    turn(&s, &t, "user", "inProgress");
    s.send_to_thread(
        &t,
        serde_json::from_value(
            json!({"text":"user queued message","delivery":"queue","kind":"task"}),
        )
        .unwrap(),
    )
    .unwrap();
    let a = s.automation_create(&t, hourly(prompt()), None).unwrap();
    let id = a["id"].as_str().unwrap();
    s.automation_tick("2030-01-01T01:00:00Z").await.unwrap();
    assert_eq!(pending(&s, &t), 2);
    s.automation_control(&t, id, "pause").unwrap();
    assert_eq!(pending(&s, &t), 1);
    s.automation_tick("2030-01-01T05:00:00Z").await.unwrap();
    assert_eq!(pending(&s, &t), 1);
    s.automation_control(&t, id, "resume").unwrap();
    s.automation_tick("2030-01-01T05:00:00Z").await.unwrap();
    s.interrupt(&t).await.unwrap();
    assert_eq!(pending(&s, &t), 1);
    assert_eq!(s.automation_show(&t, id).unwrap()["state"], "paused");
    s.automation_control(&t, id, "cancel").unwrap();
    assert!(s.automation_control(&t, id, "resume").is_err());
    assert_eq!(pending(&s, &t), 1);
}

#[tokio::test]
async fn automation_at_inbox_is_passive_for_idle_and_missed_policy_skips_late_runs() {
    let (_dir, s, t) = setup().await;
    let a = s
        .automation_create(
            &t,
            def(json!({"kind":"at","at":"2030-01-01T01:00:00Z"}), notice()),
            None,
        )
        .unwrap();
    s.automation_tick("2030-01-01T01:00:00Z").await.unwrap();
    assert_eq!(mail(&s, &t), 1);
    assert_eq!(pending(&s, &t), 0);
    assert_eq!(s.get_thread(&t).unwrap().status, "idle");
    assert_eq!(
        runs(&s, &t, a["id"].as_str().unwrap())[0]["state"],
        "completed"
    );
    let mut d = hourly(prompt());
    d.missed_run_policy = MissedRunPolicy::Skip;
    let a = s.automation_create(&t, d, None).unwrap();
    s.automation_tick("2030-01-01T04:00:00Z").await.unwrap();
    assert_eq!(
        runs(&s, &t, a["id"].as_str().unwrap())[0]["state"],
        "skipped"
    );
    let a = s
        .automation_create(
            &t,
            def(json!({"kind":"at","at":"2030-01-01T01:00:00Z"}), prompt()),
            None,
        )
        .unwrap();
    s.automation_tick("2030-01-03T01:00:00Z").await.unwrap();
    assert_eq!(
        runs(&s, &t, a["id"].as_str().unwrap())[0]["state"],
        "skipped"
    );
    assert_eq!(pending(&s, &t), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn automation_time_and_command_events_execute_real_scripts_once_and_exclude_failures() {
    let (dir, s, t) = setup().await;
    let script = json!({"kind":"runScript","argv":["/bin/sh","-c","printf 'run\\n' >> executions; test -z \"$POCKYMOE_TOKEN$POCKYMOE_URL$POCKYMOE_CLI_CONFIG\""],"cwd":".","timeoutSeconds":3});
    let a = s
        .automation_create(
            &t,
            def(
                json!({"kind":"at","at":"2030-01-01T01:00:00Z"}),
                script.clone(),
            ),
            None,
        )
        .unwrap();
    let aid = a["id"].as_str().unwrap();
    s.automation_tick("2030-01-01T01:00:00Z").await.unwrap();
    assert_eq!(wait_command(&s, &t, aid).await["state"], "completed");
    let mut d = def(
        json!({"kind":"commandEnded","sourceThreadId":t,"commandKey":"build"}),
        script,
    );
    d.condition = Condition::ExitCodeEquals { value: 0 };
    let a = s.automation_create(&t, d, None).unwrap();
    let aid = a["id"].as_str().unwrap();
    let input:CommandRunInput=serde_json::from_value(json!({"argv":["/bin/sh","-c","printf wrapper"],"cwd":".","commandKey":"build","clientRequestId":"build-once"})).unwrap();
    let result = s.command_run(&t, input.clone()).await.unwrap();
    assert_eq!(result["state"], "completed");
    assert_eq!(result["stdout"], "wrapper");
    assert_eq!(s.command_run(&t, input).await.unwrap()["id"], result["id"]);
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(wait_command(&s, &t, aid).await["state"], "completed");
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("executions")).unwrap(),
        "run\nrun\n"
    );
    assert_eq!(runs(&s, &t, aid).len(), 1);
    assert_eq!(pending(&s, &t), 0);
    for (key, shell, timeout, expected) in [
        ("fail", "exit 7", 3, "failed"),
        ("timeout", "sleep 30", 1, "timedOut"),
    ] {
        let result=s.command_run(&t,serde_json::from_value(json!({"shell":shell,"cwd":".","timeoutSeconds":timeout,"commandKey":"build","clientRequestId":key})).unwrap()).await.unwrap();
        assert_eq!(result["state"], expected);
    }
    s.automation_tick(&now_rfc3339()).await.unwrap();
    let r = runs(&s, &t, aid);
    assert_eq!(r.len(), 3);
    assert_eq!(
        r.iter()
            .filter(|r| r["state"] == "conditionSkipped")
            .count(),
        2
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("executions")).unwrap(),
        "run\nrun\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn automation_real_wrapper_nonzero_exit_matches_once_and_not_timeout_or_unknown() {
    let (_dir, s, t) = setup().await;
    let mut d = def(
        json!({"kind":"commandEnded","sourceThreadId":t,"commandKey":"expected-seven"}),
        notice(),
    );
    d.condition = Condition::ExitCodeEquals { value: 7 };
    for event in [
        json!({"status":"timedOut","exitCode":7}),
        json!({"status":"uncertain","exitCode":7}),
        json!({"status":"failed"}),
        json!({"status":"completed"}),
    ] {
        assert!(!condition_ok(&d.condition, &event));
    }
    let a = s.automation_create(&t, d, None).unwrap();
    let id = a["id"].as_str().unwrap();
    let input: CommandRunInput = serde_json::from_value(json!({
        "shell":"printf expected-failure; exit 7","cwd":".",
        "commandKey":"expected-seven","clientRequestId":"exit-seven-once"
    }))
    .unwrap();
    let result = s.command_run(&t, input.clone()).await.unwrap();
    assert_eq!(result["state"], "failed");
    assert_eq!(result["exitCode"], 7);
    assert_eq!(result["stdout"], "expected-failure");
    assert_eq!(s.command_run(&t, input).await.unwrap()["id"], result["id"]);
    assert_eq!(mail(&s, &t), 1); // Wrapper's own completion notice.
    s.automation_tick(&now_rfc3339()).await.unwrap();
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(runs(&s, &t, id).len(), 1);
    assert_eq!(runs(&s, &t, id)[0]["state"], "completed");
    assert_eq!(mail(&s, &t), 2); // Exactly one additional hook notice.
    assert_eq!(pending(&s, &t), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn automation_spawn_then_crash_is_uncertain_and_does_not_repeat_effects() {
    let (dir, s, t) = setup().await;
    let input:CommandRunInput=serde_json::from_value(json!({"shell":"printf x >> effect; echo $$ > childpid; sleep 30","cwd":".","clientRequestId":"crash"})).unwrap();
    let id =
        s.db.with(|c| insert_command(c, &t, &input, None, &[], &now_rfc3339()))
            .unwrap();
    let worker = {
        let s = s.clone();
        let id = id.clone();
        tokio::spawn(async move { s.execute_command(&id).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !dir.path().join("childpid").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    let _ = worker.await;
    let pid = std::fs::read_to_string(dir.path().join("childpid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    kill_command_tree(pid).await;
    s.recover_automation_commands().unwrap();
    assert_eq!(s.command_show(&t, &id).unwrap()["state"], "uncertain");
    assert_eq!(
        s.command_run(&t, input).await.unwrap()["state"],
        "uncertain"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("effect")).unwrap(),
        "x"
    );
    assert_eq!(mail(&s, &t), 1);
}

#[test]
fn automation_typed_conditions_and_loop_guard_do_not_treat_unknown_exit_as_success() {
    let cond = Condition::Any {
        conditions: vec![
            Condition::ExitCodeEquals { value: 0 },
            Condition::All {
                conditions: vec![
                    Condition::StatusIn {
                        values: vec!["completed".into()],
                    },
                    Condition::CommandId {
                        value: "selected".into(),
                    },
                ],
            },
        ],
    };
    assert!(!condition_ok(
        &cond,
        &json!({"status":"uncertain","exitCode":0})
    ));
    assert!(!condition_ok(&cond, &json!({"status":"completed"})));
    assert!(condition_ok(
        &cond,
        &json!({"status":"completed","commandId":"selected"})
    ));
    assert!(serde_json::from_value::<Definition>(
        json!({"name":"bad","trigger":{"kind":"ptyRegex"},"action":prompt()})
    )
    .is_err());
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("db.sqlite")).unwrap();
    db.with(|c|{c.execute("INSERT INTO automations(id,thread_id,definition_json,state,event_cursor,created_at,updated_at) VALUES('same','t','{}','enabled',0,'now','now')",[])?;create_run(c,"same",&hourly(prompt()),"loop","2030-01-01T00:00:00Z","2030-01-01T00:00:00Z",&json!({"ancestry":["same"]}),0)?;let state:String=c.query_row("SELECT state FROM automation_runs",[],|r|r.get(0))?;assert_eq!(state,"loopSkipped");Ok(())}).unwrap();
}

#[tokio::test]
async fn automation_failed_and_interrupted_turn_conditions_are_exact_and_expired_queue_is_removed()
{
    let (_dir, s, t) = setup().await;
    for status in ["failed", "interrupted"] {
        turn(&s, &t, status, "inProgress");
        let mut d = def(
            json!({"kind":"turnEnded","sourceThreadId":t,"turnId":status}),
            notice(),
        );
        d.condition = Condition::StatusIn {
            values: vec![status.into()],
        };
        let a = s.automation_create(&t, d, None).unwrap();
        finish(&s, &t, status, status);
        s.automation_tick("2030-01-01T03:30:00Z").await.unwrap();
        assert_eq!(
            runs(&s, &t, a["id"].as_str().unwrap())[0]["state"],
            "completed"
        );
    }
    turn(&s, &t, "busy", "inProgress");
    let mut d = def(json!({"kind":"at","at":"2020-01-01T00:00:00Z"}), prompt());
    d.max_lateness_seconds = u64::MAX.min(31536000);
    // Admit with a deterministic clock, then prove the real queue boundary checks lateness.
    let a = s.automation_create(&t, d, None).unwrap();
    let id = a["id"].as_str().unwrap();
    s.automation_tick("2020-01-01T00:00:00Z").await.unwrap();
    assert_eq!(pending(&s, &t), 1);
    finish(&s, &t, "busy", "completed");
    s.drain_steers(&t).await.unwrap();
    assert_eq!(pending(&s, &t), 0);
    assert_eq!(runs(&s, &t, id)[0]["state"], "skipped");
}

#[tokio::test]
async fn automation_stop_does_not_reemit_historical_interrupted_turns() {
    let (_dir, s, t) = setup().await;
    turn(&s, &t, "historical", "interrupted");
    let mut d = def(
        json!({"kind":"turnEnded","sourceThreadId":t,"turnId":"historical"}),
        notice(),
    );
    d.replay_existing = true;
    let a = s.automation_create(&t, d, None).unwrap();
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(mail(&s, &t), 1);
    turn(&s, &t, "current", "inProgress");
    s.interrupt(&t).await.unwrap();
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(runs(&s, &t, a["id"].as_str().unwrap()).len(), 1);
    assert_eq!(mail(&s, &t), 1);
    let old_events =
        s.db.with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM automation_events WHERE event_key='turn:historical:terminal'",
                [],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .unwrap();
    assert_eq!(old_events, 0);
}

#[cfg(unix)]
#[tokio::test]
async fn automation_target_deleted_before_spawn_records_failure_without_execution() {
    let (dir, s, t) = setup().await;
    let input: CommandRunInput =
        serde_json::from_value(json!({"shell":"touch should-not-exist","cwd":"."})).unwrap();
    let id =
        s.db.with(|c| insert_command(c, &t, &input, None, &[], &now_rfc3339()))
            .unwrap();
    s.delete_thread(&t).unwrap();
    s.execute_command(&id).await.unwrap();
    assert_eq!(s.command_show(&t, &id).unwrap()["state"], "failed");
    assert!(!dir.path().join("should-not-exist").exists());
}

#[tokio::test]
async fn lifetime_statistics_include_all_runs_deduplicate_turns_and_price_each_model() {
    let (_dir, s, t) = setup().await;
    let a = s.automation_create(&t, hourly(prompt()), None).unwrap();
    let id = a["id"].as_str().unwrap();
    let raw = a["definition"].to_string();
    let usage = json!({"total":{"inputTokens":10,"outputTokens":5},"last":{"inputTokens":10,"outputTokens":5}}).to_string();
    s.db.with(|c| {
        for n in 0..105 {
            let turn = format!("attributed-{n}");
            let model = if n == 103 { "unpriced-model" } else if n % 2 == 0 { "gpt-6.1-sol" } else { "gpt-6-astra" };
            let state = if n == 104 { "running" } else { "completed" };
            c.execute("INSERT INTO thread_turns(id,thread_id,status,model,token_usage_json,started_at,ordinal) VALUES(?1,?2,?3,?4,?5,'2030-01-01T01:00:00Z',?6)", params![turn,t,state,model,if n == 102 {None}else{Some(&usage)},n])?;
            c.execute("INSERT INTO automation_runs(id,automation_id,occurrence_key,state,scheduled_at,observed_at,definition_json,event_json,turn_id,started_at) VALUES(?1,?2,?1,?3,'2030-01-01T01:00:00Z','2030-01-01T01:00:00Z',?4,'{}',?5,'2030-01-01T01:00:00Z')",params![format!("run-{n}"),id,state,raw,turn])?;
        }
        // Duplicate binding and coalesced ticks must never multiply model charges.
        c.execute("INSERT INTO automation_runs(id,automation_id,occurrence_key,state,scheduled_at,observed_at,definition_json,event_json,turn_id,missed_count,started_at) VALUES('duplicate',?1,'duplicate','completed','2030-01-01T01:00:00Z','2030-01-01T01:00:00Z',?2,'{}','attributed-0',4,'2030-01-01T01:00:00Z')",params![id,raw])?;
        // Same-thread ordinary usage must not leak into automation totals.
        c.execute("INSERT INTO thread_turns(id,thread_id,status,model,token_usage_json,started_at,ordinal) VALUES('ordinary',?1,'completed','gpt-6.1-sol',?2,'2030-01-01T01:00:00Z',200)",params![t,usage])?;
        Ok(())
    }).unwrap();
    assert_eq!(runs(&s, &t, id).len(), 100);
    let shown = s.automation_show(&t, id).unwrap();
    let stats = &shown["statistics"];
    assert_eq!(stats["triggerCount"], 110);
    assert_eq!(stats["runCount"], 106);
    assert_eq!(stats["executedActionCount"], 106);
    assert_eq!(stats["runningActionCount"], 1);
    assert_eq!(stats["promptTurnCount"], 105);
    assert_eq!(stats["usageTurnCount"], 104);
    assert_eq!(stats["pricedTurnCount"], 103);
    assert_eq!(stats["tokenUsage"]["totalTokens"], 104 * 15);
    let expected: f64 = s
        .load_turns_meta(&t)
        .unwrap()
        .iter()
        .filter(|turn| turn.id != "ordinary")
        .filter_map(|turn| turn.price_estimate.as_ref()?.get("totalUsd")?.as_f64())
        .sum();
    assert!((stats["priceEstimate"]["totalUsd"].as_f64().unwrap() - expected).abs() < 1e-12);
    assert_eq!(
        s.automation_list(&t).unwrap()["automations"][0]["statistics"],
        *stats
    );
}

#[tokio::test]
async fn lifetime_statistics_exclude_ambiguous_and_missing_turns_and_unmeasured_actions() {
    let (_dir, s, t) = setup().await;
    let a = s.automation_create(&t, hourly(prompt()), None).unwrap();
    let b = s.automation_create(&t, hourly(prompt()), None).unwrap();
    let inbox = s.automation_create(&t, hourly(notice()), None).unwrap();
    let script = s
        .automation_create(
            &t,
            hourly(json!({"kind":"runScript","argv":["true"],"cwd":"."})),
            None,
        )
        .unwrap();
    s.db.with(|c| {
        c.execute("INSERT INTO thread_turns(id,thread_id,status,model,token_usage_json,started_at,ordinal) VALUES('shared-turn',?1,'completed','gpt-6.1-sol',?2,'2030-01-01T01:00:00Z',1)",params![t,json!({"total":{"inputTokens":100,"outputTokens":10}}).to_string()])?;
        for (n, a) in [&a,&b,&inbox,&script].iter().enumerate() {
            let id = a["id"].as_str().unwrap();
            c.execute("INSERT INTO automation_runs(id,automation_id,occurrence_key,state,scheduled_at,observed_at,definition_json,event_json,turn_id,started_at) VALUES(?1,?2,?1,'completed','2030-01-01T01:00:00Z','2030-01-01T01:00:00Z',?3,'{}','shared-turn','2030-01-01T01:00:00Z')",params![format!("shared-{n}"),id,a["definition"].to_string()])?;
        }
        let id = a["id"].as_str().unwrap();
        for (key, turn, state) in [("missing",Some("deleted-turn"),"completed"),("unbound",None,"uncertain"),("skipped",None,"conditionSkipped"),("queued",None,"queued")] {
            c.execute("INSERT INTO automation_runs(id,automation_id,occurrence_key,state,scheduled_at,observed_at,definition_json,event_json,turn_id,missed_count) VALUES(?1,?2,?1,?3,'2030-01-01T01:00:00Z','2030-01-01T01:00:00Z',?4,'{}',?5,2)",params![key,id,state,a["definition"].to_string(),turn])?;
        }
        Ok(())
    }).unwrap();
    let stats = s.automation_show(&t, a["id"].as_str().unwrap()).unwrap()["statistics"].clone();
    assert_eq!(stats["triggerCount"], 13);
    assert_eq!(stats["promptTurnCount"], 2);
    assert_eq!(stats["ambiguousTurnCount"], 1);
    assert_eq!(stats["missingTurnCount"], 1);
    assert_eq!(stats["unattributedRunCount"], 1);
    assert!(stats["tokenUsage"].is_null());
    assert!(stats["priceEstimate"].is_null());
    for a in [inbox, script] {
        let stats = s.automation_show(&t, a["id"].as_str().unwrap()).unwrap()["statistics"].clone();
        assert_eq!(stats["promptTurnCount"], 0);
        assert_eq!(stats["ambiguousTurnCount"], 0);
        assert_eq!(stats["tokenUsage"]["totalTokens"], 0);
        assert_eq!(stats["priceEstimate"]["totalUsd"], 0.0);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn command_env_keeps_basics_and_explicit_values_but_not_supervisor_secrets() {
    let (_d, s, t) = setup().await;
    // cargo sets CARGO_MANIFEST_DIR for the test process; like any Supervisor
    // variable outside the basics, a script must not inherit it.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let input: CommandRunInput = serde_json::from_value(json!({
        "shell": "printf '%s|%s|%s' \"${HOME:+home}\" \"$EXTRA\" \"${CARGO_MANIFEST_DIR:-none}\"",
        "cwd": ".",
        "env": {"EXTRA": "given"},
    }))
    .unwrap();
    let result = s.command_run(&t, input).await.unwrap();
    assert_eq!(result["state"], "completed");
    assert_eq!(result["stdout"], "home|given|none");

    for bad in [
        json!({"POCKYMOE_COMMAND_ID": "x"}),
        json!({"1BAD": "x"}),
        json!({"A-B": "x"}),
    ] {
        let input: CommandRunInput =
            serde_json::from_value(json!({"argv": ["true"], "cwd": ".", "env": bad})).unwrap();
        assert!(s.command_run(&t, input).await.is_err(), "{bad}");
    }
}

fn active_commands(s: &Supervisor) -> i64 {
    s.db.with(|c| Ok(c.query_row(ACTIVE_COMMANDS, [], |r| r.get(0))?))
        .unwrap()
}

#[cfg(unix)]
#[tokio::test]
async fn command_run_outlives_a_dropped_request_and_saves_its_outcome() {
    let (dir, s, t) = setup().await;
    let input: CommandRunInput = serde_json::from_value(json!({
        "shell":"touch started; sleep 1; printf done","cwd":".","clientRequestId":"dropped"
    }))
    .unwrap();
    let request = {
        let (s, t, input) = (s.clone(), t.clone(), input.clone());
        tokio::spawn(async move { s.command_run(&t, input).await })
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !dir.path().join("started").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    // A client disconnect drops the request future mid-run.
    request.abort();
    let _ = request.await;
    let saved = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let saved = s.command_run(&t, input.clone()).await.unwrap();
            if saved["state"] != "running" {
                return saved;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(saved["state"], "completed");
    assert_eq!(saved["stdout"], "done");
    assert_eq!(active_commands(&s), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn command_failing_after_it_is_marked_running_releases_its_slot() {
    let (dir, s, t) = setup().await;
    // A program that does not exist fails at spawn, after `running` is saved.
    for n in 0..6 {
        let input: CommandRunInput = serde_json::from_value(json!({
            "argv":[dir.path().join("no-such-program").to_string_lossy()],
            "cwd":".","clientRequestId":format!("missing-{n}")
        }))
        .unwrap();
        let result = s.command_run(&t, input).await.unwrap();
        assert_eq!(result["state"], "failed", "{result}");
        assert!(result["error"].as_str().unwrap().contains("spawn failed"));
        assert_eq!(result["cleanupPending"], false);
    }
    assert_eq!(active_commands(&s), 0);
    let input: CommandRunInput =
        serde_json::from_value(json!({"argv":["true"],"cwd":"."})).unwrap();
    assert_eq!(
        s.command_run(&t, input).await.unwrap()["state"],
        "completed"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unconfirmed_command_cleanup_holds_its_slot_until_reconciled() {
    let (_dir, s, t) = setup().await;
    let held = (0..4)
        .map(|n| {
            let input: CommandRunInput = serde_json::from_value(
                json!({"argv":["true"],"cwd":".","clientRequestId":format!("held-{n}")}),
            )
            .unwrap();
            let id =
                s.db.with(|c| insert_command(c, &t, &input, None, &[], &now_rfc3339()))
                    .unwrap();
            s.save_command(
                &id,
                "uncertain",
                Some(0),
                "",
                "",
                Some("unconfirmed"),
                Some(&json!({"processId":format!("process-{n}")}).to_string()),
            )
            .unwrap();
            id
        })
        .collect::<Vec<_>>();
    assert_eq!(s.command_show(&t, &held[0]).unwrap()["state"], "uncertain");
    assert_eq!(
        s.command_show(&t, &held[0]).unwrap()["cleanupPending"],
        true
    );
    let next: CommandRunInput = serde_json::from_value(json!({"argv":["true"],"cwd":"."})).unwrap();
    assert!(s
        .command_run(&t, next.clone())
        .await
        .unwrap_err()
        .to_string()
        .contains("concurrency limit"));
    // An unreadable guardian receipt cannot prove anything stopped.
    let guardian = s.environments.host_process_context(&t).directory;
    std::fs::create_dir_all(&guardian).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&guardian, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let receipts = (0..4)
        .map(|n| guardian.join(format!("process-{n}.json")))
        .collect::<Vec<_>>();
    for receipt in &receipts {
        std::fs::write(receipt, b"not a receipt").unwrap();
    }
    s.reconcile_command_cleanup().await.unwrap();
    assert_eq!(active_commands(&s), 4);
    for receipt in &receipts {
        std::fs::remove_file(receipt).unwrap();
    }
    s.reconcile_command_cleanup().await.unwrap();
    assert_eq!(active_commands(&s), 0);
    assert_eq!(
        s.command_show(&t, &held[0]).unwrap()["cleanupPending"],
        false
    );
    assert_eq!(s.command_run(&t, next).await.unwrap()["state"], "completed");
}

#[tokio::test]
async fn idle_scheduler_probe_uses_the_queue_indexes_and_ignores_rules_not_yet_due() {
    let (_dir, s, t) = setup().await;
    for _ in 0..3 {
        s.automation_create(&t, hourly(notice()), None).unwrap();
    }
    let watch = s
        .automation_create(
            &t,
            def(json!({"kind":"threadEnded","sourceThreadId":t}), notice()),
            None,
        )
        .unwrap();
    // Unrelated events leave time rules' cursors behind; they must not count.
    s.db.with(|c| {
        record_event(
            c,
            "fixture:event",
            &json!({"kind":"fixture"}),
            "2030-01-01T00:00:00Z",
        )
    })
    .unwrap();
    s.automation_tick("2030-01-01T00:00:00Z").await.unwrap();
    let watch_cursor: i64 =
        s.db.with(|c| {
            Ok(c.query_row(
                "SELECT event_cursor FROM automations WHERE id=?1",
                [watch["id"].as_str().unwrap()],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert!(watch_cursor > 0);
    let (work, _) = s.db.with(|c| probe(c, "2030-01-01T00:30:00.000Z")).unwrap();
    assert!(!work);
    let (work, _) = s.db.with(|c| probe(c, "2030-01-01T01:00:00.000Z")).unwrap();
    assert!(work);
    let plan = s
        .db
        .with(|c| {
            let mut q = c.prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT EXISTS(SELECT 1 FROM automations WHERE state='enabled' AND trigger_kind IN {TIME_KINDS} AND next_run_at<=?1), EXISTS(SELECT 1 FROM automations WHERE state='enabled' AND trigger_kind IN {EVENT_KINDS} AND event_cursor<1)"
            ))?;
            let rows = q
                .query_map(["2030-01-01T00:30:00.000Z"], |r| r.get::<_, String>(3))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.join("\n"))
        })
        .unwrap();
    assert!(plan.contains("automations_time_queue"), "{plan}");
    assert!(plan.contains("automations_event_queue"), "{plan}");
    assert!(!plan.contains("SCAN automations"), "{plan}");
}

#[tokio::test]
async fn closing_a_target_pauses_its_rule_before_the_rule_is_due() {
    let (_dir, s, t) = setup().await;
    let target = child(&s, &t).await;
    let a = s
        .automation_create(&target, hourly(notice()), None)
        .unwrap();
    let id = a["id"].as_str().unwrap();
    s.automation_tick("2030-01-01T00:00:00Z").await.unwrap();
    assert_eq!(s.automation_show(&target, id).unwrap()["state"], "enabled");
    s.close_agent_thread(Some(&t), &target, false).unwrap();
    // Not due for another hour: the close itself wakes the availability sweep.
    s.automation_tick("2030-01-01T00:00:01Z").await.unwrap();
    let current = s.automation_show(&target, id).unwrap();
    assert_eq!(current["state"], "paused");
    assert_eq!(current["error"], "targetUnavailable");
}

fn cron(expression: &str, zone: &str, action: Value) -> Definition {
    def(
        json!({"kind":"cron","expression":expression,"timeZone":zone}),
        action,
    )
}
/// Creation computes nextRunAt from the real clock; tests move it to a fixed date.
fn set_next(s: &Supervisor, id: &str, at: &str) {
    s.db.with(|c| {
        c.execute(
            "UPDATE automations SET next_run_at=?2 WHERE id=?1",
            params![id, at],
        )?;
        Ok(())
    })
    .unwrap();
}

#[tokio::test]
async fn cron_rule_runs_through_the_scheduler_and_follows_the_zone_across_dst() {
    let (_dir, s, t) = setup().await;
    let a = s
        .automation_create(&t, cron("30 2 * * *", "America/New_York", notice()), None)
        .unwrap();
    let id = a["id"].as_str().unwrap();
    assert_eq!(a["definition"]["trigger"]["kind"], "cron");
    assert!(a["nextRunAt"].is_string());
    // 02:30 does not exist on 2030-03-10 in New York: it runs once at 03:00 EDT.
    set_next(&s, id, "2030-03-10T07:00:00.000Z");
    s.automation_tick("2030-03-10T06:59:59Z").await.unwrap();
    assert_eq!(mail(&s, &t), 0);
    s.automation_tick("2030-03-10T07:00:00Z").await.unwrap();
    assert_eq!(mail(&s, &t), 1);
    let r = runs(&s, &t, id);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["state"], "completed");
    assert_eq!(r[0]["scheduledAt"], "2030-03-10T07:00:00.000Z");
    assert_eq!(
        s.automation_show(&t, id).unwrap()["nextRunAt"],
        "2030-03-11T06:30:00.000Z"
    );
    // A repeat of the same tick does not run it again.
    s.automation_tick("2030-03-10T07:00:01Z").await.unwrap();
    assert_eq!(mail(&s, &t), 1);
}

#[tokio::test]
async fn cron_downtime_coalesces_into_one_occurrence_or_skips() {
    let (dir, s, t) = setup().await;
    let a = s
        .automation_create(&t, cron("*/15 * * * *", "UTC", prompt()), Some("cron"))
        .unwrap();
    let id = a["id"].as_str().unwrap().to_owned();
    set_next(&s, &id, "2030-01-01T00:15:00.000Z");
    // Restart, then wake up after five missed quarter hours while busy.
    drop(s);
    let s = supervisor(dir.path());
    turn(&s, &t, "busy", "inProgress");
    s.automation_tick("2030-01-01T01:07:00Z").await.unwrap();
    s.drain_steers(&t).await.unwrap();
    let r = runs(&s, &t, &id);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["state"], "queued");
    assert_eq!(r[0]["scheduledAt"], "2030-01-01T01:00:00.000Z");
    assert_eq!(r[0]["missedCount"], 3);
    assert_eq!(pending(&s, &t), 1);
    assert_eq!(
        s.automation_show(&t, &id).unwrap()["nextRunAt"],
        "2030-01-01T01:15:00.000Z"
    );
    // Still busy: the next tick merges into the same pending occurrence.
    s.automation_tick("2030-01-01T01:15:00Z").await.unwrap();
    let r = runs(&s, &t, &id);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0]["missedCount"], 4);

    let mut d = cron("*/15 * * * *", "UTC", notice());
    d.missed_run_policy = MissedRunPolicy::Skip;
    let skip = s.automation_create(&t, d, None).unwrap();
    let skip = skip["id"].as_str().unwrap();
    set_next(&s, skip, "2030-01-01T00:15:00.000Z");
    let before = mail(&s, &t);
    s.automation_tick("2030-01-01T01:16:00Z").await.unwrap();
    assert_eq!(runs(&s, &t, skip)[0]["state"], "skipped");
    assert_eq!(mail(&s, &t), before);
    // maxLatenessSeconds applies to cron like to interval rules.
    let mut d = cron("0 9 * * *", "Europe/Berlin", notice());
    d.max_lateness_seconds = 60;
    let late = s.automation_create(&t, d, None).unwrap();
    let late = late["id"].as_str().unwrap();
    set_next(&s, late, "2030-01-01T08:00:00.000Z");
    s.automation_tick("2030-01-01T08:05:00Z").await.unwrap();
    assert_eq!(runs(&s, &t, late)[0]["state"], "skipped");
    assert_eq!(
        s.automation_show(&t, late).unwrap()["nextRunAt"],
        "2030-01-02T08:00:00.000Z"
    );
}

#[tokio::test]
async fn cron_definitions_are_validated_and_previewed_in_their_zone() {
    let (_dir, s, t) = setup().await;
    for (expression, zone, needle) in [
        ("* * *", "UTC", "invalidCron: expected 5 fields"),
        ("0 0 30 2 *", "UTC", "never matches"),
        ("0 9 * * *", "Not/AZone", "invalidTimeZone"),
    ] {
        let error = s
            .automation_create(&t, cron(expression, zone, notice()), None)
            .unwrap_err()
            .to_string();
        assert!(error.contains(needle), "{error}");
    }
    let preview = s
        .automation_preview(&t, cron("0 9 * * MON-FRI", "Asia/Tokyo", notice()))
        .unwrap();
    let runs = preview["nextRuns"].as_array().unwrap();
    assert_eq!(runs.len(), 5);
    for run in runs {
        // 09:00 in Tokyo is always 00:00 UTC.
        assert!(run.as_str().unwrap().ends_with("T00:00:00.000Z"), "{run}");
    }
    // Pause/resume keeps the rule and recomputes from the future.
    let a = s
        .automation_create(&t, cron("@hourly", "UTC", notice()), None)
        .unwrap();
    let id = a["id"].as_str().unwrap();
    assert!(s.automation_control(&t, id, "pause").unwrap()["nextRunAt"].is_null());
    let resumed = s.automation_control(&t, id, "resume").unwrap();
    assert!(resumed["nextRunAt"]
        .as_str()
        .unwrap()
        .ends_with(":00:00.000Z"));
}

#[tokio::test]
async fn run_now_adds_one_ledger_occurrence_and_keeps_the_schedule() {
    let (_dir, s, t) = setup().await;
    let a = s
        .automation_create(&t, cron("0 9 * * *", "UTC", notice()), None)
        .unwrap();
    let id = a["id"].as_str().unwrap();
    let next = a["nextRunAt"].clone();
    let first = s.automation_run_now(&t, id, Some("now-1")).unwrap();
    assert_eq!(first["alreadyPending"], false);
    assert_eq!(first["run"]["state"], "due");
    assert!(first["run"]["occurrenceKey"]
        .as_str()
        .unwrap()
        .starts_with("manual:"));
    // A second request while one is unexecuted returns that one.
    let again = s.automation_run_now(&t, id, None).unwrap();
    assert_eq!(again["alreadyPending"], true);
    assert_eq!(again["run"]["id"], first["run"]["id"]);
    s.automation_tick(&now_rfc3339()).await.unwrap();
    assert_eq!(mail(&s, &t), 1);
    // A retried request (lost response) returns its original run.
    let retry = s.automation_run_now(&t, id, Some("now-1")).unwrap();
    assert_eq!(retry["run"]["id"], first["run"]["id"]);
    assert_eq!(retry["run"]["state"], "completed");
    assert_eq!(runs(&s, &t, id).len(), 1);
    assert_eq!(s.automation_show(&t, id).unwrap()["nextRunAt"], next);

    s.automation_control(&t, id, "pause").unwrap();
    let error = s.automation_run_now(&t, id, None).unwrap_err().to_string();
    assert!(
        error.starts_with("conflict: automation is paused"),
        "{error}"
    );
    turn(&s, &t, "source-turn", "inProgress");
    let event = s
        .automation_create(
            &t,
            def(json!({"kind":"threadEnded","sourceThreadId":t}), notice()),
            None,
        )
        .unwrap();
    let error = s
        .automation_run_now(&t, event["id"].as_str().unwrap(), None)
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("manualRunUnsupported"), "{error}");
}

#[tokio::test]
async fn device_list_covers_every_thread_with_context_and_upcoming_runs() {
    let (_dir, s, t) = setup().await;
    let other = child(&s, &t).await;
    let a = s
        .automation_create(&t, cron("*/30 * * * *", "UTC", notice()), None)
        .unwrap();
    let b = s.automation_create(&other, hourly(notice()), None).unwrap();
    let gone = s.automation_create(&other, hourly(notice()), None).unwrap();
    s.automation_control(&other, gone["id"].as_str().unwrap(), "cancel")
        .unwrap();
    s.automation_run_now(&t, a["id"].as_str().unwrap(), None)
        .unwrap();
    s.automation_tick(&now_rfc3339()).await.unwrap();
    let list = s.automation_list_device(false).unwrap();
    let items = list["automations"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let by = |id: &Value| items.iter().find(|i| i["id"] == *id).unwrap().clone();
    let cron_item = by(&a["id"]);
    assert_eq!(cron_item["thread"]["id"], t.as_str());
    assert_eq!(cron_item["thread"]["closed"], false);
    assert!(cron_item["thread"]["workspaceLabel"].is_string());
    assert_eq!(cron_item["lastRun"]["state"], "completed");
    let upcoming = cron_item["upcomingRuns"].as_array().unwrap();
    assert_eq!(upcoming.len(), 3);
    assert_eq!(upcoming[0], cron_item["nextRunAt"]);
    let interval = by(&b["id"]);
    assert_eq!(interval["threadId"], other.as_str());
    assert_eq!(
        interval["upcomingRuns"],
        json!([
            "2030-01-01T01:00:00.000Z",
            "2030-01-01T02:00:00.000Z",
            "2030-01-01T03:00:00.000Z"
        ])
    );
    assert!(interval["lastRun"].is_null());
    assert_eq!(
        s.automation_list_device(true).unwrap()["automations"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn batch_cancel_handles_live_closed_deleted_and_mixed_batches() {
    let (_dir, s, live_t) = setup().await;
    let closed_t = child(&s, &live_t).await;
    let deleted_t = child(&s, &live_t).await;

    let a_live = s
        .automation_create(&live_t, hourly(notice()), None)
        .unwrap();
    let a_closed = s
        .automation_create(&closed_t, hourly(notice()), None)
        .unwrap();
    let a_deleted = s
        .automation_create(&deleted_t, hourly(notice()), None)
        .unwrap();
    let a_already = s
        .automation_create(&live_t, hourly(notice()), None)
        .unwrap();

    let id_live = a_live["id"].as_str().unwrap().to_string();
    let id_closed = a_closed["id"].as_str().unwrap().to_string();
    let id_deleted = a_deleted["id"].as_str().unwrap().to_string();
    let id_already = a_already["id"].as_str().unwrap().to_string();

    // Queue a pending run on the deleted-thread automation before deleting the thread.
    s.automation_run_now(&deleted_t, &id_deleted, None).unwrap();
    s.automation_control(&live_t, &id_already, "cancel")
        .unwrap();

    // Close one thread and delete the other.
    s.close_agent_thread(Some(&live_t), &closed_t, false)
        .unwrap();
    s.delete_thread(&deleted_t).unwrap();

    let listed_before = s.automation_list_device(false).unwrap();
    let before_items = listed_before["automations"].as_array().unwrap();
    assert_eq!(before_items.len(), 3);
    assert!(before_items.iter().find(|i| i["id"] == id_deleted).unwrap()["thread"].is_null());

    // One mixed batch: live, closed, deleted, alreadyCancelled, notFound, plus a duplicate.
    let res = s
        .automation_batch_cancel(&[
            id_live.clone(),
            id_closed.clone(),
            id_deleted.clone(),
            id_already.clone(),
            "missing-id".into(),
            id_deleted.clone(),
        ])
        .unwrap();
    assert_eq!(
        res["results"],
        json!([
            {"id": id_live, "status": "cancelled"},
            {"id": id_closed, "status": "cancelled"},
            {"id": id_deleted, "status": "cancelled"},
            {"id": id_already, "status": "alreadyCancelled"},
            {"id": "missing-id", "status": "notFound"},
            {"id": id_deleted, "status": "alreadyCancelled"},
        ])
    );

    // Every non-cancelled automation is gone from the default list, and pending runs were cancelled.
    assert_eq!(
        s.automation_list_device(false).unwrap()["automations"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let pending_left: i64 = s
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM automation_runs WHERE automation_id=?1 AND state IN ('due','queued')",
                [&id_deleted],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(pending_left, 0);

    // Cap of 200 IDs is enforced.
    let too_many: Vec<String> = (0..201).map(|i| format!("id-{i}")).collect();
    assert!(s.automation_batch_cancel(&too_many).is_err());
}

#[tokio::test]
async fn batch_pause_and_resume_validate_each_id() {
    let (_dir, s, live_t) = setup().await;
    let closed_t = child(&s, &live_t).await;
    let deleted_t = child(&s, &live_t).await;

    let a_live = s
        .automation_create(&live_t, hourly(notice()), None)
        .unwrap();
    let a_live_keep_on = s
        .automation_create(&live_t, hourly(notice()), None)
        .unwrap();
    let a_closed = s
        .automation_create(&closed_t, hourly(notice()), None)
        .unwrap();
    let a_deleted = s
        .automation_create(&deleted_t, hourly(notice()), None)
        .unwrap();
    let a_cancelled = s
        .automation_create(&live_t, hourly(notice()), None)
        .unwrap();

    let id_live = a_live["id"].as_str().unwrap().to_string();
    let id_on = a_live_keep_on["id"].as_str().unwrap().to_string();
    let id_closed = a_closed["id"].as_str().unwrap().to_string();
    let id_deleted = a_deleted["id"].as_str().unwrap().to_string();
    let id_cancelled = a_cancelled["id"].as_str().unwrap().to_string();

    s.automation_control(&live_t, &id_cancelled, "cancel")
        .unwrap();
    // Simulate a paused row with a plugin error reason to verify batch pause preserves it.
    s.db.with(|c| {
        c.execute(
            "UPDATE automations SET state='paused', error='pluginSettingsDisabled', next_run_at=NULL WHERE id=?1",
            [&id_closed],
        )?;
        Ok(())
    })
    .unwrap();

    // Pause batch: live pauses, already-paused keeps error reason, deleted pauses, cancelled refused, missing notFound.
    let paused = s
        .automation_batch_pause(&[
            id_live.clone(),
            id_closed.clone(),
            id_deleted.clone(),
            id_cancelled.clone(),
            "missing".into(),
        ])
        .unwrap();
    assert_eq!(paused["results"][0]["status"], "paused");
    assert_eq!(paused["results"][1]["status"], "alreadyPaused");
    assert_eq!(paused["results"][2]["status"], "paused");
    assert_eq!(paused["results"][3]["status"], "alreadyCancelled");
    assert_eq!(paused["results"][4]["status"], "notFound");
    assert_eq!(
        s.automation_show(&closed_t, &id_closed).unwrap()["error"],
        "pluginSettingsDisabled"
    );

    // Now close closed_t and delete deleted_t, then test batch resume across all states.
    s.close_agent_thread(Some(&live_t), &closed_t, false)
        .unwrap();
    s.delete_thread(&deleted_t).unwrap();

    let resumed = s
        .automation_batch_resume(&[
            id_live.clone(),
            id_on.clone(),
            id_closed.clone(),
            id_deleted.clone(),
            id_cancelled.clone(),
            "missing".into(),
        ])
        .unwrap();
    assert_eq!(resumed["results"][0]["status"], "resumed");
    assert_eq!(resumed["results"][1]["status"], "alreadyEnabled");
    assert_eq!(resumed["results"][2]["status"], "refused");
    assert_eq!(resumed["results"][2]["errorCode"], "threadClosed");
    assert_eq!(resumed["results"][3]["status"], "refused");
    assert_eq!(resumed["results"][3]["errorCode"], "threadDeleted");
    assert_eq!(resumed["results"][4]["status"], "alreadyCancelled");
    assert_eq!(resumed["results"][5]["status"], "notFound");

    assert_eq!(
        s.automation_show(&live_t, &id_live).unwrap()["state"],
        "enabled"
    );
    assert_eq!(
        s.automation_show(&closed_t, &id_closed).unwrap()["state"],
        "paused"
    );
}
