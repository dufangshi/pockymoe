//! Relay org routes against a disposable store, signing with the PR 1 org
//! vector keys (`test-fixtures/account-key-v2.json`, `org.keys`).
use super::*;
use p256::{
    ecdsa::{signature::Signer, Signature, SigningKey},
    pkcs8::DecodePrivateKey,
};
use pockymoe_protocol::org::{
    membership_signing_input, revocation_signing_input, roster_signing_input, OrgAccount,
};

pub(crate) fn vectors() -> Value {
    let all: Value =
        serde_json::from_str(include_str!("../test-fixtures/account-key-v2.json")).unwrap();
    all["org"].clone()
}

pub(crate) fn key(name: &str) -> SigningKey {
    let pkcs8 = vectors()["keys"][name]["privateKeyPkcs8"]
        .as_str()
        .unwrap()
        .to_string();
    SigningKey::from_pkcs8_der(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(pkcs8)
            .unwrap(),
    )
    .unwrap()
}

pub(crate) fn account(name: &str) -> OrgAccount {
    serde_json::from_value(json!({
        "userId": vectors()["keys"][name]["userId"],
        "label": vectors()["keys"][name]["label"],
        "accountKeyId": vectors()["keys"][name]["accountKeyId"],
        "accountPublicKey": vectors()["keys"][name]["accountPublicKey"],
    }))
    .unwrap()
}

pub(crate) fn uid(name: &str) -> String {
    account(name).user_id
}

pub(crate) fn kid(name: &str) -> String {
    account(name).account_key_id
}

pub(crate) fn sign(name: &str, input: &str) -> String {
    let signature: Signature = key(name).sign(input.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.to_bytes())
}

pub(crate) fn roster(
    org: &str,
    revision: u64,
    prev: Option<&Roster>,
    admins: &[&str],
    signer: &str,
) -> Roster {
    let mut admins: Vec<_> = admins.iter().map(|a| account(a)).collect();
    admins.sort_by(|a, b| a.account_key_id.cmp(&b.account_key_id));
    let mut r = Roster {
        version: 1,
        org_id: org.into(),
        revision,
        prev_hash: prev.map(records::roster_hash),
        admins,
        closed: false,
        created_at: prev.map_or(now_ms(), |p| p.created_at.max(now_ms())),
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &roster_signing_input(&r));
    r
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn certificate(
    org: &str,
    project: &str,
    member: &str,
    role: ProjectRole,
    signer: &str,
    revision: u64,
    issued_at: i64,
) -> MembershipCertificate {
    let mut c = MembershipCertificate {
        version: 1,
        org_id: org.into(),
        project_id: project.into(),
        member: account(member),
        role,
        issued_at,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    c.signature = sign(signer, &membership_signing_input(&c));
    c
}

pub(crate) fn revocation(
    org: &str,
    kind: RevocationKind,
    subject: &str,
    revoked_at: i64,
    signer: &str,
    revision: u64,
) -> OrgRevocation {
    let mut r = OrgRevocation {
        version: 1,
        org_id: org.into(),
        kind,
        subject_id: subject.into(),
        revoked_at,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &revocation_signing_input(&r));
    r
}

pub(crate) fn membership_revocation(
    org: &str,
    project: &str,
    member: &str,
    at: i64,
    signer: &str,
    revision: u64,
) -> OrgRevocation {
    revocation(
        org,
        RevocationKind::Membership,
        &membership_subject(project, &kid(member)),
        at,
        signer,
        revision,
    )
}

pub(crate) fn v<T: Serialize>(record: &T) -> Value {
    serde_json::to_value(record).unwrap()
}

pub(crate) fn code(name: &str) -> String {
    share_verification::safety_code(&kid(name))
}

pub(crate) const PEOPLE: [&str; 4] = ["founder", "admin2", "member", "outsider"];

pub(crate) struct Fixture {
    pub(crate) base: String,
    pub(crate) client: reqwest::Client,
    pub(crate) state: Arc<AppState>,
    pub(crate) tokens: HashMap<&'static str, String>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Fixture {
    pub(crate) async fn new(name: &str) -> Self {
        let (state, _dir) = crate::tests::test_app_state(name);
        let mut tokens = HashMap::new();
        {
            let conn = state.store.conn.lock().await;
            conn.execute_batch(
                "INSERT INTO relay_users VALUES ('op','op@test','op','admin',1,NULL,'now','salt','hash');
                 INSERT INTO relay_users VALUES ('nokey','nokey@test','nokey','user',1,NULL,'now','salt','hash');",
            )
            .unwrap();
            for person in PEOPLE {
                let a = account(person);
                conn.execute(
                    "INSERT INTO relay_users VALUES (?1,?2,?3,'user',1,NULL,'now','salt','hash')",
                    params![a.user_id, format!("{person}@test"), person],
                )
                .unwrap();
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
                let token = create_session(&conn, &state.store.session_secret, &a.user_id).unwrap();
                account::mark_session(&conn, &token, account::FULL).unwrap();
                tokens.insert(person, token);
            }
            tokens.insert(
                "op",
                create_session(&conn, &state.store.session_secret, "op").unwrap(),
            );
            let token = create_session(&conn, &state.store.session_secret, "nokey").unwrap();
            account::mark_session(&conn, &token, account::FULL).unwrap();
            tokens.insert("nokey", token);
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // Attachments and the access they give (org_access_tests) use the same
        // people and records.
        let app = Router::new()
            .merge(routes())
            .merge(crate::org_access::routes())
            .merge(crate::org_devices::routes())
            .merge(crate::project_peer::routes())
            .merge(crate::sandboxes::routes())
            // Device setup, bootstrap, token rotation and certificates.
            .merge(crate::auth_api::device_routes())
            .merge(crate::admin::routes())
            .merge(crate::workbench::routes())
            // The device owner's public key (`owner-account`), which a project member's browser reads.
            .merge(crate::account::routes())
            .route("/relay/access", get(crate::relay_access))
            .route("/relay/portal", get(crate::portal))
            .route("/relay/devices", get(crate::list_devices))
            .route(
                "/relay/devices/{device_id}",
                axum::routing::delete(crate::delete_device),
            )
            .route(
                "/relay/devices/{device_id}/api/{*rest}",
                axum::routing::any(crate::device_api),
            )
            .route("/supervisor/tunnel", get(crate::supervisor_tunnel))
            .route("/relay/devices/{device_id}/ws", get(crate::client_ws))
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

    /// A request as `who`. A roster revision that adds exactly one admin to
    /// the stored head goes the way the Web sends it (docs/orgs-and-projects.md):
    /// an admin invitation from `who` that the added member accepts; the relay
    /// refuses it as a plain revision. `raw_call` sends it as it is.
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        who: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        if method == Method::POST {
            if let (Some(org), Some(roster)) = (
                path.strip_prefix("/relay/orgs/")
                    .and_then(|rest| rest.strip_suffix("/rosters")),
                body.as_ref().and_then(|b| b.get("roster")),
            ) {
                if let Some(target) = self.single_added_admin(org, roster).await {
                    let (status, invitation) = self
                        .raw_call(
                            Method::POST,
                            &format!("/relay/orgs/{org}/admin-invitations"),
                            who,
                            Some(json!({"targetUserId": target.0, "roster": roster})),
                        )
                        .await;
                    if !status.is_success() {
                        return (status, invitation);
                    }
                    let id = invitation["id"].as_str().unwrap().to_string();
                    return self
                        .raw_call(
                            Method::POST,
                            &format!("/relay/orgs/{org}/admin-invitations/{id}/accept"),
                            &target.1,
                            None,
                        )
                        .await;
                }
            }
        }
        self.raw_call(method, path, who, body).await
    }

    /// The (user ID, username) a revision adds as the only new admin directly
    /// after the stored head, if it is that and the person has an account.
    async fn single_added_admin(&self, org: &str, roster: &Value) -> Option<(String, String)> {
        let roster: Roster = serde_json::from_value(roster.clone()).ok()?;
        let conn = self.state.store.conn.lock().await;
        let (revision, head): (i64, String) = conn
            .query_row(
                "SELECT revision,roster_json FROM relay_org_rosters WHERE org_id=?1
                 ORDER BY revision DESC LIMIT 1",
                [org],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()?;
        let head: Roster = serde_json::from_str(&head).ok()?;
        if roster.revision as i64 != revision + 1 || roster.closed {
            return None;
        }
        let added: Vec<&str> = roster
            .admins
            .iter()
            .filter(|a| !head.admins.iter().any(|h| h.user_id == a.user_id))
            .map(|a| a.user_id.as_str())
            .collect();
        let [target] = added.as_slice() else {
            return None;
        };
        let username: String = conn
            .query_row(
                "SELECT username FROM relay_users WHERE id=?1",
                [target],
                |row| row.get(0),
            )
            .ok()?;
        Some((target.to_string(), username))
    }

    pub(crate) async fn raw_call(
        &self,
        method: Method,
        path: &str,
        who: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut request = self
            .client
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(self.tokens.get(who).map_or(who, String::as_str));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let value = response.json().await.unwrap_or(Value::Null);
        // No org or sandbox route ever answers a device token
        // (docs/sandboxes.md: tokens go to the provisioner only).
        assert!(
            !holds_device_token(&value.to_string()),
            "{path} answered a device token: {value}"
        );
        (status, value)
    }

    pub(crate) async fn ok(
        &self,
        method: Method,
        path: &str,
        who: &str,
        body: Option<Value>,
    ) -> Value {
        let (status, value) = self.call(method, path, who, body).await;
        assert!(status.is_success(), "{path} as {who}: {status} {value}");
        value
    }

    pub(crate) async fn sql<T: rusqlite::types::FromSql>(&self, query: &str) -> T {
        self.state
            .store
            .conn
            .lock()
            .await
            .query_row(query, [], |row| row.get(0))
            .unwrap()
    }

    /// An org named "Acme" with the founder as its first admin, after genesis.
    pub(crate) async fn org(&self) -> (String, Roster) {
        let org = self
            .ok(
                Method::POST,
                "/relay/admin/orgs",
                "op",
                Some(json!({"name": "Acme", "firstAdmin": "founder"})),
            )
            .await;
        let id = org["id"].as_str().unwrap().to_string();
        let genesis = roster(&id, 1, None, &["founder"], "founder");
        self.ok(
            Method::POST,
            &format!("/relay/orgs/{id}/rosters"),
            "founder",
            Some(json!({"roster": v(&genesis)})),
        )
        .await;
        (id, genesis)
    }

    /// The founder invites `who`, who accepts with the founder's code, and the
    /// founder approves with theirs.
    pub(crate) async fn join(&self, org: &str, who: &str) {
        self.ok(
            Method::POST,
            &format!("/relay/orgs/{org}/invitations"),
            "founder",
            Some(json!({"login": who, "role": "member"})),
        )
        .await;
        let mine = self.ok(Method::GET, "/relay/invitations", who, None).await;
        let id = mine["invitations"][0]["id"].as_str().unwrap().to_string();
        self.ok(
            Method::POST,
            &format!("/relay/invitations/{id}/accept"),
            who,
            Some(json!({"adminAccountKeyId": kid("founder"), "safetyCode": code("founder")})),
        )
        .await;
        self.ok(
            Method::POST,
            &format!("/relay/orgs/{org}/invitations/{id}/approve"),
            "founder",
            Some(json!({"safetyCode": code(who)})),
        )
        .await;
    }

    pub(crate) async fn project(&self, org: &str, name: &str) -> String {
        let project = self
            .ok(
                Method::POST,
                &format!("/relay/orgs/{org}/projects"),
                "founder",
                Some(json!({"name": name})),
            )
            .await;
        project["id"].as_str().unwrap().to_string()
    }
}

/// Whether `text` holds a whole `rcd_` device token (32 base64url
/// characters), not a preview such as `rcd_egG...1Ub4`.
pub(crate) fn holds_device_token(text: &str) -> bool {
    text.match_indices("rcd_").any(|(at, _)| {
        text[at + 4..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .count()
            >= 32
    })
}

pub(crate) fn code_of(body: &Value) -> Option<&str> {
    body["code"].as_str()
}

#[tokio::test]
async fn only_the_operator_creates_orgs_and_only_the_named_admin_signs_the_genesis() {
    let f = Fixture::new("orgs-genesis").await;
    let create = json!({"name": "Acme", "firstAdmin": "founder"});
    // People cannot create orgs, and the operator cannot use org routes.
    let (status, _) = f
        .call(
            Method::POST,
            "/relay/admin/orgs",
            "founder",
            Some(create.clone()),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = f.call(Method::GET, "/relay/orgs", "op", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // The first admin must exist and hold an account key.
    let (status, _) = f
        .call(
            Method::POST,
            "/relay/admin/orgs",
            "op",
            Some(json!({"name": "X", "firstAdmin": "ghost"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = f
        .call(
            Method::POST,
            "/relay/admin/orgs",
            "op",
            Some(json!({"name": "X", "firstAdmin": "nokey"})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("account_key_required"))
    );
    let (status, body) = f
        .call(
            Method::POST,
            "/relay/admin/orgs",
            "op",
            Some(json!({"name": "", "firstAdmin": "founder"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    let org = f
        .ok(Method::POST, "/relay/admin/orgs", "op", Some(create))
        .await;
    let id = org["id"].as_str().unwrap().to_string();
    assert!(records::valid_uuid(&id));
    assert_eq!(org["state"], "awaitingGenesis");
    assert_eq!(org["firstAdminUsername"], "founder");
    let mine = f.ok(Method::GET, "/relay/orgs", "founder", None).await;
    assert_eq!(mine["orgs"][0]["id"], id.as_str());
    assert_eq!(mine["orgs"][0]["awaitingGenesis"], true);
    assert_eq!(mine["orgs"][0]["namedFirstAdmin"], true);
    // Nobody else sees it.
    let others = f.ok(Method::GET, "/relay/orgs", "member", None).await;
    assert_eq!(others["orgs"], json!([]));
    let (status, _) = f
        .call(Method::GET, &format!("/relay/orgs/{id}"), "member", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let path = format!("/relay/orgs/{id}/rosters");
    let submit = |who: &'static str, r: Roster| {
        let path = path.clone();
        let f = &f;
        async move {
            f.call(Method::POST, &path, who, Some(json!({"roster": v(&r)})))
                .await
        }
    };
    // Someone else's valid genesis of themselves is refused.
    let (status, _) = submit("member", roster(&id, 1, None, &["member"], "member")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The named admin must sign with their own key...
    let (status, body) = submit("founder", roster(&id, 1, None, &["admin2"], "admin2")).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("signer_not_caller"))
    );
    // ...and list exactly themselves.
    let (status, body) = submit(
        "founder",
        roster(&id, 1, None, &["founder", "admin2"], "founder"),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("genesis_signer_mismatch"))
    );
    let mut other_user = roster(&id, 1, None, &["founder"], "founder");
    other_user.admins[0].user_id = uid("member");
    other_user.signature = sign("founder", &roster_signing_input(&other_user));
    let (status, body) = submit("founder", other_user).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("genesis_signer_mismatch"))
    );
    // A bad signature or another org's ID is refused by the protocol checks.
    let mut forged = roster(&id, 1, None, &["founder"], "founder");
    forged.signature = sign("founder", "something else");
    let (status, body) = submit("founder", forged).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_bad_signature"))
    );
    let (status, body) = submit(
        "founder",
        roster(
            "5d4c3b2a-1f0e-4d9c-8b7a-6f5e4d3c2b1a",
            1,
            None,
            &["founder"],
            "founder",
        ),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("org_mismatch"))
    );
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": {"version": 1}})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("org_record_malformed"))
    );
    assert_eq!(
        f.sql::<i64>("SELECT COUNT(*) FROM relay_org_rosters").await,
        0
    );

    // The real genesis, stored verbatim; repeating it changes nothing.
    let genesis = roster(&id, 1, None, &["founder"], "founder");
    let (status, body) = submit("founder", genesis.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["org"]["state"], "active");
    assert_eq!(
        body["rosterPin"]["rosterHash"],
        records::roster_hash(&genesis)
    );
    let (_, body) = submit("founder", genesis.clone()).await;
    assert_eq!(body["unchanged"], true);
    let stored: String = f.sql("SELECT roster_json FROM relay_org_rosters").await;
    assert_eq!(records::parse::<Roster>(&stored).unwrap(), genesis);
    let mine = f.ok(Method::GET, "/relay/orgs", "founder", None).await;
    assert_eq!(mine["orgs"][0]["role"], "admin");
    let members = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{id}/members"),
            "founder",
            None,
        )
        .await;
    assert_eq!(members["members"][0]["role"], "admin");
    assert_eq!(members["members"][0]["accountKeyId"], kid("founder"));

    // The operator lists it with counts and can disable writes.
    let list = f.ok(Method::GET, "/relay/admin/orgs", "op", None).await;
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["adminCount"], 1);
    assert_eq!(list["items"][0]["memberCount"], 1);
    assert_eq!(list["items"][0]["state"], "active");
    assert!(list["items"][0]["lastActiveAt"].is_string());
    let (status, _) = f
        .call(Method::GET, "/relay/admin/orgs", "founder", None)
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let disabled = f
        .ok(
            Method::POST,
            &format!("/relay/admin/orgs/{id}/disable"),
            "op",
            None,
        )
        .await;
    assert_eq!(disabled["state"], "disabled");
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{id}/projects"),
            "founder",
            Some(json!({"name": "Web"})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_disabled"))
    );
    f.ok(
        Method::POST,
        &format!("/relay/admin/orgs/{id}/enable"),
        "op",
        None,
    )
    .await;
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{id}/projects"),
        "founder",
        Some(json!({"name": "Web"})),
    )
    .await;
    let actions: i64 = f
        .sql("SELECT COUNT(*) FROM relay_admin_actions WHERE action IN ('org.created','org.disabled','org.enabled')")
        .await;
    assert_eq!(actions, 3);
}

#[tokio::test]
async fn sessions_without_a_full_account_are_refused() {
    let f = Fixture::new("orgs-sessions").await;
    let (state, conn) = (&f.state, f.state.store.conn.lock().await);
    let setup = create_session(&conn, &state.store.session_secret, &uid("member")).unwrap();
    drop(conn);
    let (status, body) = f.call(Method::GET, "/relay/orgs", &setup, None).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("forbidden"))
    );
    let (status, _) = f.call(Method::GET, "/relay/orgs", "nobody", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn invitations_check_safety_codes_both_ways_and_do_not_reveal_accounts() {
    let f = Fixture::new("orgs-invitations").await;
    let (org, _) = f.org().await;
    let invitations = format!("/relay/orgs/{org}/invitations");
    // Same answer for an account, an unknown login and a repeat.
    for login in ["member", "ghost@nowhere.test", "MEMBER@test", "member"] {
        let (status, body) = f
            .call(
                Method::POST,
                &invitations,
                "founder",
                Some(json!({"login": login, "role": "member"})),
            )
            .await;
        assert_eq!(
            (status, body),
            (StatusCode::ACCEPTED, json!({"ok": true})),
            "{login}"
        );
    }
    let list = f.ok(Method::GET, &invitations, "founder", None).await;
    let items = list["invitations"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items
        .iter()
        .all(|i| i["status"] == "sent" && i["userId"].is_null()));
    // Only admins invite; non-members learn nothing.
    let (status, _) = f
        .call(
            Method::POST,
            &invitations,
            "outsider",
            Some(json!({"login": "admin2", "role": "member"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = f
        .call(
            Method::POST,
            &invitations,
            "founder",
            Some(json!({"login": "x", "role": "owner"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The invitee sees the org's admins to compare a code with.
    let mine = f
        .ok(Method::GET, "/relay/invitations", "member", None)
        .await;
    let invitation = &mine["invitations"][0];
    let id = invitation["id"].as_str().unwrap().to_string();
    assert_eq!(invitation["orgName"], "Acme");
    assert_eq!(invitation["invitedByUsername"], "founder");
    assert_eq!(invitation["admins"][0]["accountKeyId"], kid("founder"));
    assert_eq!(invitation["admins"][0]["username"], "founder");
    assert_eq!(invitation["rosterPin"]["revision"], 1);
    let pin = invitation["rosterPin"].clone();
    let accept = format!("/relay/invitations/{id}/accept");
    let (status, _) = f
        .call(Method::POST, &accept, "outsider", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = f
        .call(Method::POST, &accept, "member", Some(json!({})))
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("safety_code_required"))
    );
    let (status, body) = f
        .call(
            Method::POST,
            &accept,
            "member",
            Some(json!({"adminAccountKeyId": kid("founder"), "safetyCode": code("member")})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("safety_code_mismatch"))
    );
    let (status, body) = f
        .call(
            Method::POST,
            &accept,
            "member",
            Some(json!({"adminAccountKeyId": kid("member"), "safetyCode": code("member")})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("not_an_admin"))
    );
    let (status, body) = f
        .call(
            Method::POST,
            &accept,
            "member",
            Some(json!({"adminAccountKeyId": kid("founder"), "safetyCode": code("founder"),
                        "rosterPin": {"revision": 1, "rosterHash": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("roster_changed"))
    );
    let accepted = f
        .ok(
            Method::POST,
            &accept,
            "member",
            Some(json!({"adminAccountKeyId": kid("founder"),
                        "safetyCode": code("founder").to_lowercase().replace(' ', "-"),
                        "rosterPin": pin})),
        )
        .await;
    assert_eq!(accepted["rosters"].as_array().unwrap().len(), 1);
    assert_eq!(accepted["rosterPin"]["revision"], 1);

    // The admin reads the invitee's key and confirms their code.
    let account = f
        .ok(
            Method::GET,
            &format!("{invitations}/{id}/recipient-account"),
            "founder",
            None,
        )
        .await;
    assert_eq!(account["accountKeyId"], kid("member"));
    let approve = format!("{invitations}/{id}/approve");
    let (status, _) = f
        .call(
            Method::POST,
            &approve,
            "member",
            Some(json!({"safetyCode": code("member")})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = f
        .call(Method::POST, &approve, "founder", Some(json!({})))
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("safety_code_required"))
    );
    let (status, body) = f
        .call(
            Method::POST,
            &approve,
            "founder",
            Some(json!({"safetyCode": code("founder")})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("safety_code_mismatch"))
    );
    let approved = f
        .ok(
            Method::POST,
            &approve,
            "founder",
            Some(json!({"safetyCode": code("member")})),
        )
        .await;
    assert_eq!(approved["role"], "member");
    assert!(approved["verifiedAt"].is_string());
    let list = f.ok(Method::GET, &invitations, "founder", None).await;
    let row = list["invitations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == id.as_str())
        .unwrap()
        .clone();
    assert_eq!(
        (row["status"].as_str(), row["username"].as_str()),
        (Some("approved"), Some("member"))
    );
    assert!(row["inviteeVerifiedAt"].is_string());
    // Members see names and roles only; admins also see keys.
    let members = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/members"),
            "member",
            None,
        )
        .await;
    let names: Vec<_> = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["username"].clone())
        .collect();
    assert_eq!(names, vec![json!("founder"), json!("member")]);
    assert!(members["members"][0].get("accountKeyId").is_none());
    assert!(members["members"][0].get("accountPublicKey").is_none());
    // Admins read the key the member's vault holds now with its public key,
    // which their browsers sign into certificates and roster revisions.
    let seen = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/members"),
            "founder",
            None,
        )
        .await;
    let member = seen["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["username"] == "member")
        .unwrap();
    assert_eq!(member["accountKeyId"], kid("member"));
    assert_eq!(member["currentAccountKeyId"], kid("member"));
    assert_eq!(
        member["accountPublicKey"]
            .as_str()
            .map(records::account_key_id),
        Some(Ok(kid("member")))
    );

    // A key that changes between accepting and approving is refused.
    f.ok(
        Method::POST,
        &invitations,
        "founder",
        Some(json!({"login": "admin2", "role": "admin"})),
    )
    .await;
    let mine = f
        .ok(Method::GET, "/relay/invitations", "admin2", None)
        .await;
    let id2 = mine["invitations"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(mine["invitations"][0]["role"], "admin");
    f.ok(
        Method::POST,
        &format!("/relay/invitations/{id2}/accept"),
        "admin2",
        Some(json!({"adminAccountKeyId": kid("founder"), "safetyCode": code("founder")})),
    )
    .await;
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_account_vaults SET account_key_id=?1 WHERE user_id=?2",
            params![kid("outsider"), uid("admin2")],
        )
        .unwrap();
    let (status, body) = f
        .call(
            Method::POST,
            &format!("{invitations}/{id2}/approve"),
            "founder",
            Some(json!({"safetyCode": code("outsider")})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("account_key_changed"))
    );

    // Declining ends an invitation; it cannot be accepted afterwards.
    f.ok(
        Method::POST,
        &invitations,
        "founder",
        Some(json!({"login": "outsider", "role": "member"})),
    )
    .await;
    let mine = f
        .ok(Method::GET, "/relay/invitations", "outsider", None)
        .await;
    let id3 = mine["invitations"][0]["id"].as_str().unwrap().to_string();
    f.ok(
        Method::POST,
        &format!("/relay/invitations/{id3}/decline"),
        "outsider",
        None,
    )
    .await;
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/invitations/{id3}/accept"),
            "outsider",
            Some(json!({"adminAccountKeyId": kid("founder"), "safetyCode": code("founder")})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Cancelled and expired invitations cannot be accepted either.
    f.ok(
        Method::POST,
        &invitations,
        "founder",
        Some(json!({"login": "outsider", "role": "member"})),
    )
    .await;
    let mine = f
        .ok(Method::GET, "/relay/invitations", "outsider", None)
        .await;
    let id4 = mine["invitations"][0]["id"].as_str().unwrap().to_string();
    f.ok(
        Method::DELETE,
        &format!("{invitations}/{id4}"),
        "founder",
        None,
    )
    .await;
    let mine = f
        .ok(Method::GET, "/relay/invitations", "outsider", None)
        .await;
    assert_eq!(mine["invitations"], json!([]));
    f.ok(
        Method::POST,
        &invitations,
        "founder",
        Some(json!({"login": "outsider", "role": "member"})),
    )
    .await;
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_org_invitations SET expires_at='2000-01-01T00:00:00.000Z' WHERE status='sent'",
            [],
        )
        .unwrap();
    let mine = f
        .ok(Method::GET, "/relay/invitations", "outsider", None)
        .await;
    assert_eq!(mine["invitations"], json!([]));
    let list = f.ok(Method::GET, &invitations, "founder", None).await;
    assert!(list["invitations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["status"] == "expired"));
}

#[tokio::test]
async fn roster_revisions_promote_only_confirmed_members_and_extend_the_chain() {
    let f = Fixture::new("orgs-rosters").await;
    let (org, r1) = f.org().await;
    let path = format!("/relay/orgs/{org}/rosters");
    // admin2 is not a member yet: there is nobody to invite.
    let r2 = roster(&org, 2, Some(&r1), &["founder", "admin2"], "founder");
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&r2)})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    f.join(&org, "admin2").await;
    // A plain revision never makes anyone an admin; an admin invitation the
    // member accepts does.
    let (status, body) = f
        .raw_call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&r2)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("admin_invitation_required"))
    );
    f.join(&org, "member").await;
    // A member cannot sign the next revision; a gap or a broken link is refused.
    let by_member = roster(&org, 2, Some(&r1), &["founder", "member"], "member");
    let (status, body) = f
        .raw_call(
            Method::POST,
            &path,
            "member",
            Some(json!({"roster": v(&by_member)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_signer_not_admin"))
    );
    let gap = roster(&org, 3, Some(&r2), &["founder", "admin2"], "founder");
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&gap)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("roster_gap"))
    );
    let mut broken = r2.clone();
    broken.prev_hash = Some(records::roster_hash(&by_member));
    broken.signature = sign("founder", &roster_signing_input(&broken));
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&broken)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("roster_broken"))
    );
    // The founder promotes admin2.
    f.ok(
        Method::POST,
        &path,
        "founder",
        Some(json!({"roster": v(&r2)})),
    )
    .await;
    let members = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/members"),
            "admin2",
            None,
        )
        .await;
    let role = |name: &str| {
        members["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["username"] == name)
            .unwrap()["role"]
            .clone()
    };
    assert_eq!(
        (role("founder"), role("admin2"), role("member")),
        (json!("admin"), json!("admin"), json!("member"))
    );
    // admin2 removes the founder; the founder is a member and no longer an admin.
    let r3 = roster(&org, 3, Some(&r2), &["admin2"], "admin2");
    f.ok(
        Method::POST,
        &path,
        "admin2",
        Some(json!({"roster": v(&r3)})),
    )
    .await;
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org}/projects"),
            "founder",
            Some(json!({"name": "Web"})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_admin_required"))
    );
    let state = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/state"),
            "member",
            None,
        )
        .await;
    assert_eq!(state["rosters"].as_array().unwrap().len(), 3);
    assert_eq!(state["state"], "active");
    let chain: Vec<Roster> = serde_json::from_value(state["rosters"].clone()).unwrap();
    assert!(VerifiedChain::verify(&chain, None)
        .unwrap()
        .is_admin(&kid("admin2")));
}

/// An invitation that says "join as admin", once the invitee accepted it, is
/// their consent: the approving admin commits the revision adding them in the
/// same step. Nothing wider: not for a member-role invitation, not for anyone
/// besides the invitee, and not from a stale head.
#[tokio::test]
async fn approving_an_accepted_admin_invitation_commits_the_admin_revision() {
    let f = Fixture::new("orgs-admin-approval").await;
    let (org, r1) = f.org().await;
    let invite = |who: &'static str, role: &'static str| {
        let f = &f;
        let org = org.clone();
        async move {
            f.ok(
                Method::POST,
                &format!("/relay/orgs/{org}/invitations"),
                "founder",
                Some(json!({"login": who, "role": role})),
            )
            .await;
            let mine = f.ok(Method::GET, "/relay/invitations", who, None).await;
            let invitation = &mine["invitations"][0];
            assert_eq!(invitation["role"], role);
            let id = invitation["id"].as_str().unwrap().to_string();
            f.ok(
                Method::POST,
                &format!("/relay/invitations/{id}/accept"),
                who,
                Some(json!({"adminAccountKeyId": kid("founder"), "safetyCode": code("founder")})),
            )
            .await;
            format!("/relay/orgs/{org}/invitations/{id}/approve")
        }
    };
    let roles = |members: &Value| -> Vec<(String, String)> {
        let mut out: Vec<_> = members["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["username"].as_str().unwrap().to_string(),
                    m["role"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        out.sort();
        out
    };
    let members_path = format!("/relay/orgs/{org}/members");

    // A member-role invitation cannot carry an admin revision.
    let approve_member = invite("member", "member").await;
    let r2_member = roster(&org, 2, Some(&r1), &["founder", "member"], "founder");
    let (status, body) = f
        .call(
            Method::POST,
            &approve_member,
            "founder",
            Some(json!({"safetyCode": code("member"), "roster": v(&r2_member)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("admin_invitation_required"))
    );
    let joined = f
        .ok(
            Method::POST,
            &approve_member,
            "founder",
            Some(json!({"safetyCode": code("member")})),
        )
        .await;
    assert_eq!(
        (joined["role"].clone(), joined["invitedRole"].clone()),
        (json!("member"), json!("member"))
    );
    assert!(joined.get("rosterPin").is_none());

    // admin2 is invited as an admin and accepts.
    let approve_admin = invite("admin2", "admin").await;
    // Adding an unrelated member too, or instead, is refused and changes nothing.
    for admins in [
        &["founder", "admin2", "member"][..],
        &["founder", "member"][..],
    ] {
        let wider = roster(&org, 2, Some(&r1), admins, "founder");
        let (status, body) = f
            .call(
                Method::POST,
                &approve_admin,
                "founder",
                Some(json!({"safetyCode": code("admin2"), "roster": v(&wider)})),
            )
            .await;
        assert_eq!(
            (status, code_of(&body)),
            (StatusCode::BAD_REQUEST, Some("roster_mismatch")),
            "{admins:?}"
        );
    }
    // Dropping an existing admin is not "only adding the invitee" either.
    let swap = roster(&org, 2, Some(&r1), &["admin2"], "founder");
    let (status, body) = f
        .call(
            Method::POST,
            &approve_admin,
            "founder",
            Some(json!({"safetyCode": code("admin2"), "roster": v(&swap)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("roster_mismatch"))
    );
    assert_eq!(
        roles(&f.ok(Method::GET, &members_path, "founder", None).await),
        vec![
            ("founder".into(), "admin".into()),
            ("member".into(), "member".into())
        ]
    );
    // A plain revision still cannot add the member as an admin.
    let (status, body) = f
        .raw_call(
            Method::POST,
            &format!("/relay/orgs/{org}/rosters"),
            "founder",
            Some(json!({"roster": v(&r2_member)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("admin_invitation_required"))
    );

    // One step: approving commits revision 2 with admin2 as an admin.
    let r2 = roster(&org, 2, Some(&r1), &["founder", "admin2"], "founder");
    let approved = f
        .ok(
            Method::POST,
            &approve_admin,
            "founder",
            Some(json!({"safetyCode": code("admin2"), "roster": v(&r2)})),
        )
        .await;
    assert_eq!(approved["role"], "admin");
    assert_eq!(approved["invitedRole"], "admin");
    assert_eq!(
        approved["rosterPin"],
        json!({"revision": 2, "rosterHash": records::roster_hash(&r2)})
    );
    assert_eq!(
        roles(&f.ok(Method::GET, &members_path, "admin2", None).await),
        vec![
            ("admin2".into(), "admin".into()),
            ("founder".into(), "admin".into()),
            ("member".into(), "member".into())
        ]
    );
    let pending: i64 = f
        .sql("SELECT COUNT(*) FROM relay_org_admin_invitations")
        .await;
    assert_eq!(pending, 0, "no second invitation to accept");
    let state = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/state"),
            "admin2",
            None,
        )
        .await;
    let chain: Vec<Roster> = serde_json::from_value(state["rosters"].clone()).unwrap();
    assert!(VerifiedChain::verify(&chain, None)
        .unwrap()
        .is_admin(&kid("admin2")));

    // The head moved since the approving admin signed: refused cleanly, no
    // fork, and the invitee is not let in.
    let approve_outsider = invite("outsider", "admin").await;
    let stale = roster(&org, 2, Some(&r1), &["founder", "outsider"], "founder");
    let (status, body) = f
        .call(
            Method::POST,
            &approve_outsider,
            "founder",
            Some(json!({"safetyCode": code("outsider"), "roster": v(&stale)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("roster_changed"))
    );
    let state = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/state"),
            "founder",
            None,
        )
        .await;
    assert_eq!(state["state"], "active");
    assert_eq!(state["forks"].as_array().map_or(0, Vec::len), 0);
    assert!(
        !roles(&f.ok(Method::GET, &members_path, "founder", None).await)
            .iter()
            .any(|(name, _)| name == "outsider")
    );
    // Signed on the new head, it goes through.
    let r3 = roster(
        &org,
        3,
        Some(&r2),
        &["founder", "admin2", "outsider"],
        "admin2",
    );
    let (status, body) = f
        .call(
            Method::POST,
            &approve_outsider,
            "founder",
            Some(json!({"safetyCode": code("outsider"), "roster": v(&r3)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("signer_not_caller")),
        "the approving admin signs it"
    );
    let r3 = roster(
        &org,
        3,
        Some(&r2),
        &["founder", "admin2", "outsider"],
        "founder",
    );
    f.ok(
        Method::POST,
        &approve_outsider,
        "founder",
        Some(json!({"safetyCode": code("outsider"), "roster": v(&r3)})),
    )
    .await;
    let audit = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/audit"),
            "founder",
            None,
        )
        .await;
    assert!(audit.to_string().contains("roster.revision"));
}

#[tokio::test]
async fn membership_certificates_are_verified_against_the_stored_chain() {
    let f = Fixture::new("orgs-memberships").await;
    let (org, r1) = f.org().await;
    f.join(&org, "admin2").await;
    f.join(&org, "member").await;
    f.join(&org, "outsider").await;
    let r2 = roster(&org, 2, Some(&r1), &["founder", "admin2"], "founder");
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/rosters"),
        "founder",
        Some(json!({"roster": v(&r2)})),
    )
    .await;

    // Projects: admins create them; members see names only; others nothing.
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org}/projects"),
            "member",
            Some(json!({"name": "Web"})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_admin_required"))
    );
    let project = f.project(&org, "Web").await;
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org}/projects"),
            "founder",
            Some(json!({"name": "Web"})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("project_name_taken"))
    );
    let other = f.project(&org, "Other").await;
    f.ok(
        Method::PATCH,
        &format!("/relay/projects/{other}"),
        "admin2",
        Some(json!({"name": "Docs"})),
    )
    .await;
    let (status, _) = f
        .call(
            Method::PATCH,
            &format!("/relay/projects/{other}"),
            "member",
            Some(json!({"name": "X"})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/projects"),
            "member",
            None,
        )
        .await;
    assert_eq!(
        listed["projects"][0],
        json!({"id": other, "name": "Docs", "myRole": null})
    );
    assert!(listed["projects"][1].get("memberCount").is_none());
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "DELETE FROM relay_org_members WHERE user_id=?1",
            [uid("outsider")],
        )
        .unwrap();
    let (status, _) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org}/projects"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = f
        .call(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let put = format!("/relay/projects/{project}/members/{}", uid("member"));
    let t = now_ms();
    let good = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Contributor,
        "founder",
        2,
        t,
    );
    let send = |who: &'static str, path: String, body: Value| {
        let f = &f;
        async move { f.call(Method::PUT, &path, who, Some(body)).await }
    };
    // Only admins add members, with their own signature.
    let (status, _) = send(
        "member",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&good)}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = send(
        "admin2",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&good)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("signer_not_caller"))
    );
    // A forged signature, a revision the signer was no admin at, another
    // member's certificate and a role that differs are refused.
    let mut forged = good.clone();
    forged.role = ProjectRole::Viewer;
    let (status, body) = send(
        "founder",
        put.clone(),
        json!({"role": "viewer", "certificate": v(&forged)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_bad_signature"))
    );
    let before_admin = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Contributor,
        "admin2",
        1,
        t,
    );
    let (status, body) = send(
        "admin2",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&before_admin)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_signer_not_admin"))
    );
    let unknown_revision = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Contributor,
        "founder",
        9,
        t,
    );
    let (status, body) = send(
        "founder",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&unknown_revision)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("roster_revision_unknown"))
    );
    let for_admin2 = format!("/relay/projects/{project}/members/{}", uid("admin2"));
    let (status, body) = send(
        "founder",
        for_admin2,
        json!({"role": "contributor", "certificate": v(&good)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("certificate_mismatch"))
    );
    let (status, body) = send(
        "founder",
        put.clone(),
        json!({"role": "viewer", "certificate": v(&good)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("certificate_mismatch"))
    );
    let other_project = certificate(
        &org,
        &other,
        "member",
        ProjectRole::Contributor,
        "founder",
        2,
        t,
    );
    let (status, body) = send(
        "founder",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&other_project)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("certificate_mismatch"))
    );
    let future = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Contributor,
        "founder",
        2,
        t + 3_600_000,
    );
    let (status, _) = send(
        "founder",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&future)}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // The real one is stored verbatim.
    let added = f
        .ok(
            Method::PUT,
            &put,
            "founder",
            Some(json!({"role": "contributor", "certificate": v(&good)})),
        )
        .await;
    assert_eq!(added["role"], "contributor");
    let stored: String = f
        .sql("SELECT certificate_json FROM relay_project_members")
        .await;
    assert_eq!(
        records::parse::<MembershipCertificate>(&stored).unwrap(),
        good
    );
    // An older or equal certificate is stale.
    let (status, body) = send(
        "founder",
        put.clone(),
        json!({"role": "contributor", "certificate": v(&good)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("stale_certificate"))
    );

    // Lowering the role needs a revocation of the older certificate.
    let lower = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Viewer,
        "admin2",
        2,
        t + 10,
    );
    let (status, body) = send(
        "admin2",
        put.clone(),
        json!({"role": "viewer", "certificate": v(&lower)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("revocation_required"))
    );
    let too_late = membership_revocation(&org, &project, "member", t + 11, "admin2", 2);
    let (status, body) = send(
        "admin2",
        put.clone(),
        json!({"role": "viewer", "certificate": v(&lower), "revocation": v(&too_late)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("revocation_mismatch"))
    );
    let revoke = membership_revocation(&org, &project, "member", t + 10, "admin2", 2);
    f.ok(
        Method::PUT,
        &put,
        "admin2",
        Some(json!({"role": "viewer", "certificate": v(&lower), "revocation": v(&revoke)})),
    )
    .await;
    // A certificate the stored revocation already ends is refused.
    f.join(&org, "outsider").await;
    let outsider_put = format!("/relay/projects/{project}/members/{}", uid("outsider"));
    let dead = membership_revocation(&org, &project, "outsider", t + 50, "founder", 2);
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/revocations"),
        "founder",
        Some(json!({"revocations": [v(&dead)]})),
    )
    .await;
    let old = certificate(
        &org,
        &project,
        "outsider",
        ProjectRole::Viewer,
        "founder",
        2,
        t + 20,
    );
    let (status, body) = send(
        "founder",
        outsider_put.clone(),
        json!({"role": "viewer", "certificate": v(&old)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_revoked"))
    );

    // Project members see each other without certificates; other members are refused.
    let seen = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "member",
            None,
        )
        .await;
    assert_eq!(
        seen["members"],
        json!([{"userId": uid("member"), "username": "member", "role": "viewer"}])
    );
    let (status, body) = f
        .call(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("project_member_required"))
    );
    let admin_view = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "founder",
            None,
        )
        .await;
    assert_eq!(admin_view["members"][0]["certificate"], v(&lower));
    // A member's state holds their own certificates; an admin's all of them.
    let mine = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/state"),
            "member",
            None,
        )
        .await;
    assert_eq!(mine["memberships"], json!([v(&lower)]));
    assert_eq!(mine["revocations"].as_array().unwrap().len(), 2);

    // Removing a project member needs a revocation that ends the certificate.
    let (status, _) = f
        .call(Method::DELETE, &put, "founder", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let early = membership_revocation(&org, &project, "member", t + 10, "founder", 2);
    let (status, body) = f
        .call(
            Method::DELETE,
            &put,
            "founder",
            Some(json!({"revocation": v(&early)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("revocation_mismatch"))
    );
    let end = membership_revocation(&org, &project, "member", t + 100, "founder", 2);
    f.ok(
        Method::DELETE,
        &put,
        "founder",
        Some(json!({"revocation": v(&end)})),
    )
    .await;
    let admin_view = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "founder",
            None,
        )
        .await;
    assert_eq!(admin_view["members"], json!([]));

    // A removed admin's signatures stop granting: admin2 removes the founder.
    let r3 = roster(&org, 3, Some(&r2), &["admin2"], "admin2");
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/rosters"),
        "admin2",
        Some(json!({"roster": v(&r3)})),
    )
    .await;
    let again = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Viewer,
        "founder",
        2,
        t + 200,
    );
    let (status, body) = send(
        "founder",
        put.clone(),
        json!({"role": "viewer", "certificate": v(&again)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_admin_required"))
    );

    // Closing a project needs its signed project revocation.
    let (status, _) = f
        .call(
            Method::DELETE,
            &format!("/relay/projects/{project}"),
            "admin2",
            Some(json!({})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let wrong = revocation(&org, RevocationKind::Project, &other, t, "admin2", 3);
    let (status, body) = f
        .call(
            Method::DELETE,
            &format!("/relay/projects/{project}"),
            "admin2",
            Some(json!({"revocation": v(&wrong)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("revocation_mismatch"))
    );
    let close = revocation(&org, RevocationKind::Project, &project, t, "admin2", 3);
    f.ok(
        Method::DELETE,
        &format!("/relay/projects/{project}"),
        "admin2",
        Some(json!({"revocation": v(&close)})),
    )
    .await;
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/projects"),
            "member",
            None,
        )
        .await;
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);
    let (status, body) = send(
        "admin2",
        put,
        json!({"role": "viewer", "certificate": v(&again)}),
    )
    .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("project_closed"))
    );
}

/// The PR 1 roster vectors, then the vector fork: a removed admin signs another
/// revision 3 from revision 2.
#[tokio::test]
async fn a_validly_signed_fork_freezes_the_org_and_a_forged_one_does_not() {
    let f = Fixture::new("orgs-fork").await;
    let vectors = vectors();
    let rosters: Vec<Roster> = vectors["rosters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| serde_json::from_value(r["record"].clone()).unwrap())
        .collect();
    let fork: Roster = serde_json::from_value(vectors["fork"]["record"].clone()).unwrap();
    let org = rosters[0].org_id.clone();
    assert_eq!(rosters.len(), 3);
    {
        let conn = f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_orgs(id,name,created_by_user_id,first_admin_user_id,created_at) VALUES (?1,'Vectors','op',?2,'now')",
            params![org, uid("founder")],
        )
        .unwrap();
    }
    let path = format!("/relay/orgs/{org}/rosters");
    f.ok(
        Method::POST,
        &path,
        "founder",
        Some(json!({"roster": v(&rosters[0])})),
    )
    .await;
    // admin2 becomes a confirmed member, as an approved invitation makes them.
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "INSERT INTO relay_org_members(org_id,user_id,role,account_key_id,joined_at) VALUES (?1,?2,'member',?3,'now')",
            params![org, uid("admin2"), kid("admin2")],
        )
        .unwrap();
    f.ok(
        Method::POST,
        &path,
        "founder",
        Some(json!({"roster": v(&rosters[1])})),
    )
    .await;
    f.ok(
        Method::POST,
        &path,
        "admin2",
        Some(json!({"roster": v(&rosters[2])})),
    )
    .await;
    let project = {
        let created = f
            .ok(
                Method::POST,
                &format!("/relay/orgs/{org}/projects"),
                "admin2",
                Some(json!({"name": "Web"})),
            )
            .await;
        created["id"].as_str().unwrap().to_string()
    };

    // A forged alternative is refused and freezes nothing.
    let mut forged = fork.clone();
    forged.signature = sign("outsider", &roster_signing_input(&forged));
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&forged)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_bad_signature"))
    );
    // Nobody may offer a revision signed by someone else.
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "admin2",
            Some(json!({"roster": v(&fork)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("signer_not_caller"))
    );
    let read = f
        .ok(Method::GET, &format!("/relay/orgs/{org}"), "admin2", None)
        .await;
    assert_eq!(read["state"], "active");

    // The removed founder's validly signed revision 3 is a fork.
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&fork)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_fork"))
    );
    let read = f
        .ok(Method::GET, &format!("/relay/orgs/{org}"), "admin2", None)
        .await;
    assert_eq!(
        (read["state"].as_str(), read["frozenAtRevision"].as_i64()),
        (Some("frozen"), Some(3))
    );
    let state = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/state"),
            "admin2",
            None,
        )
        .await;
    assert_eq!(state["forks"], json!([v(&fork)]));
    assert_eq!(
        state["rosters"].as_array().unwrap().len(),
        3,
        "the chain keeps its head"
    );
    let events: i64 = f
        .sql("SELECT COUNT(*) FROM relay_org_audit WHERE event='roster.fork'")
        .await;
    assert_eq!(events, 1);
    let operator = f.ok(Method::GET, "/relay/admin/orgs", "op", None).await;
    assert_eq!(operator["items"][0]["state"], "frozen");

    // Frozen: no extension and no new certificate; revocations still count.
    let r4 = roster(&org, 4, Some(&rosters[2]), &["admin2"], "admin2");
    let (status, body) = f
        .call(
            Method::POST,
            &path,
            "admin2",
            Some(json!({"roster": v(&r4)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_frozen"))
    );
    let t = now_ms();
    let c = certificate(
        &org,
        &project,
        "admin2",
        ProjectRole::Contributor,
        "admin2",
        3,
        t,
    );
    let (status, body) = f
        .call(
            Method::PUT,
            &format!("/relay/projects/{project}/members/{}", uid("admin2")),
            "admin2",
            Some(json!({"role": "contributor", "certificate": v(&c)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_frozen"))
    );
    let r = membership_revocation(&org, &project, "admin2", t, "admin2", 3);
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/revocations"),
        "admin2",
        Some(json!({"revocations": [v(&r)]})),
    )
    .await;
    // Repeating the fork does not add evidence.
    let (status, _) = f
        .call(
            Method::POST,
            &path,
            "founder",
            Some(json!({"roster": v(&fork)})),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        f.sql::<i64>("SELECT COUNT(*) FROM relay_org_roster_forks")
            .await,
        1
    );
}

#[tokio::test]
async fn members_leave_and_are_removed_with_signed_records() {
    let f = Fixture::new("orgs-removal").await;
    let (org, r1) = f.org().await;
    f.join(&org, "admin2").await;
    f.join(&org, "member").await;
    let project = f.project(&org, "Web").await;
    let t = now_ms();
    for (who, at) in [("member", t), ("admin2", t + 1)] {
        let c = certificate(
            &org,
            &project,
            who,
            ProjectRole::Contributor,
            "founder",
            1,
            at,
        );
        f.ok(
            Method::PUT,
            &format!("/relay/projects/{project}/members/{}", uid(who)),
            "founder",
            Some(json!({"role": "contributor", "certificate": v(&c)})),
        )
        .await;
    }
    // The only admin cannot leave.
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org}/leave"),
            "founder",
            None,
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("last_admin"))
    );
    // A member leaves; their certificate waits for an admin's revocation.
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/leave"),
        "member",
        None,
    )
    .await;
    let (status, _) = f
        .call(Method::GET, &format!("/relay/orgs/{org}"), "member", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let view = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "founder",
            None,
        )
        .await;
    let pending: Vec<_> = view["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["revocationPending"] == true)
        .map(|m| m["username"].clone())
        .collect();
    assert_eq!(pending, vec![json!("member")]);
    let r = membership_revocation(&org, &project, "member", t + 5, "founder", 1);
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/revocations"),
        "founder",
        Some(json!({"revocations": [v(&r)]})),
    )
    .await;
    let view = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{project}/members"),
            "founder",
            None,
        )
        .await;
    assert_eq!(view["members"].as_array().unwrap().len(), 1);

    // Removing an admin needs the roster revision without them and a
    // revocation for each certified project membership; either alone fails
    // and leaves nothing behind.
    let r2 = roster(&org, 2, Some(&r1), &["founder", "admin2"], "founder");
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{org}/rosters"),
        "founder",
        Some(json!({"roster": v(&r2)})),
    )
    .await;
    let remove = format!("/relay/orgs/{org}/members/{}", uid("admin2"));
    let (status, body) = f
        .call(Method::DELETE, &remove, "member", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, body) = f
        .call(Method::DELETE, &remove, "founder", Some(json!({})))
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("roster_required"))
    );
    let r3 = roster(&org, 3, Some(&r2), &["founder"], "founder");
    let (status, body) = f
        .call(
            Method::DELETE,
            &remove,
            "founder",
            Some(json!({"roster": v(&r3)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("revocation_required"))
    );
    assert_eq!(
        f.sql::<i64>("SELECT MAX(revision) FROM relay_org_rosters")
            .await,
        2
    );
    let other_change = roster(
        &org,
        3,
        Some(&r2),
        &["founder", "admin2", "member"],
        "founder",
    );
    let (status, _) = f
        .call(
            Method::DELETE,
            &remove,
            "founder",
            Some(json!({"roster": v(&other_change)})),
        )
        .await;
    assert_ne!(status, StatusCode::OK);
    let end = membership_revocation(&org, &project, "admin2", t + 5, "founder", 2);
    f.ok(
        Method::DELETE,
        &remove,
        "founder",
        Some(json!({"roster": v(&r3), "revocations": [v(&end)]})),
    )
    .await;
    assert_eq!(
        f.sql::<i64>("SELECT MAX(revision) FROM relay_org_rosters")
            .await,
        3
    );
    let (status, _) = f
        .call(Method::GET, &format!("/relay/orgs/{org}"), "admin2", None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let members = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/members"),
            "founder",
            None,
        )
        .await;
    assert_eq!(members["members"].as_array().unwrap().len(), 1);

    // A member re-joins after a key change once an admin confirms the new code.
    f.join(&org, "member").await;
    f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_account_vaults SET account_key_id=?1 WHERE user_id=?2",
            params![kid("outsider"), uid("member")],
        )
        .unwrap();
    let c = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Viewer,
        "founder",
        3,
        t + 10,
    );
    let (status, body) = f
        .call(
            Method::PUT,
            &format!("/relay/projects/{project}/members/{}", uid("member")),
            "founder",
            Some(json!({"role": "viewer", "certificate": v(&c)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("account_key_changed"))
    );
    let confirm = format!("/relay/orgs/{org}/members/{}/confirm", uid("member"));
    let (status, body) = f
        .call(
            Method::POST,
            &confirm,
            "founder",
            Some(json!({"safetyCode": code("member")})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("safety_code_mismatch"))
    );
    let confirmed = f
        .ok(
            Method::POST,
            &confirm,
            "founder",
            Some(json!({"safetyCode": code("outsider")})),
        )
        .await;
    assert_eq!(confirmed["accountKeyId"], kid("outsider"));
}

#[tokio::test]
async fn the_audit_log_is_for_admins_and_holds_no_secrets() {
    let f = Fixture::new("orgs-audit").await;
    let (org, _) = f.org().await;
    f.join(&org, "member").await;
    let project = f.project(&org, "Web").await;
    let c = certificate(
        &org,
        &project,
        "member",
        ProjectRole::Viewer,
        "founder",
        1,
        now_ms(),
    );
    f.ok(
        Method::PUT,
        &format!("/relay/projects/{project}/members/{}", uid("member")),
        "founder",
        Some(json!({"role": "viewer", "certificate": v(&c)})),
    )
    .await;
    f.ok(
        Method::PATCH,
        &format!("/relay/orgs/{org}"),
        "founder",
        Some(json!({"name": "Acme Inc", "requireSafetyCode": true})),
    )
    .await;
    let (status, _) = f
        .call(
            Method::PATCH,
            &format!("/relay/orgs/{org}"),
            "member",
            Some(json!({"name": "Mine"})),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org}/audit"),
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org}/audit"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let log = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/audit"),
            "founder",
            None,
        )
        .await;
    let events: Vec<&str> = log["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["event"].as_str().unwrap())
        .collect();
    for expected in [
        "org.created",
        "roster.genesis",
        "invitation.sent",
        "invitation.accepted",
        "invitation.approved",
        "member.added",
        "project.created",
        "project.member_added",
        "org.updated",
    ] {
        assert!(events.contains(&expected), "{expected} in {events:?}");
    }
    let page = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/audit?limit=2"),
            "founder",
            None,
        )
        .await;
    let before = page["items"][1]["id"].as_i64().unwrap();
    let next = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{org}/audit?before={before}&limit=500"),
            "founder",
            None,
        )
        .await;
    assert_eq!(next["items"].as_array().unwrap().len(), events.len() - 2);
    let text = log.to_string();
    for secret in [
        code("member"),
        code("founder"),
        c.signature.clone(),
        "member@test".into(),
    ] {
        assert!(!text.contains(&secret), "audit holds {secret}");
    }
    // The operator's security events carry org IDs only.
    let rows: Vec<(String, Option<String>)> = {
        let conn = f.state.store.conn.lock().await;
        let mut stmt = conn
            .prepare("SELECT event,resource_id FROM relay_security_events WHERE event LIKE 'org.%'")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|(event, resource)| {
        crate::admin::event_category_for_tests(event) == "activity"
            && resource.as_deref() == Some(org.as_str())
    }));
}

#[test]
fn the_schema_is_additive_idempotent_and_never_blocks_user_deletion() {
    let path = std::env::temp_dir()
        .join(format!("relay-orgs-schema-{}", Uuid::new_v4()))
        .join("relay-store.sqlite");
    {
        // A relay from before orgs: its data, without the org tables.
        let store = RelayStore::open(path.clone(), "secret".into()).unwrap();
        let conn = store.conn.try_lock().unwrap();
        conn.execute_batch(
            "DROP TABLE relay_org_sandbox_attachments; DROP TABLE relay_org_sandbox_revocations;
             DROP TABLE relay_org_provisioner_revocations; DROP TABLE relay_org_sandboxes;
             DROP TABLE relay_org_provisioners;
             DROP TABLE relay_device_capabilities; DROP TABLE relay_project_approvals;
             DROP TABLE relay_project_attachments;
             DROP TABLE relay_org_audit; DROP TABLE relay_org_revocations; DROP TABLE relay_project_members;
             DROP TABLE relay_projects; DROP TABLE relay_org_invitations; DROP TABLE relay_org_members;
             DROP TABLE relay_org_roster_forks; DROP TABLE relay_org_rosters; DROP TABLE relay_orgs;
             INSERT INTO relay_users VALUES ('owner','o@t','owner','user',1,NULL,'now','s','h');
             INSERT INTO relay_users VALUES ('guest','g@t','guest','user',1,NULL,'now','s','h');
             INSERT INTO relay_devices VALUES ('dev','owner','Laptop',NULL,'hash','rcd_x','now');
             INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at)
               VALUES ('share','owner','guest','dev','t1','read','now');",
        )
        .unwrap();
        assert!(!store::table_exists(&conn, "relay_orgs"));
    }
    for _ in 0..2 {
        let store = RelayStore::open(path.clone(), "secret".into()).unwrap();
        let conn = store.conn.try_lock().unwrap();
        ensure_schema(&conn).unwrap();
        crate::org_access::ensure_schema(&conn).unwrap();
        crate::org_devices::ensure_schema(&conn).unwrap();
        crate::sandboxes::ensure_schema(&conn).unwrap();
        for table in [
            "relay_org_devices",
            "relay_org_device_policies",
            "relay_org_provisioners",
            "relay_org_sandboxes",
            "relay_org_sandbox_attachments",
            "relay_org_sandbox_revocations",
            "relay_org_provisioner_revocations",
            "relay_project_attachments",
            "relay_project_approvals",
            "relay_device_capabilities",
            "relay_orgs",
            "relay_org_rosters",
            "relay_org_roster_forks",
            "relay_org_members",
            "relay_org_invitations",
            "relay_projects",
            "relay_project_members",
            "relay_org_revocations",
            "relay_org_audit",
        ] {
            assert!(store::table_exists(&conn, table), "{table}");
        }
        let kept: i64 = conn
            .query_row(
                "SELECT (SELECT COUNT(*) FROM relay_users)+(SELECT COUNT(*) FROM relay_devices)+(SELECT COUNT(*) FROM relay_shares)",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, 4);
        conn.execute_batch(
            "INSERT OR IGNORE INTO relay_orgs(id,name,created_by_user_id,first_admin_user_id,created_at,roster_revision)
               VALUES ('org','Acme','owner','guest','now',1);
             INSERT OR IGNORE INTO relay_org_members VALUES ('org','guest','admin','k','now',NULL);
             INSERT OR IGNORE INTO relay_projects VALUES ('p','org','Web','guest','now',NULL);
             INSERT OR IGNORE INTO relay_project_members(project_id,user_id,role,added_by_user_id,added_at)
               VALUES ('p','guest','viewer','guest','now');
             INSERT OR IGNORE INTO relay_org_invitations(id,org_id,invited_login,invited_user_id,invited_by_user_id,role,status,created_at,expires_at)
               VALUES ('i','org','owner','owner','guest','member','sent','now','later');
             INSERT INTO relay_org_audit(org_id,actor_user_id,event,created_at) VALUES ('org','guest','x',1);
             INSERT OR IGNORE INTO relay_project_attachments(id,org_id,project_id,device_id,owner_user_id,
               owner_account_key_id,scope,thread_access,workspace_access,record_json,created_at,updated_at,
               revoked_by_user_id)
               VALUES ('att','org','p','dev','owner','k','device','read','read','{}','now','now','guest');
             INSERT OR IGNORE INTO relay_project_approvals VALUES ('att','k','h','{}',1,'now');
             INSERT OR IGNORE INTO relay_device_capabilities VALUES ('dev','[\"projects\"]','now');",
        )
        .unwrap();
    }
    let store = RelayStore::open(path, "secret".into()).unwrap();
    let conn = store.conn.try_lock().unwrap();
    let audits: i64 = conn
        .query_row("SELECT COUNT(*) FROM relay_org_audit", [], |row| row.get(0))
        .unwrap();
    assert_eq!(audits, 2, "reopening keeps org rows");
    // Deleting people never fails: their rows go or lose the reference.
    conn.execute("DELETE FROM relay_users WHERE id='guest'", [])
        .unwrap();
    conn.execute("DELETE FROM relay_users WHERE id='owner'", [])
        .unwrap();
    let (members, project_members, invitations, creator): (i64, i64, i64, Option<String>) = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM relay_org_members),(SELECT COUNT(*) FROM relay_project_members),
                    (SELECT COUNT(*) FROM relay_org_invitations),(SELECT created_by_user_id FROM relay_orgs)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (members, project_members, invitations, creator),
        (0, 0, 0, None)
    );
    let projects: i64 = conn
        .query_row("SELECT COUNT(*) FROM relay_projects", [], |row| row.get(0))
        .unwrap();
    assert_eq!(projects, 1);
    // The owner's attachments, approvals and capabilities go with the device.
    let attachments: i64 = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM relay_project_attachments)+(SELECT COUNT(*) FROM relay_project_approvals)
                    +(SELECT COUNT(*) FROM relay_device_capabilities)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(attachments, 0);
}

#[tokio::test]
async fn sandbox_and_provisioner_revocations_need_their_sandbox_or_provisioner() {
    // The batch takes them (sandboxes_tests), checked against what they end.
    let f = Fixture::new("orgs-sandbox-revocation").await;
    let (org, _) = f.org().await;
    for (kind, subject, expected) in [
        (
            RevocationKind::Sandbox,
            "CQkJCQkJCQkJCQkJCQkJCQ/1",
            (StatusCode::NOT_FOUND, Some("not_found")),
        ),
        (
            RevocationKind::Provisioner,
            "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk",
            (StatusCode::CONFLICT, Some("revocation_mismatch")),
        ),
    ] {
        let r = revocation(&org, kind, subject, now_ms(), "founder", 1);
        let (status, body) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org}/revocations"),
                "founder",
                Some(json!({"revocations": [v(&r)]})),
            )
            .await;
        assert_eq!((status, code_of(&body)), expected);
    }
    let stored: i64 = f.sql("SELECT COUNT(*) FROM relay_org_revocations").await;
    assert_eq!(stored, 0);
}
