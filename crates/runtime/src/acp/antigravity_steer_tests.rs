use super::*;
use pockymoe_protocol::ThreadEventType;

const SCRIPTED_ANTIGRAVITY_AGENT: &str = r#"
import json, os, sys, threading, time

cwd = sys.argv[1]
prompt_log = os.path.join(cwd, "prompts.jsonl")
lock = threading.Lock()
active_prompts = []  # list of (req_id, text)
cancelled = threading.Event()

def send(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()

def notify(update):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy-sess-1", "update": update}})

def log_prompt(req_id, text):
    with open(prompt_log, "a") as f:
        f.write(json.dumps({"id": req_id, "text": text}) + "\n")

def wait_for_file(name, timeout=10.0):
    path = os.path.join(cwd, name)
    end = time.time() + timeout
    while time.time() < end and not cancelled.is_set():
        if os.path.exists(path):
            return True
        time.sleep(0.02)
    return False

def run_turn_worker(mode):
    if mode == "single-steer":
        notify({"sessionUpdate": "tool_call", "toolCallId": "tc-1", "title": "sleep 12", "kind": "execute", "status": "in_progress"})
        if wait_for_file("release-turn"):
            notify({"sessionUpdate": "tool_call_update", "toolCallId": "tc-1", "title": "sleep 12", "status": "completed"})
            with lock:
                last_id, last_text = active_prompts[-1]
                active_prompts.clear()
            notify({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"Done — {last_text}"}})
            send({"jsonrpc": "2.0", "id": last_id, "result": {
                "stopReason": "end_turn",
                "usage": {"inputTokens": 9953, "outputTokens": 955, "cachedReadTokens": 32274, "totalTokens": 43182}
            }})
    elif mode == "double-steer":
        notify({"sessionUpdate": "tool_call", "toolCallId": "tc-2", "title": "sleep 8", "kind": "execute", "status": "in_progress"})
        if wait_for_file("release-turn"):
            notify({"sessionUpdate": "tool_call_update", "toolCallId": "tc-2", "title": "sleep 8", "status": "completed"})
            with lock:
                last_id, _ = active_prompts[-1]
                texts = [t for _, t in active_prompts]
                active_prompts.clear()
            notify({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Combined: " + " + ".join(texts)}})
            send({"jsonrpc": "2.0", "id": last_id, "result": {
                "stopReason": "end_turn",
                "usage": {"inputTokens": 2925, "outputTokens": 325, "cachedReadTokens": 7207, "totalTokens": 10457}
            }})
    elif mode == "cancel-after-steer":
        notify({"sessionUpdate": "tool_call", "toolCallId": "tc-3", "title": "sleep 15", "kind": "execute", "status": "in_progress"})
        cancelled.wait(timeout=10.0)
        notify({"sessionUpdate": "tool_call_update", "toolCallId": "tc-3", "title": "sleep 15", "status": "failed"})
        with lock:
            pending = list(active_prompts)
            active_prompts.clear()
        for req_id, _ in pending:
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "cancelled"}})
    elif mode == "cancel-both-in-flight":
        notify({"sessionUpdate": "tool_call", "toolCallId": "tc-4", "title": "sleep 15", "kind": "execute", "status": "in_progress"})
        cancelled.wait(timeout=10.0)
        notify({"sessionUpdate": "tool_call_update", "toolCallId": "tc-4", "title": "sleep 15", "status": "failed"})
        with lock:
            pending = list(active_prompts)
            active_prompts.clear()
        for idx, (req_id, _) in enumerate(pending):
            reason = "end_turn" if idx == 0 and len(pending) > 1 else "cancelled"
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": reason}})
    elif mode == "superseded-cancelled":
        notify({"sessionUpdate": "tool_call", "toolCallId": "tc-5", "title": "work", "kind": "execute", "status": "in_progress"})
        if wait_for_file("release-turn"):
            notify({"sessionUpdate": "tool_call_update", "toolCallId": "tc-5", "title": "work", "status": "completed"})
            with lock:
                last_id, last_text = active_prompts[-1]
                active_prompts.clear()
            notify({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"Finished: {last_text}"}})
            send({"jsonrpc": "2.0", "id": last_id, "result": {"stopReason": "end_turn"}})
    elif mode == "agent-cancels-second":
        notify({"sessionUpdate": "tool_call", "toolCallId": "tc-6", "title": "work", "kind": "execute", "status": "in_progress"})
        if wait_for_file("release-turn"):
            with lock:
                last_id, _ = active_prompts[-1]
                active_prompts.clear()
            send({"jsonrpc": "2.0", "id": last_id, "result": {"stopReason": "cancelled"}})

current_mode = None
all_steers = []

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")

    if method == "initialize":
        # Real agy acp 1.5.20 advertises no `_meta.steering`.
        send({"jsonrpc": "2.0", "id": req_id, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": True},
            "agentInfo": {"name": "antigravity", "version": "1.5.20"},
            "_meta": {"antigravity": {"tier": True, "systemPrompt": {"append": True}}}
        }})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "agy-sess-1"}})
    elif method == "session/cancel":
        cancelled.set()
    elif method == "_session/steering":
        send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32601, "message": "Method not found"}})
    elif method == "session/prompt":
        blocks = msg.get("params", {}).get("prompt") or []
        text = "".join(b.get("text", "") for b in blocks if b.get("type") == "text")
        log_prompt(req_id, text)
        if text == "fast-finish":
            notify({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "FIRST"}})
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
            open(os.path.join(cwd, "fast-finished"), "w").close()
        elif text == "followup":
            notify({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "FOLLOWUP OK"}})
            send({"jsonrpc": "2.0", "id": req_id, "result": {"stopReason": "end_turn"}})
        elif not active_prompts:
            cancelled.clear()
            current_mode = text
            all_steers = [text]
            with lock:
                active_prompts.append((req_id, text))
            threading.Thread(target=run_turn_worker, args=(current_mode,), daemon=True).start()
        else:
            all_steers.append(text)
            if current_mode == "cancel-both-in-flight":
                # Keep both prompts unanswered until session/cancel arrives.
                with lock:
                    active_prompts.append((req_id, text))
                open(os.path.join(cwd, "second-arrived"), "w").close()
            else:
                with lock:
                    prev_id, _ = active_prompts[-1]
                    if current_mode == "double-steer":
                        active_prompts[-1] = (req_id, text)
                        # Preserve all steer texts in active_prompts list for final reply
                        active_prompts[:] = [(req_id, t) for t in all_steers[1:]]
                    else:
                        active_prompts[:] = [(req_id, text)]
                # Immediately answer the superseded prompt (reproducing real agy race!).
                if current_mode == "superseded-cancelled":
                    send({"jsonrpc": "2.0", "id": prev_id, "result": {"stopReason": "cancelled"}})
                elif len(all_steers) == 2:
                    send({"jsonrpc": "2.0", "id": prev_id, "result": {
                        "stopReason": "end_turn",
                        "usage": {"inputTokens": 9264, "outputTokens": 341, "totalTokens": 9605}
                    }})
                else:
                    # Second steer answers the first steer immediately with no usage (as observed live).
                    send({"jsonrpc": "2.0", "id": prev_id, "result": {"stopReason": "end_turn"}})
                open(os.path.join(cwd, f"steer-{len(all_steers) - 1}-handled"), "w").close()
"#;

async fn spawn_antigravity_fixture(
    dir: &std::path::Path,
) -> (Arc<AcpRuntime>, String, StartupProcess) {
    let script = dir.join("antigravity_fake.py");
    std::fs::write(&script, SCRIPTED_ANTIGRAVITY_AGENT).unwrap();
    let python = which::which("python3").unwrap();
    let command = shell_words::join([
        python.to_str().unwrap(),
        script.to_str().unwrap(),
        dir.to_str().unwrap(),
    ]);
    let def = AcpAgentDef {
        id: "antigravity".into(),
        display_name: "Google Antigravity fixture".into(),
        description: String::new(),
        transport: "native".into(),
        base_command: command.clone(),
        server_command: command,
        install_command: None,
        model_list_command: None,
        sign_in_command: None,
    };
    let runtime = Arc::new(AcpRuntime::bound(Provider::Acp, "antigravity", 5_000));
    let (session, live) = runtime
        .spawn_session(
            &def,
            dir.to_str().unwrap(),
            ProductSessionPolicy::default(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let cleanup = StartupProcess(Some(live.process.clone()));
    runtime
        .inner
        .sessions
        .lock()
        .await
        .insert(session.clone(), live);
    (runtime, session, cleanup)
}

fn spawn_turn(
    runtime: &Arc<AcpRuntime>,
    session: &str,
    turn_id: &str,
    prompt: &str,
    bus: EventBus,
    cancel: CancellationToken,
) -> tokio::task::JoinHandle<Result<Vec<ThreadHistoryItemDto>>> {
    let runtime = runtime.clone();
    let input = turn_input(session, turn_id, prompt);
    tokio::spawn(async move { runtime.start_turn(input, bus, cancel).await })
}

fn turn_input(session: &str, turn_id: &str, prompt: &str) -> StartTurnInput {
    StartTurnInput {
        provider_session_id: session.into(),
        prompt: prompt.into(),
        model: None,
        reasoning_effort: None,
        sandbox_mode: None,
        collaboration_mode: None,
        approval_mode: None,
        performance_mode: None,
        thread_id: "thread-agy".into(),
        turn_id: turn_id.into(),
        hidden: false,
        images: vec![],
        title: None,
        context_delivered: false,
    }
}

async fn wait_for_tool_call(events: &mut broadcast::Receiver<ThreadEventEnvelope>) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = events.recv().await.unwrap();
            if ev.event_type == ThreadEventType::ThreadItemStarted {
                break;
            }
        }
    })
    .await
    .expect("timed out waiting for tool_call");
}

async fn wait_for_marker(dir: &std::path::Path, name: &str) {
    let path = dir.join(name);
    tokio::time::timeout(Duration::from_secs(5), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for marker {name}"));
}

#[tokio::test]
async fn antigravity_steers_by_concurrent_prompt_and_emits_both_usages() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, session, _cleanup) = spawn_antigravity_fixture(dir.path()).await;

    // Capabilities advertise steer even without `_meta.steering` from initialize.
    assert!(
        runtime
            .session_negotiated_caps(Some("antigravity"), &session)
            .turns
            .steer
    );

    let bus = EventBus::new();
    let mut events = bus.subscribe();
    let cancel = CancellationToken::new();
    let mut turn = spawn_turn(
        &runtime,
        &session,
        "turn-1",
        "single-steer",
        bus.clone(),
        cancel.clone(),
    );

    wait_for_tool_call(&mut events).await;

    // Send steer while tool is in progress; agent answers request 1 immediately with end_turn.
    let outcome = runtime
        .send_input(&session, "turn-1", "BANANA")
        .await
        .expect("steer delivery should succeed once written");
    assert_eq!(
        outcome,
        crate::actor::SteerOutcome::written(crate::actor::SteerMode::ConcurrentPrompt)
    );
    wait_for_marker(dir.path(), "steer-1-handled").await;

    // Request 1 answered immediately, yet the turn must stay open past the 250ms drain window.
    assert!(
        tokio::time::timeout(Duration::from_millis(400), &mut turn)
            .await
            .is_err(),
        "early end_turn of request 1 must not complete the steered turn"
    );

    std::fs::write(dir.path().join("release-turn"), "").unwrap();
    let items = tokio::time::timeout(Duration::from_secs(5), &mut turn)
        .await
        .expect("steered turn did not finish")
        .expect("turn task panicked")
        .expect("steered turn failed");

    assert!(
        items.iter().any(|item| item.text.contains("Done — BANANA")),
        "missing steered reply in items: {items:?}"
    );

    // Collect emitted events: both responses' usage reports must reach emit_usage,
    // and the turn must complete cleanly once.
    let mut usages = Vec::new();
    let mut completed_statuses = Vec::new();
    while let Ok(ev) = events.try_recv() {
        if ev.event_type == ThreadEventType::RuntimeUsageUpdated {
            usages.push(ev.payload["usage"].clone());
        } else if ev.event_type == ThreadEventType::ThreadTurnCompleted {
            completed_statuses.push(
                ev.payload["status"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
    }
    assert_eq!(completed_statuses, vec!["completed"]);
    // Each response is one report; the turn's total is their sum (input includes
    // cache reads: 9264, then 9953 + 32274).
    assert_eq!(
        usages
            .iter()
            .filter_map(|u| u["last"]["inputTokens"].as_u64())
            .collect::<Vec<_>>(),
        vec![9264, 42227],
        "both prompt responses must emit usage: {usages:?}"
    );
    let total = &usages.last().unwrap()["total"];
    assert_eq!(total["inputTokens"], 51491);
    assert_eq!(total["outputTokens"], 1296);
    assert_eq!(usages.last().unwrap()["lastScope"], "turn");

    // Zero leaked pending RPC entries and session remains reusable.
    let pending = {
        let sessions = runtime.inner.sessions.lock().await;
        let live = &sessions[&session];
        assert!(live.active.is_none());
        live.process.pending_request_count().await
    };
    assert_eq!(pending, 0);
}

#[tokio::test]
async fn antigravity_handles_two_steers_in_a_row() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, session, _cleanup) = spawn_antigravity_fixture(dir.path()).await;

    let bus = EventBus::new();
    let mut events = bus.subscribe();
    let cancel = CancellationToken::new();
    let mut turn = spawn_turn(
        &runtime,
        &session,
        "turn-double",
        "double-steer",
        bus.clone(),
        cancel.clone(),
    );

    wait_for_tool_call(&mut events).await;

    runtime
        .send_input(&session, "turn-double", "MANGO")
        .await
        .unwrap();
    wait_for_marker(dir.path(), "steer-1-handled").await;
    runtime
        .send_input(&session, "turn-double", "PAPAYA")
        .await
        .unwrap();
    wait_for_marker(dir.path(), "steer-2-handled").await;

    assert!(
        tokio::time::timeout(Duration::from_millis(350), &mut turn)
            .await
            .is_err(),
        "turn must wait for the third prompt response"
    );

    std::fs::write(dir.path().join("release-turn"), "").unwrap();
    let items = tokio::time::timeout(Duration::from_secs(5), &mut turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        items
            .iter()
            .any(|item| item.text.contains("Combined: MANGO + PAPAYA")),
        "missing both steers in reply: {items:?}"
    );
}

#[tokio::test]
async fn antigravity_rejects_late_steer_after_last_response_during_drain() {
    let dir = tempfile::tempdir().unwrap();
    let (runtime, session, _cleanup) = spawn_antigravity_fixture(dir.path()).await;

    let bus = EventBus::new();
    let cancel = CancellationToken::new();
    let mut turn = spawn_turn(
        &runtime,
        &session,
        "turn-fast",
        "fast-finish",
        bus.clone(),
        cancel.clone(),
    );

    // Wait until the agent has replied and the runtime loop has processed the response,
    // while the turn is still in its 250ms post-prompt drain window.
    wait_for_marker(dir.path(), "fast-finished").await;
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let settled = runtime
                .inner
                .sessions
                .lock()
                .await
                .get(&session)
                .and_then(|live| live.active.as_ref())
                .is_none_or(|active| active.prompt_settled);
            if settled {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();

    let err = runtime
        .send_input(&session, "turn-fast", "too late")
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        err,
        "conflict: The active turn finished before this prompt could be steered."
    );

    // Finish draining the first turn cleanly.
    let _ = tokio::time::timeout(Duration::from_secs(5), &mut turn)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    // Agent must have received only the first prompt, never a detached late prompt.
    let logged = std::fs::read_to_string(dir.path().join("prompts.jsonl")).unwrap();
    assert_eq!(logged.lines().count(), 1, "unexpected prompts: {logged}");
}

#[tokio::test]
async fn antigravity_cancel_during_steered_turn_cleans_up_both_requests() {
    for mode in ["cancel-after-steer", "cancel-both-in-flight"] {
        let dir = tempfile::tempdir().unwrap();
        let (runtime, session, _cleanup) = spawn_antigravity_fixture(dir.path()).await;

        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let cancel = CancellationToken::new();
        let mut turn = spawn_turn(
            &runtime,
            &session,
            "turn-cancel",
            mode,
            bus.clone(),
            cancel.clone(),
        );

        wait_for_tool_call(&mut events).await;
        runtime
            .send_input(&session, "turn-cancel", "KIWI")
            .await
            .unwrap();
        let marker = if mode == "cancel-both-in-flight" {
            "second-arrived"
        } else {
            "steer-1-handled"
        };
        wait_for_marker(dir.path(), marker).await;

        cancel.cancel();
        let _items = tokio::time::timeout(Duration::from_secs(5), &mut turn)
            .await
            .unwrap_or_else(|_| panic!("{mode}: cancelled steered turn hung"))
            .unwrap_or_else(|e| panic!("{mode}: turn task panicked: {e}"))
            .unwrap_or_else(|e| panic!("{mode}: unexpected error: {e}"));

        let mut completed = Vec::new();
        while let Ok(ev) = events.try_recv() {
            if ev.event_type == ThreadEventType::ThreadTurnCompleted {
                completed.push(
                    ev.payload["status"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
            }
        }
        assert_eq!(completed, vec!["interrupted"], "{mode}");

        let pending = {
            let sessions = runtime.inner.sessions.lock().await;
            let live = &sessions[&session];
            assert!(live.active.is_none(), "{mode}: active turn not cleared");
            live.process.pending_request_count().await
        };
        assert_eq!(pending, 0, "{mode}: leaked pending RPC request");

        // Session remains usable for a subsequent turn after clean cancellation.
        let follow_items = runtime
            .start_turn(
                turn_input(&session, "turn-followup", "followup"),
                bus.clone(),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(
            follow_items
                .iter()
                .any(|item| item.text.contains("FOLLOWUP OK")),
            "{mode}: follow-up turn failed: {follow_items:?}"
        );
    }
}

#[tokio::test]
async fn antigravity_turn_uses_last_prompt_stop_reason() {
    for (mode, expected_status) in [
        ("superseded-cancelled", "completed"),
        ("agent-cancels-second", "interrupted"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (runtime, session, _cleanup) = spawn_antigravity_fixture(dir.path()).await;

        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let cancel = CancellationToken::new();
        let mut turn = spawn_turn(
            &runtime,
            &session,
            "turn-stop",
            mode,
            bus.clone(),
            cancel.clone(),
        );

        wait_for_tool_call(&mut events).await;
        runtime
            .send_input(&session, "turn-stop", "FINAL")
            .await
            .unwrap();
        wait_for_marker(dir.path(), "steer-1-handled").await;
        std::fs::write(dir.path().join("release-turn"), "").unwrap();

        let _items = tokio::time::timeout(Duration::from_secs(5), &mut turn)
            .await
            .unwrap()
            .unwrap()
            .unwrap();

        let mut statuses = Vec::new();
        while let Ok(ev) = events.try_recv() {
            if ev.event_type == ThreadEventType::ThreadTurnCompleted {
                statuses.push(
                    ev.payload["status"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
            }
        }
        assert_eq!(statuses, vec![expected_status], "{mode}");
    }
}
