use super::*;
use crate::orgs::tests::{account, certificate, code, kid, roster, sign, uid, v, PEOPLE};
use pockymoe_protocol::org::{
    attachment_signing_input, membership_hash, roster_hash, Attachment, AttachmentScope,
    ProjectRole, RosterPin,
};
use std::collections::HashMap;

struct InboxFixture {
    base: String,
    client: reqwest::Client,
    state: Arc<AppState>,
    tokens: HashMap<&'static str, String>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for InboxFixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl InboxFixture {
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
                crate::account::mark_session(&conn, &token, crate::account::FULL).unwrap();
                tokens.insert(person, token);
            }
            tokens.insert(
                "op",
                create_session(&conn, &state.store.session_secret, "op").unwrap(),
            );
            conn.execute(
                "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
                 VALUES ('dev-founder',?1,'Founder Mac','hash','tok','2026-01-01T00:00:00Z')",
                params![uid("founder")],
            )
            .unwrap();
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new()
            .merge(routes())
            .merge(crate::share_verification::routes())
            .merge(crate::preferences::routes())
            .merge(crate::orgs::routes())
            .merge(crate::org_access::routes())
            .merge(crate::sandboxes::routes())
            .merge(crate::admin::routes())
            .route("/relay/portal", get(crate::portal))
            .route("/relay/access", get(crate::relay_access))
            .route(
                "/relay/shares",
                get(crate::list_shares).post(crate::create_share),
            )
            .route(
                "/relay/shares/{share_id}",
                axum::routing::patch(crate::update_share).delete(crate::revoke_share),
            )
            .route(
                "/relay/grants",
                get(crate::list_grants).post(crate::create_grant),
            )
            .route(
                "/relay/grants/{grant_id}",
                axum::routing::patch(crate::update_grant).delete(crate::revoke_grant),
            )
            .route(
                "/relay/devices/{device_id}/api/{*rest}",
                axum::routing::any(crate::device_api),
            )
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
        let json = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
        (status, json)
    }

    async fn inbox(&self, who: &str) -> Value {
        let (status, body) = self.call(Method::GET, "/relay/inbox", who, None).await;
        assert_eq!(status, StatusCode::OK, "inbox failed: {body}");
        body
    }

    async fn setup_org_with_member(&self) -> (String, pockymoe_protocol::org::Roster) {
        let (status, created) = self
            .call(
                Method::POST,
                "/relay/admin/orgs",
                "op",
                Some(json!({ "name": "Acme", "firstAdmin": "founder" })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let org_id = created["id"].as_str().unwrap().to_string();
        let r1 = roster(&org_id, 1, None, &["founder"], "founder");
        let (status, body) = self
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/rosters"),
                "founder",
                Some(json!({ "roster": v(&r1) })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");

        // Invite member, accept, and approve.
        let (status, inv) = self
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/invitations"),
                "founder",
                Some(json!({ "login": "member", "role": "member" })),
            )
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{inv}");
        let (status, mine) = self
            .call(Method::GET, "/relay/invitations", "member", None)
            .await;
        assert_eq!(status, StatusCode::OK, "{mine}");
        let inv_id = mine["invitations"][0]["id"].as_str().unwrap().to_string();
        let (status, body) = self
            .call(
                Method::POST,
                &format!("/relay/invitations/{inv_id}/accept"),
                "member",
                Some(json!({ "adminAccountKeyId": kid("founder"), "safetyCode": code("founder") })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/invitations/{inv_id}/approve"),
                "founder",
                Some(json!({ "safetyCode": code("member") })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        (org_id, r1)
    }
}

#[tokio::test]
async fn share_and_grant_require_recipient_acceptance_and_drive_inbox_unread_rules() {
    let f = InboxFixture::new("inbox-shares").await;

    // Default preference: requireSafetyCode is true.
    let (status, created) = f
        .call(
            Method::POST,
            "/relay/shares",
            "founder",
            Some(json!({
                "targetIdentifier": "member",
                "deviceId": "dev-founder",
                "threadId": "thread-1",
                "threadTitle": "Debug API",
                "threadAccess": "read",
                "workspaceAccess": "none"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["acceptanceState"], "pending");
    assert_eq!(created["pending"], true);
    let share_id = created["id"].as_str().unwrap().to_string();

    // Unaccepted share grants NO access and does not appear in portal sharedWithMe;
    // the refusal names the invitation so the Web can offer to accept it.
    let (status, refused) = f
        .call(
            Method::GET,
            "/relay/access?deviceId=dev-founder&threadId=thread-1",
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refused["code"], "share_invitation_pending", "{refused}");
    assert_eq!(refused["share"]["id"], share_id.as_str());
    assert_eq!(refused["share"]["kind"], "share");
    let (status, refused) = f
        .call(
            Method::GET,
            "/relay/devices/dev-founder/api/threads/thread-1",
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refused["code"], "share_invitation_pending", "{refused}");
    let (status, portal) = f.call(Method::GET, "/relay/portal", "member", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(portal["sharedWithMe"].as_array().unwrap().len(), 0);
    assert_eq!(portal["sharedThreadsWithMe"].as_array().unwrap().len(), 0);

    // Owner cannot approve before recipient accepts.
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/shares/{share_id}/approve"),
            "founder",
            Some(json!({ "safetyCode": code("member") })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "share_not_accepted");

    // Recipient sees actionable share_invite in inbox; marking all read MUST NOT clear it!
    let inbox = f.inbox("member").await;
    assert_eq!(inbox["unreadCount"], 1);
    assert_eq!(inbox["actionableCount"], 1);
    let item = &inbox["items"][0];
    assert_eq!(item["kind"], "share_invite");
    assert_eq!(item["actionable"], true);
    assert_eq!(item["unread"], true);
    assert_eq!(item["actorUsername"], "founder");
    assert_eq!(item["resourceLabel"], "Debug API");

    let (status, _) = f
        .call(Method::POST, "/relay/inbox/read", "member", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK);
    let after_read = f.inbox("member").await;
    assert_eq!(
        after_read["unreadCount"], 1,
        "actionable items must stay unread after /relay/inbox/read"
    );
    assert_eq!(after_read["actionableCount"], 1);

    // Owner does not see share_confirm yet (recipient hasn't accepted).
    let owner_inbox = f.inbox("founder").await;
    assert_eq!(owner_inbox["actionableCount"], 0);

    // Recipient accepts -> still waiting for owner safety code confirmation; now owner sees share_confirm!
    let (status, accepted) = f
        .call(
            Method::POST,
            &format!("/relay/shares/{share_id}/accept"),
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["acceptanceState"], "accepted");
    assert_eq!(accepted["pending"], true);
    assert_eq!(accepted["live"], false);

    // Recipient's actionable count is now 0, owner's actionable count is 1 (share_confirm).
    let member_inbox = f.inbox("member").await;
    assert_eq!(member_inbox["actionableCount"], 0);
    let owner_inbox = f.inbox("founder").await;
    assert_eq!(owner_inbox["actionableCount"], 1);
    assert_eq!(owner_inbox["unreadCount"], 1);
    assert_eq!(owner_inbox["items"][0]["kind"], "share_confirm");
    assert_eq!(owner_inbox["items"][0]["actionable"], true);

    // Owner approves with safety code -> live!
    let (status, approved) = f
        .call(
            Method::POST,
            &format!("/relay/shares/{share_id}/approve"),
            "founder",
            Some(json!({ "safetyCode": code("member") })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["pending"], false);

    // The owner's check finishing is news to the recipient: unread until read.
    let member_inbox = f.inbox("member").await;
    assert_eq!(member_inbox["unreadCount"], 1, "{member_inbox}");
    assert_eq!(member_inbox["actionableCount"], 0);
    let started = &member_inbox["items"][0];
    assert_eq!(started["kind"], "share_invite");
    assert_eq!(started["status"], "accepted");
    assert_eq!(started["unread"], true);
    let (status, _) = f
        .call(
            Method::POST,
            "/relay/inbox/read",
            "member",
            Some(json!({ "itemIds": [started["id"]] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(f.inbox("member").await["unreadCount"], 0);

    let (status, access) = f
        .call(
            Method::GET,
            "/relay/access?deviceId=dev-founder&threadId=thread-1",
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{access}");
    assert_eq!(access["threadAccess"], "read");

    // Disable requireSafetyCode -> grant accept becomes immediately live!
    let (status, _) = f
        .call(
            Method::PATCH,
            "/relay/account/preferences",
            "founder",
            Some(json!({ "requireSafetyCode": false })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, grant) = f
        .call(
            Method::POST,
            "/relay/grants",
            "founder",
            Some(json!({
                "targetIdentifier": "admin2",
                "deviceId": "dev-founder",
                "scope": "device",
                "threadAccess": "read",
                "workspaceAccess": "read"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{grant}");
    assert_eq!(grant["acceptanceState"], "pending");
    assert_eq!(grant["pending"], false);
    let grant_id = grant["id"].as_str().unwrap().to_string();

    // Before acceptance: admin2 has no access and portal sharedDevicesWithMe is empty.
    let (status, _) = f
        .call(
            Method::GET,
            "/relay/access?deviceId=dev-founder",
            "admin2",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, portal) = f.call(Method::GET, "/relay/portal", "admin2", None).await;
    assert_eq!(portal["sharedDevicesWithMe"].as_array().unwrap().len(), 0);

    // Admin2 accepts -> immediately live!
    let (status, accepted) = f
        .call(
            Method::POST,
            &format!("/relay/grants/{grant_id}/accept"),
            "admin2",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["live"], true);

    let (status, _) = f
        .call(
            Method::GET,
            "/relay/access?deviceId=dev-founder",
            "admin2",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, portal) = f.call(Method::GET, "/relay/portal", "admin2", None).await;
    assert_eq!(portal["sharedDevicesWithMe"].as_array().unwrap().len(), 1);

    // Decline flow: create another share, decline -> revoked_at set, never grants access,
    // shows informational unread item for owner that DOES clear via /relay/inbox/read.
    let (status, declined_share) = f
        .call(
            Method::POST,
            "/relay/shares",
            "founder",
            Some(json!({
                "targetIdentifier": "outsider",
                "deviceId": "dev-founder",
                "threadId": "thread-2",
                "threadAccess": "read",
                "workspaceAccess": "none"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let declined_id = declined_share["id"].as_str().unwrap();

    let (status, decl) = f
        .call(
            Method::POST,
            &format!("/relay/shares/{declined_id}/decline"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{decl}");
    assert_eq!(decl["acceptanceState"], "declined");

    let (status, _) = f
        .call(
            Method::GET,
            "/relay/access?deviceId=dev-founder&threadId=thread-2",
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let declined_item_id = format!("share_confirm:share:{declined_id}:declined");
    let owner_inbox = f.inbox("founder").await;
    let declined_item = owner_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == declined_item_id)
        .expect("owner sees declined share in history");
    assert_eq!(declined_item["actionable"], false);
    assert_eq!(declined_item["status"], "declined");
    assert_eq!(declined_item["unread"], true);

    let (status, _) = f
        .call(
            Method::POST,
            "/relay/inbox/read",
            "founder",
            Some(json!({ "itemIds": [declined_item_id] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let owner_after = f.inbox("founder").await;
    let declined_after = owner_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == declined_item_id)
        .unwrap();
    assert_eq!(declined_after["unread"], false);
}

#[tokio::test]
async fn org_genesis_invites_and_admin_promotion_invitations_flow_through_site_inbox() {
    let f = InboxFixture::new("inbox-orgs").await;

    // 1. First-admin genesis invite -> decline -> create another -> accept.
    let (status, org_a) = f
        .call(
            Method::POST,
            "/relay/admin/orgs",
            "op",
            Some(json!({ "name": "Declined Org", "firstAdmin": "founder" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{org_a}");
    let org_a_id = org_a["id"].as_str().unwrap();

    let founder_inbox = f.inbox("founder").await;
    let genesis_item = founder_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "org_genesis" && i["orgId"] == org_a_id)
        .expect("founder sees org_genesis");
    assert_eq!(genesis_item["actionable"], true);
    assert_eq!(genesis_item["unread"], true);

    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_a_id}/genesis/decline"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let founder_after = f.inbox("founder").await;
    let declined_genesis = founder_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "org_genesis" && i["orgId"] == org_a_id)
        .unwrap();
    assert_eq!(declined_genesis["status"], "declined");
    assert_eq!(declined_genesis["actionable"], false);

    // 2. Active org with founder + member; test org_invite + org_invite_approve (with safety code).
    let (org_id, r1) = f.setup_org_with_member().await;
    let (status, inv) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/invitations"),
            "founder",
            Some(json!({ "login": "admin2", "role": "member" })),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{inv}");

    // admin2 sees org_invite (and can get invitationId directly from inbox payload!)
    let admin2_inbox = f.inbox("admin2").await;
    let org_inv_item = admin2_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "org_invite" && i["actionable"] == true)
        .expect("admin2 sees org_invite");
    let inv_id = org_inv_item["payload"]["id"].as_str().unwrap().to_string();

    // admin2 accepts -> now founder sees org_invite_approve!
    let (status, body) = f
        .call(
            Method::POST,
            &format!("/relay/invitations/{inv_id}/accept"),
            "admin2",
            Some(json!({ "adminAccountKeyId": kid("founder"), "safetyCode": code("founder") })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let founder_inbox = f.inbox("founder").await;
    assert!(founder_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["kind"] == "org_invite_approve" && i["actionable"] == true));

    // founder approves admin2
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/invitations/{inv_id}/approve"),
            "founder",
            Some(json!({ "safetyCode": code("admin2") })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // 3. Admin promotion invitation: founder pre-signs revision 2 adding member.
    let r2_member = roster(&org_id, 2, Some(&r1), &["founder", "member"], "founder");
    let (status, promo) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations"),
            "founder",
            Some(json!({
                "targetUserId": uid("member"),
                "roster": v(&r2_member),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{promo}");
    assert_eq!(promo["status"], "pending");
    let promo_id = promo["id"].as_str().unwrap().to_string();

    // Roster MUST NOT have moved yet (still rev 1; member is still 'member').
    let (status, org_detail) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org_id}"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(org_detail["rosterRevision"], 1);
    let (status, members_resp) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org_id}/members"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{members_resp}");
    let member_row = members_resp["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["userId"] == uid("member"))
        .unwrap();
    assert_eq!(member_row["role"], "member");

    // Member sees org_admin_invite in inbox.
    let member_inbox = f.inbox("member").await;
    assert!(member_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["kind"] == "org_admin_invite" && i["actionable"] == true));

    // Also create a second promotion invite for admin2 (also chained to rev 1) to test 409 roster_changed!
    let r2_admin2 = roster(&org_id, 2, Some(&r1), &["founder", "admin2"], "founder");
    let (status, promo2) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations"),
            "founder",
            Some(json!({
                "targetUserId": uid("admin2"),
                "roster": v(&r2_admin2),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{promo2}");
    let promo2_id = promo2["id"].as_str().unwrap().to_string();

    // Member accepts -> commits rev 2 atomically, member becomes admin!
    let (status, accepted) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations/{promo_id}/accept"),
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert_eq!(accepted["org"]["rosterRevision"], 2);
    assert_eq!(accepted["rosterPin"]["revision"], 2);

    // admin2 tries to accept stale rev 2 invite -> 409 roster_changed!
    let (status, stale) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations/{promo2_id}/accept"),
            "admin2",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    assert_eq!(stale["code"], "roster_changed");
    // The stale invitation is history in admin2's inbox, not something to act on.
    let admin2_inbox = f.inbox("admin2").await;
    let stale_item = admin2_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == format!("org_admin_invite:{promo2_id}"))
        .cloned()
        .unwrap();
    assert_eq!(stale_item["status"], "expired");
    assert_eq!(stale_item["actionable"], false);
    // A plain roster revision cannot make admin2 an admin behind their back.
    let r3_plain = roster(
        &org_id,
        3,
        Some(&r2_member),
        &["founder", "member", "admin2"],
        "founder",
    );
    let (status, refused) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/rosters"),
            "founder",
            Some(json!({ "roster": v(&r3_plain) })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "admin_invitation_required");

    // Founder re-issues for admin2 chained to rev 2, then admin2 declines.
    let r3_admin2 = roster(
        &org_id,
        3,
        Some(&r2_member),
        &["founder", "member", "admin2"],
        "founder",
    );
    let (status, promo3) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations"),
            "founder",
            Some(json!({
                "targetUserId": uid("admin2"),
                "roster": v(&r3_admin2),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{promo3}");
    let promo3_id = promo3["id"].as_str().unwrap();

    let (status, declined) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations/{promo3_id}/decline"),
            "admin2",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{declined}");
    assert_eq!(declined["status"], "declined");

    // Founder re-issues and then cancels via DELETE.
    let (status, promo4) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/admin-invitations"),
            "founder",
            Some(json!({
                "targetUserId": uid("admin2"),
                "roster": v(&r3_admin2),
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let promo4_id = promo4["id"].as_str().unwrap();

    let (status, cancelled) = f
        .call(
            Method::DELETE,
            &format!("/relay/orgs/{org_id}/admin-invitations/{promo4_id}"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["ok"], true);

    let admin2_inbox = f.inbox("admin2").await;
    let cancelled_item = admin2_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == format!("org_admin_invite:{promo4_id}"))
        .expect("admin2 sees cancelled org_admin_invite in history");
    assert_eq!(cancelled_item["status"], "cancelled");
    assert_eq!(cancelled_item["actionable"], false);
}

#[tokio::test]
async fn sandbox_assignments_and_project_approvals_appear_in_site_inbox() {
    let f = InboxFixture::new("inbox-sandbox-project").await;
    let (org_id, r1) = f.setup_org_with_member().await;
    crate::org_access::record_capabilities(&f.state, "dev-founder", &json!(["projects"])).await;

    // Create project.
    let (status, project) = f
        .call(
            Method::POST,
            &format!("/relay/orgs/{org_id}/projects"),
            "founder",
            Some(json!({ "name": "Core" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{project}");
    let project_id = project["id"].as_str().unwrap().to_string();

    // Issue membership certificate for member.
    let cert = certificate(
        &org_id,
        &project_id,
        "member",
        ProjectRole::Contributor,
        "founder",
        1,
        100,
    );
    let cert_hash = membership_hash(&cert);
    let (status, cert_resp) = f
        .call(
            Method::PUT,
            &format!("/relay/projects/{project_id}/members/{}", uid("member")),
            "founder",
            Some(json!({ "role": "contributor", "certificate": v(&cert) })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{cert_resp}");

    // Attach dev-founder to project with requireApproval: true.
    let mut att = Attachment {
        version: 1,
        attachment_id: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([7_u8; 16]),
        device_id: "dev-founder".into(),
        owner_account_key_id: kid("founder"),
        org_id: org_id.clone(),
        project_id: project_id.clone(),
        roster_pin: RosterPin {
            revision: r1.revision,
            roster_hash: roster_hash(&r1),
        },
        scope: AttachmentScope::Device,
        workspace_id: None,
        ceiling: serde_json::from_value(json!({
            "threadAccess": "control",
            "workspaceAccess": "write",
            "canCreateThreads": true
        }))
        .unwrap(),
        require_approval: true,
        created_at: 200,
        expires_at: None,
        signature: String::new(),
    };
    att.signature = sign("founder", &attachment_signing_input(&att));
    let attachment_id = att.attachment_id.clone();

    let (status, att_resp) = f
        .call(
            Method::POST,
            &format!("/relay/projects/{project_id}/attachments"),
            "founder",
            Some(json!({ "attachment": v(&att) })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{att_resp}");

    // Founder sees project_approval in inbox!
    let founder_inbox = f.inbox("founder").await;
    let approval_item = founder_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "project_approval")
        .expect("founder sees pending project approval");
    assert_eq!(approval_item["actionable"], true);
    assert_eq!(approval_item["unread"], true);
    assert_eq!(approval_item["payload"]["attachmentId"], attachment_id);
    assert_eq!(approval_item["payload"]["certificateHash"], cert_hash);

    // Founder declines the project approval -> moves out of actionable into history!
    let (status, declined) = f
        .call(
            Method::POST,
            &format!("/relay/inbox/project-approvals/{attachment_id}/{cert_hash}/decline"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{declined}");

    let founder_after = f.inbox("founder").await;
    assert_eq!(founder_after["actionableCount"], 0);
    let declined_item = founder_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "project_approval")
        .unwrap();
    assert_eq!(declined_item["status"], "declined");
    assert_eq!(declined_item["actionable"], false);

    // The member learns of it: an informational item, unread until read.
    let notice_id = format!("project_approval_declined:{attachment_id}:{cert_hash}");
    let member_inbox = f.inbox("member").await;
    let notice = member_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == notice_id)
        .expect("member sees the declined approval");
    assert_eq!(notice["kind"], "project_approval");
    assert_eq!(notice["status"], "declined");
    assert_eq!(notice["actionable"], false);
    assert_eq!(notice["unread"], true);
    assert_eq!(notice["actorUsername"], "founder");
    assert_eq!(notice["deviceName"], "Founder Mac");
    assert_eq!(notice["payload"]["direction"], "incoming");
    assert_eq!(notice["payload"]["projectName"], "Core");
    assert_eq!(notice["payload"]["role"], "contributor");
    assert!(notice["payload"].get("certificate").is_none());
    let unread_before = member_inbox["unreadCount"].as_u64().unwrap();
    // Declining again adds nothing; the owner sees no such notice.
    let (status, _) = f
        .call(
            Method::POST,
            &format!("/relay/inbox/project-approvals/{attachment_id}/{cert_hash}/decline"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let count = |inbox: &Value| {
        inbox["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["id"] == notice_id)
            .count()
    };
    assert_eq!(count(&f.inbox("member").await), 1);
    assert_eq!(count(&f.inbox("founder").await), 0);
    let (status, read) = f
        .call(
            Method::POST,
            "/relay/inbox/read",
            "member",
            Some(json!({ "itemIds": [notice_id] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["unreadCount"], unread_before - 1);
    let member_inbox = f.inbox("member").await;
    let notice = member_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == notice_id)
        .unwrap();
    assert_eq!(notice["unread"], false);

    // The project list counts attached devices: the admin sees the founder's
    // laptop; the member, still not approved there, sees none.
    let (_, projects) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org_id}/projects"),
            "founder",
            None,
        )
        .await;
    assert_eq!(projects["projects"][0]["deviceCount"], 1, "{projects}");
    let (_, projects) = f
        .call(
            Method::GET,
            &format!("/relay/orgs/{org_id}/projects"),
            "member",
            None,
        )
        .await;
    assert_eq!(projects["projects"][0]["deviceCount"], 0, "{projects}");

    // Insert a pending sandbox assignment for member (provisioner + org_sandbox row).
    {
        let conn = f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES ('sbx-dev',?1,'Build Box','h','p','2026-01-01T00:00:00Z')",
            params![uid("member")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO relay_org_sandboxes
             (id,org_id,allocated_device_id,device_id,name,provider,provisioner_device_id,
              assigned_user_id,record_json,record_revision,provider_state,created_by_user_id,
              created_at,updated_at)
             VALUES ('sbx-1',?1,'sbx-dev','sbx-dev','Build Box','manual','dev-founder',
                     ?2,'{}',1,'running',?3,'2026-01-02T00:00:00Z','2026-01-02T00:00:00Z')",
            params![org_id, uid("member"), uid("founder")],
        )
        .unwrap();
    }

    let member_inbox = f.inbox("member").await;
    let sbx_item = member_inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["kind"] == "sandbox_invite")
        .expect("member sees pending sandbox_invite");
    assert_eq!(sbx_item["actionable"], true);
    assert_eq!(sbx_item["unread"], true);
    assert_eq!(sbx_item["payload"]["sandboxId"], "sbx-1");
    assert_eq!(sbx_item["payload"]["deviceId"], "sbx-dev");
    assert_eq!(sbx_item["payload"]["orgId"], org_id);
}
