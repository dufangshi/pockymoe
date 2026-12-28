use super::*;
use std::path::Path;
use tokio::time::timeout;

const BAD: &str = r#"["fake","bad"]"#;
const GOOD: &str = r#"["fake","good"]"#;
const FIXTURE: &str = r#"
import json, socket, sys, threading

patch = json.load(open(sys.argv[-1]))
config = patch[0]['insert'][0]['config']
model = json.dumps(['fake', patch[1]['config']['model']], separators=(',', ':'))
bridge = socket.create_connection(('127.0.0.1', config['port']))
def emit(message):
    bridge.sendall((json.dumps(message)+'\n').encode())
emit({'token':config['token'], 'hello':{'protocol':1}})
turn = None
def serve():
    global turn
    preset = 'standard'
    for raw in bridge.makefile():
        request = json.loads(raw)
        if request['method'] == 'watchTurn':
            turn = request['params']['turnId']
        result = {}
        if request['method'] == 'session':
            result = {'running':request['params']['sessionId'] == 'busy', 'projections':{'agentPreset':preset}}
        if request['method'] == 'selectPreset':
            proposed = request['params']['preset']
            if proposed != 'ignored':
                preset = proposed
            result = {'agentPreset':proposed}
        emit({'id':request['id'], 'result':result})
threading.Thread(target=serve, daemon=True).start()
def options():
    return {'configOptions':[{'category':'model', 'id':'model', 'currentValue':model}]}
for raw in sys.stdin:
    request = json.loads(raw)
    method, params = request['method'], request['params']
    result = {}
    if method == 'initialize':
        result = {'agentCapabilities':{'sessionCapabilities':{'resume':{},'close':{}}}}
    elif method in ('session/new', 'session/resume'):
        result = options()
        result['sessionId'] = params.get('sessionId', 'source')
    elif method == 'session/set_config_option':
        result = options()
    elif method == 'session/prompt':
        text = params['prompt'][-1]['text']
        with open('submitted', 'a') as log:
            print(model, text, file=log)
        if text == 'large-tool':
            def update(body):
                print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'source','update':body}}), flush=True)
            update({'sessionUpdate':'tool_call','toolCallId':'capture','kind':'other','title':'Screenshot','status':'in_progress'})
            update({'sessionUpdate':'tool_call_update','toolCallId':'capture','status':'completed','content':[
                {'type':'content','content':{'type':'image','mimeType':'image/png','data':'A'*(4*1024*1024)}},
                {'type':'content','content':{'type':'text','text':'saved capture'}}]})
            update({'sessionUpdate':'agent_message_chunk','messageId':'answer','content':{'type':'text','text':'finished capture'}})
        if text.startswith('disconnect'):
            bridge.shutdown(socket.SHUT_RDWR)
            if text == 'disconnect-hung':
                continue
        if text == 'rpc-error':
            print(json.dumps({'jsonrpc':'2.0','id':request['id'],'error':{'code':-32603,'message':'upstream error'}}), flush=True)
            continue
        if text.startswith('fail'):
            emit({'event':'status','sessionId':'source','status':'running'})
            emit({'event':'turnFailed','sessionId':'source','turnId':turn,'message':'model not found'})
            if text == 'fail-hung':
                continue
        elif text == 'recover':
            emit({'event':'turnFailed','sessionId':'unrelated','turnId':turn,'message':'other session'})
            emit({'event':'turnFailed','sessionId':'source','turnId':'previous','message':'stale turn'})
        result = {'stopReason':'end_turn'}
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
"#;

async fn load(
    runtime: &AcpRuntime,
    dir: &Path,
    model: &str,
    resume: Option<&str>,
) -> StartupProcess {
    let script = dir.join("fixture.py");
    std::fs::write(&script, FIXTURE).unwrap();
    let mut def = runtime.agent_def(None).unwrap();
    def.base_command = "python3".into();
    def.server_command = shell_words::join(["python3", script.to_str().unwrap()]);
    let (key, live) = runtime
        .spawn_session(
            &def,
            dir.to_str().unwrap(),
            ProductSessionPolicy::default(),
            resume,
            None,
            Some(model),
        )
        .await
        .unwrap();
    assert_eq!(key, format!("deepseek::{}", resume.unwrap_or("source")));
    let cleanup = StartupProcess(Some(live.process.clone()));
    runtime.inner.sessions.lock().await.insert(key, live);
    cleanup
}

async fn prompt(
    runtime: &AcpRuntime,
    text: &str,
    model: &str,
) -> Result<Vec<ThreadHistoryItemDto>> {
    let input = StartTurnInput {
        provider_session_id: "deepseek::source".into(),
        prompt: text.into(),
        model: Some(model.into()),
        reasoning_effort: None,
        sandbox_mode: None,
        collaboration_mode: None,
        approval_mode: None,
        performance_mode: None,
        thread_id: "fixture".into(),
        turn_id: text.into(),
        hidden: false,
        images: vec![],
        title: None,
        context_delivered: false,
    };
    timeout(
        Duration::from_secs(5),
        runtime.start_turn(input, EventBus::new(), CancellationToken::new()),
    )
    .await
    .expect("DSH turn never settled")
}

#[tokio::test]
async fn run_mode_requires_the_session_projection_not_just_a_successful_reply() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let _process = load(&runtime, dir.path(), GOOD, None).await;
    let select = |mode: &str| {
        runtime.harness_action(
            "deepseek::source",
            json!({"kind":"selectRunMode","id":mode}),
        )
    };
    assert!(select("ignored")
        .await
        .unwrap_err()
        .to_string()
        .contains("did not confirm"));
    assert!(!dir.path().join("submitted").exists());
    let reply = select("plugin:notes").await.unwrap();
    assert_eq!(
        reply["harness"]["session"]["projections"]["agentPreset"],
        "plugin:notes"
    );
}

#[tokio::test]
async fn large_tool_image_keeps_the_reply_and_the_next_turn_on_the_same_session() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let first = load(&runtime, dir.path(), GOOD, None).await;
    let items = prompt(&runtime, "large-tool", GOOD).await.unwrap();
    let capture = items.iter().find(|item| item.id == "capture").unwrap();
    assert_eq!(capture.status.as_deref(), Some("completed"));
    let detail = capture.detail_text.as_deref().unwrap();
    assert!(detail.contains("saved capture") && detail.contains("image/png"));
    assert!(items.iter().any(|item| item.text == "finished capture"));
    assert!(first.0.as_ref().unwrap().connection_open().await);
    prompt(&runtime, "recover", GOOD).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("submitted")).unwrap(),
        format!("{GOOD} large-tool\n{GOOD} recover\n")
    );
}

#[tokio::test]
async fn terminal_failure_releases_a_stranded_prompt_and_resume_never_replays_it() {
    for text in ["fail-hung", "fail-end-turn", "rpc-error"] {
        let dir = tempfile::tempdir().unwrap();
        let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
        let first = load(&runtime, dir.path(), BAD, None).await;
        let error = prompt(&runtime, text, BAD).await.unwrap_err();
        assert!(!error.is::<crate::actor::ExecutionUncertain>());
        let detail = if text == "rpc-error" {
            "upstream error"
        } else {
            "model not found"
        };
        assert!(error.to_string().contains(detail), "{error:#}");
        assert!(!runtime.session_loaded("deepseek::source"));
        let process = first.0.as_ref().unwrap();
        assert!(process.exited().await.unwrap());
        assert_eq!(process.pending_request_count().await, 0);
        let _next = load(&runtime, dir.path(), GOOD, Some("source")).await;
        prompt(&runtime, "recover", GOOD).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("submitted")).unwrap(),
            format!("{BAD} {text}\n{GOOD} recover\n")
        );
    }
}

#[tokio::test]
async fn unconfirmed_model_switch_never_sends_the_prompt_to_the_old_route() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let _cleanup = load(&runtime, dir.path(), BAD, None).await;
    let error = prompt(&runtime, "recover", GOOD).await.unwrap_err();
    assert!(error.to_string().contains("model"));
    assert!(!dir.path().join("submitted").exists());
    assert!(!runtime.session_loaded("deepseek::source"));
}

#[tokio::test]
async fn resumed_dsh_with_background_work_is_not_confirmed_idle() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let _busy = load(&runtime, dir.path(), GOOD, Some("busy")).await;
    let _idle = load(&runtime, dir.path(), GOOD, Some("idle")).await;
    assert_eq!(
        runtime.execution_state("deepseek::busy").await,
        crate::actor::ExecutionState::Unknown
    );
    assert_eq!(
        runtime.execution_state("deepseek::idle").await,
        crate::actor::ExecutionState::Idle
    );
}

#[tokio::test]
async fn disconnected_bridge_prevents_reuse_even_with_open_stdio() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let first = load(&runtime, dir.path(), GOOD, None).await;
    prompt(&runtime, "disconnect", GOOD).await.unwrap();
    assert!(!runtime.session_loaded("deepseek::source"));
    assert!(first.0.as_ref().unwrap().exited().await.unwrap());
    assert_eq!(
        runtime.execution_state("deepseek::source").await,
        crate::actor::ExecutionState::Unknown
    );
}

#[tokio::test]
async fn disconnected_bridge_without_acp_result_is_uncertain_and_never_retried() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let first = load(&runtime, dir.path(), GOOD, None).await;
    let error = prompt(&runtime, "disconnect-hung", GOOD).await.unwrap_err();
    assert!(error.is::<crate::actor::ExecutionUncertain>(), "{error:#}");
    assert!(first.0.as_ref().unwrap().exited().await.unwrap());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("submitted")).unwrap(),
        format!("{GOOD} disconnect-hung\n")
    );
}

#[tokio::test]
async fn failed_session_does_not_stop_a_shared_process() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AcpRuntime::bound(Provider::Acp, "deepseek", 5000);
    let first = load(&runtime, dir.path(), BAD, None).await;
    let _other = load(&runtime, dir.path(), GOOD, Some("sibling")).await;
    let mut sessions = runtime.inner.sessions.lock().await;
    let bridge = sessions["deepseek::source"].dsh.clone();
    let sibling = sessions.get_mut("deepseek::sibling").unwrap();
    sibling.dsh = bridge;
    sibling.process = first.0.as_ref().unwrap().clone();
    sibling.active = Some(ActiveTurn {
        thread_id: "other".into(),
        turn_id: "busy".into(),
        bus: EventBus::new(),
        cancel: CancellationToken::new(),
        background_owned: false,
        pending_prompts: 0,
        prompt_settled: false,
        continuations: mpsc::unbounded_channel().0,
    });
    drop(sessions);
    let error = prompt(&runtime, "rpc-error", BAD).await.unwrap_err();
    assert!(error.to_string().contains("upstream error"));
    assert!(!runtime.session_loaded("deepseek::source"));
    assert!(runtime.session_loaded("deepseek::sibling"));
    assert!(first.0.as_ref().unwrap().connection_open().await);
}
