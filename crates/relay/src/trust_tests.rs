use super::*;

#[tokio::test]
async fn shared_encrypted_socket_events_keep_thread_terminal_and_revocation_boundaries() {
    let f = Fixture::new("shared-encrypted-events").await;
    let connection_id = Uuid::new_v4();
    let (tx, mut received) = crate::socket_queue::test_channel(8);
    f.state.clients.write().await.insert(
        "viewer".into(),
        ClientSocket {
            tx,
            device_id: "device".into(),
            supervisor_connection_id: connection_id,
            user_id: "share-guest".into(),
            thread_id: Some("shared-thread".into()),
            attached_shell_id: None,
            session_token: f.tokens["share-guest"].clone(),
        },
    );
    // Session::seal emits both routing keys even when their value is null.
    let sealed = |kind: &str, thread: Value, shell: Value| {
        json!({"type":kind,"threadId":thread,"shellId":shell,
            "encrypted":{"version":1,"channelId":"channel","sequence":1,"body":"opaque"}})
    };
    for event in [
        sealed("supervisor.connected", Value::Null, Value::Null),
        sealed("supervisor.pong", Value::Null, Value::Null),
        sealed("thread.turn.updated", json!("shared-thread"), Value::Null),
    ] {
        forward_server_message_to_client(&f.state, "device", connection_id, "viewer", &event).await;
        assert_eq!(received.try_recv().unwrap(), event.to_string());
    }
    for event in [
        sealed("thread.turn.updated", json!("private-thread"), Value::Null),
        sealed(
            "thread.turn.updated",
            json!("shared-thread"),
            json!("terminal"),
        ),
        sealed("shell.output", json!("shared-thread"), Value::Null),
        sealed("device.ports.changed", json!(""), Value::Null),
    ] {
        forward_server_message_to_client(&f.state, "device", connection_id, "viewer", &event).await;
        assert!(
            received.try_recv().is_err(),
            "out-of-scope/terminal event forwarded"
        );
    }
    // The owner's page of one thread hears that the device's ports changed.
    let (tx, mut own) = crate::socket_queue::test_channel(8);
    f.state.clients.write().await.insert(
        "owner-page".into(),
        ClientSocket {
            tx,
            device_id: "device".into(),
            supervisor_connection_id: connection_id,
            user_id: "owner".into(),
            thread_id: Some("shared-thread".into()),
            attached_shell_id: None,
            session_token: f.tokens["owner"].clone(),
        },
    );
    for (event, heard) in [
        (sealed("device.ports.changed", json!(""), Value::Null), true),
        (sealed("thread.updated", json!("other"), Value::Null), false),
    ] {
        forward_server_message_to_client(&f.state, "device", connection_id, "owner-page", &event)
            .await;
        assert_eq!(own.try_recv().is_ok(), heard);
    }
    let event = sealed("thread.turn.updated", json!("shared-thread"), Value::Null);
    for (device, connection) in [("other-device", connection_id), ("device", Uuid::new_v4())] {
        forward_server_message_to_client(&f.state, device, connection, "viewer", &event).await;
        assert!(
            received.try_recv().is_err(),
            "wrong device/connection forwarded"
        );
    }
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_shares SET revoked_at='now' WHERE id='share'",
            [],
        )
        .unwrap();
    forward_server_message_to_client(&f.state, "device", connection_id, "viewer", &event).await;
    assert!(
        received.try_recv().is_err(),
        "revoked share received an event"
    );
    assert!(!f.state.clients.read().await.contains_key("viewer"));
}

#[tokio::test]
async fn a_profile_holder_reaches_only_the_terminal_they_attached_to_through_a_strict_device() {
    let f = Fixture::new("profile-sign-in-terminal").await;
    {
        // The workspace guest's grant gives them their own profile.
        f.state
            .store
            .conn
            .lock()
            .await
            .execute(
                "UPDATE relay_access_grants SET thread_access='control',can_create_threads=1,own_profile=1
                 WHERE id='workspace-guest'",
                [],
            )
            .unwrap();
        let store = &f.state.store;
        let socket_access = |user: &'static str, terminal: bool| {
            store.socket_access(user, "device", None, terminal)
        };
        // A terminal message names no thread: only the profile grant allows it,
        // and only as a profile-only terminal the device must check.
        let holder = socket_access("workspace-guest", true).await.unwrap();
        assert!(holder.own_profile);
        assert!(profile_only_terminal(&holder));
        for kind in [
            "shell.attach",
            "shell.input",
            "shell.resize",
            "shell.detach",
        ] {
            assert!(
                pockymoe_protocol::access::client_message_allowed(&holder, kind),
                "{kind}"
            );
        }
        // Without a terminal, nothing changes: no thread, no access.
        assert!(socket_access("workspace-guest", false).await.is_none());
        // A grant without the profile still sends no terminal message.
        let other = socket_access("device-guest", true).await.unwrap();
        assert!(!other.own_profile);
        assert!(!pockymoe_protocol::access::client_message_allowed(
            &other,
            "shell.attach"
        ));
        // The owner is never a profile-only terminal.
        let owner = socket_access("owner", true).await.unwrap();
        assert!(!profile_only_terminal(&owner));
    }
    let connection_id = Uuid::new_v4();
    let mut receivers = Vec::new();
    for user in ["workspace-guest", "device-guest"] {
        let (tx, received) = crate::socket_queue::test_channel(8);
        f.state.clients.write().await.insert(
            user.into(),
            ClientSocket {
                tx,
                device_id: "device".into(),
                supervisor_connection_id: connection_id,
                user_id: user.into(),
                thread_id: None,
                attached_shell_id: Some("sign-in".into()),
                session_token: f.tokens[user].clone(),
            },
        );
        receivers.push(received);
    }
    let sealed = |kind: &str, shell: &str| {
        json!({"type":kind,"threadId":null,"shellId":shell,
            "encrypted":{"version":1,"channelId":"channel","sequence":1,"body":"opaque"}})
    };
    let own = sealed("shell.output", "sign-in");
    forward_server_message_to_client(&f.state, "device", connection_id, "workspace-guest", &own)
        .await;
    assert_eq!(receivers[0].try_recv().unwrap(), own.to_string());
    // Another terminal's output never reaches the holder.
    let other = sealed("shell.output", "owner-terminal");
    forward_server_message_to_client(&f.state, "device", connection_id, "workspace-guest", &other)
        .await;
    assert!(receivers[0].try_recv().is_err());
    // A recipient without the profile gets no terminal output, attached or not.
    forward_server_message_to_client(&f.state, "device", connection_id, "device-guest", &own).await;
    assert!(receivers[1].try_recv().is_err());
}

pub(super) struct Fixture {
    pub state: Arc<AppState>,
    pub base: String,
    pub client: reqwest::Client,
    tokens: HashMap<String, String>,
    data_dir: PathBuf,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.data_dir);
    }
}

impl Fixture {
    pub async fn new(name: &str) -> Self {
        let (mut state, data_dir) = crate::tests::test_app_state(name);
        Arc::get_mut(&mut state).unwrap().oauth.public_base_url =
            Some("https://pockymoe.test:8443/base/".into());
        let mut tokens = HashMap::new();
        {
            let conn = state.store.conn.lock().await;
            for user in [
                "owner",
                "stranger",
                "device-guest",
                "thread-guest",
                "workspace-guest",
                "share-guest",
            ] {
                conn.execute(
                    "INSERT INTO relay_users (id,email,username,role,enabled,created_at,password_salt,password_hash)
                     VALUES (?1,?2,?1,'user',1,'now','salt','hash')",
                    params![user, format!("{user}@example.test")],
                ).unwrap();
                if user == "owner" {
                    account::store_vault(&conn,user,&json!({"revision":1,"accountKeyId":"test-key","accountPublicKey":"test-public"})).unwrap();
                }
                tokens.insert(
                    user.into(),
                    create_session(&conn, &state.store.session_secret, user).unwrap(),
                );
            }
            for token in tokens.values() {
                account::mark_session(&conn, token, account::FULL).unwrap();
            }
            conn.execute("INSERT INTO relay_devices (id,owner_user_id,name,token_hash,token_preview,created_at)
                          VALUES ('device','owner','Test device','hash','test','now')", []).unwrap();
            for (user, scope, thread, workspace, workspace_access) in [
                ("device-guest", "device", None, None, "none"),
                ("thread-guest", "thread", Some("thread"), None, "none"),
                (
                    "workspace-guest",
                    "workspace",
                    None,
                    Some("workspace"),
                    "read",
                ),
            ] {
                conn.execute("INSERT INTO relay_access_grants
                    (id,owner_user_id,target_user_id,device_id,scope,thread_id,workspace_id,thread_access,workspace_access,created_at)
                    VALUES (?1,'owner',?1,'device',?2,?3,?4,'read',?5,'now')",
                    params![user, scope, thread, workspace, workspace_access]).unwrap();
            }
            conn.execute(
                "INSERT INTO relay_shares
                (id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at)
                VALUES ('share','owner','share-guest','device','shared-thread','read','now')",
                [],
            )
            .unwrap();
        }
        let app = Router::new()
            .merge(auth_api::routes())
            .route(
                "/relay/shares/{share_id}",
                axum::routing::patch(update_share),
            )
            .route(
                "/relay/grants/{grant_id}",
                axum::routing::patch(update_grant),
            )
            .route("/relay/shares/{share_id}/leave", post(leave_share))
            .route("/relay/grants/{grant_id}/leave", post(leave_grant))
            .route("/relay/devices/{device_id}", delete(delete_device))
            .route("/relay/devices/{device_id}/api/{*rest}", any(device_api))
            .route("/relay/api/{*rest}", any(relay_api_compat))
            .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                security::browser_security,
            ))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            state,
            base,
            client: reqwest::Client::new(),
            tokens,
            data_dir,
            server,
        }
    }

    pub fn request(
        &self,
        method: Method,
        path: &str,
        user: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let request = self.client.request(method, format!("{}{path}", self.base));
        match user {
            Some(user) => request.bearer_auth(&self.tokens[user]),
            None => request,
        }
    }
}

#[tokio::test]
async fn browser_device_and_compat_routes_forward_owner_session_headers() {
    let fixture = Fixture::new("owner-header-routing").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    for path in [
        "/relay/devices/device/api/transport/session",
        "/relay/api/transport/session",
    ] {
        let request = fixture
            .request(Method::POST, path, Some("owner"))
            .header("x-rcd-key", "key")
            .header("x-rcd-request", "request")
            .header("x-rcd-session", "session-value")
            .header("x-rcd-signature", "signature-value")
            .header("authorization-untrusted", "filtered")
            .body("ciphertext");
        let result = tokio::spawn(async move { request.send().await.unwrap() });
        let raw = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(&raw).unwrap();
        let headers = &frame["payload"]["headers"];
        assert_eq!(headers["x-rcd-session"], "session-value");
        assert_eq!(headers["x-rcd-signature"], "signature-value");
        assert_eq!(headers["x-rcd-key"], "key");
        assert!(headers.get("authorization").is_none());
        assert!(headers.get("authorization-untrusted").is_none());
        assert!(frame.get("peer").is_none());
        fixture
            .state
            .pending
            .lock()
            .unwrap()
            .remove(frame["requestId"].as_str().unwrap())
            .unwrap()
            .tx
            .send(json!({"statusCode":200,"body":"ok"}))
            .unwrap();
        assert_eq!(result.await.unwrap().status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn a_plain_secret_request_is_refused_before_it_is_forwarded() {
    let fixture = Fixture::new("sealed-token-route").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    for (path, body) in [
        (
            "/relay/devices/device/api/source-control/github-token",
            r#"{"token":"ghp_plain"}"#,
        ),
        (
            "/relay/api/source-control/github-token",
            r#"{"token":"ghp_plain"}"#,
        ),
        (
            "/relay/devices/device/api/source-control/github-token?x=1",
            r#"{"token":"ghp_plain"}"#,
        ),
        (
            "/relay/devices/device/api/source-control/ssh-key/import",
            r#"{"privateKey":"-----BEGIN OPENSSH PRIVATE KEY-----\nplain\n-----END OPENSSH PRIVATE KEY-----\n"}"#,
        ),
        (
            "/relay/api/source-control/ssh-key/import",
            r#"{"privateKey":"plain","replace":true}"#,
        ),
        // A personal profile's secrets (docs/device-profiles.md).
        (
            "/relay/devices/device/api/profile/github-token",
            r#"{"token":"ghp_plain"}"#,
        ),
        (
            "/relay/devices/device/api/profile/ssh-key/import",
            r#"{"privateKey":"plain"}"#,
        ),
        (
            "/relay/api/profile/ssh-key/import?replace=1",
            r#"{"privateKey":"plain"}"#,
        ),
    ] {
        let response = fixture
            .request(Method::POST, path, Some("owner"))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["code"], "encryption_required", "{path}");
        assert!(rx.try_recv().is_err(), "{path} was forwarded");
    }
    // The encrypted envelope (its body is ciphertext) is forwarded.
    let request = fixture
        .request(
            Method::POST,
            "/relay/devices/device/api/source-control/github-token",
            Some("owner"),
        )
        .header("x-rcd-key", "key")
        .header("x-rcd-request", "request")
        .header("x-rcd-enc", "enc")
        .body("ciphertext");
    let result = tokio::spawn(async move { request.send().await.unwrap() });
    let raw = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let frame: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(frame["payload"]["path"], "/api/source-control/github-token");
    fixture
        .state
        .pending
        .lock()
        .unwrap()
        .remove(frame["requestId"].as_str().unwrap())
        .unwrap()
        .tx
        .send(json!({"statusCode":200,"body":"ok"}))
        .unwrap();
    assert_eq!(result.await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn certificates_preserve_json_and_enforce_access_and_deletion() {
    let fixture = Fixture::new("certificate-access").await;
    let path = "/relay/devices/device/certificate";
    for user in [None, Some("owner"), Some("stranger")] {
        let status = fixture
            .request(Method::GET, path, user)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(
            status,
            if user.is_none() {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::NOT_FOUND
            }
        );
    }
    // Unknown fields, whitespace and unverified assertions are preserved by the relay.
    let raw = "{\n \"version\": 1, \"deviceId\": \"device\", \"accountKeyId\": \"key\", \"identityKey\": \"identity\", \"createdAt\": 0, \"signature\": \"unverified\", \"future\": [1,2] }\n";
    let response = fixture
        .request(Method::PUT, path, Some("owner"))
        .body(raw)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.unwrap(), raw);
    for user in [
        "owner",
        "device-guest",
        "thread-guest",
        "workspace-guest",
        "share-guest",
    ] {
        let response = fixture
            .request(Method::GET, path, Some(user))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{user}");
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(response.text().await.unwrap(), raw);
        if user != "owner" {
            assert_eq!(
                fixture
                    .request(Method::PUT, path, Some(user))
                    .body(raw)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::NOT_FOUND
            );
        }
    }
    assert_eq!(
        fixture
            .request(Method::GET, path, Some("stranger"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        fixture
            .request(Method::PUT, path, None)
            .body(raw)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    {
        let conn = fixture.state.store.conn.lock().await;
        conn.execute(
            "UPDATE relay_access_grants SET revoked_at='now' WHERE id='device-guest'",
            [],
        )
        .unwrap();
        conn.execute("UPDATE relay_access_grants SET expires_at='2000-01-01T00:00:00Z' WHERE id='thread-guest'", []).unwrap();
        // A workspace grant without file access still shares the workspace's
        // conversations, so only revoking it ends access.
        conn.execute(
            "UPDATE relay_access_grants SET revoked_at='now' WHERE id='workspace-guest'",
            [],
        )
        .unwrap();
        conn.execute("UPDATE relay_shares SET revoked_at='now'", [])
            .unwrap();
    }
    for user in [
        "device-guest",
        "thread-guest",
        "workspace-guest",
        "share-guest",
    ] {
        assert_eq!(
            fixture
                .request(Method::GET, path, Some(user))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND,
            "{user}"
        );
    }
    let updated = "{\"version\":1,\"deviceId\":\"device\",\"accountKeyId\":\"key\",\"identityKey\":\"identity\",\"createdAt\":0,\"signature\":\"unverified\",\"replacement\":true}";
    assert_eq!(
        fixture
            .request(Method::PUT, path, Some("owner"))
            .body(updated)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        fixture
            .request(Method::GET, path, Some("owner"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        updated
    );
    assert_eq!(
        fixture
            .request(Method::DELETE, "/relay/devices/device", Some("owner"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let count: i64 = fixture
        .state
        .store
        .conn
        .lock()
        .await
        .query_row(
            "SELECT count(*) FROM relay_device_certificates",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        fixture
            .request(Method::GET, path, Some("owner"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn certificate_validation_size_limit_and_browser_origin_protection() {
    let fixture = Fixture::new("certificate-validation").await;
    let path = "/relay/devices/device/certificate";
    for raw in [
        "not json",
        "[]",
        "null",
        "1",
        "{}",
        "{\"version\":2,\"deviceId\":\"device\"}",
        "{\"version\":1,\"deviceId\":\"wrong\"}",
        "{\"version\":\"1\",\"deviceId\":\"device\"}",
    ] {
        assert_eq!(
            fixture
                .request(Method::PUT, path, Some("owner"))
                .body(raw)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    let prefix = "{\"version\":1,\"deviceId\":\"device\",\"accountKeyId\":\"key\",\"identityKey\":\"identity\",\"createdAt\":0,\"signature\":\"unverified\"}";
    let exact = format!("{prefix}{}", " ".repeat(16 * 1024 - prefix.len()));
    assert_eq!(
        fixture
            .request(Method::PUT, path, Some("owner"))
            .body(exact.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        fixture
            .request(Method::PUT, path, Some("owner"))
            .body(format!("{exact} "))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        fixture
            .request(Method::GET, path, Some("owner"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        exact
    );
    // Cookie mutations need a same-origin Origin; bearer mutations reject foreign origins too.
    for origin in [
        None,
        Some("https://evil.test"),
        Some("https://pockymoe.test:8443"),
    ] {
        let request = fixture
            .request(Method::PUT, path, None)
            .header(
                header::COOKIE,
                format!("remote_codex_relay_session={}", fixture.tokens["owner"]),
            )
            .body(prefix);
        let request = match origin {
            Some(origin) => request.header(header::ORIGIN, origin),
            None => request,
        };
        assert_eq!(
            request.send().await.unwrap().status(),
            if origin == Some("https://pockymoe.test:8443") {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
    }
    assert_eq!(
        fixture
            .request(Method::PUT, path, Some("owner"))
            .header(header::ORIGIN, "https://evil.test")
            .body(prefix)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        fixture
            .request(Method::PUT, path, Some("owner"))
            .header("sec-fetch-site", "cross-site")
            .body(prefix)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn certificates_store_v2_interop_vectors_without_verifying_signatures() {
    let fixture = Fixture::new("certificate-interop-storage").await;
    let vectors: Value =
        serde_json::from_str(include_str!("../test-fixtures/account-key-v2.json")).unwrap();
    let certificate = &vectors["deviceCertificate"]["certificate"];
    let id = certificate["deviceId"].as_str().unwrap();
    fixture
        .state
        .store
        .conn
        .lock()
        .await
        .execute(
            "INSERT INTO relay_devices (id,owner_user_id,name,token_hash,token_preview,created_at)
         VALUES (?1,'owner','Vector device','vector-hash','test','now')",
            params![id],
        )
        .unwrap();
    let path = format!("/relay/devices/{id}/certificate");
    let mut certificates = vec![certificate.clone()];
    let mut tampered = certificate.clone();
    tampered["signature"] = json!("invalid");
    certificates.push(tampered);
    for certificate in certificates {
        let raw = serde_json::to_string_pretty(&certificate).unwrap();
        assert_eq!(
            fixture
                .request(Method::PUT, &path, Some("owner"))
                .body(raw.clone())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            fixture
                .request(Method::GET, &path, Some("owner"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
            raw
        );
        let reopened = RelayStore::open(
            fixture.data_dir.join("relay-store.sqlite"),
            "test-secret".into(),
        )
        .unwrap();
        let stored: String = reopened
            .conn
            .lock()
            .await
            .query_row(
                "SELECT certificate_json FROM relay_device_certificates WHERE device_id=?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, raw);
    }
}

#[tokio::test]
async fn grantee_registration_routes_any_live_scope_without_resource_ids() {
    let fixture = Fixture::new("grantee-registration-routing").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    for prefix in ["/relay/devices/device/api", "/relay/api"] {
        for user in [
            "thread-guest",
            "workspace-guest",
            "device-guest",
            "share-guest",
        ] {
            for (method, path) in [
                (Method::POST, "/transport/browser"),
                (Method::PUT, "/transport/revocations"),
            ] {
                let request = fixture
                    .request(method.clone(), &format!("{prefix}{path}"), Some(user))
                    .header("x-rcd-key", "scoped-key")
                    .header("x-rcd-request", "request")
                    .header("x-rcd-enc", "encapsulation")
                    .header("x-rcd-sealed", "ciphertext");
                let result = tokio::spawn(async move { request.send().await.unwrap() });
                let raw = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .unwrap()
                    .unwrap();
                let frame: Value = serde_json::from_str(&raw).unwrap();
                assert_eq!(frame["payload"]["path"], format!("/api{path}"));
                assert_eq!(frame["payload"]["method"], method.as_str());
                assert_eq!(frame["payload"]["headers"]["x-rcd-key"], "scoped-key");
                assert_eq!(frame["payload"]["headers"]["x-rcd-enc"], "encapsulation");
                assert_eq!(frame["payload"]["headers"]["x-rcd-sealed"], "ciphertext");
                fixture
                    .state
                    .pending
                    .lock()
                    .unwrap()
                    .remove(frame["requestId"].as_str().unwrap())
                    .unwrap()
                    .tx
                    .send(json!({"statusCode":200,"body":"{\"role\":\"grantee\"}"}))
                    .unwrap();
                assert_eq!(
                    result.await.unwrap().status(),
                    StatusCode::OK,
                    "{prefix} {user} {path}"
                );
            }
        }
        // The existing thread/workspace key handshake remains available.
        for (user, resource) in [
            ("thread-guest", "threads/thread"),
            ("share-guest", "threads/shared-thread"),
            ("workspace-guest", "workspaces/workspace"),
        ] {
            let request = fixture.request(
                Method::GET,
                &format!("{prefix}/{resource}/transport/key?challenge=fresh"),
                Some(user),
            );
            let result = tokio::spawn(async move { request.send().await.unwrap() });
            let raw = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap();
            let frame: Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(
                frame["payload"]["path"],
                format!("/api/{resource}/transport/key?challenge=fresh")
            );
            fixture
                .state
                .pending
                .lock()
                .unwrap()
                .remove(frame["requestId"].as_str().unwrap())
                .unwrap()
                .tx
                .send(json!({"statusCode":200,"body":"{}"}))
                .unwrap();
            assert_eq!(
                result.await.unwrap().status(),
                StatusCode::OK,
                "{prefix} {user}"
            );
        }
    }
}

#[tokio::test]
async fn registration_exception_does_not_open_other_transport_routes_or_plaintext() {
    let fixture = Fixture::new("grantee-registration-boundaries").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    for prefix in ["/relay/devices/device/api", "/relay/api"] {
        for user in [
            "thread-guest",
            "workspace-guest",
            "device-guest",
            "share-guest",
        ] {
            for (method, path) in [
                (Method::GET, "/transport/browser"),
                (Method::PUT, "/transport/browser"),
                (Method::DELETE, "/transport/browser"),
                (Method::POST, "/transport/browser/extra"),
                (Method::POST, "/transport/owner-session"),
                (Method::POST, "/transport/session"),
                (Method::POST, "/transport/enrollment"),
                (Method::GET, "/transport/trust"),
                (Method::GET, "/transport/grants"),
                (Method::POST, "/transport/device-certificate"),
                (Method::DELETE, "/transport/revocations"),
            ] {
                let response = fixture
                    .request(method, &format!("{prefix}{path}"), Some(user))
                    .header("x-rcd-key", "key")
                    .header("x-rcd-request", "request")
                    .header("x-rcd-enc", "enc")
                    .header("x-rcd-sealed", "ciphertext")
                    .send()
                    .await
                    .unwrap();
                assert!(!response.status().is_success(), "{prefix} {user} {path}");
                assert!(
                    rx.try_recv().is_err(),
                    "unauthorized request forwarded: {path}"
                );
            }
            // Reject plaintext and partial encryption envelopes at the relay.
            for supplied in [
                vec![],
                vec!["x-rcd-key"],
                vec!["x-rcd-key", "x-rcd-request"],
                vec!["x-rcd-request", "x-rcd-enc"],
                vec!["x-rcd-key", "x-rcd-enc"],
            ] {
                let mut request = fixture.request(
                    Method::POST,
                    &format!("{prefix}/transport/browser"),
                    Some(user),
                );
                for name in supplied {
                    request = request.header(name, "value");
                }
                assert!(!request
                    .body("plaintext")
                    .send()
                    .await
                    .unwrap()
                    .status()
                    .is_success());
                assert!(rx.try_recv().is_err());
            }
        }
        for user in [None, Some("stranger")] {
            let response = fixture
                .request(Method::POST, &format!("{prefix}/transport/browser"), user)
                .header("x-rcd-key", "key")
                .header("x-rcd-request", "request")
                .header("x-rcd-enc", "enc")
                .header("x-rcd-sealed", "ciphertext")
                .send()
                .await
                .unwrap();
            assert!(!response.status().is_success());
            assert!(rx.try_recv().is_err());
        }
    }
}

#[tokio::test]
async fn revoked_expired_disabled_and_other_device_rows_cannot_register() {
    let fixture = Fixture::new("grantee-registration-live-rows").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    for mutation in ["revoked", "expired", "other-device", "disabled"] {
        {
            let conn = fixture.state.store.conn.lock().await;
            conn.execute(
                "UPDATE relay_shares SET revoked_at=NULL,expires_at=NULL,device_id='device'",
                [],
            )
            .unwrap();
            conn.execute(
                "UPDATE relay_access_grants SET revoked_at=NULL,expires_at=NULL,device_id='device'",
                [],
            )
            .unwrap();
            conn.execute("UPDATE relay_users SET enabled=1", [])
                .unwrap();
            match mutation {
                "revoked" => {
                    conn.execute("UPDATE relay_shares SET revoked_at='now'", [])
                        .unwrap();
                    conn.execute("UPDATE relay_access_grants SET revoked_at='now'", [])
                        .unwrap();
                }
                "expired" => {
                    conn.execute(
                        "UPDATE relay_shares SET expires_at='2000-01-01T00:00:00Z'",
                        [],
                    )
                    .unwrap();
                    conn.execute(
                        "UPDATE relay_access_grants SET expires_at='2000-01-01T00:00:00Z'",
                        [],
                    )
                    .unwrap();
                }
                "other-device" => {
                    conn.execute("INSERT OR IGNORE INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at) VALUES('other-device','owner','Other device','other-hash','test','now')",[]).unwrap();
                    conn.execute("UPDATE relay_shares SET device_id='other-device'", [])
                        .unwrap();
                    conn.execute(
                        "UPDATE relay_access_grants SET device_id='other-device'",
                        [],
                    )
                    .unwrap();
                }
                _ => {
                    conn.execute("UPDATE relay_users SET enabled=0 WHERE id<>'owner'", [])
                        .unwrap();
                }
            }
        }
        // Explicit target route cannot borrow another device's live rows.
        for user in [
            "thread-guest",
            "workspace-guest",
            "device-guest",
            "share-guest",
        ] {
            let response = fixture
                .request(
                    Method::POST,
                    "/relay/devices/device/api/transport/browser",
                    Some(user),
                )
                .header("x-rcd-key", "key")
                .header("x-rcd-request", "request")
                .header("x-rcd-enc", "enc")
                .header("x-rcd-sealed", "ciphertext")
                .send()
                .await
                .unwrap();
            assert!(!response.status().is_success(), "{mutation} {user}");
            assert!(rx.try_recv().is_err());
        }
    }
}

#[tokio::test]
async fn a_recipient_leaves_access_shared_with_them_and_only_they_can() {
    let fixture = Fixture::new("leave-shared-access").await;
    {
        // Recipients hold account keys, as sharing requires.
        let conn = fixture.state.store.conn.lock().await;
        for user in ["share-guest", "device-guest"] {
            account::store_vault(&conn, user, &json!({"revision":1,"accountKeyId":format!("{user}-key"),"accountPublicKey":"test-public"})).unwrap();
        }
    }
    let leave = |path: &'static str, user: &'static str| {
        let request = fixture.request(Method::POST, path, Some(user));
        async move { request.send().await.unwrap().status() }
    };
    // Neither the owner nor another recipient can leave someone else's access.
    assert_eq!(
        leave("/relay/shares/share/leave", "owner").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        leave("/relay/shares/share/leave", "device-guest").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        leave("/relay/grants/device-guest/leave", "share-guest").await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        leave("/relay/shares/share/leave", "share-guest").await,
        StatusCode::OK
    );
    assert_eq!(
        leave("/relay/grants/device-guest/leave", "device-guest").await,
        StatusCode::OK
    );
    // Leaving twice finds nothing left to leave.
    assert_eq!(
        leave("/relay/shares/share/leave", "share-guest").await,
        StatusCode::NOT_FOUND
    );
    let conn = fixture.state.store.conn.lock().await;
    for (table, id) in [
        ("relay_shares", "share"),
        ("relay_access_grants", "device-guest"),
    ] {
        let revoked: Option<String> = conn
            .query_row(
                &format!("SELECT revoked_at FROM {table} WHERE id=?1"),
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(revoked.is_some(), "{table} {id}");
    }
    let audited: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_security_events WHERE event='shared_access_left'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(audited, 2);
    drop(conn);
    // The recipient's next request through the relay is refused.
    let status = fixture
        .request(
            Method::GET,
            "/relay/devices/device/api/threads/shared-thread",
            Some("share-guest"),
        )
        .send()
        .await
        .unwrap()
        .status();
    assert!(
        matches!(
            status,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ),
        "{status}"
    );
}

#[tokio::test]
async fn sharing_patch_can_restore_null_values_after_failed_device_edits() {
    let fixture = Fixture::new("sharing-null-rollback").await;
    for (table, path, id) in [
        ("relay_shares", "/relay/shares/share", "share"),
        (
            "relay_access_grants",
            "/relay/grants/device-guest",
            "device-guest",
        ),
    ] {
        {
            let conn = fixture.state.store.conn.lock().await;
            conn.execute(&format!("UPDATE {table} SET label='New label',expires_at='2030-01-01T00:00:00Z' WHERE id=?1"), params![id]).unwrap();
        }
        assert_eq!(
            fixture
                .request(Method::PATCH, path, Some("owner"))
                .json(&json!({"threadAccess":"control"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        {
            let conn = fixture.state.store.conn.lock().await;
            let values: (Option<String>, Option<String>) = conn
                .query_row(
                    &format!("SELECT label,expires_at FROM {table} WHERE id=?1"),
                    params![id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(
                values,
                (
                    Some("New label".into()),
                    Some("2030-01-01T00:00:00Z".into())
                )
            );
        }
        assert_eq!(
            fixture
                .request(Method::PATCH, path, Some("owner"))
                .json(&json!({"label":null,"expiresAt":null,"threadAccess":"read"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let conn = fixture.state.store.conn.lock().await;
        let values: (Option<String>, Option<String>, String) = conn
            .query_row(
                &format!("SELECT label,expires_at,thread_access FROM {table} WHERE id=?1"),
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(values, (None, None, "read".into()));
    }
    {
        let conn = fixture.state.store.conn.lock().await;
        conn.execute("UPDATE relay_shares SET workspace_id='new',workspace_label='New',thread_title='New' WHERE id='share'", []).unwrap();
    }
    assert_eq!(
        fixture
            .request(Method::PATCH, "/relay/shares/share", Some("owner"))
            .json(&json!({"workspaceId":null,"workspaceLabel":null,"threadTitle":null}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let conn = fixture.state.store.conn.lock().await;
    let values: (Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT workspace_id,workspace_label,thread_title FROM relay_shares WHERE id='share'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(values, (None, None, None));
}

#[tokio::test]
async fn forwarded_requests_carry_the_authorized_account_and_whether_it_owns_the_device() {
    let fixture = Fixture::new("actor-headers").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    for (user, owner) in [("owner", "1"), ("device-guest", "0")] {
        let request = fixture
            .request(Method::GET, "/relay/devices/device/api/threads", Some(user))
            // A browser cannot speak for the relay.
            .header("x-rcd-actor-owner", "1")
            .header("x-rcd-actor-name", "forged");
        let result = tokio::spawn(async move { request.send().await.unwrap() });
        let raw = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        let frame: Value = serde_json::from_str(&raw).unwrap();
        let headers = &frame["payload"]["headers"];
        assert_eq!(headers["x-rcd-file-actor"], user);
        assert_eq!(headers["x-rcd-actor-owner"], owner);
        assert_eq!(headers["x-rcd-actor-name"], user);
        fixture
            .state
            .pending
            .lock()
            .unwrap()
            .remove(frame["requestId"].as_str().unwrap())
            .unwrap()
            .tx
            .send(json!({"statusCode":200,"body":"[]"}))
            .unwrap();
        assert_eq!(result.await.unwrap().status(), StatusCode::OK);
    }
}

async fn forwarded(
    fixture: &Fixture,
    rx: &mut crate::socket_queue::TestReceiver,
    method: Method,
    path: &str,
    user: &str,
) -> Result<String, StatusCode> {
    let request = fixture.request(method, path, Some(user));
    let mut result = tokio::spawn(async move { request.send().await.unwrap().status() });
    tokio::select! {
        status = &mut result => Err(status.unwrap()),
        raw = rx.recv() => {
            let frame: Value = serde_json::from_str(&raw.unwrap()).unwrap();
            fixture
                .state
                .pending
                .lock()
                .unwrap()
                .remove(frame["requestId"].as_str().unwrap())
                .unwrap()
                .tx
                .send(json!({"statusCode":200,"body":"{}"}))
                .unwrap();
            assert_eq!(result.await.unwrap(), StatusCode::OK);
            Ok(frame["payload"]["path"].as_str().unwrap().to_string())
        }
    }
}

#[tokio::test]
async fn lineage_increments_extend_and_end_workspace_grant_access() {
    let fixture = Fixture::new("lineage-increments").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    let [root, child] = [(); 2].map(|_| Uuid::new_v4().to_string());
    let store = &fixture.state.store;
    // The connect snapshot names only the root; a new agent thread arrives as
    // an increment, in another workspace, inheriting the root's.
    let snapshot = json!({"threadLineage":[{"id":root,"workspaceId":"workspace"}]});
    assert!(store
        .persist_heartbeat("device", &snapshot)
        .await
        .is_empty());
    let path = format!("/relay/devices/device/api/threads/{child}");
    assert!(
        forwarded(&fixture, &mut rx, Method::GET, &path, "workspace-guest")
            .await
            .is_err()
    );
    let added = json!({"threadLineageChanges":{"upsert":[{"id":child,"parentThreadId":root,"workspaceId":"elsewhere"}]}});
    assert!(store.persist_heartbeat("device", &added).await.is_empty());
    assert_eq!(
        forwarded(&fixture, &mut rx, Method::GET, &path, "workspace-guest").await,
        Ok(format!("/api/threads/{child}"))
    );
    // Removing the root cuts the inherited workspace: the child is outside.
    let removed = json!({"threadLineageChanges":{"remove":[root]}});
    assert!(store.persist_heartbeat("device", &removed).await.is_empty());
    assert!(
        forwarded(&fixture, &mut rx, Method::GET, &path, "workspace-guest")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn workspace_grants_reach_threads_the_device_reports_in_that_workspace() {
    let fixture = Fixture::new("workspace-grant-threads").await;
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    let [inside, child, outside, unreported] = [(); 4].map(|_| Uuid::new_v4().to_string());
    {
        let conn = fixture.state.store.conn.lock().await;
        let lineage = json!([
            {"id": inside, "workspaceId": "workspace"},
            {"id": child, "parentThreadId": inside, "workspaceId": "elsewhere"},
            {"id": outside, "workspaceId": "private"},
            {"id": unreported}
        ]);
        thread_groups::replace(&conn, "device", &lineage).unwrap();
        fixture
            .state
            .store
            .lineage
            .replace_json("device", &lineage)
            .unwrap();
        conn.execute(
            "UPDATE relay_access_grants SET thread_access='control',can_create_threads=1 WHERE id='workspace-guest'",
            [],
        )
        .unwrap();
    }
    let base = "/relay/devices/device/api";
    for thread in [&inside, &child] {
        for (method, suffix) in [(Method::GET, ""), (Method::POST, "/prompt")] {
            let path = format!("{base}/threads/{thread}{suffix}");
            assert_eq!(
                forwarded(&fixture, &mut rx, method, &path, "workspace-guest").await,
                Ok(format!("/api/threads/{thread}{suffix}"))
            );
        }
    }
    for thread in [&outside, &unreported] {
        assert!(forwarded(
            &fixture,
            &mut rx,
            Method::GET,
            &format!("{base}/threads/{thread}"),
            "workspace-guest"
        )
        .await
        .is_err());
    }
    for (method, path) in [
        (Method::GET, "/workspaces/workspace/threads"),
        (Method::POST, "/workspaces/workspace/threads"),
        (Method::GET, "/workspaces/workspace/files/tree"),
        // Harness metadata names no resource; any live share reads it.
        (Method::GET, "/agent-runtimes"),
        (Method::GET, "/agent-runtimes/codex/models?cwd=%2Fx"),
    ] {
        assert!(
            forwarded(
                &fixture,
                &mut rx,
                method,
                &format!("{base}{path}"),
                "workspace-guest"
            )
            .await
            .is_ok(),
            "{path}"
        );
    }
    let denied = [
        (Method::POST, "/threads/start".to_string()),
        (Method::GET, "/threads".to_string()),
        (Method::GET, "/workspaces".to_string()),
        (Method::GET, "/workspaces/private/threads".to_string()),
        (Method::POST, "/workspaces/workspace/files/save".to_string()),
        (Method::GET, format!("/threads/{inside}/shell")),
        (Method::POST, format!("/threads/{inside}/shell")),
        (Method::POST, format!("/threads/{inside}/commands")),
        (
            Method::GET,
            format!("/threads/{inside}/linked-files/raw?path=%2Fetc%2Fpasswd"),
        ),
    ];
    for (method, path) in denied {
        assert!(
            forwarded(
                &fixture,
                &mut rx,
                method,
                &format!("{base}{path}"),
                "workspace-guest"
            )
            .await
            .is_err(),
            "{path}"
        );
    }
    // The owner keeps every route, terminals included.
    assert!(forwarded(
        &fixture,
        &mut rx,
        Method::POST,
        &format!("{base}/threads/{inside}/shell"),
        "owner"
    )
    .await
    .is_ok());
    for path in ["/agent-runtimes", "/transport/key"] {
        assert!(
            forwarded(
                &fixture,
                &mut rx,
                Method::GET,
                &format!("{base}{path}"),
                "stranger"
            )
            .await
            .is_err(),
            "{path}"
        );
    }
    // Other recipients never gain the workspace's threads.
    for user in ["thread-guest", "share-guest", "stranger"] {
        assert!(forwarded(
            &fixture,
            &mut rx,
            Method::GET,
            &format!("{base}/threads/{inside}"),
            user
        )
        .await
        .is_err());
    }
}

/// Socket checks read cached decisions (`authz`): with nothing changing a
/// message takes no store lock, and a grant ended through its route closes the
/// socket at the very next message.
#[tokio::test]
async fn a_socket_closes_at_its_next_message_after_its_grant_ends() {
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as ClientMessage};
    let fixture = Fixture::new("socket-revocation").await;
    // Recipients hold account keys, as leaving requires.
    account::store_vault(
        &*fixture.state.store.conn.lock().await,
        "device-guest",
        &json!({"revision":1,"accountKeyId":"device-guest-key","accountPublicKey":"test-public"}),
    )
    .unwrap();
    let (tx, mut device) = crate::socket_queue::test_channel(16);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    let app = Router::new()
        .route("/relay/devices/{device_id}/ws", get(client_ws))
        .with_state(fixture.state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut request = format!("ws://{address}/relay/devices/device/ws")
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", fixture.tokens["device-guest"])
            .parse()
            .unwrap(),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    async fn next_frame(device: &mut crate::socket_queue::TestReceiver) -> Value {
        let raw = tokio::time::timeout(Duration::from_secs(5), device.recv())
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str::<Value>(&raw).unwrap()["type"].clone()
    }
    assert_eq!(next_frame(&mut device).await, "relay.client.connected");
    let ping = || ClientMessage::Text(json!({"type":"supervisor.ping"}).to_string().into());
    socket.send(ping()).await.unwrap();
    assert_eq!(next_frame(&mut device).await, "relay.client.message");
    fixture.state.store.conn.take_sample();
    for _ in 0..3 {
        socket.send(ping()).await.unwrap();
        assert_eq!(next_frame(&mut device).await, "relay.client.message");
    }
    assert_eq!(
        fixture.state.store.conn.take_sample().acquired,
        0,
        "messages read cached decisions"
    );
    let left = fixture
        .request(
            Method::POST,
            "/relay/grants/device-guest/leave",
            Some("device-guest"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(left.status(), StatusCode::OK);
    socket.send(ping()).await.unwrap();
    assert_eq!(
        next_frame(&mut device).await,
        "relay.client.disconnected",
        "the message after the grant ended is not forwarded"
    );
    server.abort();
}

#[tokio::test]
async fn device_requests_are_refused_right_after_access_ends() {
    let fixture = Fixture::new("request-revocation").await;
    // Recipients hold account keys, as leaving requires.
    account::store_vault(
        &*fixture.state.store.conn.lock().await,
        "device-guest",
        &json!({"revision":1,"accountKeyId":"device-guest-key","accountPublicKey":"test-public"}),
    )
    .unwrap();
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    let path = "/relay/devices/device/api/threads";
    for _ in 0..2 {
        assert_eq!(
            forwarded(&fixture, &mut rx, Method::GET, path, "device-guest").await,
            Ok("/api/threads".into())
        );
    }
    let left = fixture
        .request(
            Method::POST,
            "/relay/grants/device-guest/leave",
            Some("device-guest"),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(left.status(), StatusCode::OK);
    assert!(
        forwarded(&fixture, &mut rx, Method::GET, path, "device-guest")
            .await
            .is_err()
    );
    // The owner, until the device is deleted.
    assert_eq!(
        forwarded(&fixture, &mut rx, Method::GET, path, "owner").await,
        Ok("/api/threads".into())
    );
    let deleted = fixture
        .request(Method::DELETE, "/relay/devices/device", Some("owner"))
        .send()
        .await
        .unwrap();
    assert!(deleted.status().is_success(), "{}", deleted.status());
    // Deleting the device also dropped its tunnel; the refusal comes first.
    let status = |user: &'static str, path: &'static str| {
        let request = fixture.request(Method::GET, path, Some(user));
        async move { request.send().await.unwrap().status() }
    };
    assert_eq!(status("owner", path).await, StatusCode::UNAUTHORIZED);
    // A signed-out session is refused at once too.
    let thread = "/relay/devices/device/api/threads/thread";
    let (tx, mut rx) = crate::socket_queue::test_channel(4);
    fixture.state.sockets.write().await.insert(
        "device".into(),
        DeviceSocket {
            tx,
            connection_id: Uuid::new_v4(),
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    fixture.state.store.conn.lock().await.execute_batch(
        "INSERT INTO relay_devices (id,owner_user_id,name,token_hash,token_preview,created_at)
           VALUES ('device','owner','Test device','hash','test','now');
         INSERT INTO relay_access_grants (id,owner_user_id,target_user_id,device_id,scope,thread_id,created_at)
           VALUES ('again','owner','thread-guest','device','thread','thread','now');",
    )
    .unwrap();
    assert_eq!(
        forwarded(&fixture, &mut rx, Method::GET, thread, "thread-guest").await,
        Ok("/api/threads/thread".into())
    );
    security::revoke_session(
        &*fixture.state.store.conn.lock().await,
        &fixture.tokens["thread-guest"],
    )
    .unwrap();
    assert_eq!(
        status("thread-guest", thread).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn browser_backlog_is_isolated_and_queued_events_recheck_access_on_delivery() {
    let f = Fixture::new("socket-browser-backlog").await;
    let id = Uuid::new_v4();
    let event = json!({"type":"thread.turn.updated","threadId":"shared-thread"});
    let bytes = event.to_string().len();
    let mut receivers = Vec::new();
    for client in ["slow", "fast"] {
        let (tx, rx) =
            crate::socket_queue::bounded(8, bytes, f.state.metrics.browser_queues.clone());
        f.state.clients.write().await.insert(
            client.into(),
            ClientSocket {
                tx,
                device_id: "device".into(),
                supervisor_connection_id: id,
                user_id: "share-guest".into(),
                thread_id: Some("shared-thread".into()),
                attached_shell_id: None,
                session_token: f.tokens["share-guest"].clone(),
            },
        );
        receivers.push(rx);
        forward_server_message_to_client(&f.state, "device", id, client, &event).await;
    }
    forward_server_message_to_client(&f.state, "device", id, "slow", &event).await;
    assert!(receivers[0].is_closed());
    assert!(!receivers[1].is_closed());
    let sample = {
        let clients = f.state.clients.read().await;
        assert_eq!(clients.len(), 1);
        f.state
            .metrics
            .browser_queues
            .sample(clients.values().map(|c| &c.tx))
    };
    assert_eq!(
        (sample.bytes, sample.max_bytes, sample.peak, sample.full),
        (bytes, bytes, bytes, 1)
    );
    let queued = receivers[1].try_recv().unwrap();
    assert_eq!(queued.text, event.to_string());
    let allowed = || {
        queued.scope.as_ref().unwrap().allowed(
            &f.state.store,
            &f.tokens["share-guest"],
            "share-guest",
            "device",
            Some("shared-thread"),
        )
    };
    assert!(allowed().await);
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_shares SET revoked_at='now' WHERE id='share'",
            [],
        )
        .unwrap();
    assert!(!allowed().await);
}
