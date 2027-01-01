use super::*;
use crate::actor::AgentRuntime;
use crate::fake::FakeRuntime;
use pockymoe_protocol::ThreadEventEnvelope;

const TEN_SECONDS: Duration = Duration::from_secs(10);

fn at(seconds_ago: i64) -> DateTime<Utc> {
    Utc::now() - chrono::TimeDelta::seconds(seconds_ago)
}

fn member(session: &str, process: &str, reason: HarnessLoadReason) -> Member {
    Member {
        provider: Provider::Codex,
        session: LoadedSession {
            session_id: session.into(),
            thread_id: Some(format!("thread-{session}")),
            process_id: process.into(),
            root_pid: None,
            load_reason: reason,
            requested_at: at(3600),
            loaded_at: at(3600),
            last_activity_at: at(3600),
            prompted: false,
            baseline: Vec::new(),
            busy: Vec::new(),
        },
        thread_id: Some(format!("thread-{session}")),
        displayed: false,
        left_at: None,
        busy: Vec::new(),
        pinned: false,
        bytes: Some(100),
    }
}

fn due(member: &Member, idle: Option<u32>) -> Option<ReleaseReason> {
    release_due(std::slice::from_ref(member), Utc::now(), idle, TEN_SECONDS)
}

#[test]
fn release_view_load_goes_ten_seconds_after_the_last_viewer_leaves() {
    let mut view = member("a", "p1", HarnessLoadReason::View);
    view.session.requested_at = at(60);
    view.session.last_activity_at = at(60);
    assert_eq!(due(&view, Some(10)), None, "never left: idle rule only");
    view.left_at = Some(at(5));
    assert_eq!(due(&view, Some(10)), None, "within the 10 second grace");
    view.left_at = Some(at(11));
    assert_eq!(due(&view, Some(10)), Some(ReleaseReason::View));
    view.displayed = true;
    assert_eq!(due(&view, Some(10)), None, "shown again");
    view.displayed = false;
    view.session.prompted = true;
    assert_eq!(
        due(&view, Some(10)),
        None,
        "a prompt switches to the idle rule"
    );
    view.session.prompted = false;
    view.left_at = Some(at(120));
    assert_eq!(
        due(&view, Some(10)),
        None,
        "a viewer who left before the load started does not count"
    );
    let mut turn = member("b", "p2", HarnessLoadReason::Turn);
    turn.left_at = Some(at(11));
    turn.session.last_activity_at = at(60);
    assert_eq!(
        due(&turn, Some(10)),
        None,
        "only view loads use the view rule"
    );
}

#[test]
fn release_idle_rule_counts_from_activity_or_leaving() {
    let mut idle = member("a", "p1", HarnessLoadReason::Turn);
    idle.session.last_activity_at = at(11 * 60);
    assert_eq!(due(&idle, Some(10)), Some(ReleaseReason::Idle));
    assert_eq!(due(&idle, None), None, "idle release can be turned off");
    assert_eq!(due(&idle, Some(20)), None);
    idle.left_at = Some(at(120));
    assert_eq!(
        due(&idle, Some(10)),
        None,
        "idle counts from leaving the page"
    );
    idle.left_at = Some(at(11 * 60));
    assert_eq!(due(&idle, Some(10)), Some(ReleaseReason::Idle));
    idle.displayed = true;
    assert_eq!(
        due(&idle, Some(10)),
        None,
        "a displayed thread is never released"
    );
    idle.displayed = false;
    idle.pinned = true;
    assert_eq!(due(&idle, Some(10)), None, "an operation is using it");
}

#[test]
fn release_waits_for_every_busy_reason() {
    for reason in [
        Busy::Turn,
        Busy::PendingRequest,
        Busy::QueuedInput,
        Busy::BackgroundTask,
        Busy::Subagent,
        Busy::Goal,
    ] {
        let mut busy = member("a", "p1", HarnessLoadReason::View);
        busy.session.requested_at = at(60);
        busy.left_at = Some(at(30));
        busy.busy = vec![reason];
        assert_eq!(due(&busy, Some(1)), None, "{reason:?}");
        let groups = groups(vec![busy]);
        let settings = HarnessResourceSettingsDto {
            max_loaded_threads: Some(1),
            ..Default::default()
        };
        assert!(
            limit_victims(&groups, &settings, None, None, Utc::now(), TEN_SECONDS).is_empty(),
            "limits never release a busy thread ({reason:?})"
        );
    }
}

#[test]
fn release_of_a_shared_process_needs_every_session() {
    let mut parent = member("parent", "shared", HarnessLoadReason::Turn);
    parent.session.last_activity_at = at(20 * 60);
    let mut fork = member("fork", "shared", HarnessLoadReason::Fork);
    fork.session.last_activity_at = at(60);
    let lone = member("lone", "other", HarnessLoadReason::Turn);
    let grouped = groups(vec![parent.clone(), lone, fork.clone()]);
    assert_eq!(grouped.len(), 2);
    assert_eq!(grouped[0].len(), 2);
    let now = Utc::now();
    assert_eq!(release_due(&grouped[0], now, Some(10), TEN_SECONDS), None);
    fork.session.last_activity_at = at(11 * 60);
    let pair = [parent.clone(), fork.clone()];
    assert_eq!(
        release_due(&pair, now, Some(10), TEN_SECONDS),
        Some(ReleaseReason::Idle)
    );
    fork.busy = vec![Busy::Turn];
    assert_eq!(
        release_due(&[parent, fork], now, Some(10), TEN_SECONDS),
        None,
        "a busy fork keeps its parent's process"
    );
}

#[test]
fn release_unattributed_loads_after_a_grace_period() {
    let mut orphan = member("gone", "p1", HarnessLoadReason::Fork);
    orphan.thread_id = None;
    orphan.session.loaded_at = at(10);
    orphan.session.last_activity_at = at(10);
    assert_eq!(due(&orphan, Some(10)), None, "a fork may still be saving");
    orphan.session.loaded_at = at(120);
    assert_eq!(due(&orphan, Some(10)), Some(ReleaseReason::Idle));
}

#[test]
fn release_limits_take_least_recently_used_settled_threads_first() {
    let make = |id: &str, minutes: i64| {
        let mut member = member(id, id, HarnessLoadReason::Turn);
        member.session.last_activity_at = at(minutes * 60);
        member
    };
    let mut busy_oldest = make("oldest", 40);
    busy_oldest.busy = vec![Busy::BackgroundTask];
    let groups = groups(vec![
        make("newest", 1),
        busy_oldest,
        make("old", 30),
        make("middle", 20),
    ]);
    let limit_victims_at =
        |groups: &[Vec<Member>], settings: &HarnessResourceSettingsDto, bytes, exclude| {
            limit_victims(groups, settings, bytes, exclude, Utc::now(), TEN_SECONDS)
        };
    let ids = |victims: Vec<usize>| -> Vec<String> {
        victims
            .into_iter()
            .map(|index| groups[index][0].session.session_id.clone())
            .collect()
    };
    let limit = |threads: Option<u32>, bytes: Option<u64>| HarnessResourceSettingsDto {
        idle_release_minutes: Some(10),
        max_loaded_threads: threads,
        max_harness_memory_bytes: bytes,
    };
    assert_eq!(
        ids(limit_victims_at(&groups, &limit(Some(2), None), None, None)),
        ["old", "middle"]
    );
    assert_eq!(
        ids(limit_victims_at(
            &groups,
            &limit(Some(2), None),
            None,
            Some("old")
        )),
        ["middle", "newest"],
        "the load that triggered the check is kept"
    );
    assert!(limit_victims_at(&groups, &limit(Some(4), None), None, None).is_empty());
    assert_eq!(
        ids(limit_victims_at(
            &groups,
            &limit(None, Some(250)),
            Some(400),
            None
        )),
        ["old", "middle"],
        "release until the harness memory is under the limit"
    );
    assert_eq!(
        ids(limit_victims_at(&groups, &limit(Some(1), None), None, None)),
        ["old", "middle", "newest"],
        "a busy thread may stay over the limit"
    );
    let mut fresh = groups.clone();
    fresh[0][0].session.loaded_at = at(5);
    assert_eq!(
        ids(limit_victims_at(&fresh, &limit(Some(1), None), None, None)),
        ["old", "middle"],
        "a load still finishing its user action is kept"
    );
}

#[test]
fn release_display_state_counts_viewers_and_clears_a_disconnect() {
    let mut display = DisplayState::default();
    let set = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<HashSet<_>>();
    let shown = |changes: Vec<DisplayChange>| -> Vec<(String, bool)> {
        changes
            .into_iter()
            .map(|change| (change.thread_id, change.displayed))
            .collect()
    };
    let now = Utc::now();
    assert_eq!(
        shown(display.set(1, set(&["a", "b"]), now)),
        [("a".into(), true), ("b".into(), true)]
    );
    assert!(
        display.set(2, set(&["b"]), now).is_empty(),
        "split view of the same thread"
    );
    assert!(
        display.set(1, set(&["a"]), now).is_empty(),
        "b is still shown by viewer 2"
    );
    assert!(display.displayed("b"));
    assert_eq!(shown(display.clear(2, now)), [("b".into(), false)]);
    assert!(!display.displayed("b"));
    assert_eq!(display.left_at("b"), Some(now));
    assert_eq!(display.left_at("a"), None);
    assert_eq!(shown(display.set(1, set(&[]), now)), [("a".into(), false)]);
    assert!(display.clear(1, now).is_empty());
    assert!(!display.displayed("a"));
}

#[test]
fn release_settings_validation() {
    let valid = HarnessResourceSettingsDto {
        idle_release_minutes: Some(1440),
        max_loaded_threads: Some(200),
        max_harness_memory_bytes: Some(256 * 1024 * 1024),
    };
    assert!(validate_settings(&valid).is_ok());
    assert!(validate_settings(&HarnessResourceSettingsDto {
        idle_release_minutes: None,
        max_loaded_threads: None,
        max_harness_memory_bytes: None,
    })
    .is_ok());
    for invalid in [
        HarnessResourceSettingsDto {
            idle_release_minutes: Some(0),
            ..valid.clone()
        },
        HarnessResourceSettingsDto {
            idle_release_minutes: Some(1441),
            ..valid.clone()
        },
        HarnessResourceSettingsDto {
            max_loaded_threads: Some(0),
            ..valid.clone()
        },
        HarnessResourceSettingsDto {
            max_loaded_threads: Some(201),
            ..valid.clone()
        },
        HarnessResourceSettingsDto {
            max_harness_memory_bytes: Some(256 * 1024 * 1024 - 1),
            ..valid.clone()
        },
    ] {
        assert!(validate_settings(&invalid).is_err(), "{invalid:?}");
    }
}

fn config(dir: &Path) -> RuntimeConfig {
    RuntimeConfig {
        supervisor_restart_strategy: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        treer_enabled: false,
        host_mode: Default::default(),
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
    }
}

fn supervisor(dir: &Path) -> Arc<Supervisor> {
    supervisor_with(dir, Provider::Codex).0
}

fn supervisor_with(dir: &Path, provider: Provider) -> (Arc<Supervisor>, Arc<FakeRuntime>) {
    let mut config = config(dir);
    config.enabled_providers = vec![provider];
    let db = Database::open(&config.database_url).unwrap();
    let fake = Arc::new(FakeRuntime::new(provider));
    let s = Arc::new(
        Supervisor::new(config, db, vec![fake.clone()]).with_local_session_homes(
            LocalSessionHomes {
                codex_home: dir.join("codex-home"),
                grok_home: dir.join("grok-home"),
                claude_home: dir.join("claude-home"),
            },
        ),
    );
    s.spawn_live_item_persister();
    (s, fake)
}

async fn thread(s: &Supervisor, dir: &Path, parent: Option<&str>) -> String {
    thread_for(s, dir, parent, Provider::Codex).await
}

async fn thread_for(
    s: &Supervisor,
    dir: &Path,
    parent: Option<&str>,
    provider: Provider,
) -> String {
    let workspace = s
        .list_workspaces()
        .unwrap()
        .into_iter()
        .next()
        .map(Ok)
        .unwrap_or_else(|| {
            s.create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.to_string_lossy().into()),
                git_url: None,
                label: None,
            })
        })
        .unwrap();
    s.create_thread(pockymoe_protocol::CreateThreadInput {
        workspace_id: workspace.id,
        title: Some("Release".into()),
        provider: Some(provider),
        agent_id: None,
        model: "ios-e2e-stream".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: parent.map(str::to_owned),
    })
    .await
    .unwrap()
    .id
}

async fn loaded(s: &Supervisor) -> Vec<LoadedSession> {
    let mut all = Vec::new();
    for provider in [Provider::Codex, Provider::Claude] {
        if let Ok(runtime) = s.runtime(provider) {
            all.extend(runtime.loaded_sessions().await);
        }
    }
    all
}

async fn prompt(s: &Supervisor, id: &str, text: &str) {
    s.prompt(
        id,
        pockymoe_protocol::SendThreadPromptInput {
            prompt: text.into(),
            client_request_id: None,
            model: None,
            reasoning_effort: None,
            collaboration_mode: None,
            images: Vec::new(),
        },
    )
    .await
    .unwrap();
}

async fn broken_dsh(dir: &Path, status: &str) -> (Arc<Supervisor>, String) {
    let (supervisor, fake) = supervisor_with(dir, Provider::Acp);
    fake.set_slow_turn(Duration::ZERO);
    let id = thread_for(&supervisor, dir, None, Provider::Acp).await;
    supervisor
        .db
        .with(|conn| {
            conn.execute(
                "UPDATE threads SET agent_id='deepseek', model='missing' WHERE id=?1",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
    prompt(&supervisor, &id, "original").await;
    supervisor.db.with(|conn| {
        conn.execute("UPDATE thread_turns SET status=?2,error='model unavailable',completed_at=CASE WHEN ?2='recovering' THEN NULL ELSE completed_at END WHERE thread_id=?1", params![id,status])?;
        conn.execute("UPDATE threads SET status=?2,last_error='model unavailable' WHERE id=?1", params![id,status])?;
        Ok(())
    }).unwrap();
    (supervisor, id)
}

#[tokio::test]
async fn long_turn_finalization_archives_the_prefix_and_delivers_stop_without_lag() {
    let dir = tempfile::tempdir().unwrap();
    let (supervisor, id) = broken_dsh(dir.path(), "recovering").await;
    let turn = supervisor.interruptible_turn_id(&id).unwrap().unwrap();
    let bus = supervisor.bus.for_turn(&id, &turn);
    let mut events = bus.subscribe();
    let mut items = (0..2800)
        .map(|index| {
            serde_json::from_value(json!({
                "id":format!("item-{index}"), "text":format!("step {index}"), "status":"completed",
                "kind":if index % 10 == 0 { "agentMessage" } else { "commandExecution" },
                "createdAt":"2026-12-28T12:00:00Z"
            }))
            .unwrap()
        })
        .collect::<Vec<_>>();
    bus.emit_final_items(&id, &turn, &mut items);
    bus.emit(ThreadEventEnvelope {
        thread_id: id.clone(),
        timestamp: now_rfc3339(),
        event_type: "thread.turn.completed".into(),
        payload: json!({"turnId":turn,"status":"interrupted"}),
    });
    for index in 2770..2800 {
        assert_eq!(
            events.try_recv().unwrap().payload["item"]["id"],
            format!("item-{index}")
        );
    }
    assert_eq!(events.try_recv().unwrap().payload["status"], "interrupted");
    let summary = supervisor
        .get_thread_detail_page_with(&id, Some(1), None, true, true)
        .await
        .unwrap();
    assert_eq!(summary.thread.status, "interrupted");
    assert!(summary.turns[0].items.len() <= 13);
    assert!(summary.turns[0].deferred_item_count.unwrap() > 2700);
    let full = supervisor.get_thread_turn_detail(&id, &turn).await.unwrap();
    assert_eq!(
        full.items
            .iter()
            .filter(|item| item.id.starts_with("item-"))
            .count(),
        2800
    );
}

#[tokio::test]
async fn dsh_model_switch_verifies_idle_and_delivers_waiting_input_once() {
    let dir = tempfile::tempdir().unwrap();
    let (supervisor, id) = broken_dsh(dir.path(), "recovering").await;
    supervisor
        .db
        .with(|conn| {
            conn.execute(
                "UPDATE threads SET reasoning_effort='low' WHERE id=?1",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
    let original = supervisor.get_thread(&id).unwrap();
    let input = pockymoe_protocol::SendThreadPromptInput {
        prompt: "follow up".into(),
        client_request_id: Some("retry".into()),
        model: original.model.clone(),
        reasoning_effort: None,
        collaboration_mode: None,
        images: Vec::new(),
    };
    supervisor.prompt(&id, input.clone()).await.unwrap();
    assert_eq!(supervisor.load_steers(&id).unwrap().len(), 1);
    let updated = supervisor
        .update_settings(
            &id,
            Some("available".into()),
            Some("high".into()),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    assert_ne!(updated.status, "recovering");
    assert_eq!(updated.provider_session_id, original.provider_session_id);
    tokio::time::timeout(Duration::from_secs(5), async {
        while supervisor.get_thread(&id).unwrap().status != "idle" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    supervisor.prompt(&id, input).await.unwrap();
    let detail = supervisor.get_thread_detail(&id, None).await.unwrap();
    assert!(detail.pending_steers.is_empty());
    assert_eq!(detail.turns.len(), 2);
    assert_eq!(detail.turns[0].status, "interrupted");
    assert_ne!(detail.turns[0].reasoning_effort.as_deref(), Some("high"));
    assert_eq!(detail.turns[1].model.as_deref(), Some("available"));
    assert_eq!(detail.turns[1].reasoning_effort.as_deref(), Some("high"));
    assert_eq!(detail.turns[1].items[0].text, "follow up");
}

#[tokio::test]
async fn dsh_model_switch_unblocks_preflight_without_retargeting_other_queued_routes() {
    let dir = tempfile::tempdir().unwrap();
    let (supervisor, id) = broken_dsh(dir.path(), "failed").await;
    supervisor.db.with(|conn| {
        conn.execute("UPDATE threads SET status='idle', last_error='Message saved, but delivery could not start: missing model' WHERE id=?1", [&id])?;
        Ok(())
    }).unwrap();
    for model in ["missing", "other"] {
        supervisor
            .accept_prompt(
                &id,
                &pockymoe_protocol::SendThreadPromptInput {
                    prompt: model.into(),
                    client_request_id: Some(model.into()),
                    model: Some(model.into()),
                    reasoning_effort: None,
                    collaboration_mode: None,
                    images: Vec::new(),
                },
            )
            .await
            .unwrap();
    }
    supervisor
        .update_settings(&id, Some("available".into()), None, None, None, None, None)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !supervisor.load_steers(&id).unwrap().is_empty()
            || supervisor.get_thread(&id).unwrap().status != "idle"
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let turns = supervisor.get_thread_detail(&id, None).await.unwrap().turns;
    assert_eq!(turns.len(), 3);
    assert_eq!(turns[0].status, "failed");
    assert_eq!(turns[1].model.as_deref(), Some("available"));
    assert_eq!(turns[2].model.as_deref(), Some("other"));
}

#[tokio::test]
async fn dsh_unloadable_session_keeps_its_queue_and_offers_a_portable_fork() {
    let dir = tempfile::tempdir().unwrap();
    let (supervisor, id) = broken_dsh(dir.path(), "recovering").await;
    let unavailable = supervisor
        .runtime(Provider::Acp)
        .unwrap()
        .start_session(crate::actor::StartSessionInput {
            agent_id: Some(crate::fake::MISSING_HARNESS.into()),
            cwd: dir.path().to_string_lossy().into_owned(),
            model: "missing".into(),
            reasoning_effort: None,
            approval_mode: "guarded".into(),
            sandbox_mode: None,
        })
        .await
        .unwrap();
    supervisor
        .db
        .with(|conn| {
            conn.execute(
                "UPDATE threads SET provider_session_id=?1 WHERE id=?2",
                params![unavailable.provider_session_id, id],
            )?;
            Ok(())
        })
        .unwrap();
    prompt(&supervisor, &id, "wait for me").await;
    assert!(supervisor
        .update_settings(&id, Some("available".into()), None, None, None, None, None)
        .await
        .is_err());
    let caps = supervisor
        .thread_capabilities(&id, true)
        .await
        .unwrap()
        .effective_capabilities
        .unwrap();
    assert!(caps.branching.fork && caps.branching.fork_at);
    let fork = supervisor.fork_thread(&id).await.unwrap();
    assert!(fork.provider_session_id.is_none());
    assert!(supervisor.load_steers(&fork.id).unwrap().is_empty());
    assert_eq!(supervisor.load_steers(&id).unwrap().len(), 1);
    assert_eq!(supervisor.get_thread(&id).unwrap().status, "recovering");
}

#[tokio::test]
async fn dsh_failed_turn_can_fork_without_a_native_fork_point() {
    let dir = tempfile::tempdir().unwrap();
    let (supervisor, id) = broken_dsh(dir.path(), "failed").await;
    let source = supervisor.get_thread(&id).unwrap();
    let caps = supervisor
        .thread_capabilities(&id, false)
        .await
        .unwrap()
        .effective_capabilities
        .unwrap();
    assert!(caps.branching.fork && caps.branching.fork_at);
    let turn = supervisor.list_fork_turn_options(&id).unwrap().remove(0);
    let (fork, through, count) = supervisor
        .fork_thread_at(&id, "latest", None)
        .await
        .unwrap();
    assert_eq!(through.as_ref(), Some(&turn.turn_id));
    assert_eq!(count, Some(1));
    assert!(fork.provider_session_id.is_none());
    let handoff = supervisor
        .pending_handoff(&fork, "continue")
        .unwrap()
        .unwrap();
    assert!(handoff.text.contains("original"));
    assert_eq!(
        supervisor.get_thread(&id).unwrap().provider_session_id,
        source.provider_session_id
    );
    prompt(&supervisor, &fork.id, "continue").await;
    assert_eq!(
        supervisor.list_fork_turn_options(&fork.id).unwrap().len(),
        2
    );
    assert_eq!(supervisor.list_fork_turn_options(&id).unwrap().len(), 1);
}

#[tokio::test]
async fn dsh_recovery_fork_keeps_the_selected_prefix_and_never_owns_the_source_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (supervisor, id) = broken_dsh(dir.path(), "failed").await;
    let first = supervisor.list_fork_turn_options(&id).unwrap().remove(0);
    prompt(&supervisor, &id, "later").await;
    supervisor.db.with(|conn| {
        conn.execute("UPDATE thread_turns SET status='recovering',completed_at=NULL WHERE thread_id=?1 AND ordinal=2", [&id])?;
        conn.execute("UPDATE threads SET status='recovering' WHERE id=?1", [&id])?;
        Ok(())
    }).unwrap();
    let (early, through, count) = supervisor
        .fork_thread_at(&id, "turn", Some(&first.turn_id))
        .await
        .unwrap();
    assert_eq!(through.as_ref(), Some(&first.turn_id));
    assert_eq!(count, Some(1));
    assert_eq!(
        supervisor.list_fork_turn_options(&early.id).unwrap().len(),
        1
    );
    let latest = supervisor.fork_thread(&id).await.unwrap();
    assert_eq!(
        supervisor.list_fork_turn_options(&latest.id).unwrap()[1].status,
        "interrupted"
    );
    assert_eq!(
        supervisor.list_fork_turn_options(&id).unwrap()[1].status,
        "recovering"
    );
    assert_eq!(supervisor.get_thread(&id).unwrap().status, "recovering");
}

async fn next_runtime_event(
    events: &mut broadcast::Receiver<ThreadEventEnvelope>,
    kind: &str,
) -> ThreadEventEnvelope {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let event = events.recv().await.unwrap();
            if event.event_type == kind {
                return event;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {kind} event"))
}

#[tokio::test]
async fn release_settings_default_and_persist_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    assert_eq!(
        s.harness_resource_settings().unwrap(),
        HarnessResourceSettingsDto::default()
    );
    let wanted = HarnessResourceSettingsDto {
        idle_release_minutes: None,
        max_loaded_threads: Some(3),
        max_harness_memory_bytes: Some(2 * 1024 * 1024 * 1024),
    };
    assert_eq!(
        s.update_harness_resource_settings(wanted.clone()).unwrap(),
        wanted
    );
    let error = s
        .update_harness_resource_settings(HarnessResourceSettingsDto {
            max_loaded_threads: Some(0),
            ..wanted.clone()
        })
        .unwrap_err();
    assert!(error.to_string().contains("maxLoadedThreads"));
    // The stored row, as a restarted Supervisor reads it.
    let raw = rusqlite::Connection::open(dir.path().join("db.sqlite")).unwrap();
    let row: (Option<u32>, Option<u32>, Option<i64>) = raw
        .query_row(
            "SELECT idle_release_minutes, max_loaded_threads, max_harness_memory_bytes FROM harness_resource_settings",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (None, Some(3), Some(2 * 1024 * 1024 * 1024)));
    assert_eq!(s.harness_resource_settings().unwrap(), wanted);
}

#[tokio::test]
async fn release_explicitly_with_load_reasons_and_events() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    s.spawn_harness_release();
    let mut events = s.bus.subscribe();
    let id = thread(&s, dir.path(), None).await;
    let event = next_runtime_event(&mut events, "thread.runtime.loaded").await;
    assert_eq!(
        (event.thread_id.as_str(), &event.payload),
        (id.as_str(), &json!({"loadReason":"create"}))
    );
    assert_eq!(loaded(&s).await[0].load_reason, HarnessLoadReason::Create);

    let result = s.release_thread_harness(&id, false, None).await.unwrap();
    assert!(result.released && result.also_released.is_empty());
    let event = next_runtime_event(&mut events, "thread.runtime.released").await;
    assert_eq!(event.payload, json!({"reason":"explicit"}));
    assert!(loaded(&s).await.is_empty());
    assert!(
        !s.release_thread_harness(&id, false, None)
            .await
            .unwrap()
            .released
    );

    // A thread with history: capabilities without loading start nothing, and
    // the page load is a view.
    prompt(&s, &id, "hello").await;
    next_runtime_event(&mut events, "thread.runtime.loaded").await;
    s.release_thread_harness(&id, false, None).await.unwrap();
    s.thread_capabilities(&id, false).await.unwrap();
    assert!(loaded(&s).await.is_empty());
    s.thread_capabilities(&id, true).await.unwrap();
    assert_eq!(loaded(&s).await[0].load_reason, HarnessLoadReason::View);
    let event = next_runtime_event(&mut events, "thread.runtime.loaded").await;
    assert_eq!(event.payload, json!({"loadReason":"view"}));

    let processes = s.harness_processes().await.unwrap();
    assert_eq!(processes.threads.len(), 1);
    let listed = &processes.threads[0];
    assert_eq!(
        (listed.thread_id.as_str(), listed.title.as_str()),
        (id.as_str(), "Release")
    );
    assert_eq!(listed.load_reason, HarnessLoadReason::View);
    assert!(listed.busy.is_empty() && !listed.displayed);
    assert_eq!(processes.supervisor_pid, std::process::id());
    assert!(processes.supervisor_bytes.is_some());
    assert_eq!(processes.settings, HarnessResourceSettingsDto::default());
}

#[tokio::test]
async fn release_refuses_a_running_turn_unless_interrupting() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let id = thread(&s, dir.path(), None).await;
    let running = s.clone();
    let turn_thread = id.clone();
    let turn = tokio::spawn(async move {
        running
            .prompt(
                &turn_thread,
                pockymoe_protocol::SendThreadPromptInput {
                    prompt: "inspect this repository slowly".into(),
                    client_request_id: None,
                    model: None,
                    reasoning_effort: None,
                    collaboration_mode: None,
                    images: Vec::new(),
                },
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !s.live.lock().await.contains_key(&id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (members, _, _) = s.harness_members(false, &HashSet::new()).await.unwrap();
    assert!(members[0].busy.contains(&Busy::Turn));
    let error = s
        .release_thread_harness(&id, false, None)
        .await
        .unwrap_err();
    assert!(error.is::<TurnRunning>(), "{error:#}");
    let result = s.release_thread_harness(&id, true, None).await.unwrap();
    assert!(result.released);
    assert!(loaded(&s).await.is_empty());
    let _ = turn.await;
}

#[tokio::test]
async fn release_busy_reasons_include_queued_input_but_not_held_steers() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let id = thread(&s, dir.path(), None).await;
    let busy = |s: Arc<Supervisor>| async move {
        s.harness_members(false, &HashSet::new()).await.unwrap().0[0]
            .busy
            .clone()
    };
    assert!(busy(s.clone()).await.is_empty());
    for (delivery, expected) in [
        ("cli-steer", vec![]),
        ("continuation", vec![Busy::QueuedInput]),
    ] {
        s.db.with(|conn| {
            conn.execute("DELETE FROM thread_pending_steers", [])?;
            conn.execute(
                "INSERT INTO thread_pending_steers(id,thread_id,turn_id,display_prompt,submitted_prompt,delivery,created_at,updated_at)
                 VALUES('p1',?1,'','hi','hi',?2,'now','now')",
                params![id, delivery],
            )?;
            Ok(())
        })
        .unwrap();
        assert_eq!(busy(s.clone()).await, expected, "{delivery}");
    }
    let gate = s.hold_harness(&id).await;
    assert!(s.harness_members(false, &HashSet::new()).await.unwrap().0[0].pinned);
    drop(gate);
}

#[tokio::test]
async fn release_when_the_viewer_leaves_a_view_load() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    s.harness.view_delay_ms.store(100, Ordering::Relaxed);
    let id = thread(&s, dir.path(), None).await;
    let mut turns = s.bus.subscribe();
    prompt(&s, &id, "hello").await;
    // `prompt` returns once the turn is accepted. Under load the turn can still
    // be running when the viewer leaves, and a busy harness is (by design) not
    // released for a view, so wait for it before testing the view rule.
    next_runtime_event(&mut turns, "thread.turn.completed").await;
    drop(turns);
    s.release_thread_harness(&id, false, None).await.unwrap();
    s.spawn_harness_release();
    let mut events = s.bus.subscribe();
    let viewer = s.harness_viewer();
    viewer.set([id.clone()]);
    assert!(s.thread_displayed(&id));
    s.thread_capabilities(&id, true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(loaded(&s).await.len(), 1, "displayed threads stay loaded");
    drop(viewer);
    assert!(!s.thread_displayed(&id));
    let event = next_runtime_event(&mut events, "thread.runtime.released").await;
    assert_eq!(
        (event.thread_id.as_str(), &event.payload),
        (id.as_str(), &json!({"reason":"view"}))
    );
    assert!(loaded(&s).await.is_empty());

    // After a prompt the same thread waits for the idle rule instead.
    let viewer = s.harness_viewer();
    viewer.set([id.clone()]);
    s.thread_capabilities(&id, true).await.unwrap();
    s.prompt(
        &id,
        pockymoe_protocol::SendThreadPromptInput {
            prompt: "hello".into(),
            client_request_id: None,
            model: None,
            reasoning_effort: None,
            collaboration_mode: None,
            images: Vec::new(),
        },
    )
    .await
    .unwrap();
    drop(viewer);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(loaded(&s).await.len(), 1);
    assert!(loaded(&s).await[0].prompted);
}

#[tokio::test]
async fn release_over_the_thread_limit_after_a_load() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    s.update_harness_resource_settings(HarnessResourceSettingsDto {
        idle_release_minutes: Some(10),
        max_loaded_threads: Some(1),
        max_harness_memory_bytes: None,
    })
    .unwrap();
    s.harness.recent_load_ms.store(0, Ordering::Relaxed);
    s.spawn_harness_release();
    let mut events = s.bus.subscribe();
    let first = thread(&s, dir.path(), None).await;
    next_runtime_event(&mut events, "thread.runtime.loaded").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let second = thread(&s, dir.path(), None).await;
    let event = next_runtime_event(&mut events, "thread.runtime.released").await;
    assert_eq!(
        (event.thread_id.as_str(), &event.payload),
        (first.as_str(), &json!({"reason":"limit"}))
    );
    let remaining = loaded(&s).await;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].thread_id.as_deref(), Some(second.as_str()));
    // A displayed thread is not evicted; the limit is then exceeded.
    let viewer = s.harness_viewer();
    viewer.set([second.clone()]);
    // The released `first` was never prompted; its first prompt starts a session.
    prompt(&s, &first, "hello").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let processes = s.harness_processes().await.unwrap();
    assert_eq!(processes.threads.len(), 2);
    assert!(processes.over_thread_limit);
}

#[tokio::test]
async fn release_on_delete_and_close() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let root = thread(&s, dir.path(), None).await;
    let child = thread(&s, dir.path(), Some(&root)).await;
    let mut events = s.bus.subscribe();
    s.close_agent_thread_releasing(Some(&root), &child, false)
        .await
        .unwrap();
    let event = next_runtime_event(&mut events, "thread.runtime.released").await;
    assert_eq!(
        (event.thread_id.as_str(), &event.payload),
        (child.as_str(), &json!({"reason":"closed"}))
    );
    s.delete_thread_releasing(&root).await.unwrap();
    let event = next_runtime_event(&mut events, "thread.runtime.released").await;
    assert_eq!(
        (event.thread_id.as_str(), &event.payload),
        (root.as_str(), &json!({"reason":"deleted"}))
    );
    assert!(loaded(&s).await.is_empty());
}

#[tokio::test]
async fn removing_a_workspace_does_not_delete_a_new_arrival_during_release() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let original = thread(&s, dir.path(), None).await;
    let workspace = s.get_thread(&original).unwrap().workspace_id;
    // Stop the release at the live-turn lookup, after the snapshot.
    let held = s.live.lock().await;
    let removal = s.delete_workspace_releasing(&workspace);
    tokio::pin!(removal);
    assert!(futures_util::poll!(&mut removal).is_pending());
    drop(held);
    let late = thread(&s, dir.path(), None).await;
    assert!(removal
        .await
        .unwrap_err()
        .to_string()
        .starts_with("conflict:"));
    for id in [original, late] {
        assert_eq!(s.get_thread(&id).unwrap().workspace_id, workspace);
    }
}

#[tokio::test]
async fn release_when_the_workspace_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let id = thread(&s, dir.path(), None).await;
    let workspace = s.get_thread(&id).unwrap().workspace_id;
    let running = s.clone();
    let turn_thread = id.clone();
    let turn = tokio::spawn(async move {
        running
            .prompt(
                &turn_thread,
                pockymoe_protocol::SendThreadPromptInput {
                    prompt: "inspect this repository slowly".into(),
                    client_request_id: None,
                    model: None,
                    reasoning_effort: None,
                    collaboration_mode: None,
                    images: Vec::new(),
                },
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !s.live.lock().await.contains_key(&id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(loaded(&s).await.len(), 1);
    s.delete_workspace_releasing(&workspace).await.unwrap();
    // Its agent no longer works in a folder the owner removed.
    assert!(loaded(&s).await.is_empty());
    assert!(!s.live.lock().await.contains_key(&id));
    let _ = turn.await;
    assert!(s.get_thread(&id).is_err());
    assert!(s.get_workspace(&workspace).is_err());
}

#[test]
fn release_counts_running_native_subagents_and_unfinished_scans() {
    let agent = pockymoe_protocol::NativeSubagentDto {
        agent: pockymoe_protocol::ThreadSubagentDto {
            id: "worker".into(),
            name: None,
            status: "running".into(),
            started_at: None,
            completed_at: None,
            parent_tool_call_id: None,
            is_background: None,
        },
        provider: "codex".into(),
        native_session_id: None,
        model: None,
        prompt: None,
        updated_at: None,
        latest_activity: None,
        token_usage: None,
        price_estimate: None,
        activity_count: 0,
        details_available: false,
    };
    let running = serde_json::to_value(&agent).unwrap();
    assert!(native_activity(
        &json!({"agents":[running],"refreshing":false})
    ));
    let mut done = running.clone();
    done["status"] = json!("completed");
    assert!(!native_activity(
        &json!({"agents":[done.clone()],"refreshing":false})
    ));
    assert!(
        native_activity(&json!({"agents":[done],"refreshing":true})),
        "a large transcript still being read may hold running agents"
    );
}

#[test]
fn release_memory_limit_ignores_partly_rss_samples() {
    let entry = |pid, ppid, bytes| crate::harness_processes::ProcessEntry {
        pid,
        ppid: Some(ppid),
        start: Some(1),
        argv: vec!["node".into()],
        bytes: Some(bytes),
    };
    let mut sample = ProcessSample::from_entries(
        1,
        vec![
            entry(1, 0, 80),
            entry(10, 1, 300),
            entry(11, 10, 200),
            entry(20, 1, 50),
        ],
        pockymoe_protocol::ProcessMemoryMetric::Pss,
    );
    assert_eq!(limit_bytes(&sample, [10, 20, 10]), Some(550));
    sample.degraded = true;
    assert_eq!(limit_bytes(&sample, [10, 20]), None);
}

async fn busy_of(s: &Supervisor, thread: &str) -> Vec<Busy> {
    s.harness_members(false, &HashSet::new())
        .await
        .unwrap()
        .0
        .into_iter()
        .find(|member| member.thread_id.as_deref() == Some(thread))
        .unwrap()
        .busy
}

#[tokio::test]
async fn release_waits_for_claude_session_crons_and_wakeups() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = supervisor_with(dir.path(), Provider::Claude);
    let id = thread_for(&s, dir.path(), None, Provider::Claude).await;
    assert!(busy_of(&s, &id).await.is_empty());
    let mut at = Utc::now();
    let record = |at: DateTime<Utc>, text: &str, input: Value, result: &str| {
        let item = json!({"id":format!("{text}-{}", at.timestamp_millis()),"createdAt":rfc3339(at),"kind":"toolCall","text":text,"status":"completed",
            "detailText":format!("Tool: {text}\n\nStatus: completed\n\nInput:\n{input}\n\nResult:\n{result}")});
        s.db.with(|c| {
            c.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?1,?2,'turn',?1,?3,?4,?4)",
                params![item["id"].as_str().unwrap(), id, item.to_string(), rfc3339(at)])?;
            Ok(())
        })
        .unwrap();
    };
    record(
        at,
        "CronCreate",
        json!({"cron":"*/5 * * * *","prompt":"Check the build","recurring":true}),
        "Scheduled recurring job job1 (*/5 * * * *). Auto-expires after 7 days.",
    );
    assert_eq!(
        busy_of(&s, &id).await,
        [Busy::BackgroundTask],
        "a /loop cron"
    );
    at += chrono::TimeDelta::seconds(1);
    record(
        at,
        "CronDelete",
        json!({"id":"job1"}),
        "Cancelled job job1.",
    );
    assert!(busy_of(&s, &id).await.is_empty(), "the cron was deleted");
    at += chrono::TimeDelta::seconds(1);
    record(
        at,
        "ScheduleWakeup",
        json!({"delaySeconds":600,"prompt":"continue","reason":"waiting for CI"}),
        "Wakeup scheduled.",
    );
    assert_eq!(
        busy_of(&s, &id).await,
        [Busy::BackgroundTask],
        "a pending wakeup"
    );
}

#[tokio::test]
async fn release_counts_a_scheduled_claude_turn_as_activity() {
    let dir = tempfile::tempdir().unwrap();
    let (s, fake) = supervisor_with(dir.path(), Provider::Claude);
    let id = thread_for(&s, dir.path(), None, Provider::Claude).await;
    let session = Uuid::new_v4().to_string();
    s.db.with(|c| {
        c.execute(
            "UPDATE threads SET provider_session_id=?1 WHERE id=?2",
            params![session, id],
        )?;
        Ok(())
    })
    .unwrap();
    fake.resume_session(&session, None, Default::default())
        .await
        .unwrap();
    let activity = |loaded: Vec<LoadedSession>| {
        loaded
            .into_iter()
            .find(|load| load.session_id == session)
            .unwrap()
            .last_activity_at
    };
    let before = activity(loaded(&s).await);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let at = rfc3339(Utc::now());
    let rows = [
        json!({"type":"user","uuid":"timer-1","turnOrigin":"scheduled","sessionId":session,"timestamp":at,"message":{"content":"Check the build"}}),
        json!({"type":"assistant","sessionId":session,"timestamp":at,"message":{"id":"reply","content":[{"type":"text","text":"Still green."}],"stop_reason":"end_turn"}}),
    ];
    let project = dir.path().join("claude-home/projects/workspace");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(format!("{session}.jsonl")),
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    s.sync_claude_scheduled_history(&id).await.unwrap();
    assert!(
        activity(loaded(&s).await) > before,
        "a timer turn between prompts restarts the idle clock"
    );
}

#[tokio::test]
async fn release_by_a_shared_caller_never_ends_a_thread_outside_its_access() {
    let dir = tempfile::tempdir().unwrap();
    let (s, fake) = supervisor_with(dir.path(), Provider::Codex);
    let parent = thread(&s, dir.path(), None).await;
    let fork = thread(&s, dir.path(), None).await;
    let session = |id: &str| s.get_thread(id).unwrap().provider_session_id.unwrap();
    fake.share_process(&session(&parent), &session(&fork));
    let only_parent = |thread: &str| thread == parent;
    let error = s
        .release_thread_harness(
            &parent,
            false,
            Some(&only_parent as &(dyn Fn(&str) -> bool + Send + Sync)),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().starts_with("conflict:"), "{error:#}");
    assert_eq!(loaded(&s).await.len(), 2);
    let both = |thread: &str| thread == parent || thread == fork;
    let result = s
        .release_thread_harness(
            &parent,
            false,
            Some(&both as &(dyn Fn(&str) -> bool + Send + Sync)),
        )
        .await
        .unwrap();
    assert!(result.released);
    assert_eq!(result.also_released, std::slice::from_ref(&fork));
    assert!(loaded(&s).await.is_empty());
}

#[tokio::test]
async fn release_forgets_an_unsaved_first_session_and_the_first_prompt_starts_one() {
    let dir = tempfile::tempdir().unwrap();
    let (s, fake) = supervisor_with(dir.path(), Provider::Codex);
    let id = thread(&s, dir.path(), None).await;
    s.update_settings(
        &id,
        Some("gpt-5.4".into()),
        Some("high".into()),
        None,
        Some("plan".into()),
        Some("workspace-write".into()),
        None,
    )
    .await
    .unwrap();
    let original = s.get_thread(&id).unwrap().provider_session_id.unwrap();
    assert!(
        s.release_thread_harness(&id, false, None)
            .await
            .unwrap()
            .released
    );
    // Claude and Codex save a session with its first message: this one is gone.
    assert_eq!(s.get_thread(&id).unwrap().provider_session_id, None);
    let caps = s.thread_capabilities(&id, true).await.unwrap();
    assert!(caps.effective_capabilities.is_some());
    assert!(loaded(&s).await.is_empty(), "capabilities start no process");
    assert_eq!(
        s.thread_goal(&id, None, None, None, false).await.unwrap()["goal"],
        Value::Null
    );

    prompt(&s, &id, "hello").await;
    let thread = s.get_thread(&id).unwrap();
    let session = thread.provider_session_id.clone().unwrap();
    assert_ne!(session, original);
    let detail = s.get_thread_detail(&id, None).await.unwrap();
    assert_eq!(detail.turns.len(), 1);
    assert_eq!(detail.turns[0].status, "completed");
    assert!(thread.last_error.is_none());
    let start = fake.started_sessions().pop().unwrap();
    assert_eq!(
        (
            start.model.as_str(),
            start.reasoning_effort.as_deref(),
            start.approval_mode.as_str(),
            start.sandbox_mode.as_deref()
        ),
        ("gpt-5.4", Some("high"), "guarded", Some("workspace-write")),
        "the new session keeps the thread's saved settings"
    );
    let load = loaded(&s).await.into_iter().next().unwrap();
    assert_eq!(load.load_reason, HarnessLoadReason::Create);
    assert!(load.prompted);
    // Now it has history: a release keeps the session.
    s.release_thread_harness(&id, false, None).await.unwrap();
    assert_eq!(
        s.get_thread(&id).unwrap().provider_session_id,
        Some(session)
    );
}

#[tokio::test]
async fn release_keeps_sessions_of_forks_imports_and_threads_with_history() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = supervisor_with(dir.path(), Provider::Claude);
    let session = |id: &str| s.get_thread(id).unwrap().provider_session_id;
    // A fork of an empty thread has no turns but a session made by session/fork.
    let source = thread_for(&s, dir.path(), None, Provider::Claude).await;
    let fork = s.fork_thread(&source).await.unwrap();
    s.release_thread_harness(&source, false, None)
        .await
        .unwrap();
    let forked = session(&fork.id);
    assert!(forked.is_some());
    s.thread_capabilities(&fork.id, true).await.unwrap();
    s.release_thread_harness(&fork.id, false, None)
        .await
        .unwrap();
    assert_eq!(session(&fork.id), forked, "forks keep their session");
    // An import, even before any turn is copied.
    let imported = thread_for(&s, dir.path(), None, Provider::Claude).await;
    s.db.with(|c| {
        c.execute(
            "UPDATE threads SET source='local_provider_import' WHERE id=?1",
            [&imported],
        )?;
        Ok(())
    })
    .unwrap();
    let kept = session(&imported);
    s.release_thread_harness(&imported, false, None)
        .await
        .unwrap();
    assert_eq!(session(&imported), kept);
    // Any turn, even a failed one, means the session was written.
    let with_turn = thread_for(&s, dir.path(), None, Provider::Claude).await;
    s.db.with(|c| {
        c.execute(
            "INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('t1',?1,'failed',1)",
            [&with_turn],
        )?;
        Ok(())
    })
    .unwrap();
    let kept = session(&with_turn);
    s.release_thread_harness(&with_turn, false, None)
        .await
        .unwrap();
    assert_eq!(session(&with_turn), kept);
}

#[tokio::test]
async fn an_effort_changed_mid_turn_is_the_running_turns_effort() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _fake) = supervisor_with(dir.path(), Provider::Codex);
    let id = thread(&s, dir.path(), None).await;
    s.db.with(|conn| {
        conn.execute(
            "INSERT INTO thread_turns(id,thread_id,status,reasoning_effort,ordinal) VALUES('done',?1,'completed','low',1),('running',?1,'inProgress','high',2)",
            params![id],
        )?;
        Ok(())
    })
    .unwrap();
    s.update_settings(&id, None, Some("max".into()), None, None, None, None)
        .await
        .unwrap();
    let effort = |turn: &str| {
        s.db.with(|conn| {
            Ok(conn.query_row(
                "SELECT reasoning_effort FROM thread_turns WHERE id=?1",
                params![turn],
                |row| row.get::<_, Option<String>>(0),
            )?)
        })
        .unwrap()
    };
    // The live session takes it for its next call; a finished turn keeps its own.
    assert_eq!(effort("running").as_deref(), Some("max"));
    assert_eq!(effort("done").as_deref(), Some("low"));
    assert_eq!(
        s.get_thread(&id).unwrap().reasoning_effort.as_deref(),
        Some("max")
    );
}

#[tokio::test]
async fn a_thread_stops_its_delegate_and_withdraws_only_its_own_queued_messages() {
    let dir = tempfile::tempdir().unwrap();
    let s = supervisor(dir.path());
    let parent = thread(&s, dir.path(), None).await;
    let child = thread(&s, dir.path(), Some(&parent)).await;
    let grandchild = thread(&s, dir.path(), Some(&child)).await;
    let stranger = thread(&s, dir.path(), None).await;

    // Control reaches down the lineage only.
    s.ensure_delegate_of(&parent, &child).unwrap();
    s.ensure_delegate_of(&parent, &grandchild).unwrap();
    for (who, target) in [
        (&child, &parent),
        (&stranger, &child),
        (&parent, &parent),
        (&grandchild, &child),
    ] {
        let error = s.ensure_delegate_of(who, target).unwrap_err().to_string();
        assert!(error.starts_with("forbidden"), "{error}");
    }

    let running = s.clone();
    let turn_thread = child.clone();
    let turn = tokio::spawn(async move {
        running
            .prompt(
                &turn_thread,
                pockymoe_protocol::SendThreadPromptInput {
                    prompt: "inspect this repository slowly".into(),
                    client_request_id: None,
                    model: None,
                    reasoning_effort: None,
                    collaboration_mode: None,
                    images: Vec::new(),
                },
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !s.live.lock().await.contains_key(&child) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // The parent piles up two tasks behind the running turn; someone else's
    // message waits there too.
    let send = |text: &str| {
        s.send_to_thread(
            &child,
            serde_json::from_value(
                json!({"text":text,"delivery":"queue","kind":"task","fromThreadId":parent}),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let first = send("first correction");
    let second = send("second correction");
    assert_eq!(first["delivery"], "queued");
    s.db.with(|conn| {
        conn.execute(
            "INSERT INTO thread_pending_steers(id,thread_id,turn_id,display_prompt,submitted_prompt,delivery,created_at,updated_at)
             VALUES('theirs',?1,'gone','held note','held note','cli-steer','9999','9999')",
            params![child],
        )?;
        Ok(())
    })
    .unwrap();

    let listed = s.queued_messages(&child, Some(&parent)).unwrap();
    assert_eq!(listed["queuedCount"], 3);
    let rows = listed["messages"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| (
                row["mine"].as_bool().unwrap(),
                row["state"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [(true, "queued"), (true, "queued"), (false, "held")]
    );
    assert_eq!(rows[0]["fromThreadId"], parent);
    assert!(rows[0]["preview"]
        .as_str()
        .unwrap()
        .contains("first correction"));

    // One by id; never someone else's.
    let error = s
        .remove_queued_messages(&child, &["theirs".into()], false, Some(&parent))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("forbidden"), "{error}");
    let removed = s
        .remove_queued_messages(
            &child,
            &[first["messageId"].as_str().unwrap().into()],
            false,
            Some(&parent),
        )
        .await
        .unwrap();
    assert_eq!(removed["removed"], json!([first["messageId"]]));
    assert_eq!(removed["remainingCount"], 2);

    // Stop with the queue cleared: the parent's remaining message goes, the
    // other sender's stays, and the turn ends.
    let stopped = s
        .stop_thread_for_agent(&child, Some("wrong branch"), true, Some(&parent))
        .await
        .unwrap();
    assert_eq!(stopped["stopped"], true);
    assert_eq!(stopped["removed"], json!([second["messageId"]]));
    assert_eq!(stopped["queuedCount"], 1);
    let _ = turn.await;
    assert!(!s.live.lock().await.contains_key(&child));
    let kept: i64 =
        s.db.with(|conn| {
            Ok(conn.query_row(
                "SELECT count(*) FROM kv WHERE key LIKE 'cli:prompt-from:%'",
                [],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(kept, 0, "a withdrawn message leaves no sender record");

    // Stopping an idle thread interrupts nothing; the owner may clear anything.
    let again = s
        .stop_thread_for_agent(&child, None, true, None)
        .await
        .unwrap();
    assert_eq!(
        (again["stopped"].clone(), again["queuedCount"].clone()),
        (json!(false), json!(0))
    );
}

#[test]
fn only_processes_that_end_with_the_thread_count_as_its_preview_servers() {
    let session = |thread: &str, process: &str, root: u32| {
        (Some(thread.to_owned()), process.to_owned(), Some(root))
    };
    let sessions = vec![
        session("delegate", "own", 10),
        // A fork served by its source's process: closing the fork keeps it.
        session("fork", "shared", 20),
        session("source", "shared", 20),
        session("other", "elsewhere", 30),
        (None, "unknown".to_owned(), Some(40)),
        (Some("unloaded".to_owned()), "no-pid".to_owned(), None),
    ];
    assert_eq!(super::roots_ending_with("delegate", &sessions), vec![10]);
    assert!(super::roots_ending_with("fork", &sessions).is_empty());
    assert!(super::roots_ending_with("unloaded", &sessions).is_empty());
    assert!(super::roots_ending_with("nobody", &sessions).is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn a_service_in_the_thread_process_tree_is_found_by_its_port() {
    // This test process stands in for a harness whose tree holds a dev server.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let me = std::process::id();
    let found = super::listeners_in_trees(&[me], &[port, 1]);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].port, found[0].pid), (port, me));
    assert!(!found[0].name.is_empty());
    assert!(super::listeners_in_trees(&[], &[port]).is_empty());
    drop(listener);
    assert!(super::listeners_in_trees(&[me], &[port]).is_empty());
}
