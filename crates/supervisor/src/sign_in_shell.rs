//! Sign in to a harness from the Web: a terminal on this device that runs the
//! harness's catalog sign-in command (`codex login --device-auth`). The reader
//! completes the flow there; when the command ends, or the window closes and
//! terminates it, the harness is checked again. The VS Code tunnel signs in
//! the same way (`agentId: "vscode-tunnel"` with a `provider`, docs/vscode.md),
//! and so does the GitHub CLI (`agentId: "github-cli"`, docs/source-control.md).
use axum::{extract::State, http::StatusCode, Json};
use pockymoe_runtime::acp::AcpAgentDef;
use pockymoe_runtime::profiles::launch::LaunchProfile;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::http::{err, map_err, ApiErr, AppState};

/// Only a harness id and a size: the command comes from the catalog, never
/// from the client.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SignInShellBody {
    agent_id: String,
    /// The VS Code tunnel's account: `github` or `microsoft`.
    provider: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
}

/// `POST /api/shells/sign-in`. Owner only: `/api/shells/*` is a terminal route
/// (`access::terminal_route`), which no share or grant reaches, and a scoped
/// agent interface (Treer) never reaches it either.
pub(crate) async fn create(
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    Json(body): Json<SignInShellBody>,
) -> Result<Json<Value>, ApiErr> {
    if scope.is_some() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "A scoped agent interface cannot open a sign-in terminal.",
        ));
    }
    // The same rule as `capabilities.terminal` in the runtime config.
    if !cfg!(unix) {
        return Err(err(
            StatusCode::NOT_IMPLEMENTED,
            "terminal_unavailable",
            "This device has no Web terminal.",
        ));
    }
    if body.agent_id == pockymoe_runtime::vscode_tunnel::JOB {
        return start_vscode_tunnel(&state, body.provider.as_deref(), body.cols, body.rows)
            .map(Json);
    }
    if body.provider.is_some() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Only the VS Code tunnel signs in with a provider.",
        ));
    }
    if body.agent_id == pockymoe_runtime::source_control::git_state::GITHUB_CLI {
        return start_github_cli(&state, None, body.cols, body.rows).map(Json);
    }
    let def = pockymoe_runtime::acp::builtin_agents(state.config.acp_command.as_deref())
        .into_iter()
        .find(|def| def.id == body.agent_id)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "not_found", "Unknown harness."))?;
    start(&state, &def, body.cols, body.rows).map(Json)
}

/// The VS Code tunnel's device-code sign-in: `code tunnel user login
/// --provider <github|microsoft>` with the tunnel's own CLI data directory.
/// When it ends, the device checks the sign-in and starts a tunnel the owner
/// had turned on.
pub(crate) fn start_vscode_tunnel(
    state: &AppState,
    provider: Option<&str>,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<Value, ApiErr> {
    use pockymoe_runtime::vscode_tunnel;
    let provider = provider.and_then(vscode_tunnel::provider).ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Choose GitHub or Microsoft.",
        )
    })?;
    let (program, args) = vscode_tunnel::sign_in_program(state, provider)
        .map_err(|error| err(StatusCode::CONFLICT, "not_installed", format!("{error:#}")))?;
    let (cols, rows) = size(cols, rows)?;
    // What the window names: the CLI's own words, without the data directory.
    let command = format!("code {}", args[..5].join(" "));
    let runtime = tokio::runtime::Handle::current();
    let checker = state.clone();
    let on_exit = Box::new(move |_| {
        vscode_tunnel::begin_sign_in_check(&checker);
        runtime.spawn(vscode_tunnel::after_sign_in(checker));
    });
    let home = pockymoe_runtime::config::home_dir();
    let (_, shell) = crate::shells::hub()
        .create_sign_in(
            crate::shells::ShellProgram {
                program,
                args,
                env: vec![],
                env_remove: vec![],
                sign_in: vscode_tunnel::JOB.into(),
                profile: None,
                full_env: None,
            },
            &home.to_string_lossy(),
            cols,
            rows,
            on_exit,
        )
        .map_err(map_err)?;
    Ok(json!({
        "agentId": vscode_tunnel::JOB,
        "command": command,
        "shell": shell,
    }))
}

/// The GitHub CLI's device-code sign-in, `gh auth login --web --git-protocol
/// https`, in the git-state HOME (`GitTools`): the owner's, or for `profile`
/// the profile's, where gh also gets `--insecure-storage` so the token lands
/// in the profile's `hosts.yml`, never the shared OS keyring. gh prints the
/// one-time code and URL in the terminal and then configures itself as git's
/// HTTPS credential helper. When it ends, `gh auth status` decides the
/// `github-cli` job (`github-cli@<pid>` for a profile).
pub(crate) fn start_github_cli(
    state: &AppState,
    profile: Option<LaunchProfile>,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<Value, ApiErr> {
    use pockymoe_runtime::source_control::git_state::{
        github_cli_sign_in_result, GitHome, GithubCliSnapshot, GH_ENVIRONMENT, GITHUB_CLI,
        GITHUB_CLI_SIGN_IN_ARGS,
    };
    let tools = state.git_tools_for(match &profile {
        Some(profile) => GitHome::Profile(profile),
        None => GitHome::Owner,
    });
    let program = tools.gh_program().ok_or_else(|| {
        err(
            StatusCode::CONFLICT,
            "not_installed",
            "The GitHub CLI (gh) is not installed on this device.",
        )
    })?;
    let (cols, rows) = size(cols, rows)?;
    let mut args = GITHUB_CLI_SIGN_IN_ARGS.map(String::from).to_vec();
    let full_env = match &profile {
        Some(profile) => {
            args.push("--insecure-storage".into());
            Some(profile_environment(profile, None, tools.env())?)
        }
        None => None,
    };
    let job = pockymoe_runtime::management::sign_in_job_key(GITHUB_CLI, profile.as_ref());
    let runtime = tokio::runtime::Handle::current();
    // What gh had before, so an abandoned login is not taken for a new one:
    // the hosts file's time now, its working accounts in the background.
    let snapshot = GithubCliSnapshot::written_now(&tools);
    let snapshot_tools = tools.clone();
    let before = runtime.spawn(async move { snapshot.with_accounts(&snapshot_tools).await });
    let checker = state.clone();
    let check_tools = tools.clone();
    let profile_user = profile.as_ref().map(|p| p.user_id.clone());
    let on_exit = Box::new(move |_| {
        // A profile deleted or disabled meanwhile is not checked.
        if profile_user
            .as_deref()
            .is_some_and(|user| !checker.profile_live(user).unwrap_or(false))
        {
            return;
        }
        let running = json!({"state":"running","action":"signIn"});
        checker
            .management_jobs
            .lock()
            .unwrap()
            .insert(job.clone(), running);
        runtime.spawn(async move {
            let before = before.await.unwrap_or_default();
            let value = github_cli_sign_in_result(&check_tools, &before).await;
            checker.management_jobs.lock().unwrap().insert(job, value);
        });
    });
    let command = format!("gh {}", args.join(" "));
    let (_, shell) = crate::shells::hub()
        .create_sign_in(
            crate::shells::ShellProgram {
                program: program.to_string_lossy().into_owned(),
                args,
                env: if full_env.is_some() {
                    Vec::new()
                } else {
                    tools.env()
                },
                env_remove: if full_env.is_some() {
                    Vec::new()
                } else {
                    GH_ENVIRONMENT.map(String::from).to_vec()
                },
                sign_in: GITHUB_CLI.into(),
                profile: profile.as_ref().map(|p| p.user_id.clone()),
                full_env,
            },
            &tools.home.to_string_lossy(),
            cols,
            rows,
            on_exit,
        )
        .map_err(map_err)?;
    Ok(json!({
        "agentId": GITHUB_CLI,
        "command": command,
        "shell": shell,
    }))
}

/// A profile sign-in terminal's whole environment: the profile launch
/// environment of `harness` (an allowlist of the Supervisor's, the profile's
/// homes, no keyring, none of the owner's credentials), PATH with the managed
/// installs and the profile's `ssh` first, then `added`.
fn profile_environment(
    profile: &LaunchProfile,
    harness: Option<&str>,
    added: Vec<(String, String)>,
) -> Result<Vec<(String, String)>, ApiErr> {
    pockymoe_runtime::profiles::launch::prepare(profile, harness).map_err(|error| {
        err(
            StatusCode::CONFLICT,
            "profile_unavailable",
            format!("{error:#}"),
        )
    })?;
    let env = pockymoe_runtime::profiles::launch::launch(profile, harness);
    let path = pockymoe_runtime::acp::child_path()
        .to_string_lossy()
        .into_owned();
    let added = std::iter::once(("PATH".to_string(), path)).chain(added);
    // E's launch path: the allowlist without the hub's own identity or
    // workload proxy, then the profile's variables and `added`.
    Ok(env.env_map(added).into_iter().collect())
}

/// `POST /api/profile/sign-in`: a person's sign-in terminal in their own
/// profile (docs/device-profiles.md#sign-in-terminal). The exception to "no
/// terminal for recipients": only a catalog login command that exits
/// (`management::PROFILE_SIGN_INS`) or the GitHub CLI's, never a shell, never
/// Gemini (its sign-in is the interactive agent itself) or the VS Code tunnel,
/// run with the profile's launch environment in the profile's home. It
/// replaces only an open sign-in of the same harness in the same profile.
pub(crate) fn start_profile(
    state: &AppState,
    profile: LaunchProfile,
    agent_id: &str,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<Value, ApiErr> {
    if !cfg!(unix) {
        return Err(err(
            StatusCode::NOT_IMPLEMENTED,
            "terminal_unavailable",
            "This device has no Web terminal.",
        ));
    }
    if agent_id == pockymoe_runtime::source_control::git_state::GITHUB_CLI {
        return start_github_cli(state, Some(profile), cols, rows);
    }
    let unsupported = || {
        err(
            StatusCode::FORBIDDEN,
            "profile_sign_in_unsupported",
            "This sign-in is not available in a personal profile: only a harness login that ends by itself runs here, never an interactive agent or a shell.",
        )
    };
    if !pockymoe_runtime::management::PROFILE_SIGN_INS.contains(&agent_id) {
        return Err(unsupported());
    }
    let def = pockymoe_runtime::acp::builtin_agents(state.config.acp_command.as_deref())
        .into_iter()
        .find(|def| def.id == agent_id)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "not_found", "Unknown harness."))?;
    let (program, args, switches) = pockymoe_runtime::management::profile_sign_in_program(&def)
        .map_err(|error| {
            err(
                StatusCode::CONFLICT,
                "harness_unavailable",
                format!("{error:#}"),
            )
        })?
        .ok_or_else(unsupported)?;
    let (cols, rows) = size(cols, rows)?;
    let full_env = profile_environment(&profile, Some(&def.id), switches)?;
    let runtime = tokio::runtime::Handle::current();
    let checker = state.clone();
    let id = def.id.clone();
    let checked = profile.clone();
    let job = pockymoe_runtime::management::sign_in_job_key(&id, Some(&profile));
    let on_exit = Box::new(move |_| {
        // A profile deleted or disabled meanwhile is not checked.
        if !checker.profile_live(&checked.user_id).unwrap_or(false) {
            return;
        }
        // Recorded before the window hears of the exit.
        checker
            .management_jobs
            .lock()
            .unwrap()
            .insert(job, json!({"state":"running","action":"signIn"}));
        runtime.spawn(async move {
            pockymoe_runtime::management::check_profile_sign_in(&checker, &id, checked).await;
        });
    });
    let (_, shell) = crate::shells::hub()
        .create_sign_in(
            crate::shells::ShellProgram {
                program,
                args,
                env: Vec::new(),
                env_remove: Vec::new(),
                sign_in: def.id.clone(),
                profile: Some(profile.user_id.clone()),
                full_env: Some(full_env),
            },
            &profile.home.to_string_lossy(),
            cols,
            rows,
            on_exit,
        )
        .map_err(map_err)?;
    Ok(json!({
        "agentId": def.id,
        "command": def.sign_in_command,
        "shell": shell,
    }))
}

fn size(cols: Option<u16>, rows: Option<u16>) -> Result<(u16, u16), ApiErr> {
    let cols = cols.unwrap_or(80);
    let rows = rows.unwrap_or(24);
    if cols == 0 || rows == 0 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Shell rows and columns must be positive.",
        ));
    }
    Ok((cols, rows))
}

/// Start `def`'s sign-in terminal with the program its ACP launch would
/// resolve and the environment that launch would add.
pub(crate) fn start(
    state: &AppState,
    def: &AcpAgentDef,
    cols: Option<u16>,
    rows: Option<u16>,
) -> Result<Value, ApiErr> {
    let (program, args, env) = pockymoe_runtime::management::sign_in_program_for(state, def)
        .map_err(|error| {
            err(
                StatusCode::CONFLICT,
                "harness_unavailable",
                format!("{error:#}"),
            )
        })?
        .ok_or_else(|| {
            err(
                StatusCode::BAD_REQUEST,
                "no_sign_in_command",
                format!("{} has no sign-in command.", def.display_name),
            )
        })?;
    let (cols, rows) = size(cols, rows)?;
    let runtime = tokio::runtime::Handle::current();
    let checker = state.clone();
    let id = def.id.clone();
    let on_exit = Box::new(move |exit_code| {
        // Recorded before the window hears of the exit, so it never reads
        // the result of an earlier check.
        pockymoe_runtime::management::begin_sign_in_check(&checker, &id);
        runtime.spawn(async move {
            pockymoe_runtime::management::check_sign_in(&checker, &id, exit_code).await;
        });
    });
    let home = pockymoe_runtime::config::home_dir();
    let (_, shell) = crate::shells::hub()
        .create_sign_in(
            crate::shells::ShellProgram {
                program,
                args,
                env,
                env_remove: vec![],
                sign_in: def.id.clone(),
                profile: None,
                full_env: None,
            },
            &home.to_string_lossy(),
            cols,
            rows,
            on_exit,
        )
        .map_err(map_err)?;
    Ok(json!({
        "agentId": def.id,
        "command": def.sign_in_command,
        "shell": shell,
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use std::time::{Duration, Instant};
    use tower::ServiceExt;

    async fn post(state: &AppState, body: Value) -> (StatusCode, Value) {
        let token = crate::auth::login(&state.config, "admin", "secret123")
            .unwrap()
            .0;
        let response = crate::router(state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/shells/sign-in")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[tokio::test]
    async fn refuses_an_unknown_harness_a_harness_without_a_command_and_a_command_line() {
        let (_dir, original) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let mut config = original.config.clone();
        drop(original);
        config.acp_command = Some("/bin/cat".into());
        config.database_url = _dir.path().join("sign-in.sqlite");
        let db = pockymoe_runtime::Database::open(&config.database_url).unwrap();
        let state = std::sync::Arc::new(pockymoe_runtime::Supervisor::new(config, db, vec![]));

        let (status, body) = post(&state, json!({"agentId": "no-such-harness"})).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        // The custom ACP agent and DeepSeek Harness have no checked sign-in command.
        for agent in ["custom", "deepseek"] {
            let (status, body) = post(&state, json!({"agentId": agent})).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{agent}: {body}");
            assert_eq!(body["code"], "no_sign_in_command", "{body}");
        }
        // A client cannot name the command.
        let (status, _) = post(
            &state,
            json!({"agentId": "codex", "command": "/bin/sh -c 'touch /tmp/x'"}),
        )
        .await;
        assert!(status.is_client_error(), "{status}");
    }

    #[test]
    fn the_route_is_a_terminal_route_no_share_or_grant_reaches() {
        use pockymoe_protocol::access;
        assert!(access::terminal_route("/api/shells/sign-in"));
        let mut shared = access::owner_access();
        shared.kind = "shared";
        shared.scope = "device".into();
        assert!(!access::access_allows(
            &shared,
            "POST",
            "/api/shells/sign-in"
        ));
        assert!(access::access_allows(
            &access::owner_access(),
            "POST",
            "/api/shells/sign-in"
        ));
    }

    fn wait<T>(mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(value) = probe() {
                return value;
            }
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn runs_the_catalog_command_in_a_pty_and_checks_the_harness_when_it_ends() {
        let _hub = crate::shells::SIGN_IN_TESTS.lock().await;
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let script = _dir.path().join("fake-login");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf 'login-args:%s|%s tty:%s term:%s\\n' \"$1\" \"$2\" \"$(test -t 0 && echo yes)\" \"$TERM\"\nread code\nprintf 'code:%s\\n' \"$code\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        let program = script.to_string_lossy().into_owned();
        let def = AcpAgentDef {
            id: "codex".into(),
            display_name: "OpenAI Codex".into(),
            description: String::new(),
            transport: "adapter".into(),
            base_command: program.clone(),
            server_command: "codex-acp".into(),
            install_command: None,
            model_list_command: None,
            sign_in_command: Some(format!("{program} login --device-auth")),
        };
        let started = start(&state, &def, Some(100), Some(30)).ok().unwrap();
        assert_eq!(started["agentId"], "codex");
        let shell = &started["shell"];
        assert_eq!(shell["signIn"], "codex");
        assert_eq!(shell["threadId"], "", "belongs to no thread");
        let id = shell["id"].as_str().unwrap().to_string();
        let hub = crate::shells::hub();
        let output = wait(|| {
            let (replay, _) = hub.replay(&id).ok()?;
            replay.contains("term:").then_some(replay)
        });
        assert!(
            output.contains("login-args:login|--device-auth tty:yes term:xterm-256color"),
            "{output:?}"
        );
        hub.write(&id, "ABCD-1234\r").unwrap();
        // The command ends by itself: the entry goes and the harness is checked.
        wait(|| hub.get(&id).is_err().then_some(()));
        let job = wait(|| {
            let job = state
                .management_jobs
                .lock()
                .unwrap()
                .get("codex")
                .cloned()?;
            (job["state"] != "running").then_some(job)
        });
        assert_eq!(job["action"], "signIn", "{job}");
        // The fake Codex runtime answers the model probe: signed in.
        assert_eq!(job["state"], "completed", "{job}");
        assert_eq!(job["signedIn"], true, "{job}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_vscode_tunnel_signs_in_with_a_device_code_in_its_own_data_dir() {
        use pockymoe_runtime::vscode_tunnel;
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        // Not installed yet; and only GitHub or Microsoft.
        let (status, body) = post(
            &state,
            json!({"agentId": "vscode-tunnel", "provider": "github"}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "not_installed");
        let (status, _) = post(
            &state,
            json!({"agentId": "vscode-tunnel", "provider": "gitlab"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = post(&state, json!({"agentId": "vscode-tunnel"})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // A harness takes no provider.
        let (status, _) = post(&state, json!({"agentId": "codex", "provider": "github"})).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let paths = vscode_tunnel::Paths::for_supervisor(&state);
        let marker = paths.root.join("signed-in");
        std::fs::create_dir_all(paths.executable().parent().unwrap()).unwrap();
        std::fs::write(
            paths.executable(),
            format!(
                "#!/bin/sh\nif [ \"$2 $3\" = \"user show\" ]; then [ -f {m} ] && echo 'Logged in with provider github' && exit 0; exit 1; fi\nprintf 'login:%s\\n' \"$*\"\nread code\ntouch {m}\n",
                m = marker.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            paths.executable(),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(
            paths.root.join("state.json"),
            serde_json::to_vec(&vscode_tunnel::Stored {
                license_accepted_at: Some("2026-11-29T00:00:00Z".into()),
                installed: Some(vscode_tunnel::Installed {
                    version: "1.148.0".into(),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .unwrap(),
        )
        .unwrap();

        let (status, started) = post(
            &state,
            json!({"agentId": "vscode-tunnel", "provider": "microsoft"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{started}");
        assert_eq!(
            started["command"],
            "code tunnel user login --provider microsoft"
        );
        assert_eq!(started["shell"]["signIn"], "vscode-tunnel");
        let id = started["shell"]["id"].as_str().unwrap().to_string();
        let hub = crate::shells::hub();
        let output = wait(|| {
            let (replay, _) = hub.replay(&id).ok()?;
            replay.contains("login:").then_some(replay)
        });
        assert!(
            output.contains(&format!(
                "login:tunnel user login --provider microsoft --cli-data-dir {}",
                paths.cli_data().display()
            )),
            "{output:?}"
        );
        hub.write(&id, "done\r").unwrap();
        let job = wait(|| {
            let job = state
                .management_jobs
                .lock()
                .unwrap()
                .get("vscode-tunnel")
                .cloned()?;
            (job["state"] != "running").then_some(job)
        });
        assert_eq!(job["action"], "signIn", "{job}");
        assert_eq!(job["signedIn"], true, "{job}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_github_cli_signs_in_with_gh_auth_login_in_the_git_home() {
        let _hub = crate::shells::SIGN_IN_TESTS.lock().await;
        use pockymoe_runtime::source_control::git_state::GitTools;
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let home = _dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        // Not installed: refused before a terminal opens.
        state.set_git_tools(GitTools::new(home.clone(), "/nonexistent/gh"));
        let (status, body) = post(&state, json!({"agentId": "github-cli"})).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["code"], "not_installed");
        // No provider, and no command line from the client.
        let (status, _) = post(
            &state,
            json!({"agentId": "github-cli", "provider": "github"}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let gh = _dir.path().join("gh");
        std::fs::write(
            &gh,
            "#!/bin/sh\nif [ \"$1 $2\" = \"auth status\" ]; then\n  if [ -f \"$HOME/ok\" ]; then echo '{\"hosts\":{\"github.com\":[{\"state\":\"success\",\"login\":\"octo\"}]}}'; else echo '{\"hosts\":{}}'; fi; exit 0\nfi\nprintf 'gh:%s home:%s\\n' \"$*\" \"$HOME\"\nread code\ntouch \"$HOME/ok\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        state.set_git_tools(GitTools::new(home.clone(), gh.to_string_lossy()));
        let (status, started) = post(&state, json!({"agentId": "github-cli"})).await;
        assert_eq!(status, StatusCode::OK, "{started}");
        assert_eq!(
            started["command"],
            "gh auth login --web --git-protocol https"
        );
        assert_eq!(started["shell"]["signIn"], "github-cli");
        let id = started["shell"]["id"].as_str().unwrap().to_string();
        let hub = crate::shells::hub();
        let output = wait(|| {
            let (replay, _) = hub.replay(&id).ok()?;
            replay.contains("gh:").then_some(replay)
        });
        assert!(
            output.contains(&format!(
                "gh:auth login --web --git-protocol https home:{}",
                home.display()
            )),
            "{output:?}"
        );
        hub.write(&id, "done\r").unwrap();
        let job = wait(|| {
            let job = state
                .management_jobs
                .lock()
                .unwrap()
                .get("github-cli")
                .cloned()?;
            (job["state"] != "running").then_some(job)
        });
        assert_eq!(job["action"], "signIn", "{job}");
        assert_eq!(job["signedIn"], true, "{job}");

        // Already signed in, then a login abandoned by closing the window:
        // not a success, and it says the earlier account stays.
        let (status, started) = post(&state, json!({"agentId": "github-cli"})).await;
        assert_eq!(status, StatusCode::OK, "{started}");
        let id = started["shell"]["id"].as_str().unwrap().to_string();
        wait(|| {
            let (replay, _) = hub.replay(&id).ok()?;
            replay.contains("gh:").then_some(())
        });
        // Let the snapshot of the earlier account finish first.
        std::thread::sleep(Duration::from_millis(300));
        hub.terminate(&id).unwrap();
        let job = wait(|| {
            let job = state
                .management_jobs
                .lock()
                .unwrap()
                .get("github-cli")
                .cloned()?;
            (job["state"] != "running" && job.get("message").is_some()).then_some(job)
        });
        assert_eq!(job["signedIn"], false, "{job}");
        assert!(
            job["message"].as_str().unwrap().contains("earlier account"),
            "{job}"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn closing_the_window_terminates_the_login_and_a_new_one_replaces_an_open_one() {
        let _hub = crate::shells::SIGN_IN_TESTS.lock().await;
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let def = AcpAgentDef {
            id: "claude".into(),
            display_name: "Claude Agent".into(),
            description: String::new(),
            transport: "adapter".into(),
            base_command: "/bin/sh".into(),
            server_command: "claude-agent-acp".into(),
            install_command: None,
            model_list_command: None,
            sign_in_command: Some("/bin/sh -c 'sleep 30'".into()),
        };
        let hub = crate::shells::hub();
        let first = start(&state, &def, None, None).ok().unwrap()["shell"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let second = start(&state, &def, None, None).ok().unwrap()["shell"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(hub.get(&first).is_err(), "the earlier sign-in was ended");
        assert!(hub.get(&second).is_ok());
        hub.terminate(&second).unwrap();
        let job = wait(|| {
            let job = state
                .management_jobs
                .lock()
                .unwrap()
                .get("claude")
                .cloned()?;
            (job["state"] != "running").then_some(job)
        });
        assert_eq!(job["action"], "signIn", "{job}");
    }
}
