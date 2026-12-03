//! `/api/profile/*` over the encrypted device channel: who reaches it, where
//! the git operations land, the sealed secret routes, and the profile
//! sign-in terminal with its WebSocket carve-out.
use crate::profiles::tests::{call, code, device, Device, Who};
use axum::body::Body;
use axum::http::Request;
use pockymoe_runtime::source_control::git_state::GitTools;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tower::ServiceExt;

/// A fake `gh` that keeps its state under `$XDG_CONFIG_HOME/gh` and records
/// each run's arguments and gh environment in `$HOME/gh-runs`.
fn fake_gh(dir: &Path) -> PathBuf {
    let gh = dir.join("fake-gh");
    std::fs::write(
        &gh,
        r#"#!/bin/sh
printf '%s|GH_CONFIG_DIR=%s|GIT_CONFIG_GLOBAL=%s|GH_TOKEN=%s|BROWSER=%s|GH_BROWSER=%s|GH_PROMPT_DISABLED=%s|TREER_AGENT_ID=%s\n' "$*" "$GH_CONFIG_DIR" "$GIT_CONFIG_GLOBAL" "$GH_TOKEN" "$BROWSER" "$GH_BROWSER" "$GH_PROMPT_DISABLED" "$TREER_AGENT_ID" >> "$HOME/gh-runs"
if [ "$1 $2" = "auth login" ] && [ -n "$GH_BROWSER" ]; then "$GH_BROWSER" https://github.com/login/device; fi
state="$XDG_CONFIG_HOME/gh/hosts.json"
case "$1 $2" in
  "auth status") if [ -f "$state" ]; then cat "$state"; else echo '{"hosts":{}}'; fi ;;
  "auth login") read token; mkdir -p "$XDG_CONFIG_HOME/gh"
    printf '{"hosts":{"github.com":[{"state":"success","active":true,"login":"octo","tokenSource":"%s/gh/hosts.yml","gitProtocol":"https"}]}}' "$XDG_CONFIG_HOME" > "$state"
    printf '%s' "$token" > "$HOME/stored-token" ;;
  "auth setup-git") ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    gh
}

/// The owner's git HOME with the fake `gh`; profiles use the same `gh`.
fn owner_home(d: &Device) -> PathBuf {
    let dir = d.state.config.workspace_root.parent().unwrap().join("git");
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let gh = fake_gh(&dir);
    d.state
        .set_git_tools(GitTools::new(dir.join("home"), gh.to_string_lossy()));
    dir.join("home")
}

fn bob_home(d: &Device) -> PathBuf {
    d.state.profile_dir("recipient").join("home")
}

const PROFILE_ROUTES: [(&str, &str); 8] = [
    ("GET", "/api/profile"),
    ("GET", "/api/profile/git-state"),
    ("PUT", "/api/profile/identity"),
    ("POST", "/api/profile/ssh-key"),
    ("POST", "/api/profile/ssh-key/import"),
    ("POST", "/api/profile/github-token"),
    ("POST", "/api/profile/sign-in"),
    ("DELETE", "/api/profile/sign-in/none"),
];

fn body_for(method: &str, path: &str) -> Value {
    match (method, path) {
        ("GET" | "DELETE", _) => Value::Null,
        ("PUT", _) => json!({"name": "Bob", "email": "bob@example.com"}),
        (_, "/api/profile/ssh-key/import") => json!({"privateKey": "not a key"}),
        (_, "/api/profile/github-token") => json!({"token": "ghp_profile"}),
        (_, "/api/profile/sign-in") => json!({"agentId": "gemini"}),
        _ => json!({}),
    }
}

#[tokio::test]
async fn only_the_owner_and_a_profile_holder_reach_the_profile_routes() {
    let d = device().await;
    let home = owner_home(&d);
    // Carol's grant has no profile: every route is refused before it acts.
    for (method, path) in PROFILE_ROUTES {
        let refused = call(&d, Who::Carol, method, path, body_for(method, path)).await;
        assert_eq!(code(&refused), (403, "profile_required"), "{method} {path}");
    }
    assert!(d.state.profile_records().unwrap().is_empty());
    // The owner's is the device's own; Bob's is his profile.
    let (status, owner) = call(&d, Who::Owner, "GET", "/api/profile", Value::Null).await;
    assert_eq!(status, 200, "{owner}");
    assert_eq!(owner["kind"], "owner");
    let (status, bob) = call(&d, Who::Bob, "GET", "/api/profile", Value::Null).await;
    assert_eq!(status, 200, "{bob}");
    assert_eq!(
        (&bob["kind"], &bob["userId"], &bob["label"], &bob["state"]),
        (
            &json!("person"),
            &json!("recipient"),
            &json!("Recipient"),
            &json!("active")
        )
    );
    assert!(bob_home(&d).is_dir(), "first use creates the profile");
    // Gemini's sign-in is an interactive agent: never offered to a profile.
    let gemini = bob["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["id"] == "gemini")
        .unwrap();
    assert_eq!(gemini["signInAvailable"], false);
    // The owner's own git-state routes and terminals stay owner-only.
    for (method, path, body) in [
        ("GET", "/api/source-control/git-state", Value::Null),
        (
            "PUT",
            "/api/source-control/identity",
            json!({"name": "Bob"}),
        ),
        ("POST", "/api/source-control/ssh-key", json!({})),
        ("POST", "/api/shells/sign-in", json!({"agentId": "codex"})),
    ] {
        let (status, answer) = call(&d, Who::Bob, method, path, body).await;
        assert_eq!(status, 403, "{path}: {answer}");
    }
    assert!(!home.join(".gitconfig").exists());
    // Once the grant no longer gives a profile, the routes are refused.
    let mut narrowed = d.bob_grant.clone();
    narrowed.own_profile = false;
    narrowed.version = 1;
    crate::profiles::tests::put_grant(&d, &narrowed).await;
    let refused = call(&d, Who::Bob, "GET", "/api/profile", Value::Null).await;
    assert_eq!(code(&refused), (403, "profile_required"));
}

#[tokio::test]
async fn a_thread_token_opens_no_profile_route() {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let gh = fake_gh(dir.path());
    state.set_git_tools(GitTools::new(dir.path().join("home"), gh.to_string_lossy()));
    let token = state.cli_thread_token("some-thread");
    for (method, path) in PROFILE_ROUTES {
        let response = crate::router(state.clone())
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(body_for(method, path).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 401, "{method} {path}");
    }
}

#[tokio::test]
async fn an_unbound_device_refuses_a_recipient_and_plain_secrets() {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let gh = fake_gh(dir.path());
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    state.set_git_tools(GitTools::new(home.clone(), gh.to_string_lossy()));
    let forward = |method: &'static str, path: &'static str, owner: &'static str, body: Value| {
        let state = state.clone();
        async move {
            let response = crate::tunnel::forward_local(
                &state,
                json!({"method": method, "path": path,
                    "headers": {"content-type": "application/json",
                        "x-rcd-file-actor": "someone", "x-rcd-actor-owner": owner},
                    "body": body.to_string()}),
                None,
            )
            .await;
            let body: Value =
                serde_json::from_str(response["body"].as_str().unwrap_or("null")).unwrap();
            (response["statusCode"].as_u64().unwrap(), body)
        }
    };
    // The Relay's word that a recipient acts cannot pick a profile.
    let (status, body) = forward("GET", "/api/profile", "0", Value::Null).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (403, Some("device_unprotected"))
    );
    let (status, body) = forward(
        "PUT",
        "/api/profile/identity",
        "0",
        json!({"name": "Mallory"}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (403, Some("device_unprotected"))
    );
    assert!(!home.join(".gitconfig").exists());
    // The owner reaches the device's own setup there.
    let (status, body) = forward("GET", "/api/profile", "1", Value::Null).await;
    assert_eq!((status, &body["kind"]), (200, &json!("owner")), "{body}");
    // A secret never comes in plain text, from anyone.
    for path in ["/api/profile/github-token", "/api/profile/ssh-key/import"] {
        let (status, body) = forward(
            "POST",
            path,
            "1",
            json!({"token": "ghp_plain", "privateKey": "x"}),
        )
        .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (403, Some("encryption_required")),
            "{path}"
        );
    }
    assert!(!home.join("stored-token").exists());
}

#[tokio::test]
async fn git_operations_of_a_holder_land_in_their_profile_home() {
    let d = device().await;
    let owner = owner_home(&d);
    let (status, identity) = call(
        &d,
        Who::Bob,
        "PUT",
        "/api/profile/identity",
        json!({"name": "Bob", "email": "bob@example.com"}),
    )
    .await;
    assert_eq!(status, 200, "{identity}");
    let bob = bob_home(&d);
    let gitconfig = std::fs::read_to_string(bob.join(".gitconfig")).unwrap();
    assert!(gitconfig.contains("bob@example.com"), "{gitconfig}");
    assert!(!owner.join(".gitconfig").exists());

    // The token reaches gh in the profile, with file storage, never the
    // keyring; the owner's gh is untouched.
    let token = "ghp_bob_token";
    let (status, github) = call(
        &d,
        Who::Bob,
        "POST",
        "/api/profile/github-token",
        json!({"token": token}),
    )
    .await;
    assert_eq!(status, 200, "{github}");
    assert!(!github.to_string().contains(token));
    assert_eq!(
        std::fs::read_to_string(bob.join("stored-token")).unwrap(),
        token
    );
    assert!(!owner.join("stored-token").exists());
    let runs = std::fs::read_to_string(bob.join("gh-runs")).unwrap();
    let login = runs
        .lines()
        .find(|l| l.starts_with("auth login"))
        .unwrap_or_default();
    assert!(login.contains("--insecure-storage"), "{runs}");
    assert!(
        login.contains(&format!(
            "GH_CONFIG_DIR={}",
            bob.join(".config/gh").display()
        )),
        "{runs}"
    );
    assert!(
        login.contains(&format!(
            "GIT_CONFIG_GLOBAL={}",
            bob.join(".gitconfig").display()
        )),
        "{runs}"
    );
    assert!(!owner.join("gh-runs").exists());
    // The owner's token is saved without it.
    let (status, _) = call(
        &d,
        Who::Owner,
        "POST",
        "/api/profile/github-token",
        json!({"token": "ghp_owner"}),
    )
    .await;
    assert_eq!(status, 200);
    let runs = std::fs::read_to_string(owner.join("gh-runs")).unwrap();
    assert!(!runs.contains("--insecure-storage"), "{runs}");

    if pockymoe_runtime::management::resolve("ssh-keygen").is_ok() {
        let (status, key) = call(&d, Who::Bob, "POST", "/api/profile/ssh-key", json!({})).await;
        assert_eq!(status, 200, "{key}");
        assert!(bob.join(".ssh/id_ed25519").is_file());
        assert!(!owner.join(".ssh").exists());
        let refused = call(&d, Who::Bob, "POST", "/api/profile/ssh-key", json!({})).await;
        assert_eq!(code(&refused), (409, "ssh_key_exists"));
        // An imported key goes to the profile too; replacing needs the flag.
        let keys = tempfile::tempdir().unwrap();
        let path = keys.path().join("key");
        let out = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "imported", "-f"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success());
        let private = std::fs::read_to_string(&path).unwrap();
        let refused = call(
            &d,
            Who::Bob,
            "POST",
            "/api/profile/ssh-key/import",
            json!({"privateKey": private}),
        )
        .await;
        assert_eq!(code(&refused), (409, "ssh_key_exists"));
        let (status, imported) = call(
            &d,
            Who::Bob,
            "POST",
            "/api/profile/ssh-key/import",
            json!({"privateKey": private, "replace": true}),
        )
        .await;
        assert_eq!(status, 200, "{imported}");
        assert_eq!(imported["comment"], "imported");
        assert!(!imported.to_string().contains("PRIVATE"));
        assert_eq!(
            std::fs::read_to_string(bob.join(".ssh/id_ed25519")).unwrap(),
            private
        );
    }

    // The holder's git state and the owner's list show the profile's.
    let (status, state) = call(&d, Who::Bob, "GET", "/api/profile/git-state", Value::Null).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(state["identity"]["name"], "Bob");
    assert_eq!(state["savedTokens"], json!([]), "the owner's host tokens");
    let (status, owner_state) =
        call(&d, Who::Owner, "GET", "/api/profile/git-state", Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(owner_state["identity"]["name"], Value::Null);
    let (status, list) = call(
        &d,
        Who::Owner,
        "GET",
        "/api/transport/profiles",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{list}");
    let git = &list["profiles"][0]["git"];
    assert_eq!(git["identity"], true, "{list}");
    assert!(git["credentials"]
        .as_array()
        .unwrap()
        .contains(&json!("githubCli")));
    assert!(!list.to_string().contains("bob@example.com"));
}

#[tokio::test]
async fn a_workspace_holder_sees_only_their_workspaces_repositories() {
    let d = device().await;
    owner_home(&d);
    let root = &d.state.config.workspace_root;
    let other = root.join("other");
    for repo in [root.clone(), other.clone()] {
        std::fs::create_dir_all(&repo).unwrap();
        let out = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(out.status.success());
    }
    d.state
        .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
            abs_path: Some(other.to_string_lossy().into()),
            git_url: None,
            label: Some("Other".into()),
        })
        .unwrap();
    let (_, owner) = call(&d, Who::Owner, "GET", "/api/profile/git-state", Value::Null).await;
    assert!(
        owner["repositories"].as_array().unwrap().len() >= 2,
        "{owner}"
    );
    let mut workspace = d.bob_grant.clone();
    workspace.scope = "workspace".into();
    workspace.workspace_id = Some(d.workspace.clone());
    crate::profiles::tests::put_grant(&d, &workspace).await;
    let (status, bob) = call(&d, Who::Bob, "GET", "/api/profile/git-state", Value::Null).await;
    assert_eq!(status, 200, "{bob}");
    let repositories = bob["repositories"].as_array().unwrap();
    assert_eq!(repositories.len(), 1, "{bob}");
    assert_eq!(repositories[0]["workspaceId"], json!(d.workspace));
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
async fn the_profile_sign_in_terminal_runs_only_login_commands_in_the_profile() {
    let _hub = crate::shells::SIGN_IN_TESTS.lock().await;
    let d = device().await;
    let owner = owner_home(&d);
    // Never an interactive agent, the VS Code tunnel, a keyring harness or
    // an unknown id; never a command from the client.
    for agent in [
        "gemini",
        "vscode-tunnel",
        "cursor",
        "copilot",
        "custom",
        "sh",
    ] {
        let refused = call(
            &d,
            Who::Bob,
            "POST",
            "/api/profile/sign-in",
            json!({"agentId": agent}),
        )
        .await;
        assert_eq!(
            code(&refused),
            (403, "profile_sign_in_unsupported"),
            "{agent}"
        );
    }
    let (status, _) = call(
        &d,
        Who::Bob,
        "POST",
        "/api/profile/sign-in",
        json!({"agentId": "codex", "command": "/bin/sh"}),
    )
    .await;
    assert!((400..500).contains(&status));

    // The owner's GitHub CLI sign-in and Bob's run side by side.
    let (status, owners) = call(
        &d,
        Who::Owner,
        "POST",
        "/api/profile/sign-in",
        json!({"agentId": "github-cli"}),
    )
    .await;
    assert_eq!(status, 200, "{owners}");
    let (status, bobs) = call(
        &d,
        Who::Bob,
        "POST",
        "/api/profile/sign-in",
        json!({"agentId": "github-cli"}),
    )
    .await;
    assert_eq!(status, 200, "{bobs}");
    assert_eq!(
        bobs["command"],
        "gh auth login --web --git-protocol https --insecure-storage"
    );
    assert_eq!(bobs["shell"]["profile"], "recipient");
    assert_eq!(owners["shell"]["profile"], Value::Null);
    let hub = crate::shells::hub();
    let owners_id = owners["shell"]["id"].as_str().unwrap().to_owned();
    let bobs_id = bobs["shell"]["id"].as_str().unwrap().to_owned();
    assert!(hub.get(&owners_id).is_ok(), "Bob's did not end the owner's");
    let bob = bob_home(&d);
    // gh runs with the profile's environment in the profile's home.
    let runs = wait(|| {
        let runs = std::fs::read_to_string(bob.join("gh-runs")).ok()?;
        runs.contains("--web").then_some(runs)
    });
    assert!(
        runs.contains(&format!(
            "GH_CONFIG_DIR={}",
            bob.join(".config/gh").display()
        )),
        "{runs}"
    );
    assert_eq!(bobs["shell"]["cwd"], json!(bob.to_string_lossy()));
    // Non-interactive: no prompts, and the browser only prints the address.
    let shim = d
        .state
        .profile_dir("recipient")
        .join("bin/pm-print-url")
        .display()
        .to_string();
    let web = runs.lines().find(|l| l.contains("--web")).unwrap();
    assert!(
        web.contains(&format!("|BROWSER={shim}|GH_BROWSER={shim}|")),
        "{web}"
    );
    assert!(web.contains("|GH_PROMPT_DISABLED=1|"), "{web}");
    assert!(web.ends_with("|TREER_AGENT_ID="), "{web}");
    wait(|| {
        let (replay, _) = hub.replay(&bobs_id).ok()?;
        replay
            .contains("Open this address in your browser: https://github.com/login/device")
            .then_some(())
    });

    // The WebSocket reaches only the holder's own sign-in terminal.
    let state = &d.state;
    let message = |shell: &str| json!({"type": "shell.input", "shellId": shell, "data": "x"});
    assert!(crate::grants::websocket_message_allowed(
        state,
        &d.bob,
        None,
        &message(&bobs_id)
    ));
    assert!(!crate::grants::websocket_message_allowed(
        state,
        &d.bob,
        None,
        &message(&owners_id)
    ));
    assert!(!crate::grants::websocket_message_allowed(
        state,
        &d.carol,
        None,
        &message(&bobs_id)
    ));
    let output = |shell: &str| json!({"type": "shell.output", "shellId": shell, "payload": {}});
    assert!(crate::grants::websocket_event_allowed(
        state,
        &d.bob,
        None,
        &output(&bobs_id)
    ));
    assert!(!crate::grants::websocket_event_allowed(
        state,
        &d.bob,
        None,
        &output(&owners_id)
    ));
    assert!(!crate::grants::websocket_event_allowed(
        state,
        &d.carol,
        None,
        &output(&bobs_id)
    ));
    // A thread's shell stays the owner's even though Bob's grant has a profile.
    let cwd = d.state.config.workspace_root.to_string_lossy().into_owned();
    let thread = crate::profiles::tests::start(&d, Who::Owner).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (thread_shell, _) = hub
        .create(&thread, &d.workspace, &cwd, 80, 24, None)
        .unwrap();
    assert!(!crate::grants::websocket_message_allowed(
        state,
        &d.bob,
        None,
        &json!({"type": "shell.attach", "shellId": thread_shell, "cols": 80, "rows": 24})
    ));
    hub.terminate(&thread_shell).unwrap();

    // Bob ends only his own; the owner's is not his to end.
    let path = format!("/api/profile/sign-in/{owners_id}");
    let refused = call(&d, Who::Bob, "DELETE", &path, Value::Null).await;
    assert_eq!(code(&refused), (404, "shell_not_found"));
    assert!(hub.get(&owners_id).is_ok());
    let path = format!("/api/profile/sign-in/{bobs_id}");
    let (status, ended) = call(&d, Who::Bob, "DELETE", &path, Value::Null).await;
    assert_eq!(status, 200, "{ended}");
    assert!(hub.get(&bobs_id).is_err());
    // Its result is kept under the profile's job key, not the owner's.
    let key = format!(
        "github-cli@{}",
        pockymoe_runtime::profiles::profile_id("recipient")
    );
    let job = wait(|| {
        let job = state.management_jobs.lock().unwrap().get(&key).cloned()?;
        (job["state"] != "running").then_some(job)
    });
    assert_eq!(job["action"], "signIn", "{job}");
    // The holder still hears that their terminal ended.
    assert!(crate::grants::websocket_event_allowed(
        state,
        &d.bob,
        None,
        &json!({"type": "shell.exited", "shellId": bobs_id})
    ));
    hub.terminate(&owners_id).unwrap();
    assert!(!owner.join("stored-token").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_or_disabled_profile_loses_its_sign_in_terminals_without_a_check() {
    let _hub = crate::shells::SIGN_IN_TESTS.lock().await;
    let d = device().await;
    owner_home(&d);
    let key = format!(
        "github-cli@{}",
        pockymoe_runtime::profiles::profile_id("recipient")
    );
    let hub = crate::shells::hub();
    // The holder deletes their profile: the terminal ends, unchecked.
    let shell = open_github_sign_in(&d).await;
    let (status, body) = call(&d, Who::Bob, "DELETE", "/api/profile", Value::Null).await;
    assert_eq!(status, 200, "{body}");
    assert!(hub.get(&shell).is_err());
    std::thread::sleep(Duration::from_millis(300));
    assert!(d.state.management_jobs.lock().unwrap().get(&key).is_none());
    // The owner deletes it (still enabled, so with force).
    let shell = open_github_sign_in(&d).await;
    let (status, body) = call(
        &d,
        Who::Owner,
        "DELETE",
        "/api/transport/profiles/recipient?force=true",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(hub.get(&shell).is_err());
    // The grant stops giving the profile.
    let shell = open_github_sign_in(&d).await;
    let mut narrowed = d.bob_grant.clone();
    narrowed.own_profile = false;
    narrowed.version = 1;
    crate::profiles::tests::put_grant(&d, &narrowed).await;
    assert!(hub.get(&shell).is_err());
    std::thread::sleep(Duration::from_millis(300));
    assert!(d.state.management_jobs.lock().unwrap().get(&key).is_none());
}

async fn open_github_sign_in(d: &Device) -> String {
    let (status, started) = call(
        d,
        Who::Bob,
        "POST",
        "/api/profile/sign-in",
        json!({"agentId": "github-cli"}),
    )
    .await;
    assert_eq!(status, 200, "{started}");
    started["shell"]["id"].as_str().unwrap().to_owned()
}
