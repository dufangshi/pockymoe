use super::*;
use crate::orgs::tests::{account, uid, PEOPLE};
use std::collections::HashMap;

struct OfferFixture {
    base: String,
    client: reqwest::Client,
    state: Arc<AppState>,
    tokens: HashMap<&'static str, String>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for OfferFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl OfferFixture {
    async fn new(name: &str) -> Self {
        let (state, _dir) = crate::tests::test_app_state(name);
        let mut tokens = HashMap::new();
        {
            let conn = state.store.conn.lock().await;
            conn.execute_batch(
                "INSERT INTO relay_users VALUES ('op','op@test','op','admin',1,NULL,'now','salt','hash');",
            )
            .unwrap();
            for person in PEOPLE {
                let a = account(person);
                conn.execute(
                    "INSERT INTO relay_users VALUES (?1,?2,?3,'user',1,NULL,'now','salt','hash')",
                    params![a.user_id, format!("{person}@test"), person],
                )
                .unwrap();
                // `outsider` never set up an account key.
                if person != "outsider" {
                    conn.execute(
                        "INSERT INTO relay_account_vaults(user_id,vault_json,revision,account_key_id,account_public_key)
                         VALUES (?1,?2,1,?3,?4)",
                        params![
                            a.user_id,
                            json!({"accountKeyId": a.account_key_id, "accountPublicKey": a.account_public_key}).to_string(),
                            a.account_key_id,
                            a.account_public_key
                        ],
                    )
                    .unwrap();
                }
                let token = create_session(&conn, &state.store.session_secret, &a.user_id).unwrap();
                crate::account::mark_session(&conn, &token, crate::account::FULL).unwrap();
                tokens.insert(person, token);
            }
            for (id, owner, name) in [
                ("dev-host", "founder", "Founder PC"),
                ("dev-member", "member", "Member laptop"),
            ] {
                conn.execute(
                    "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
                     VALUES (?1,?2,?3,?4,'tok','2026-01-01T00:00:00Z')",
                    params![id, uid(owner), name, format!("hash-{id}")],
                )
                .unwrap();
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .merge(routes())
            .merge(crate::site_inbox::routes())
            .with_state(state.clone());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            client: reqwest::Client::new(),
            state,
            tokens,
            task,
        }
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        who: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(self.tokens.get(who).map_or(who, String::as_str));
        if let Some(body) = body {
            req = req.json(&body);
        }
        let resp = req.send().await.unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text })),
        )
    }

    async fn offer(&self) -> Value {
        let (status, body) = self
            .call(
                Method::POST,
                "/relay/sandbox-offers",
                "founder",
                Some(json!({
                    "hostDeviceId": "dev-host",
                    "sandboxId": "sbx-0123456789abcdef",
                    "name": "dev-box",
                    "friendUserId": uid("member"),
                    "cpu": 2.0,
                    "memoryBytes": 4_294_967_296_i64,
                    "profile": "standard",
                })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["offer"].clone()
    }

    async fn items(&self, who: &str) -> Vec<Value> {
        let (status, body) = self.call(Method::GET, "/relay/inbox", who, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "sandbox_offer")
            .cloned()
            .collect()
    }

    async fn access(&self, who: &str, method: &str, path: &str) -> Option<String> {
        let conn = self.state.store.conn.lock().await;
        crate::device_request_access_with(
            &conn,
            &uid(who),
            "dev-host",
            &method.parse().unwrap(),
            path,
            &HeaderMap::new(),
            None,
        )
        .filter(|a| crate::route_acl::access_allows(a, &method.parse().unwrap(), path))
        .map(|a| a.kind.to_string())
    }
}

const OFFER_PATH: &str = "/api/transport/sandbox-offers/sbx-0123456789abcdef";

#[tokio::test]
async fn lookup_names_an_account_with_its_key_and_refuses_self_unknown_and_keyless() {
    let f = OfferFixture::new("sandbox-offer-lookup").await;
    let (status, found) = f
        .call(
            Method::GET,
            "/relay/accounts/lookup?username=Member",
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["userId"], uid("member"));
    assert_eq!(found["username"], "member");
    assert_eq!(found["accountKeyId"], account("member").account_key_id);
    assert_eq!(
        found["accountPublicKey"],
        account("member").account_public_key
    );
    for (name, code) in [
        ("founder", "account_is_self"),
        ("nobody", "account_not_found"),
        ("op", "account_not_found"),
        ("outsider", "account_key_missing"),
    ] {
        let (_, body) = f
            .call(
                Method::GET,
                &format!("/relay/accounts/lookup?username={name}"),
                "founder",
                None,
            )
            .await;
        assert_eq!(body["code"], code, "{name}: {body}");
    }
}

#[tokio::test]
async fn only_the_host_owner_offers_and_the_friend_sees_one_actionable_item() {
    let f = OfferFixture::new("sandbox-offer-create").await;
    // Someone else's device cannot be offered from.
    let (status, _) = f
        .call(
            Method::POST,
            "/relay/sandbox-offers",
            "member",
            Some(json!({"hostDeviceId": "dev-host", "sandboxId": "sbx-1", "name": "x", "friendUserId": uid("admin2")})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let offer = f.offer().await;
    assert_eq!(offer["status"], "pending");
    assert_eq!(offer["hostDeviceName"], "Founder PC");
    // The same offer again answers the waiting one; to someone else it is refused.
    assert_eq!(f.offer().await["id"], offer["id"]);
    let (status, body) = f
        .call(
            Method::POST,
            "/relay/sandbox-offers",
            "founder",
            Some(json!({"hostDeviceId": "dev-host", "sandboxId": "sbx-0123456789abcdef", "name": "dev-box", "friendUserId": uid("admin2")})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let items = f.items("member").await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["actionable"], true);
    assert_eq!(items[0]["actorUsername"], "founder");
    assert_eq!(items[0]["payload"]["hostDeviceName"], "Founder PC");
    assert_eq!(items[0]["payload"]["direction"], "incoming");
    assert_eq!(items[0]["payload"]["hostOnline"], false);
    assert_eq!(
        items[0]["payload"]["creatorAccountKeyId"],
        account("founder").account_key_id
    );
    // The owner has nothing to act on while it waits.
    assert!(f.items("founder").await.is_empty());
}

#[tokio::test]
async fn the_friend_reaches_only_the_offer_routes_while_it_waits() {
    let f = OfferFixture::new("sandbox-offer-access").await;
    f.offer().await;
    let kind = Some("sandbox_offer".to_string());
    assert_eq!(f.access("member", "GET", "/api/transport/key").await, kind);
    assert_eq!(f.access("member", "GET", OFFER_PATH).await, kind);
    assert_eq!(
        f.access("member", "POST", &format!("{OFFER_PATH}/accept"))
            .await,
        kind
    );
    for (method, path) in [
        ("GET", "/api/transport/sandbox-offers/sbx-other"),
        ("POST", "/api/transport/sandbox-offers/sbx-other/accept"),
        ("DELETE", OFFER_PATH),
        ("GET", "/api/threads"),
        ("GET", "/api/transport/sandboxes"),
        ("GET", "/api/environments"),
        ("POST", "/api/sandboxes"),
        (
            "GET",
            "/api/transport/sandbox-offers/sbx-0123456789abcdef/../x",
        ),
    ] {
        assert_eq!(
            f.access("member", method, path).await,
            None,
            "{method} {path}"
        );
    }
    // Registration passes only as an encrypted request (`grantee_registration_request`).
    {
        let conn = f.state.store.conn.lock().await;
        assert!(crate::device_request_access_with(
            &conn,
            &uid("member"),
            "dev-host",
            &Method::POST,
            "/api/transport/browser",
            &HeaderMap::new(),
            None,
        )
        .is_some());
        assert!(reader(&conn, &uid("member"), "dev-host"));
        assert!(!reader(&conn, &uid("admin2"), "dev-host"));
    }
    assert_eq!(f.access("admin2", "GET", OFFER_PATH).await, None);
    assert_eq!(f.access("admin2", "GET", "/api/transport/key").await, None);
}

#[tokio::test]
async fn declining_ends_access_and_tells_the_owner() {
    let f = OfferFixture::new("sandbox-offer-decline").await;
    let offer = f.offer().await;
    let id = offer["id"].as_str().unwrap();
    // Only the friend declines.
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/decline"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/decline"),
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offer"]["status"], "declined");
    assert_eq!(f.access("member", "GET", OFFER_PATH).await, None);
    let mine = f.items("member").await;
    assert_eq!(mine[0]["actionable"], false);
    assert_eq!(mine[0]["status"], "declined");
    let owner = f.items("founder").await;
    assert_eq!(owner.len(), 1);
    assert_eq!(owner[0]["status"], "declined");
    assert_eq!(owner[0]["actorUsername"], "member");
    assert_eq!(owner[0]["payload"]["direction"], "outgoing");
    // An answered offer cannot be accepted or cancelled any more.
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/accept"),
            "member",
            Some(json!({"deviceId": "dev-member"})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/cancel"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[tokio::test]
async fn accepting_records_the_friends_own_device_and_cancel_withdraws() {
    let f = OfferFixture::new("sandbox-offer-accept").await;
    let offer = f.offer().await;
    let id = offer["id"].as_str().unwrap();
    // Not someone else's device.
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/accept"),
            "member",
            Some(json!({"deviceId": "dev-host"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/accept"),
            "member",
            Some(json!({"deviceId": "dev-member"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offer"]["status"], "accepted");
    assert_eq!(body["offer"]["deviceId"], "dev-member");
    // Repeating it answers again.
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{id}/accept"),
            "member",
            Some(json!({"deviceId": "dev-member"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.access("member", "GET", OFFER_PATH).await, None);
    assert_eq!(f.items("founder").await[0]["status"], "accepted");

    // A second sandbox: the owner withdraws it before an answer.
    let (status, body) = f
        .call(
            Method::POST,
            "/relay/sandbox-offers",
            "founder",
            Some(json!({"hostDeviceId": "dev-host", "sandboxId": "sbx-2", "name": "two", "friendUserId": uid("member")})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let second = body["offer"]["id"].as_str().unwrap().to_string();
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{second}/cancel"),
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/sandbox-offers/{second}/cancel"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["offer"]["status"], "cancelled");
    let items = f.items("member").await;
    assert!(items.iter().all(|i| i["actionable"] == false));
    let (_, listed) = f
        .call(
            Method::GET,
            "/relay/sandbox-offers?deviceId=dev-host",
            "founder",
            None,
        )
        .await;
    assert_eq!(listed["offers"].as_array().unwrap().len(), 2);
}
