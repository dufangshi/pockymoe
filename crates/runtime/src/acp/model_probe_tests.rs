use super::*;

#[tokio::test]
async fn codex_switch_refreshes_adapter_catalog_before_config_validation() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("agent.py");
    std::fs::write(&script, r#"
import json, sys, os, socket, threading
def control():
    config = json.loads(os.environ['POCKYMOE_APP_SERVER_BRIDGE'])
    host, port = config['address'].rsplit(':', 1)
    connection = socket.create_connection((host, int(port)))
    stream = connection.makefile('rw')
    stream.write(config['token'] + '\n'); stream.flush()
    for line in stream:
        request = json.loads(line)
        stream.write(json.dumps({'id':request['id'],'result':{}}) + '\n'); stream.flush()
threading.Thread(target=control, daemon=True).start()
refreshed = False
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    method = request['method']
    if method == 'initialize': result = {'protocolVersion': 1, 'agentCapabilities': {}}
    elif method == 'session/new': result = {'sessionId':'fixture'}
    elif method == 'session/set_model':
        refreshed = True
        result = {}
    elif method == 'session/set_config_option' and refreshed:
        result = {'configOptions':[{'id':'model','category':'model','currentValue':request['params']['value'],'options':[]}]}
    else:
        print(json.dumps({'id':request['id'],'error':{'code':-32602,'message':'model missing from stale catalog'}}), flush=True)
        continue
    print(json.dumps({'id':request['id'],'result':result}), flush=True)
"#).unwrap();
    let command = shell_words::join([
        which::which("python3").unwrap().to_str().unwrap(),
        script.to_str().unwrap(),
    ]);
    let def = AcpAgentDef {
        id: "codex".into(),
        display_name: "Fixture".into(),
        description: String::new(),
        transport: "native".into(),
        base_command: command.clone(),
        server_command: command,
        install_command: None,
        model_list_command: None,
        sign_in_command: None,
    };
    let runtime = AcpRuntime::bound(Provider::Codex, "codex", 5_000);
    let (_, mut live) = runtime
        .spawn_session(
            &def,
            dir.path().to_str().unwrap(),
            ProductSessionPolicy::default(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    let _cleanup = StartupProcess(Some(live.process.clone()));
    AcpRuntime::apply_setting_op(
        &live.process.clone(),
        &mut live,
        SessionSettingOp::SetConfig {
            config_id: "model".into(),
            value: "gpt-6.2-sol".into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(live.model.as_deref(), Some("gpt-6.2-sol"));
    live.process.shutdown().await.unwrap();
}

/// An agent without an account: initialize succeeds, session/new answers
/// ACP's auth_required (as `agy acp` 1.5.18 and other agents do).
#[tokio::test]
async fn an_unsigned_agent_reports_sign_in_required_instead_of_a_raw_rpc_error() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("agent.py");
    std::fs::write(&script, r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    if request['method'] == 'initialize':
        result = {'protocolVersion': 1, 'agentInfo': {'name': 'Fixture Agent', 'version': '1.0.0'},
                  'agentCapabilities': {'loadSession': True, 'promptCapabilities': {'image': True}},
                  'authMethods': [{'id': 'oauth-personal', 'name': 'Log in'}]}
        print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    else:
        print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'error': {'code': -32000, 'message': 'Authentication required'}}), flush=True)
"#).unwrap();
    let command = shell_words::join([
        which::which("python3").unwrap().to_str().unwrap(),
        script.to_str().unwrap(),
    ]);
    let def = AcpAgentDef {
        id: "copilot".into(),
        display_name: "GitHub Copilot CLI".into(),
        description: String::new(),
        transport: "native".into(),
        base_command: command.clone(),
        server_command: command,
        install_command: None,
        model_list_command: None,
        sign_in_command: Some("copilot login --device-code".into()),
    };
    let runtime = AcpRuntime::bound(Provider::Acp, "copilot", 5_000);
    let error = runtime
        .spawn_session(
            &def,
            dir.path().to_str().unwrap(),
            ProductSessionPolicy::default(),
            None,
            None,
            None,
        )
        .await
        .err()
        .unwrap()
        .to_string();
    assert_eq!(
        error,
        "Sign-in required: GitHub Copilot CLI is not signed in. To use it, run \
         `copilot login --device-code` in a terminal on this machine, then try again."
    );
    // Settings and the agent list read it as a sign-in, not a failure.
    use crate::actor::AgentRuntime;
    assert_eq!(runtime.sign_in_error("copilot"), Some(error));
    assert_eq!(runtime.sign_in_error("claude"), None);
}

#[tokio::test]
async fn antigravity_file_storage_env_reaches_acp_session_and_detects_ignored_env() {
    use crate::actor::AgentRuntime;
    use crate::antigravity_auth::{AntigravityAuthState, FORCE_FILE_STORAGE_ENV};

    let dir = tempfile::tempdir().unwrap();
    let env_log = dir.path().join("env.log");
    let script = dir.path().join("fake_agy.py");
    std::fs::write(
        &script,
        format!(
            r#"
import json, os, sys
with open({env_log:?}, 'a') as fh:
    fh.write((os.environ.get({env_key:?}) or 'UNSET') + '\n')
if len(sys.argv) > 1 and sys.argv[1] == 'models':
    print('* gemini-4-neon-high')
    sys.exit(0)
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request: continue
    if request['method'] == 'initialize':
        result = {{'protocolVersion': 1, 'agentInfo': {{'name': 'Antigravity', 'version': '1.5.21'}},
                  'agentCapabilities': {{'loadSession': True}}}}
    elif request['method'] == 'session/new':
        result = {{'sessionId': 'agy-session-1'}}
    else:
        result = {{}}
    print(json.dumps({{'jsonrpc': '2.0', 'id': request['id'], 'result': result}}), flush=True)
"#,
            env_log = env_log.to_str().unwrap(),
            env_key = FORCE_FILE_STORAGE_ENV
        ),
    )
    .unwrap();
    let py = which::which("python3").unwrap();
    let command = shell_words::join([py.to_str().unwrap(), script.to_str().unwrap()]);
    let models_command =
        shell_words::join([py.to_str().unwrap(), script.to_str().unwrap(), "models"]);
    let def = AcpAgentDef {
        id: "antigravity".into(),
        display_name: "Google Antigravity".into(),
        description: String::new(),
        transport: "native".into(),
        base_command: command.clone(),
        server_command: command,
        install_command: None,
        model_list_command: Some(models_command),
        sign_in_command: Some("agy acp --login".into()),
    };

    let db = crate::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
    let auth =
        Arc::new(AntigravityAuthState::new(&db).with_home_override(dir.path().to_path_buf()));
    let runtime = AcpRuntime::bound(Provider::Acp, "antigravity", 5_000);
    runtime.configure_antigravity_auth(auth.clone());

    // Off by default: env var is not added for Antigravity or any other harness.
    assert!(!runtime
        .launch_environment(&def)
        .iter()
        .any(|(k, _)| *k == FORCE_FILE_STORAGE_ENV));
    let (_, live_off) = runtime
        .spawn_session(
            &def,
            dir.path().to_str().unwrap(),
            ProductSessionPolicy::default(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    live_off.process.shutdown().await.unwrap();
    assert!(!auth.env_var_ignored());

    // Turn on file storage: ACP spawn and model-list command both receive the env var.
    auth.set_enabled(&db, true).unwrap();
    assert!(runtime
        .launch_environment(&def)
        .iter()
        .any(|(k, v)| *k == FORCE_FILE_STORAGE_ENV && v == "true"));
    let models = list_command_models(&def, &runtime.launch_environment(&def));
    assert_eq!(models.len(), 1);

    // Spawn succeeds while file is absent -> env_var_ignored is flagged.
    let (_, live_on) = runtime
        .spawn_session(
            &def,
            dir.path().to_str().unwrap(),
            ProductSessionPolicy::default(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    live_on.process.shutdown().await.unwrap();
    assert!(auth.env_var_ignored());

    // Once the token file exists, a subsequent spawn clears env_var_ignored.
    let token = auth.token_file_path();
    std::fs::create_dir_all(token.parent().unwrap()).unwrap();
    std::fs::write(&token, r#"{"refresh_token":"placeholder"}"#).unwrap();
    let (_, live_file) = runtime
        .spawn_session(
            &def,
            dir.path().to_str().unwrap(),
            ProductSessionPolicy::default(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    live_file.process.shutdown().await.unwrap();
    assert!(!auth.env_var_ignored());

    let observed: Vec<String> = std::fs::read_to_string(&env_log)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(observed, vec!["UNSET", "true", "true", "true"]);
}
