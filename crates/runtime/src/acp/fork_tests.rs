use super::*;

#[tokio::test]
async fn import_replays_only_target_and_terminates_on_cursor_cycles() {
    let dir = tempfile::tempdir().unwrap();
    let (mut def, _) = antigravity_fork_fixture_def(dir.path(), "1.5.20", true, false);
    let script = dir.path().join("history.py");
    std::fs::write(&script,r#"
import json, os, sys
def send(message):
    print(json.dumps(dict(message,jsonrpc='2.0')),flush=True)
for line in sys.stdin:
    message=json.loads(line)
    method=message['method']
    params=message['params']
    if method=='initialize':
        result={'agentCapabilities':{'loadSession':True,'sessionCapabilities':{'list':{}}}}
    elif method=='session/list':
        cursor=params.get('cursor')
        ids={None:['a'],'second':[],'third':['a','target','wrong']}[cursor]
        result={'sessions':[{'sessionId':key,'cwd':os.getcwd()} for key in ids],'nextCursor':'third' if cursor=='second' else 'second'}
    elif method=='session/load':
        assert params['sessionId'] in ('target','wrong')
        for role,text in [('user','query')]+[('agent','x')]*32:
            send({'method':'session/update','params':{'sessionId':'target','update':{'sessionUpdate':role+'_message_chunk','content':{'type':'text','text':text}}}})
        result={'sessionId':'target'}
    else:
        raise ValueError(method)
    send({'id':message['id'],'result':result})
"#).unwrap();
    def.server_command = shell_words::join([
        which::which("python3").unwrap().to_str().unwrap(),
        script.to_str().unwrap(),
    ]);
    let runtime = AcpRuntime::bound(Provider::Acp, "antigravity", 5000);
    let listed = tokio::time::timeout(
        Duration::from_secs(10),
        runtime.list_agent_sessions(&def, None),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(listed.len(), 3);
    assert!(listed.iter().all(|session| session.turns.is_empty()));
    let target = runtime
        .list_agent_sessions(&def, Some("target"))
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(target.turns[0].items[1].text, "x".repeat(32));
    assert!(runtime
        .list_agent_sessions(&def, Some("wrong"))
        .await
        .is_err());
}

#[tokio::test]
async fn codex_fork_releases_writer_before_independent_load() {
    let dir = tempfile::tempdir().unwrap();
    let python = which::which("python3").unwrap();
    let script = dir.path().join("agent.py");
    std::fs::write(
        &script,
        include_str!("../../tests/fixtures/fork_writer_agent.py"),
    )
    .unwrap();
    let command = shell_words::join([python.to_str().unwrap(), script.to_str().unwrap()]);
    let def = AcpAgentDef {
        id: "codex".into(),
        display_name: "Fork writer fixture".into(),
        description: String::new(),
        transport: "native".into(),
        base_command: command.clone(),
        server_command: command,
        install_command: None,
        model_list_command: None,
        sign_in_command: None,
    };
    let runtime = AcpRuntime::bound(Provider::Codex, "codex", 5_000);
    let cwd = dir.path().to_str().unwrap();
    let policy = ProductSessionPolicy {
        sandbox_mode: Some("read-only".into()),
        approval_mode: Some("guarded".into()),
        ..Default::default()
    };
    let (source_id, source) = runtime
        .spawn_session(&def, cwd, policy.clone(), None, None, None)
        .await
        .unwrap();
    let source_process = source.process.clone();
    let _source_cleanup = StartupProcess(Some(source_process.clone()));
    runtime
        .inner
        .sessions
        .lock()
        .await
        .insert(source_id.clone(), source);

    let error = runtime
        .fork_session_at(
            &source_id,
            &crate::actor::ForkPoint {
                rollback_count: 99,
                reply: None,
            },
        )
        .await
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("selected Codex turn was not found"));
    let requests = std::fs::read_to_string(dir.path().join("requests.jsonl")).unwrap();
    let last: Value = serde_json::from_str(requests.lines().last().unwrap()).unwrap();
    assert_eq!(last["method"], "thread/turns/list");
    // Even a failed fork must finish its helper before returning to the caller.
    assert_eq!(
        unsafe { libc::kill(last["pid"].as_i64().unwrap() as i32, 0) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ESRCH)
    );

    for rollback in [0, 1] {
        let fork = runtime
            .fork_session_at(
                &source_id,
                &crate::actor::ForkPoint {
                    rollback_count: rollback,
                    reply: None,
                },
            )
            .await
            .unwrap()
            .session;
        let raw = fork.provider_session_id.split_once("::").unwrap().1;
        // This is the independent load required when the fork gets its own CLI identity.
        let (_, loaded) = runtime
            .spawn_session(&def, cwd, policy.clone(), Some(raw), None, None)
            .await
            .expect("fork must release its writer before another process resumes it");
        let _fork_cleanup = StartupProcess(Some(loaded.process.clone()));
        assert!(
            !runtime.session_loaded(&fork.provider_session_id),
            "fork must not inherit the parent's process identity"
        );
        for (process, session) in [
            (&source_process, source_id.split_once("::").unwrap().1),
            (&loaded.process, raw),
        ] {
            process
                .request("session/prompt", json!({"sessionId":session,"prompt":[]}))
                .await
                .unwrap();
        }
        let params: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join(format!("{raw}.json"))).unwrap(),
        )
        .unwrap();
        if rollback == 1 {
            assert_eq!(params["lastTurnId"], "turn-1");
        } else {
            assert!(params.get("lastTurnId").is_none());
        }
        assert_eq!(params["sandbox"], "read-only");
        assert_eq!(params["approvalPolicy"], "on-request");
        assert_eq!(params["deferGoalContinuation"], true);
        let child_process = loaded.process.clone();
        runtime
            .inner
            .sessions
            .lock()
            .await
            .insert(fork.provider_session_id.clone(), loaded);
        runtime
            .release_session(&fork.provider_session_id)
            .await
            .unwrap();
        assert!(!child_process.connection_open().await);
        assert!(
            source_process.connection_open().await,
            "deleting a child must preserve its parent's process"
        );
        assert!(!runtime
            .inner
            .sessions
            .lock()
            .await
            .contains_key(&fork.provider_session_id));
    }
    source_process.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "requires an installed Codex CLI; uses an isolated CODEX_HOME and no model calls"]
async fn native_codex_fork_writer_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let command = shell_words::join([
        "env".to_string(),
        format!("CODEX_HOME={cwd}"),
        which::which("codex")
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    ]);
    let (source, _source_updates, _source_requests) =
        AcpProcess::spawn(&format!("{command} app-server"), cwd, &[])
            .await
            .unwrap();
    let source = Arc::new(source);
    let _source_cleanup = StartupProcess(Some(source.clone()));
    let initialize = json!({"clientInfo":{"name":"fork-regression","version":"1"},"capabilities":{"experimentalApi":true}});
    source
        .request("initialize", initialize.clone())
        .await
        .unwrap();
    source.notify("initialized", json!({})).await.unwrap();
    let started = source
        .request(
            "thread/start",
            json!({"cwd":cwd,"model":"gpt-5.6-luna","persistExtendedHistory":true}),
        )
        .await
        .unwrap();
    let source_id = started["thread"]["id"].as_str().unwrap();
    source.request("thread/inject_items", json!({"threadId":source_id,"items":[{"type":"message","role":"user","content":[{"type":"input_text","text":"fork regression seed"}]}]})).await.unwrap();
    let policy = ProductSessionPolicy::default();
    let bridge = super::super::codex_bridge::CodexBridge::new(&command, &mut vec![], &policy, None)
        .await
        .unwrap();
    let (child, _child_updates, _child_requests) =
        AcpProcess::spawn(&format!("{command} app-server"), cwd, &[])
            .await
            .unwrap();
    let child = Arc::new(child);
    let _child_cleanup = StartupProcess(Some(child.clone()));
    child.request("initialize", initialize).await.unwrap();
    child.notify("initialized", json!({})).await.unwrap();
    // Reproduce the old ownership conflict against the real native implementation.
    let stranded = source
        .request(
            "thread/fork",
            json!({"threadId":source_id,"deferGoalContinuation":true}),
        )
        .await
        .unwrap();
    let error = child
        .request(
            "thread/resume",
            json!({"threadId":stranded["thread"]["id"]}),
        )
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("already has an active writer"),
        "{error:#}"
    );
    let fork_id = bridge.fork(source_id, 0, cwd, &policy).await.unwrap();
    let resumed = child
        .request("thread/resume", json!({"threadId":fork_id}))
        .await
        .expect("native fork can immediately resume in another app-server");
    // Injected context has no turn, and paginated forks reference the source
    // prefix rather than duplicating it in their own rollout file.
    let rollout = std::fs::read_to_string(resumed["thread"]["path"].as_str().unwrap()).unwrap();
    let meta: Value = serde_json::from_str(rollout.lines().next().unwrap()).unwrap();
    let base = &meta["payload"]["history_base"];
    assert_eq!(base["thread_id"], source_id);
    let imported = crate::local_sessions::find_codex_session(dir.path(), &fork_id)
        .unwrap()
        .unwrap();
    assert_eq!(imported.session_id, fork_id);
    assert_eq!(imported.cwd, cwd);
    let source_rollout =
        std::fs::read_to_string(started["thread"]["path"].as_str().unwrap()).unwrap();
    assert!(
        source_rollout.lines().any(|line| {
            let item: Value = serde_json::from_str(line).unwrap();
            item["ordinal"].as_u64().unwrap() < base["end_ordinal_exclusive"].as_u64().unwrap()
                && line.contains("fork regression seed")
        }),
        "the fork's inherited prefix must include the source history"
    );
    let loaded = source
        .request("thread/loaded/list", json!({}))
        .await
        .unwrap();
    assert!(loaded["data"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == source_id));
    assert!(!loaded["data"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == &fork_id));
    child.shutdown().await.unwrap();
    source.shutdown().await.unwrap();
}

const SCRIPTED_AGY_FORK_AGENT: &str = r#"
import json, os, sqlite3, sys, uuid

version = sys.argv[1]
load_cap = sys.argv[2] == "1"
native_fork_cap = sys.argv[3] == "1"
gemini_dir = None
app_data = "antigravity-cli"
i = 4
while i < len(sys.argv):
    if sys.argv[i] == "--gemini-dir" and i + 1 < len(sys.argv):
        gemini_dir = sys.argv[i + 1]
        i += 2
    elif sys.argv[i] == "--app-data-dir" and i + 1 < len(sys.argv):
        app_data = sys.argv[i + 1]
        i += 2
    else:
        i += 1

data_dir = os.path.join(gemini_dir, app_data)
conv_dir = os.path.join(data_dir, "conversations")
os.makedirs(conv_dir, exist_ok=True)

def varint(v):
    out = bytearray()
    while True:
        b = v & 0x7f
        v >>= 7
        if v:
            b |= 0x80
        out.append(b)
        if not v:
            break
    return bytes(out)

def pb_varint(field, v):
    return varint((field << 3) | 0) + varint(v)

def pb_bytes(field, data):
    return varint((field << 3) | 2) + varint(len(data)) + data

def seed_db(sid):
    tid = str(uuid.uuid4())
    inv1 = str(uuid.uuid4())
    inv2 = str(uuid.uuid4())
    path = os.path.join(conv_dir, f"{sid}.db")
    conn = sqlite3.connect(path)
    conn.executescript("""
        PRAGMA journal_mode = WAL;
        CREATE TABLE trajectory_meta (trajectory_id TEXT PRIMARY KEY, cascade_id TEXT, trajectory_type INTEGER, source INTEGER);
        CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL DEFAULT 0, status INTEGER NOT NULL DEFAULT 0, has_subtrajectory NUMERIC NOT NULL DEFAULT false, metadata BLOB, error_details BLOB, permissions BLOB, task_details BLOB, render_info BLOB, step_payload BLOB, step_format INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB, size INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE executor_metadata (idx INTEGER PRIMARY KEY, data BLOB);
        CREATE TABLE parent_references (idx INTEGER PRIMARY KEY, data BLOB);
        CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY DEFAULT 'main', data BLOB);
        CREATE TABLE battle_mode_infos (idx INTEGER PRIMARY KEY, data BLOB);
    """)
    conn.execute("INSERT INTO trajectory_meta VALUES (?, ?, 4, 17)", (tid, sid))
    conn.execute("INSERT INTO trajectory_metadata_blob VALUES ('main', ?)", (pb_bytes(6, sid.encode()),))
    def smeta(inv):
        return pb_bytes(12, inv.encode()) + pb_bytes(20, pb_bytes(1, tid.encode()) + pb_bytes(4, sid.encode()))
    def upay(text):
        return pb_varint(1, 14) + pb_bytes(5, sid.encode()) + pb_bytes(19, pb_bytes(2, text.encode()))
    def ppay(text):
        return pb_varint(1, 15) + pb_bytes(5, sid.encode()) + pb_bytes(20, pb_bytes(1, text.encode()) + pb_bytes(8, text.encode()))
    conn.execute("INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (0, 14, 3, ?, ?)", (smeta(inv1), upay("TURN1")))
    conn.execute("INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (1, 15, 3, ?, ?)", (smeta(inv1), ppay("OK1")))
    conn.execute("INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (2, 14, 3, ?, ?)", (smeta(inv2), upay("TURN2")))
    conn.execute("INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (3, 15, 3, ?, ?)", (smeta(inv2), ppay("OK2")))
    conn.execute("INSERT INTO gen_metadata VALUES (0, ?, 0), (1, ?, 0)", (
        pb_bytes(2, varint(1)) + pb_bytes(4, inv1.encode()),
        pb_bytes(2, varint(3)) + pb_bytes(4, inv2.encode()),
    ))
    conn.execute("INSERT INTO executor_metadata VALUES (0, ?), (1, ?)", (
        pb_varint(3, 1) + pb_bytes(9, inv1.encode()),
        pb_varint(3, 3) + pb_bytes(9, inv2.encode()),
    ))
    conn.commit()
    return conn  # keep WAL handle open like a live agy acp process

open_conns = []
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

for line in sys.stdin:
    if not line.strip():
        continue
    msg = json.loads(line)
    rid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {}
    if method == "initialize":
        sess_caps = {}
        if load_cap:
            sess_caps["load"] = {}
            sess_caps["resume"] = {}
        if native_fork_cap:
            sess_caps["fork"] = {}
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": load_cap, "sessionCapabilities": sess_caps},
            "agentInfo": {"name": "Antigravity ACP Server", "version": version},
        }})
    elif method == "session/new":
        sid = str(uuid.uuid4())
        open_conns.append(seed_db(sid))
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid}})
    elif method == "session/load":
        sid = params["sessionId"]
        db = os.path.join(conv_dir, f"{sid}.db")
        if not os.path.isfile(db):
            send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32002, "message": "not found"}})
        else:
            c = sqlite3.connect(db)
            cid = c.execute("SELECT cascade_id FROM trajectory_meta").fetchone()[0]
            steps = c.execute("SELECT COUNT(*) FROM steps").fetchone()[0]
            c.close()
            if cid != sid:
                send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32603, "message": f"cascade mismatch {cid} != {sid}"}})
            else:
                send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid, "_loadedSteps": steps}})
    elif method == "session/fork":
        if not native_fork_cap:
            send({"jsonrpc": "2.0", "id": rid, "error": {"code": -32601, "message": "Method not found: session/fork"}})
        else:
            new_sid = "native-fork-" + str(uuid.uuid4())
            with open(os.path.join(data_dir, "native-fork-called"), "w") as f:
                f.write(new_sid)
            send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": new_sid}})
    elif rid is not None:
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
"#;

fn antigravity_fork_fixture_def(
    dir: &std::path::Path,
    version: &str,
    load_cap: bool,
    native_fork_cap: bool,
) -> (AcpAgentDef, std::path::PathBuf) {
    let script = dir.join(format!(
        "agy_fork_{version}_{load_cap}_{native_fork_cap}.py"
    ));
    std::fs::write(&script, SCRIPTED_AGY_FORK_AGENT).unwrap();
    let gemini_dir = dir.join("gemini");
    let python = which::which("python3").unwrap();
    let command = shell_words::join([
        python.to_str().unwrap(),
        script.to_str().unwrap(),
        version,
        if load_cap { "1" } else { "0" },
        if native_fork_cap { "1" } else { "0" },
        "--gemini-dir",
        gemini_dir.to_str().unwrap(),
        "--app-data-dir",
        "antigravity-cli",
    ]);
    let def = AcpAgentDef {
        id: "antigravity".into(),
        display_name: "Antigravity fork fixture".into(),
        description: String::new(),
        transport: "native".into(),
        base_command: command.clone(),
        server_command: command,
        install_command: None,
        model_list_command: None,
        sign_in_command: None,
    };
    (def, gemini_dir.join("antigravity-cli"))
}

#[tokio::test]
async fn antigravity_store_fork_whole_and_at_turn_and_independent_load() {
    let dir = tempfile::tempdir().unwrap();
    let (def, data_dir) = antigravity_fork_fixture_def(dir.path(), "1.5.20", true, false);
    let runtime = AcpRuntime::bound(Provider::Acp, "antigravity", 5_000);
    let cwd = dir.path().to_str().unwrap();

    let (source_id, source) = runtime
        .spawn_session(&def, cwd, ProductSessionPolicy::default(), None, None, None)
        .await
        .unwrap();
    let _source_cleanup = StartupProcess(Some(source.process.clone()));
    runtime
        .inner
        .sessions
        .lock()
        .await
        .insert(source_id.clone(), source);

    let caps = runtime
        .session_capabilities(Some("antigravity"), &source_id)
        .await
        .unwrap()
        .effective_capabilities
        .unwrap();
    assert!(caps.branching.fork && caps.branching.fork_at);
    let neg_caps = runtime.session_negotiated_caps(Some("antigravity"), &source_id);
    assert!(neg_caps.branching.fork && neg_caps.branching.fork_at);

    // 1. Whole-thread fork while source WAL writer stays alive.
    let full = runtime
        .fork_session_at(&source_id, &crate::actor::ForkPoint::default())
        .await
        .unwrap();
    assert!(!full.release_source);
    assert!(!runtime.session_loaded(&full.session.provider_session_id));
    let full_raw = full.session.provider_session_id.split_once("::").unwrap().1;
    let (_, loaded_full) = runtime
        .spawn_session(
            &def,
            cwd,
            ProductSessionPolicy::default(),
            Some(full_raw),
            None,
            None,
        )
        .await
        .expect("fresh agy acp process must session/load cloned whole conversation");
    let _full_cleanup = StartupProcess(Some(loaded_full.process.clone()));

    let full_db = rusqlite::Connection::open(
        data_dir
            .join("conversations")
            .join(format!("{full_raw}.db")),
    )
    .unwrap();
    let full_steps: i64 = full_db
        .query_row("SELECT COUNT(*) FROM steps", [], |r| r.get(0))
        .unwrap();
    assert_eq!(full_steps, 4);

    // 2. Fork at turn 1 (keeps steps 0, 1; drops steps 2, 3 and turn-2 metadata).
    let turn1 = runtime
        .fork_session_at(
            &source_id,
            &crate::actor::ForkPoint {
                rollback_count: 1,
                reply: Some(crate::actor::ForkReply {
                    message_id: None,
                    text: "OK1".into(),
                    occurrence: 1,
                }),
            },
        )
        .await
        .unwrap();
    let turn1_raw = turn1
        .session
        .provider_session_id
        .split_once("::")
        .unwrap()
        .1;
    let (_, loaded_turn1) = runtime
        .spawn_session(
            &def,
            cwd,
            ProductSessionPolicy::default(),
            Some(turn1_raw),
            None,
            None,
        )
        .await
        .expect("fresh agy acp process must session/load truncated turn-1 conversation");
    let _t1_cleanup = StartupProcess(Some(loaded_turn1.process.clone()));

    let t1_db = rusqlite::Connection::open(
        data_dir
            .join("conversations")
            .join(format!("{turn1_raw}.db")),
    )
    .unwrap();
    let t1_steps: i64 = t1_db
        .query_row("SELECT COUNT(*) FROM steps", [], |r| r.get(0))
        .unwrap();
    let t1_gens: i64 = t1_db
        .query_row("SELECT COUNT(*) FROM gen_metadata", [], |r| r.get(0))
        .unwrap();
    let t1_execs: i64 = t1_db
        .query_row("SELECT COUNT(*) FROM executor_metadata", [], |r| r.get(0))
        .unwrap();
    assert_eq!((t1_steps, t1_gens, t1_execs), (2, 1, 1));
}

#[tokio::test]
async fn antigravity_older_version_disables_fork_with_reason() {
    let dir = tempfile::tempdir().unwrap();
    let (def, _data_dir) = antigravity_fork_fixture_def(dir.path(), "1.5.14", true, false);
    let runtime = AcpRuntime::bound(Provider::Acp, "antigravity", 5_000);
    let cwd = dir.path().to_str().unwrap();

    let (source_id, source) = runtime
        .spawn_session(&def, cwd, ProductSessionPolicy::default(), None, None, None)
        .await
        .unwrap();
    let _source_cleanup = StartupProcess(Some(source.process.clone()));
    runtime
        .inner
        .sessions
        .lock()
        .await
        .insert(source_id.clone(), source);

    let caps = runtime
        .session_capabilities(Some("antigravity"), &source_id)
        .await
        .unwrap()
        .effective_capabilities
        .unwrap();
    assert!(!caps.branching.fork && !caps.branching.fork_at);

    let reason = runtime
        .fork_unsupported_reason(&source_id)
        .expect("older agy must report why fork is disabled");
    assert!(
        reason.contains("1.5.15") && reason.contains("1.5.14"),
        "{reason}"
    );

    let err = runtime
        .fork_session_at(&source_id, &crate::actor::ForkPoint::default())
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("unsupported_fork") && err.to_string().contains("1.5.14"),
        "{err:#}"
    );
}

#[tokio::test]
async fn antigravity_prefers_native_session_fork_when_future_agy_advertises_it() {
    let dir = tempfile::tempdir().unwrap();
    let (def, data_dir) = antigravity_fork_fixture_def(dir.path(), "2.0.0", true, true);
    let runtime = AcpRuntime::bound(Provider::Acp, "antigravity", 5_000);
    let cwd = dir.path().to_str().unwrap();

    let (source_id, source) = runtime
        .spawn_session(&def, cwd, ProductSessionPolicy::default(), None, None, None)
        .await
        .unwrap();
    let _source_cleanup = StartupProcess(Some(source.process.clone()));
    runtime
        .inner
        .sessions
        .lock()
        .await
        .insert(source_id.clone(), source);

    let fork = runtime
        .fork_session_at(&source_id, &crate::actor::ForkPoint::default())
        .await
        .unwrap();
    assert!(fork
        .session
        .provider_session_id
        .starts_with("antigravity::native-fork-"));
    assert!(data_dir.join("native-fork-called").is_file());
}
