use super::*;
use crate::grants::tests::{fixture, request};
use axum::body::Body;
use axum::http::Request;
use pockymoe_runtime::source_control::git_state::GitTools;
use serde_json::json;
use tower::ServiceExt;

const PATHS: [(&str, &str); 5] = [
    ("GET", "/api/source-control/git-state"),
    ("PUT", "/api/source-control/identity"),
    ("POST", "/api/source-control/ssh-key"),
    ("POST", "/api/source-control/github-token"),
    ("POST", "/api/source-control/ssh-key/import"),
];

/// A temp HOME with a fake `gh` that accepts any token from stdin.
fn temp_tools(dir: &std::path::Path) -> GitTools {
    let home = dir.join("git-home");
    std::fs::create_dir_all(&home).unwrap();
    let gh = dir.join("fake-gh");
    std::fs::write(
        &gh,
        r#"#!/bin/sh
state="$XDG_CONFIG_HOME/gh/hosts.json"
case "$1 $2" in
  "auth status") if [ -f "$state" ]; then cat "$state"; else echo '{"hosts":{}}'; fi ;;
  "auth login") read token; mkdir -p "$XDG_CONFIG_HOME/gh"
    printf '{"hosts":{"github.com":[{"state":"success","active":true,"login":"octo","tokenSource":"keyring","gitProtocol":"https"}]}}' > "$state"
    printf '%s' "$token" > "$HOME/stored-token" ;;
  "auth setup-git") ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    GitTools::new(home, gh.to_string_lossy())
}

fn body_for(method: &str, path: &str) -> Value {
    match (method, path) {
        ("PUT", _) => json!({"name": "Ada", "email": "ada@example.com"}),
        (_, "/api/source-control/ssh-key/import") => {
            json!({"privateKey": "-----BEGIN OPENSSH PRIVATE KEY-----"})
        }
        _ => json!({"token": "ghp_owner_token"}),
    }
}

/// A new private key from ssh-keygen (`None` when it is not installed).
fn new_key(dir: &std::path::Path, name: &str, passphrase: &str) -> Option<String> {
    pockymoe_runtime::management::resolve("ssh-keygen").ok()?;
    let path = dir.join(name);
    let out = std::process::Command::new("ssh-keygen")
        .args([
            "-q", "-t", "ed25519", "-N", passphrase, "-C", "imported", "-f",
        ])
        .arg(&path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    Some(std::fs::read_to_string(path).unwrap())
}

#[tokio::test]
async fn the_owner_reads_and_sets_git_state_over_the_encrypted_channel() {
    let (dir, state, owner, _g, _r, _key, _p) = fixture().await;
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    let owner_key = crate::owner_trust::tests::session_key();
    let call = |method: &'static str, path: &'static str, body: Value| {
        let state = state.clone();
        let owner = owner.clone();
        let owner_key = owner_key.clone();
        async move { request(&state, Some(&owner), &owner_key, method, path, body).await }
    };

    let (status, body) = call("GET", "/api/source-control/git-state", Value::Null).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["identity"], json!({"name": null, "email": null}));
    assert_eq!(body["githubCli"]["signInAgentId"], "github-cli");

    let (status, body) = call(
        "PUT",
        "/api/source-control/identity",
        json!({"name": "Ada", "email": "ada@example.com"}),
    )
    .await;
    assert_eq!(
        (status, body),
        (200, json!({"name": "Ada", "email": "ada@example.com"}))
    );
    let (status, body) = call(
        "PUT",
        "/api/source-control/identity",
        json!({"name": "a\nb"}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("invalid_input"))
    );

    let token = "ghp_owner_token";
    let (status, body) = call(
        "POST",
        "/api/source-control/github-token",
        json!({"token": token}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["accounts"][0]["login"], "octo");
    assert!(!body.to_string().contains(token));
    assert_eq!(
        std::fs::read_to_string(tools.home.join("stored-token")).unwrap(),
        token
    );

    if pockymoe_runtime::management::resolve("ssh-keygen").is_ok() {
        let (status, key) = call("POST", "/api/source-control/ssh-key", json!({})).await;
        assert_eq!(status, 200, "{key}");
        assert!(key["publicKey"]
            .as_str()
            .unwrap()
            .starts_with("ssh-ed25519 "));
        assert!(!key.to_string().contains("PRIVATE"));
        let (status, body) = call("POST", "/api/source-control/ssh-key", json!({})).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (409, Some("ssh_key_exists"))
        );
        let (status, replaced) = call(
            "POST",
            "/api/source-control/ssh-key",
            json!({"replace": true}),
        )
        .await;
        assert_eq!(status, 200, "{replaced}");
        assert_ne!(replaced["fingerprint"], key["fingerprint"]);
    }

    let (status, body) = call("GET", "/api/source-control/git-state", Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(body["identity"]["name"], "Ada");
    assert!(!body.to_string().contains(token));
}

#[tokio::test]
async fn a_grantee_is_refused_every_git_state_route() {
    let (dir, state, _owner, _g, _r, key, p) = fixture().await;
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    for (method, path) in PATHS {
        let body = if method == "GET" {
            Value::Null
        } else {
            body_for(method, path)
        };
        let (status, answer) = request(&state, Some(&p), &key, method, path, body).await;
        assert_eq!(status, 403, "{method} {path}: {answer}");
    }
    assert!(!tools.home.join(".gitconfig").exists());
    assert!(!tools.home.join(".ssh").exists());
    assert!(!tools.home.join("stored-token").exists());
}

#[test]
fn shares_grants_projects_and_scoped_agents_never_reach_the_routes() {
    use pockymoe_protocol::access;
    for (method, path) in PATHS {
        assert!(access::access_allows(&access::owner_access(), method, path));
        for (kind, scope) in [
            ("shared", "device"),
            ("grant", "device"),
            ("project", "device"),
        ] {
            let mut other = access::owner_access();
            other.kind = kind;
            other.scope = scope.into();
            assert!(
                !access::access_allows(&other, method, path),
                "{kind} {path}"
            );
        }
        // A scoped agent interface (Treer) is refused by its gate.
        assert!(!pockymoe_treer::gate(method, path, |_| true), "{path}");
    }
}

#[tokio::test]
async fn a_thread_token_opens_none_of_the_routes() {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    state.set_git_tools(temp_tools(dir.path()));
    let token = state.cli_thread_token("some-thread");
    for (method, path) in PATHS {
        let body = if method == "GET" {
            Body::empty()
        } else {
            Body::from(body_for(method, path).to_string())
        };
        let response = crate::router(state.clone())
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(body)
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
    }
}

#[tokio::test]
async fn a_token_through_the_relay_in_plain_text_is_refused() {
    // An unbound device accepts plain relay requests; a token is still refused.
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    let response = crate::tunnel::forward_local(
        &state,
        json!({"method":"POST","path":"/api/source-control/github-token",
            "headers":{"content-type":"application/json"},
            "body": json!({"token":"ghp_plain"}).to_string()}),
        None,
    )
    .await;
    assert_eq!(response["statusCode"], 403, "{response}");
    let body: Value = serde_json::from_str(response["body"].as_str().unwrap()).unwrap();
    assert_eq!(body["code"], "encryption_required");
    assert!(!tools.home.join("stored-token").exists());
    // The state itself is readable there, as other owner routes are.
    let response = crate::tunnel::forward_local(
        &state,
        json!({"method":"GET","path":"/api/source-control/git-state","headers":{}}),
        None,
    )
    .await;
    assert_eq!(response["statusCode"], 200, "{response}");
}

/// A direct (not relayed) token request, as from the given peer.
async fn direct_token(
    state: &Arc<Supervisor>,
    peer: Option<&str>,
    forwarded: bool,
) -> (StatusCode, Value) {
    let login = crate::auth::login(&state.config, "admin", "secret123")
        .unwrap()
        .0;
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/source-control/github-token")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {login}"));
    if forwarded {
        request = request.header("x-forwarded-for", "203.0.113.9");
    }
    let mut request = request
        .body(Body::from(json!({"token": "ghp_direct"}).to_string()))
        .unwrap();
    if let Some(peer) = peer {
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo::<std::net::SocketAddr>(
                peer.parse().unwrap(),
            ));
    }
    let response = crate::router(state.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_direct_token_is_accepted_only_from_loopback_and_not_through_a_proxy() {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    for (peer, forwarded) in [
        (None, false),
        (Some("192.0.2.4:5000"), false),
        (Some("127.0.0.1:5000"), true),
    ] {
        let (status, body) = direct_token(&state, peer, forwarded).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{peer:?}: {body}");
        assert_eq!(body["code"], "encryption_required");
        assert!(!tools.home.join("stored-token").exists());
    }
    let (status, body) = direct_token(&state, Some("127.0.0.1:5000"), false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        std::fs::read_to_string(tools.home.join("stored-token")).unwrap(),
        "ghp_direct"
    );
}

#[tokio::test]
async fn the_owner_imports_a_key_over_the_encrypted_channel_and_it_is_never_echoed() {
    let (dir, state, owner, _g, _r, _key, _p) = fixture().await;
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    let Some(first) = new_key(dir.path(), "first", "") else {
        eprintln!("ssh-keygen is not installed; skipped");
        return;
    };
    let second = new_key(dir.path(), "second", "").unwrap();
    let locked = new_key(dir.path(), "locked", "secret-pass").unwrap();
    let owner_key = crate::owner_trust::tests::session_key();
    let import = |body: Value| {
        let state = state.clone();
        let owner = owner.clone();
        let owner_key = owner_key.clone();
        async move {
            request(
                &state,
                Some(&owner),
                &owner_key,
                "POST",
                "/api/source-control/ssh-key/import",
                body,
            )
            .await
        }
    };
    let secret_line = |key: &str| key.lines().nth(1).unwrap().to_string();

    let (status, key) = import(json!({"privateKey": first})).await;
    assert_eq!(status, 200, "{key}");
    assert_eq!(key["path"], "~/.ssh/id_ed25519.pub");
    assert!(!key.to_string().contains("PRIVATE"));
    assert!(!key.to_string().contains(&secret_line(&first)));
    assert_eq!(
        std::fs::read_to_string(tools.home.join(".ssh/id_ed25519")).unwrap(),
        first
    );

    let (status, body) = import(json!({"privateKey": second})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("ssh_key_exists"))
    );
    // The device names the file it would replace.
    assert_eq!(body["details"]["name"], "id_ed25519");
    assert!(!body.to_string().contains(&secret_line(&second)));
    let (status, replaced) = import(json!({"privateKey": second, "replace": true})).await;
    assert_eq!(status, 200, "{replaced}");
    assert_ne!(replaced["fingerprint"], key["fingerprint"]);

    let (status, body) = import(json!({"privateKey": locked})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("ssh_key_passphrase"))
    );
    assert!(!body.to_string().contains(&secret_line(&locked)));
    let garbage = "-----BEGIN OPENSSH PRIVATE KEY-----\nZ2FyYmFnZWdhcmJhZ2U=\n-----END OPENSSH PRIVATE KEY-----\n";
    let (status, body) = import(json!({"privateKey": garbage})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("invalid_input"))
    );
    assert!(!body.to_string().contains("Z2FyYmFnZWdhcmJhZ2U"));
    // The installed key is still the replacement.
    assert_eq!(
        std::fs::read_to_string(tools.home.join(".ssh/id_ed25519")).unwrap(),
        second
    );
}

#[tokio::test]
async fn a_key_through_the_relay_in_plain_text_is_refused() {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    let response = crate::tunnel::forward_local(
        &state,
        json!({"method":"POST","path":"/api/source-control/ssh-key/import",
            "headers":{"content-type":"application/json"},
            "body": json!({"privateKey":"-----BEGIN OPENSSH PRIVATE KEY-----"}).to_string()}),
        None,
    )
    .await;
    assert_eq!(response["statusCode"], 403, "{response}");
    let body: Value = serde_json::from_str(response["body"].as_str().unwrap()).unwrap();
    assert_eq!(body["code"], "encryption_required");
    assert!(!tools.home.join(".ssh").exists());
}

#[tokio::test]
async fn a_direct_key_is_accepted_only_from_loopback_and_not_through_a_proxy() {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let tools = temp_tools(dir.path());
    state.set_git_tools(tools.clone());
    let Some(key) = new_key(dir.path(), "direct", "") else {
        return;
    };
    // Everything logged meanwhile, at every level, is captured.
    let logs = Captured::default();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(logs.clone())
            .finish(),
    );
    let login = crate::auth::login(&state.config, "admin", "secret123")
        .unwrap()
        .0;
    let send =
        |peer: Option<&str>, forwarded: bool| {
            let mut request = Request::builder()
                .method("POST")
                .uri("/api/source-control/ssh-key/import")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {login}"));
            if forwarded {
                request = request.header("x-forwarded-for", "203.0.113.9");
            }
            let mut request = request
                .body(Body::from(json!({"privateKey": key}).to_string()))
                .unwrap();
            if let Some(peer) = peer {
                request.extensions_mut().insert(
                    axum::extract::ConnectInfo::<std::net::SocketAddr>(peer.parse().unwrap()),
                );
            }
            crate::router(state.clone()).oneshot(request)
        };
    for (peer, forwarded) in [
        (None, false),
        (Some("192.0.2.4:5000"), false),
        (Some("127.0.0.1:5000"), true),
    ] {
        let response = send(peer, forwarded).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{peer:?}");
        assert!(!tools.home.join(".ssh").exists());
    }
    let response = send(Some("127.0.0.1:5000"), false).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(tools.home.join(".ssh/id_ed25519")).unwrap(),
        key
    );
    let response = send(Some("127.0.0.1:5000"), false).await.unwrap();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let logged = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    for line in key.lines() {
        assert!(!logged.contains(line), "logged: {line}");
    }
}

#[derive(Clone, Default)]
struct Captured(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}
