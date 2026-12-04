//! Sandboxes on the relay, with the people and keys of the org route tests
//! (`orgs::tests`): founder is the org's admin and owns the provisioner,
//! admin2 becomes a second admin, member and outsider are members.
use super::*;
use crate::orgs::now_ms;
use crate::orgs::tests::{
    account, certificate, code_of, kid, revocation, roster, sign, uid, v, Fixture,
};
use pockymoe_protocol::org::{
    provisioner_signing_input, sandbox_signing_input, Ceiling, MembershipCertificate, ProjectRole,
    Roster, RosterPin, SandboxPreset, SandboxProject, SandboxSpec, ThreadAccess, WorkspaceAccess,
};
use reqwest::Method;

const P: &str = "prov";
const P_TOKEN: &str = "prov-token";

fn b64(n: u8) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([n; 16])
}

fn pin(r: &Roster) -> RosterPin {
    RosterPin {
        revision: r.revision,
        roster_hash: records::roster_hash(r),
    }
}

fn delegation(
    org: &str,
    device: &str,
    owner: &str,
    pin_roster: &Roster,
    at: i64,
) -> ProvisionerDelegation {
    let mut d = ProvisionerDelegation {
        version: 1,
        org_id: org.into(),
        device_id: device.into(),
        owner_account_key_id: kid(owner),
        roster_pin: pin(pin_roster),
        connection_label: "dokploy-main".into(),
        created_at: at,
        signature: String::new(),
    };
    d.signature = sign(owner, &provisioner_signing_input(&d));
    d
}

fn spec() -> SandboxSpec {
    SandboxSpec {
        preset: SandboxPreset::Small,
        cpu_millis: 2000,
        memory_bytes: 4 << 30,
        pids: 4096,
        nofile: 65536,
        image: "ghcr.io/dufangshi/pockymoe-sandbox:0.15.0".into(),
        profile: None,
        allow_tun: None,
    }
}

/// A world: org "Acme" with founder (admin), admin2 (promoted to admin),
/// member and outsider; project "Web" with member as a contributor; P, the
/// founder's device with the provisioner capability, designated; and every
/// session signed in recently.
struct World {
    f: Fixture,
    org: String,
    genesis: Roster,
    /// Revision 2: founder and admin2.
    r2: Roster,
    /// member's contributor certificate of "Web".
    membership: MembershipCertificate,
    project: String,
}

impl World {
    async fn new(name: &str) -> Self {
        let f = Fixture::new(name).await;
        let (org, genesis) = f.org().await;
        for who in ["member", "outsider", "admin2"] {
            f.join(&org, who).await;
        }
        let r2 = roster(&org, 2, Some(&genesis), &["founder", "admin2"], "founder");
        f.ok(
            Method::POST,
            &format!("/relay/orgs/{org}/rosters"),
            "founder",
            Some(json!({"roster": v(&r2)})),
        )
        .await;
        let project = f.project(&org, "Web").await;
        let c = certificate(
            &org,
            &project,
            "member",
            ProjectRole::Contributor,
            "founder",
            1,
            now_ms(),
        );
        f.ok(
            Method::PUT,
            &format!("/relay/projects/{project}/members/{}", uid("member")),
            "founder",
            Some(json!({"role": "contributor", "certificate": v(&c)})),
        )
        .await;
        {
            let conn = f.state.store.conn.lock().await;
            conn.execute(
                "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
                 VALUES (?1,?2,'build-server',?3,'test','now')",
                params![P, uid("founder"), hash_device_token(P_TOKEN)],
            )
            .unwrap();
            conn.execute(
                "UPDATE relay_auth_sessions SET strong_auth_at=?1",
                [now_ms()],
            )
            .unwrap();
        }
        crate::org_access::record_capabilities(
            &f.state,
            P,
            &json!(["projects", PROVISIONER_CAPABILITY]),
        )
        .await;
        let w = Self {
            f,
            org,
            genesis,
            r2,
            project,
            membership: c,
        };
        let d = delegation(&w.org, P, "founder", &w.genesis, now_ms());
        w.f.ok(
            Method::PUT,
            &format!("/relay/orgs/{}/provisioner", w.org),
            "founder",
            Some(json!({"delegation": v(&d)})),
        )
        .await;
        w
    }

    /// The founder creates sandbox `n` for `assignee` and answers its device
    /// ID and token.
    async fn create(&self, n: u8, assignee: &str) -> (String, String) {
        let (status, value) = self
            .f
            .call(
                Method::POST,
                &format!("/relay/orgs/{}/sandboxes", self.org),
                "founder",
                Some(json!({"id": b64(n), "name": format!("box-{n}"), "assigneeUserId": uid(assignee), "provider": "dokploy"})),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{value}");
        let device = value["deviceId"].as_str().unwrap().to_string();
        let token = self.held_token(&device).await;
        (device, token)
    }

    async fn token_pending(&self) -> bool {
        self.f
            .ok(
                Method::GET,
                &format!("/relay/sandboxes/{}", b64(1)),
                "founder",
                None,
            )
            .await["sandbox"]["tokenPending"]
            .as_bool()
            .unwrap()
    }

    /// The device token the relay holds for `device` (never answered).
    async fn held_token(&self, device: &str) -> String {
        let conn = self.f.state.store.conn.lock().await;
        device_tokens::get_or_create(&conn, &self.f.state.store.session_secret, device).unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &self,
        n: u8,
        device: &str,
        revision: u64,
        prev: Option<&SandboxRecord>,
        assignee: &str,
        signer: &str,
    ) -> SandboxRecord {
        let mut r = SandboxRecord {
            version: 1,
            org_id: self.org.clone(),
            sandbox_id: b64(n),
            device_id: device.into(),
            provisioner_device_id: Some(P.into()),
            revision,
            prev_hash: prev.map(records::sandbox_record_hash),
            roster_pin: pin(&self.genesis),
            assignee: account(assignee),
            projects: vec![SandboxProject {
                attachment_id: b64(100 + n),
                project_id: self.project.clone(),
                ceiling: Ceiling {
                    thread_access: ThreadAccess::Control,
                    workspace_access: WorkspaceAccess::Write,
                    can_create_threads: true,
                },
                require_approval: false,
            }],
            spec: Some(spec()),
            keep_workspace: false,
            issued_at: prev.map_or(now_ms(), |p| p.issued_at.max(now_ms())),
            signer_account_key_id: kid(signer),
            signature: String::new(),
        };
        r.signature = sign(signer, &sandbox_signing_input(&r));
        r
    }

    fn resign(r: &mut SandboxRecord, signer: &str) {
        r.signer_account_key_id = kid(signer);
        r.signature = sign(signer, &sandbox_signing_input(r));
    }

    async fn put(&self, n: u8, who: &str, r: &SandboxRecord) -> (StatusCode, Value) {
        self.f
            .call(
                Method::PUT,
                &format!("/relay/sandboxes/{}/record", b64(n)),
                who,
                Some(json!({"record": v(r)})),
            )
            .await
    }

    /// Sandbox `n` for `assignee`, with revision 1 stored.
    async fn sandbox(&self, n: u8, assignee: &str) -> (String, String, SandboxRecord) {
        let (device, token) = self.create(n, assignee).await;
        let r = self.record(n, &device, 1, None, assignee, "founder");
        let (status, value) = self.put(n, "founder", &r).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        (device, token, r)
    }

    /// A request through the relay to `device`, encrypted like a browser's.
    async fn device(
        &self,
        who: &str,
        device: &str,
        method: Method,
        path: &str,
        encrypted: bool,
    ) -> StatusCode {
        let mut request = self
            .f
            .client
            .request(
                method,
                format!("{}/relay/devices/{device}{path}", self.f.base),
            )
            .bearer_auth(&self.f.tokens[who]);
        if encrypted {
            request = request
                .header("x-rcd-key", "key")
                .header("x-rcd-request", "request")
                .header("x-rcd-enc", "enc");
        }
        let status = request.body("{}").send().await.unwrap().status();
        // `401` when no access source applies at all, `403` when one refuses
        // the path: both are refusals.
        if status == StatusCode::UNAUTHORIZED {
            StatusCode::FORBIDDEN
        } else {
            status
        }
    }

    async fn access(&self, who: &str, device: &str) -> (StatusCode, Value) {
        self.f
            .call(
                Method::GET,
                &format!("/relay/access?deviceId={device}"),
                who,
                None,
            )
            .await
    }

    async fn audit_events(&self) -> Vec<String> {
        let audit = self
            .f
            .ok(
                Method::GET,
                &format!("/relay/orgs/{}/audit", self.org),
                "founder",
                None,
            )
            .await;
        audit["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["event"].as_str().unwrap().to_string())
            .collect()
    }

    fn sandbox_revocation(&self, n: u8, revision: u64, signer: &str) -> OrgRevocation {
        revocation(
            &self.org,
            RevocationKind::Sandbox,
            &format!("{}/{revision}", b64(n)),
            now_ms(),
            signer,
            2,
        )
    }
}

/// A connected device whose relay requests are answered `200`; every other
/// frame comes out of the receiver.
async fn fake_device(
    state: &Arc<AppState>,
    id: &str,
) -> (Uuid, tokio::sync::mpsc::Receiver<Value>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(64);
    let (out, frames) = tokio::sync::mpsc::channel(64);
    let connection_id = Uuid::new_v4();
    state.sockets.write().await.insert(
        id.into(),
        DeviceSocket {
            tx,
            connection_id,
            connected_at: now_rfc3339(),
            last_seen_at: now_rfc3339(),
            clock_skew_ms: None,
        },
    );
    let state = state.clone();
    tokio::spawn(async move {
        while let Some(text) = rx.recv().await {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "relay.request" {
                let id = frame["requestId"].as_str().unwrap();
                let pending = state.pending.lock().unwrap().remove(id);
                if let Some(request) = pending {
                    let _ = request.tx.send(json!({
                        "statusCode": 200,
                        "headers": {"content-type": "application/json"},
                        "body": "{}",
                    }));
                }
            } else if out.send(frame).await.is_err() {
                break;
            }
        }
    });
    (connection_id, frames)
}

async fn frame_of(frames: &mut tokio::sync::mpsc::Receiver<Value>, kind: &str) -> Value {
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(3), frames.recv())
            .await
            .expect("no frame")
            .unwrap();
        if frame["type"] == kind {
            return frame;
        }
    }
}

fn token_device(conn: &Connection, token: &str) -> Option<String> {
    crate::device_id_for_supervisor_token(conn, token, None)
}

#[tokio::test]
async fn designating_a_provisioner_needs_an_admin_their_capable_device_and_a_newer_delegation() {
    let w = World::new("sbx-designate").await;
    let path = format!("/relay/orgs/{}/provisioner", w.org);
    let state =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "member",
            None,
        )
        .await;
    assert_eq!(state["provisioner"]["delegation"]["deviceId"], P);
    // Only admins, for their own device, signed with their own key.
    let d = delegation(&w.org, P, "member", &w.genesis, now_ms());
    let (status, body) =
        w.f.call(
            Method::PUT,
            &path,
            "member",
            Some(json!({"delegation": v(&d)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_admin_required"))
    );
    let d = delegation(&w.org, P, "founder", &w.genesis, now_ms());
    let (status, body) =
        w.f.call(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&d)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("signer_not_caller"))
    );
    let d = delegation(&w.org, P, "admin2", &w.r2, now_ms());
    let (status, _) =
        w.f.call(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&d)})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not admin2's device");
    // A device that did not report the capability.
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES ('p2',?1,'p2','h2','test','now')",
            [uid("admin2")],
        )
        .unwrap();
    }
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    let (status, body) =
        w.f.call(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&d2)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("device_update_required"))
    );
    crate::org_access::record_capabilities(&w.f.state, "p2", &json!([PROVISIONER_CAPABILITY]))
        .await;
    // An older delegation does not replace the current one; a newer one does.
    let old = delegation(&w.org, "p2", "admin2", &w.r2, 1);
    let (status, body) =
        w.f.call(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&old)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("provisioner_stale"))
    );
    let answer =
        w.f.ok(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&d2)})),
        )
        .await;
    assert_eq!(answer["provisioner"]["deviceId"], "p2");
    // A delegation dated far ahead is refused.
    let future = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 3_600_000);
    let (status, body) =
        w.f.call(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&future)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("org_record_future"))
    );

    // Removing it needs a provisioner revocation of the stored delegation,
    // which then stays a tombstone.
    let wrong = revocation(
        &w.org,
        RevocationKind::Provisioner,
        &records::provisioner_hash(&d),
        now_ms(),
        "founder",
        2,
    );
    let (status, body) =
        w.f.call(
            Method::DELETE,
            &path,
            "founder",
            Some(json!({"revocation": v(&wrong)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("revocation_mismatch"))
    );
    let r = revocation(
        &w.org,
        RevocationKind::Provisioner,
        &records::provisioner_hash(&d2),
        now_ms(),
        "founder",
        2,
    );
    w.f.ok(
        Method::DELETE,
        &path,
        "founder",
        Some(json!({"revocation": v(&r)})),
    )
    .await;
    let state =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "member",
            None,
        )
        .await;
    assert_eq!(state["provisioner"], Value::Null);
    assert_eq!(state["provisionerRevocations"].as_array().unwrap().len(), 1);
    assert!(
        state["revocations"].as_array().unwrap().is_empty(),
        "never in revocations"
    );
    let (status, body) =
        w.f.call(
            Method::PUT,
            &path,
            "admin2",
            Some(json!({"delegation": v(&d2)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_revoked"))
    );
    let events = w.audit_events().await;
    assert!(events.contains(&"provisioner.designated".to_string()));
    assert!(events.contains(&"provisioner.removed".to_string()));
}

#[tokio::test]
async fn creating_a_sandbox_allocates_a_device_the_assignee_owns() {
    let w = World::new("sbx-create").await;
    let path = format!("/relay/orgs/{}/sandboxes", w.org);
    let input = |id: u8, who: &str| json!({"id": b64(id), "name": "api", "assigneeUserId": uid(who), "provider": "dokploy"});
    let (status, body) =
        w.f.call(Method::POST, &path, "member", Some(input(1, "member")))
            .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_admin_required"))
    );
    let (status, body) = w
        .f
        .call(Method::POST, &path, "founder", Some(json!({"id": "short", "name": "api", "assigneeUserId": uid("member"), "provider": "dokploy"})))
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("org_record_invalid"))
    );
    let (status, body) = w.f.call(Method::POST, &path, "founder", Some(json!({"id": b64(1), "name": "api", "assigneeUserId": "nokey", "provider": "dokploy"}))).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("assignee_unconfirmed"))
    );
    // A token is answered only after a recent sign-in.
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute("UPDATE relay_auth_sessions SET strong_auth_at=0", [])
            .unwrap();
    }
    let (status, body) =
        w.f.call(Method::POST, &path, "founder", Some(input(1, "member")))
            .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("reauthentication_required"))
    );
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "UPDATE relay_auth_sessions SET strong_auth_at=?1",
            [now_ms()],
        )
        .unwrap();
    }
    let (device, token) = w.create(1, "member").await;
    {
        let conn = w.f.state.store.conn.lock().await;
        assert_eq!(
            token_device(&conn, &token).as_deref(),
            Some(device.as_str())
        );
        let owner: String = conn
            .query_row(
                "SELECT owner_user_id FROM relay_devices WHERE id=?1",
                [&device],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(owner, uid("member"));
    }
    let (status, body) = w.f.call(Method::POST, &path, "founder", Some(json!({"id": b64(2), "name": "box-1", "assigneeUserId": uid("member"), "provider": "dokploy"}))).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("name_taken"))
    );
    let (status, body) = w.f.call(Method::POST, &path, "founder", Some(json!({"id": b64(1), "name": "other", "assigneeUserId": uid("member"), "provider": "dokploy"}))).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("sandbox_exists"))
    );

    // Admins see every sandbox, the assignee theirs, other members none.
    for (who, count) in [
        ("founder", 1),
        ("admin2", 1),
        ("member", 1),
        ("outsider", 0),
    ] {
        let list = w.f.ok(Method::GET, &path, who, None).await;
        assert_eq!(list["sandboxes"].as_array().unwrap().len(), count, "{who}");
        assert_eq!(list["provisioner"]["deviceId"], P);
    }
    let one =
        w.f.ok(
            Method::GET,
            &format!("/relay/sandboxes/{}", b64(1)),
            "member",
            None,
        )
        .await;
    assert_eq!(one["sandbox"]["deviceId"], device);
    assert_eq!(one["sandbox"]["providerState"], "creating");
    assert_eq!(one["audit"][0]["event"], "sandbox.created");
    let (status, _) =
        w.f.call(
            Method::GET,
            &format!("/relay/sandboxes/{}", b64(1)),
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The device list marks it; the operator sees counts only.
    let devices = w.f.ok(Method::GET, "/relay/devices", "member", None).await;
    let listed = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == device.as_str())
        .unwrap()
        .clone();
    assert_eq!(listed["sandbox"]["orgName"], "Acme");
    let orgs = w.f.ok(Method::GET, "/relay/admin/orgs", "op", None).await;
    assert_eq!(orgs["items"][0]["sandboxCount"], 1);
    assert_eq!(orgs["items"][0]["provisionerDesignated"], true);
    assert!(orgs["items"][0].get("sandboxes").is_none());
}

#[tokio::test]
async fn a_record_must_name_the_allocated_device_the_provisioner_and_a_member() {
    let w = World::new("sbx-record").await;
    let (device, _) = w.create(1, "member").await;
    let (other_device, _) = w.create(2, "member").await;
    // Another sandbox's device, or any other device.
    let r = w.record(1, &other_device, 1, None, "member", "founder");
    let (status, body) = w.put(1, "founder", &r).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("sandbox_device_mismatch"))
    );
    let r = w.record(1, P, 1, None, "member", "founder");
    assert_eq!(
        code_of(&w.put(1, "founder", &r).await.1),
        Some("sandbox_device_mismatch")
    );
    // Another provisioner.
    let mut r = w.record(1, &device, 1, None, "member", "founder");
    r.provisioner_device_id = Some("elsewhere".into());
    World::resign(&mut r, "founder");
    assert_eq!(
        code_of(&w.put(1, "founder", &r).await.1),
        Some("provisioner_mismatch")
    );
    // An assignee key no admin confirmed.
    let mut r = w.record(1, &device, 1, None, "member", "founder");
    r.assignee.account_public_key = account("outsider").account_public_key;
    World::resign(&mut r, "founder");
    let (status, body) = w.put(1, "founder", &r).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("sandbox_assignee_not_member"))
    );
    // Signed by someone else, or by a member who is no admin.
    let r = w.record(1, &device, 1, None, "member", "admin2");
    assert_eq!(
        code_of(&w.put(1, "founder", &r).await.1),
        Some("signer_not_caller")
    );
    let r = w.record(1, &device, 1, None, "member", "member");
    let (status, body) = w.put(1, "member", &r).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_signer_not_admin"))
    );
    // Revision 1 from an admin is stored, with its project as an org-managed
    // attachment that gives the project member access to the sandbox.
    let r = w.record(1, &device, 1, None, "outsider", "founder");
    let (status, body) = w.put(1, "founder", &r).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["update"], "advanced");
    assert_eq!(body["reassigned"], true, "outsider instead of member");
    assert!(body.get("deviceToken").is_none());
    assert_eq!(w.put(1, "founder", &r).await.1["update"], "unchanged");
    // A control ceiling needs the assignee's approval of each member, though
    // the record does not ask for it.
    let (status, access) = w.access("member", &device).await;
    assert_eq!(
        (status, code_of(&access)),
        (StatusCode::FORBIDDEN, Some("owner_approval_pending"))
    );
    let mut approval = pockymoe_protocol::org::OwnerApproval {
        version: 1,
        attachment_id: b64(101),
        org_id: w.org.clone(),
        project_id: w.project.clone(),
        member_account_key_id: kid("member"),
        certificate_hash: records::membership_hash(&w.membership),
        approved_at: now_ms(),
        owner_account_key_id: kid("outsider"),
        signature: String::new(),
    };
    approval.signature = sign(
        "outsider",
        &pockymoe_protocol::org::approval_signing_input(&approval),
    );
    w.f.ok(
        Method::PUT,
        &format!("/relay/attachments/{}/approvals", b64(101)),
        "outsider",
        Some(json!({"approvals": [v(&approval)]})),
    )
    .await;
    let (status, access) = w.access("member", &device).await;
    assert_eq!(status, StatusCode::OK, "{access}");
    assert_eq!(access["source"], "project");
    assert_eq!(access["via"]["attachmentId"], b64(101));
    let attachments =
        w.f.ok(
            Method::GET,
            &format!("/relay/devices/{device}/attachments"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(attachments["attachments"][0]["sandboxId"], b64(1));
    assert_eq!(attachments["orgId"], w.org.as_str());
    // The assignee cannot replace it with an owner-signed attachment.
    let (status, body) =
        w.f.call(
            Method::PATCH,
            &format!("/relay/attachments/{}", b64(101)),
            "outsider",
            Some(json!({"attachment": {}})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("sandbox_attachment"))
    );
    // A newer admin revision without the project removes the attachment.
    let mut r2 = w.record(1, &device, 2, Some(&r), "outsider", "founder");
    r2.projects.clear();
    World::resign(&mut r2, "founder");
    let (status, body) = w.put(1, "founder", &r2).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(w.access("member", &device).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        w.put(1, "founder", &r).await.1["code"],
        "sandbox_record_stale"
    );
}

#[tokio::test]
async fn the_sandbox_source_reaches_only_the_provisioners_sandbox_paths() {
    let w = World::new("sbx-access").await;
    let (_, _frames) = fake_device(&w.f.state, P).await;
    w.sandbox(1, "member").await;
    w.sandbox(2, "outsider").await;
    let mine = format!("/api/transport/sandboxes/{}", b64(1));
    let theirs = format!("/api/transport/sandboxes/{}", b64(2));
    // admin2 is an admin who does not own P.
    for (method, path) in [
        (Method::GET, "/api/transport/key".to_string()),
        (Method::GET, "/api/transport/sandboxes".to_string()),
        (Method::POST, "/api/transport/sandboxes".to_string()),
        (Method::POST, format!("{theirs}/start")),
        (Method::DELETE, mine.clone()),
    ] {
        assert_eq!(
            w.device("admin2", P, method.clone(), &path, false).await,
            StatusCode::OK,
            "{method} {path}"
        );
    }
    // The assignee: listing, their own sandbox, registration; not another
    // sandbox and not creating one.
    for (method, path, expected) in [
        (
            Method::GET,
            "/api/transport/key".to_string(),
            StatusCode::OK,
        ),
        (
            Method::GET,
            "/api/transport/sandboxes".to_string(),
            StatusCode::OK,
        ),
        (Method::POST, format!("{mine}/start"), StatusCode::OK),
        (Method::GET, format!("{mine}/enrollment"), StatusCode::OK),
        (
            Method::POST,
            format!("{theirs}/stop"),
            StatusCode::FORBIDDEN,
        ),
        (
            Method::POST,
            "/api/transport/sandboxes".to_string(),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            w.device("member", P, method.clone(), &path, false).await,
            expected,
            "{method} {path}"
        );
    }
    assert_eq!(
        w.device("member", P, Method::POST, "/api/transport/browser", true)
            .await,
        StatusCode::OK
    );
    assert_eq!(
        w.device("member", P, Method::POST, "/api/transport/browser", false)
            .await,
        StatusCode::FORBIDDEN
    );
    // Their browser revocations, encrypted only, for the assignee and admins.
    for who in ["member", "admin2"] {
        assert_eq!(
            w.device(who, P, Method::PUT, "/api/transport/revocations", true)
                .await,
            StatusCode::OK,
            "{who}"
        );
        assert_eq!(
            w.device(who, P, Method::PUT, "/api/transport/revocations", false)
                .await,
            StatusCode::FORBIDDEN,
            "{who}"
        );
    }
    {
        // The `sandbox` source itself grants it only to admins and assignees.
        let conn = w.f.state.store.conn.lock().await;
        for (who, granted) in [
            ("member", true),
            ("admin2", true),
            ("outsider", true),
            ("nokey", false),
        ] {
            assert_eq!(
                provisioner_access(
                    &conn,
                    &if who == "nokey" {
                        who.to_string()
                    } else {
                        uid(who)
                    },
                    P,
                    "PUT",
                    "/api/transport/revocations"
                )
                .is_some(),
                granted,
                "{who}"
            );
        }
    }
    // Nothing else on P, not even what any share may read.
    for who in ["member", "admin2"] {
        for (method, path) in [
            (Method::GET, "/api/threads"),
            (Method::GET, "/api/agent-runtimes"),
            (Method::GET, "/api/workspaces"),
            (Method::PUT, "/api/transport/sandbox-provisioner"),
            (Method::POST, "/api/shells/sign-in"),
            (Method::GET, "/api/transport/sandboxes/%2e%2e/start"),
            (Method::GET, "/api/transport/sandboxes//start"),
        ] {
            let status = w.device(who, P, method.clone(), path, false).await;
            assert!(
                status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
                "{who} {method} {path}: {status}"
            );
        }
    }
    let (status, access) = w.access("admin2", P).await;
    assert_eq!(
        (status, access["source"].as_str()),
        (StatusCode::OK, Some("sandbox"))
    );
    // P's owner keeps owner access.
    assert_eq!(
        w.device("founder", P, Method::GET, "/api/threads", false)
            .await,
        StatusCode::OK
    );
    // Lifecycle requests that P answered are in the audit with the caller.
    let events = w.audit_events().await;
    assert!(events.contains(&"sandbox.start".to_string()), "{events:?}");
    assert!(events.contains(&"sandbox.delete".to_string()), "{events:?}");
    // A disabled org stops forwarding.
    w.f.ok(
        Method::POST,
        &format!("/relay/admin/orgs/{}/disable", w.org),
        "op",
        None,
    )
    .await;
    assert_ne!(
        w.device("member", P, Method::GET, "/api/transport/sandboxes", false)
            .await,
        StatusCode::OK
    );
    assert_ne!(
        w.device("admin2", P, Method::GET, "/api/transport/key", false)
            .await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_member_without_a_sandbox_gets_no_sandbox_access() {
    let w = World::new("sbx-no-access").await;
    let (_, _frames) = fake_device(&w.f.state, P).await;
    w.sandbox(1, "member").await;
    for path in ["/api/transport/key", "/api/transport/sandboxes"] {
        let status = w.device("outsider", P, Method::GET, path, false).await;
        assert!(
            status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED,
            "{path}: {status}"
        );
    }
    assert_eq!(w.access("outsider", P).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn reassigning_rotates_the_token_and_the_old_assignee_loses_access_at_once() {
    let w = World::new("sbx-reassign").await;
    let (_, _p) = fake_device(&w.f.state, P).await;
    let (device, old_token, r1) = w.sandbox(1, "member").await;
    let (_, _sandbox_frames) = fake_device(&w.f.state, &device).await;
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_device_certificates(device_id,certificate_json) VALUES (?1,'{}')",
            [&device],
        )
        .unwrap();
    }
    assert_eq!(w.access("member", &device).await.1["source"], "owner");
    assert_eq!(
        w.device("member", P, Method::GET, "/api/transport/sandboxes", false)
            .await,
        StatusCode::OK
    );
    let r2 = w.record(1, &device, 2, Some(&r1), "outsider", "founder");
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute("UPDATE relay_auth_sessions SET strong_auth_at=0", [])
            .unwrap();
    }
    let (status, body) = w.put(1, "founder", &r2).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("reauthentication_required"))
    );
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "UPDATE relay_auth_sessions SET strong_auth_at=?1",
            [now_ms()],
        )
        .unwrap();
    }
    let (status, body) = w.put(1, "founder", &r2).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reassigned"], true);
    let new_token = w.held_token(&device).await;
    assert_ne!(new_token, old_token);
    {
        let conn = w.f.state.store.conn.lock().await;
        assert_eq!(token_device(&conn, &old_token), None);
        assert_eq!(
            token_device(&conn, &new_token).as_deref(),
            Some(device.as_str())
        );
        let (owner, certificates): (String, i64) = conn
            .query_row(
                "SELECT owner_user_id,(SELECT COUNT(*) FROM relay_device_certificates WHERE device_id=?1)
                 FROM relay_devices WHERE id=?1",
                [&device],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            (owner.as_str(), certificates),
            (uid("outsider").as_str(), 0)
        );
    }
    // The old assignee: no owner access to the sandbox, no sandbox access to P.
    assert_ne!(w.access("member", &device).await.1["source"], "owner");
    assert_eq!(w.access("outsider", &device).await.1["source"], "owner");
    assert_eq!(
        w.device("member", P, Method::GET, "/api/transport/sandboxes", false)
            .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        w.device(
            "outsider",
            P,
            Method::GET,
            "/api/transport/sandboxes",
            false
        )
        .await,
        StatusCode::OK
    );
    // The sandbox's tunnel was closed.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!w.f.state.sockets.read().await.contains_key(&device));
    let events = w.audit_events().await;
    assert!(events.contains(&"sandbox.reassigned".to_string()));
    // Re-delivering to P needs the admin or assignee, and answers no token.
    let (status, _) =
        w.f.call(
            Method::POST,
            &format!("/relay/sandboxes/{}/device-token", b64(1)),
            "member",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let rotated =
        w.f.ok(
            Method::POST,
            &format!("/relay/sandboxes/{}/device-token", b64(1)),
            "outsider",
            None,
        )
        .await;
    assert!(rotated["deliveryId"].is_string());
    assert!(rotated.get("deviceToken").is_none());
    let conn = w.f.state.store.conn.lock().await;
    assert_eq!(
        token_device(&conn, &new_token).as_deref(),
        Some(device.as_str())
    );
}

#[tokio::test]
async fn device_tokens_go_only_to_the_provisioner_until_it_acknowledges() {
    let w = World::new("sbx-token-delivery").await;
    // P is online: creating sends it the new token.
    let (p_conn, mut p_frames) = fake_device(&w.f.state, P).await;
    let _ = p_conn;
    let (device, token) = w.create(1, "member").await;
    let frame = frame_of(&mut p_frames, "relay.sandbox-token").await;
    assert_eq!(frame["token"], token.as_str());
    assert_eq!(frame["deviceId"], device.as_str());
    assert_eq!(frame["sandboxId"], b64(1));
    assert_eq!(frame["orgId"], w.org.as_str());
    assert_eq!(frame["recordHash"], Value::Null);
    let first = frame["deliveryId"].as_str().unwrap().to_string();
    assert!(w.token_pending().await);
    // Another device cannot acknowledge it.
    token_ack(
        &w.f.state,
        &device,
        &json!({"type": "relay.sandbox-token.ack", "deliveryId": first}),
    )
    .await;
    assert!(w.token_pending().await);

    // P goes offline; a reassignment mints a newer token that supersedes the
    // first delivery, whose late acknowledgement then counts for nothing.
    w.f.state.sockets.write().await.remove(P);
    let r1 = w.record(1, &device, 1, None, "member", "founder");
    assert_eq!(w.put(1, "founder", &r1).await.0, StatusCode::OK);
    let r2 = w.record(1, &device, 2, Some(&r1), "outsider", "founder");
    let (status, body) = w.put(1, "founder", &r2).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let newer = w.held_token(&device).await;
    assert_ne!(newer, token);
    token_ack(
        &w.f.state,
        P,
        &json!({"type": "relay.sandbox-token.ack", "deliveryId": first}),
    )
    .await;
    assert!(
        w.token_pending().await,
        "a superseded delivery's ack does not count"
    );

    // P reconnects (the tunnel sends what waits) and gets only the newer token.
    let (_, mut p_frames) = fake_device(&w.f.state, P).await;
    schedule_device_tokens(&w.f.state, P);
    let frame = frame_of(&mut p_frames, "relay.sandbox-token").await;
    assert_eq!(frame["token"], newer.as_str());
    assert_eq!(frame["recordHash"], records::sandbox_record_hash(&r2));
    let second = frame["deliveryId"].as_str().unwrap().to_string();
    assert_ne!(second, first);
    token_ack(
        &w.f.state,
        P,
        &json!({"type": "relay.sandbox-token.ack", "deliveryId": second}),
    )
    .await;
    assert!(!w.token_pending().await);
    // Acknowledged deliveries are not sent again on reconnect.
    schedule_device_tokens(&w.f.state, P);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), async {
            loop {
                let f = p_frames.recv().await.unwrap();
                if f["type"] == "relay.sandbox-token" {
                    return f;
                }
            }
        })
        .await
        .is_err(),
        "an acknowledged token was sent again"
    );
    // Re-delivery queues the same token under a new delivery ID.
    let again =
        w.f.ok(
            Method::POST,
            &format!("/relay/sandboxes/{}/device-token", b64(1)),
            "founder",
            None,
        )
        .await;
    let frame = frame_of(&mut p_frames, "relay.sandbox-token").await;
    assert_eq!(frame["deliveryId"], again["deliveryId"]);
    assert_eq!(frame["token"], newer.as_str());
    let events = w.audit_events().await;
    assert!(events.contains(&"sandbox.token_delivered".to_string()));
    assert!(events.contains(&"sandbox.token_redelivered".to_string()));
}

#[tokio::test]
async fn an_assignee_removed_from_the_org_loses_owner_access() {
    let w = World::new("sbx-removed").await;
    let (device, _, _) = w.sandbox(1, "outsider").await;
    assert_eq!(w.access("outsider", &device).await.1["source"], "owner");
    w.f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/members/{}", w.org, uid("outsider")),
        "founder",
        Some(json!({})),
    )
    .await;
    assert_eq!(w.access("outsider", &device).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn hand_offs_need_the_heads_assignee_and_a_member_target() {
    let w = World::new("sbx-handoff").await;
    let (_, _p) = fake_device(&w.f.state, P).await;
    let (device, _, r1) = w.sandbox(1, "outsider").await;
    // Only the head's assignee hands off.
    let h = w.record(1, &device, 2, Some(&r1), "admin2", "member");
    let (status, _) = w.put(1, "member", &h).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "member does not hold it");
    // To someone the org holds with that key.
    let mut bad = w.record(1, &device, 2, Some(&r1), "admin2", "outsider");
    bad.assignee.account_public_key = account("member").account_public_key;
    World::resign(&mut bad, "outsider");
    let (status, body) = w.put(1, "outsider", &bad).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("sandbox_assignee_not_member"))
    );
    // A hand-off changes nothing but the assignee.
    let mut wide = w.record(1, &device, 2, Some(&r1), "admin2", "outsider");
    wide.projects.clear();
    World::resign(&mut wide, "outsider");
    assert_eq!(
        code_of(&w.put(1, "outsider", &wide).await.1),
        Some("sandbox_handoff_invalid")
    );
    // Revision 3 does not follow revision 1.
    let skip = w.record(1, &device, 3, Some(&r1), "admin2", "outsider");
    assert_eq!(
        code_of(&w.put(1, "outsider", &skip).await.1),
        Some("sandbox_handoff_invalid")
    );
    let h2 = w.record(1, &device, 2, Some(&r1), "admin2", "outsider");
    let (status, body) = w.put(1, "outsider", &h2).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reassigned"], true);
    assert_eq!(body["sandbox"]["history"].as_array().unwrap().len(), 2);
    assert_eq!(w.access("admin2", &device).await.1["source"], "owner");
    // The previous assignee can neither hand off again nor revoke.
    let rival = w.record(1, &device, 2, Some(&r1), "member", "outsider");
    assert_eq!(w.put(1, "outsider", &rival).await.0, StatusCode::NOT_FOUND);
    let (status, _) =
        w.f.call(
            Method::DELETE,
            &format!("/relay/sandboxes/{}", b64(1)),
            "outsider",
            Some(json!({"revocation": v(&w.sandbox_revocation(1, 1, "outsider"))})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The new assignee hands it back; the history grows from the admin revision.
    let h3 = w.record(1, &device, 3, Some(&h2), "outsider", "admin2");
    let (status, body) = w.put(1, "admin2", &h3).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["sandbox"]["history"].as_array().unwrap().len(), 3);
    // outsider, the head's assignee again, signs a second hand-off of
    // revision 1: a fork. The relay keeps its record, keeps the rival as
    // evidence and freezes hand-offs.
    let rival = w.record(1, &device, 2, Some(&r1), "member", "outsider");
    let (status, body) = w.put(1, "outsider", &rival).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("sandbox_record_conflict"))
    );
    let state =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "founder",
            None,
        )
        .await;
    let held = &state["sandboxRecords"][0];
    assert_eq!(held["handOffsFrozen"], true);
    assert_eq!(held["handOffForks"], json!([v(&rival)]));
    assert_eq!(held["history"].as_array().unwrap().len(), 3);
    let h4 = w.record(1, &device, 4, Some(&h3), "member", "outsider");
    let (status, body) = w.put(1, "outsider", &h4).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("sandbox_handoffs_frozen"))
    );
    // An admin revision starts a new history and lifts the freeze.
    let a4 = w.record(1, &device, 4, Some(&h3), "member", "founder");
    let (status, body) = w.put(1, "founder", &a4).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["reassigned"], true);
    assert_eq!(body["sandbox"]["history"].as_array().unwrap().len(), 1);
    assert_eq!(body["sandbox"]["handOffsFrozen"], false);
    let events = w.audit_events().await;
    assert_eq!(
        events.iter().filter(|e| *e == "sandbox.reassigned").count(),
        3
    );
    assert!(events.contains(&"sandbox.handoff_fork".to_string()));
}

#[tokio::test]
async fn deleting_needs_a_sandbox_revocation_and_leaves_a_tombstone() {
    let w = World::new("sbx-delete").await;
    let (_, mut p_frames) = fake_device(&w.f.state, P).await;
    let (device, token, _) = w.sandbox(1, "member").await;
    let path = format!("/relay/sandboxes/{}", b64(1));
    // Someone who is neither admin nor assignee learns nothing.
    let r = w.sandbox_revocation(1, 1, "outsider");
    let (status, _) =
        w.f.call(
            Method::DELETE,
            &path,
            "outsider",
            Some(json!({"revocation": v(&r)})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The assignee must name the revision they hold.
    let r = w.sandbox_revocation(1, 7, "member");
    let (status, _) =
        w.f.call(
            Method::DELETE,
            &path,
            "member",
            Some(json!({"revocation": v(&r)})),
        )
        .await;
    assert!(status.is_client_error());
    let r = w.sandbox_revocation(1, 1, "member");
    let deleted =
        w.f.ok(
            Method::DELETE,
            &path,
            "member",
            Some(json!({"revocation": v(&r)})),
        )
        .await;
    assert!(deleted["deletedAt"].is_string());
    {
        let conn = w.f.state.store.conn.lock().await;
        assert_eq!(token_device(&conn, &token), None);
        let rows: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM relay_devices WHERE id=?1",
                [&device],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0);
    }
    assert_eq!(w.access("member", &device).await.0, StatusCode::FORBIDDEN);
    // The tombstone stays: no second revocation, no new record.
    let (status, _) =
        w.f.call(
            Method::DELETE,
            &path,
            "member",
            Some(json!({"revocation": v(&r)})),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the assignee no longer sees a deleted sandbox"
    );
    let again = w.sandbox_revocation(1, 1, "founder");
    let (status, body) =
        w.f.call(
            Method::DELETE,
            &path,
            "founder",
            Some(json!({"revocation": v(&again)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_revoked"))
    );
    let state =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "founder",
            None,
        )
        .await;
    assert_eq!(state["sandboxRevocations"].as_array().unwrap().len(), 1);
    assert!(state["sandboxRecords"].as_array().unwrap().is_empty());
    let pushed = frame_of(&mut p_frames, "relay.org-state").await;
    assert!(pushed["orgs"][0]["sandboxRecords"].is_array());
    let listed =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/sandboxes", w.org),
            "founder",
            None,
        )
        .await;
    assert!(listed["sandboxes"][0]["deletedAt"].is_string());
    assert!(listed["sandboxes"][0]["revocation"].is_object());

    // An admin deletes through the revocations batch too.
    let (device2, _, _) = w.sandbox(2, "member").await;
    let r2 = w.sandbox_revocation(2, 1, "founder");
    let stored =
        w.f.ok(
            Method::POST,
            &format!("/relay/orgs/{}/revocations", w.org),
            "founder",
            Some(json!({"revocations": [v(&r2)]})),
        )
        .await;
    assert_eq!(stored["stored"], 1);
    let conn = w.f.state.store.conn.lock().await;
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_devices WHERE id=?1",
            [&device2],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
    let revocations: i64 = conn
        .query_row("SELECT COUNT(*) FROM relay_org_revocations", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        revocations, 0,
        "sandbox revocations are tombstones, not org revocations"
    );
}

#[tokio::test]
async fn org_state_and_frames_reach_the_provisioner_and_the_sandbox_only() {
    let w = World::new("sbx-frames").await;
    let (_, mut p_frames) = fake_device(&w.f.state, P).await;
    let (device, _, r1) = w.sandbox(1, "member").await;
    let (device2, _, _) = w.sandbox(2, "outsider").await;
    let pushed = frame_of(&mut p_frames, "relay.org-state").await;
    let org = &pushed["orgs"][0];
    assert_eq!(org["provisioner"]["delegation"]["deviceId"], P);
    let ids: Vec<&str> = org["sandboxRecords"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["sandboxId"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&b64(1).as_str()));
    // P gets the confirmed members for its hand-off target check: IDs and
    // keys only.
    let members = org["members"].as_array().unwrap();
    assert_eq!(members.len(), 4);
    let mine = members
        .iter()
        .find(|m| m["userId"] == uid("member").as_str())
        .unwrap();
    assert_eq!(
        mine,
        &json!({
            "userId": uid("member"),
            "accountKeyId": kid("member"),
            "accountPublicKey": account("member").account_public_key,
        })
    );
    // A sandbox device gets its own sandbox only; members theirs; admins all.
    {
        let conn = w.f.state.store.conn.lock().await;
        let frame: Value = serde_json::from_str(
            &crate::org_access::device_frame(&conn, &device)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let records = frame["orgs"][0]["sandboxRecords"].as_array().unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["history"][0], v(&r1));
        assert_eq!(frame["orgs"][0]["provisioner"]["delegation"]["deviceId"], P);
        // A sandbox takes no hand-offs: no member list.
        assert_eq!(frame["orgs"][0]["members"], json!([]));
        let request = json!({"type": "relay.org-state.request", "orgId": w.org});
        drop(conn);
        assert!(
            crate::org_access::org_state_request(&w.f.state, &device2, &request)
                .await
                .is_some()
        );
        assert!(
            crate::org_access::org_state_request(&w.f.state, "unknown", &request)
                .await
                .is_none()
        );
    }
    for (who, count) in [("founder", 2), ("member", 1), ("outsider", 1)] {
        let state =
            w.f.ok(
                Method::GET,
                &format!("/relay/orgs/{}/state", w.org),
                who,
                None,
            )
            .await;
        assert_eq!(
            state["sandboxRecords"].as_array().unwrap().len(),
            count,
            "{who}"
        );
        // Members' keys go to admins and devices, not to other members.
        let keys = state["members"].as_array().unwrap().len();
        assert_eq!(keys, if who == "founder" { 4 } else { 0 }, "{who}");
    }

    // relay.sandbox-state: only from the designated provisioner.
    let frame = json!({"type": "relay.sandbox-state", "sandboxId": b64(1), "state": "running", "operation": "start"});
    state_frame(&w.f.state, &device2, &frame).await;
    let read = |who: &'static str| {
        let f = &w.f;
        async move {
            f.ok(
                Method::GET,
                &format!("/relay/sandboxes/{}", b64(1)),
                who,
                None,
            )
            .await
        }
    };
    assert_eq!(
        read("founder").await["sandbox"]["providerState"],
        "creating"
    );
    state_frame(
        &w.f.state,
        P,
        &json!({"type": "relay.sandbox-state", "sandboxId": b64(1), "state": "exploded"}),
    )
    .await;
    assert_eq!(
        read("founder").await["sandbox"]["providerState"],
        "creating"
    );
    state_frame(&w.f.state, P, &frame).await;
    let one = read("member").await;
    assert_eq!(one["sandbox"]["providerState"], "running");
    assert_eq!(one["sandbox"]["operation"], "start");
    assert_eq!(one["sandbox"]["provisionerOnline"], true);
    state_frame(&w.f.state, P, &json!({"type": "relay.sandbox-state", "sandboxId": b64(1), "state": "error", "error": "compose failed", "operation": "rebuild"})).await;
    let one = read("member").await;
    assert_eq!(one["sandbox"]["providerError"], "compose failed");
    let events: Vec<&str> = one["audit"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event"].as_str().unwrap())
        .collect();
    assert!(
        events.contains(&"sandbox.failed") && events.contains(&"sandbox.state"),
        "{events:?}"
    );
    // An assignee's close: stopped with its volumes kept.
    state_frame(&w.f.state, P, &json!({"type": "relay.sandbox-state", "sandboxId": b64(1), "state": "closed", "operation": "delete"})).await;
    assert_eq!(read("member").await["sandbox"]["providerState"], "closed");

    // The coarse heartbeat status, from the sandbox only, with known keys only.
    record_status(&w.f.state, &device, &json!({
        "enrolled": true,
        "harnesses": [{"id": "codex", "signIn": "signedIn", "account": "bob@example.com"}, {"id": "claude", "signIn": "weird"}],
        "git": {"identity": true, "credentials": ["savedToken", "ssh", "token-value", "gitlabCli", "ssh", "githubCli", "credentialHelper"], "repositories": 3, "names": ["secret"]},
        "extra": "x",
    })).await;
    let status = &read("member").await["sandbox"]["status"];
    assert_eq!(
        status,
        &json!({
            "enrolled": true,
            "harnesses": [{"id": "codex", "signIn": "signedIn"}, {"id": "claude", "signIn": "unknown"}],
            "git": {"identity": true, "credentials": ["githubCli", "ssh", "credentialHelper", "savedToken"], "repositories": 3},
        })
    );
}

#[tokio::test]
async fn sandbox_status_is_written_when_it_changes_and_again_after_reassignment() {
    let w = World::new("sbx-status-dedupe").await;
    let (device, _, _) = w.sandbox(1, "member").await;
    let state = &w.f.state;
    let stored = || async {
        state
            .store
            .conn
            .lock()
            .await
            .query_row(
                "SELECT status_json FROM relay_org_sandboxes WHERE device_id=?1",
                [&device],
                |r| r.get::<_, Option<String>>(0),
            )
            .unwrap()
    };
    let frame = json!({"type":"relay.heartbeat","sandboxStatus":{"enrolled":true}});
    let connection = Uuid::new_v4();
    let mut tunnel = crate::heartbeat::TunnelState::new(Duration::from_secs(3600));
    tunnel.apply(state, &device, connection, &frame).await;
    assert!(stored().await.unwrap().contains("\"enrolled\":true"));
    state.store.conn.take_sample();
    tunnel.apply(state, &device, connection, &frame).await;
    assert_eq!(
        state.store.conn.take_sample().acquired,
        0,
        "unchanged status"
    );
    // Reassignment clears the status and closes the tunnel; the device's next
    // connection opens with a full snapshot, which writes it again.
    state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_org_sandboxes SET status_json=NULL WHERE device_id=?1",
            [&device],
        )
        .unwrap();
    let mut reconnected = crate::heartbeat::TunnelState::new(Duration::from_secs(3600));
    reconnected
        .apply(state, &device, Uuid::new_v4(), &frame)
        .await;
    assert!(stored().await.is_some());
}

#[tokio::test]
async fn sandboxes_are_left_out_of_the_assignees_peer_mesh() {
    let w = World::new("sbx-peer").await;
    let (device, _, _) = w.sandbox(1, "member").await;
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES ('laptop',?1,'laptop','hl','test','now')",
            [uid("member")],
        )
        .unwrap();
    }
    let (laptop_conn, mut laptop) = fake_device(&w.f.state, "laptop").await;
    let (sandbox_conn, mut sandbox) = fake_device(&w.f.state, &device).await;
    crate::peer::directory(
        &w.f.state,
        "laptop",
        laptop_conn,
        json!({"type": "peer.directory", "requestId": "a"}),
    )
    .await;
    let listed = frame_of(&mut laptop, "peer.directory.result").await;
    let ids: Vec<&str> = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["deviceId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["laptop"]);
    crate::peer::directory(
        &w.f.state,
        &device,
        sandbox_conn,
        json!({"type": "peer.directory", "requestId": "b"}),
    )
    .await;
    let refused = frame_of(&mut sandbox, "peer.response").await;
    assert_eq!(refused["payload"]["statusCode"], 403);
    // Requests to and from a sandbox are refused too.
    let request = |target: &str| {
        json!({"type": "peer.request", "requestId": "r", "targetDeviceId": target,
        "payload": {"method": "GET", "path": "/api/peer/transport/key", "headers": {}}})
    };
    crate::peer::request(
        w.f.state.clone(),
        "laptop".into(),
        laptop_conn,
        request(&device),
    );
    let answer = frame_of(&mut laptop, "peer.response").await;
    assert_eq!(answer["payload"]["statusCode"], 404);
    crate::peer::request(
        w.f.state.clone(),
        device.clone(),
        sandbox_conn,
        request("laptop"),
    );
    let answer = frame_of(&mut sandbox, "peer.response").await;
    assert_eq!(answer["payload"]["statusCode"], 403);
}

#[test]
fn the_schema_never_blocks_user_deletion() {
    let path = std::env::temp_dir()
        .join(format!("relay-sandboxes-schema-{}", Uuid::new_v4()))
        .join("relay-store.sqlite");
    let store = RelayStore::open(path, "secret".into()).unwrap();
    let conn = store.conn.try_lock().unwrap();
    ensure_schema(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO relay_users VALUES ('admin','a@t','admin1','user',1,NULL,'now','s','h');
         INSERT INTO relay_users VALUES ('bob','b@t','bob','user',1,NULL,'now','s','h');
         INSERT INTO relay_orgs(id,name,created_at,roster_revision) VALUES ('org','Acme','now',1);
         INSERT INTO relay_devices VALUES ('p','admin','P',NULL,'hp','x','now');
         INSERT INTO relay_devices VALUES ('sbx','bob','box',NULL,'hs','x','now');
         INSERT INTO relay_org_provisioners VALUES ('org','p','admin','{}','h','now');
         INSERT INTO relay_org_sandboxes(id,org_id,allocated_device_id,device_id,name,provider,provisioner_device_id,
           assigned_user_id,created_by_user_id,created_at,updated_at,deleted_by_user_id)
           VALUES ('s','org','sbx','sbx','box','dokploy','p','bob','admin','now','now','admin');",
    )
    .unwrap();
    conn.execute("DELETE FROM relay_users WHERE id='bob'", [])
        .unwrap();
    let (device, assigned, allocated): (Option<String>, Option<String>, String) = conn
        .query_row(
            "SELECT device_id,assigned_user_id,allocated_device_id FROM relay_org_sandboxes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((device, assigned, allocated.as_str()), (None, None, "sbx"));
    conn.execute("DELETE FROM relay_users WHERE id='admin'", [])
        .unwrap();
    let provisioners: i64 = conn
        .query_row("SELECT COUNT(*) FROM relay_org_provisioners", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(provisioners, 0, "the provisioner goes with its device");
    let sandboxes: i64 = conn
        .query_row("SELECT COUNT(*) FROM relay_org_sandboxes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(sandboxes, 1, "the sandbox row stays for the audit");
}

#[test]
fn sandbox_paths_are_literal() {
    assert_eq!(
        target("GET", "/api/transport/key?challenge=x"),
        Some(Target::Key)
    );
    assert_eq!(
        target("POST", "/api/transport/sandboxes/abc/start"),
        Some(Target::Sandbox("abc", vec!["start"]))
    );
    for bad in [
        "/api/transport/sandboxes/../threads",
        "/api/transport/sandboxes/%41/start",
        "/api/transport/sandboxes//start",
        "/api/transport/sandboxes/./x",
        "/api/transport/sandboxesx",
        "/api/transport/sandbox-provisioner",
        "/api/threads",
    ] {
        assert!(!path_allowed("GET", bad), "{bad}");
    }
    assert!(
        !path_allowed("POST", "/api/transport/browser"),
        "registration only through the encrypted check"
    );
    assert!(
        !path_allowed("PUT", "/api/transport/revocations"),
        "revocation pushes only through the encrypted check"
    );
    assert!(!path_allowed("POST", "/api/transport/revocations"));
}

#[tokio::test]
async fn ordinary_device_token_routes_refuse_sandbox_devices() {
    let w = World::new("sbx-h1").await;
    let (device, token, r1) = w.sandbox(1, "member").await;
    for path in ["setup-token", "bootstrap", "token"] {
        let (status, body) =
            w.f.call(
                Method::POST,
                &format!("/relay/devices/{device}/{path}"),
                "member",
                None,
            )
            .await;
        assert_eq!(
            (status, code_of(&body)),
            (StatusCode::CONFLICT, Some("sandbox_device")),
            "{path}"
        );
    }
    // A setup code from before a reassignment never redeems the new token.
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_bootstrap_codes VALUES (?1,?2,?3)",
            params![
                security::token_hash("old-code"),
                device,
                now_ms() + 3_600_000
            ],
        )
        .unwrap();
    }
    let (status, _) =
        w.f.call(
            Method::POST,
            "/relay/setup/redeem",
            "member",
            Some(json!({"code": "old-code"})),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let r2 = w.record(1, &device, 2, Some(&r1), "outsider", "founder");
    assert_eq!(w.put(1, "founder", &r2).await.0, StatusCode::OK);
    let codes: i64 = w.f.sql("SELECT COUNT(*) FROM relay_bootstrap_codes").await;
    assert_eq!(codes, 0);
    assert_ne!(w.held_token(&device).await, token);
}

#[tokio::test]
async fn sandboxes_take_no_shares_or_grants_and_a_removed_assignee_loses_owner_routes() {
    let w = World::new("sbx-h2").await;
    let (device, _, _) = w.sandbox(1, "outsider").await;
    // A share or grant made before (directly in the store) gives nothing.
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,workspace_scope,workspace_ids,
               thread_access,workspace_access,can_create_threads,created_at)
             VALUES ('g',?1,?2,?3,'device','all','[]','control','write',1,?4)",
            params![uid("outsider"), uid("admin2"), device, now_rfc3339()],
        )
        .unwrap();
    }
    assert_eq!(w.access("admin2", &device).await.0, StatusCode::FORBIDDEN);
    // The certificate route is the owner's while they are in the org.
    let certificate = |who: &'static str| {
        let w = &w;
        let device = device.clone();
        async move {
            w.f.client
                .put(format!("{}/relay/devices/{device}/certificate", w.f.base))
                .bearer_auth(&w.f.tokens[who])
                .json(&json!({"version": 1, "deviceId": device, "accountKeyId": "k", "identityKey": "i",
                    "signature": "s", "createdAt": 1}))
                .send()
                .await
                .unwrap()
                .status()
        }
    };
    assert_eq!(certificate("outsider").await, StatusCode::OK);
    let events = w.audit_events().await;
    assert!(events.contains(&"sandbox.enrolled".to_string()));
    w.f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/members/{}", w.org, uid("outsider")),
        "founder",
        Some(json!({})),
    )
    .await;
    assert_eq!(certificate("outsider").await, StatusCode::NOT_FOUND);
    let (status, _) =
        w.f.call(
            Method::POST,
            &format!("/relay/devices/{device}/setup-token"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let devices =
        w.f.ok(Method::GET, "/relay/devices", "outsider", None)
            .await;
    assert!(devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["id"] == device.as_str()));
    assert_eq!(w.access("outsider", &device).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_provisioner_whose_owner_stops_being_admin_is_retired_and_tokens_rotate() {
    let w = World::new("sbx-h3").await;
    let (_, mut p_frames) = fake_device(&w.f.state, P).await;
    let (device, token, _) = w.sandbox(1, "member").await;
    assert_eq!(
        w.device("admin2", P, Method::GET, "/api/transport/sandboxes", false)
            .await,
        StatusCode::OK
    );
    // admin2 demotes the founder, P's owner.
    let r3 = roster(&w.org, 3, Some(&w.r2), &["admin2"], "admin2");
    w.f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/rosters", w.org),
        "admin2",
        Some(json!({"roster": v(&r3)})),
    )
    .await;
    // Not honoured at once, retired by the push that follows.
    assert_ne!(
        w.device("admin2", P, Method::GET, "/api/transport/sandboxes", false)
            .await,
        StatusCode::OK
    );
    assert_ne!(
        w.device("member", P, Method::GET, "/api/transport/sandboxes", false)
            .await,
        StatusCode::OK
    );
    let mut retired = false;
    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let rows: i64 = w.f.sql("SELECT COUNT(*) FROM relay_org_provisioners").await;
        if rows == 0 {
            retired = true;
            break;
        }
    }
    assert!(retired, "the designation stays");
    assert_ne!(w.held_token(&device).await, token, "tokens rotate");
    let list =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/sandboxes", w.org),
            "admin2",
            None,
        )
        .await;
    assert_eq!(list["provisioner"], Value::Null);
    // The former provisioner is told it is no longer designated.
    loop {
        let told = frame_of(&mut p_frames, "relay.org-state").await;
        if told["orgs"][0]["provisioner"].is_null() {
            break;
        }
    }
    let audit =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/audit", w.org),
            "admin2",
            None,
        )
        .await;
    assert!(audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["event"] == "provisioner.lapsed"));
    // No token is delivered to the former provisioner.
    schedule_device_tokens(&w.f.state, P);
    let sent = tokio::time::timeout(Duration::from_millis(300), async {
        loop {
            if p_frames.recv().await.unwrap()["type"] == "relay.sandbox-token" {
                return;
            }
        }
    })
    .await;
    assert!(sent.is_err());
}

#[tokio::test]
async fn a_new_provisioner_gets_new_tokens_and_the_old_ones_die() {
    let w = World::new("sbx-m1").await;
    let (device, token, _) = w.sandbox(1, "member").await;
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES ('p2',?1,'p2','h2','test','now')",
            [uid("admin2")],
        )
        .unwrap();
    }
    crate::org_access::record_capabilities(&w.f.state, "p2", &json!([PROVISIONER_CAPABILITY]))
        .await;
    let (_, mut p2) = fake_device(&w.f.state, "p2").await;
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    w.f.ok(
        Method::PUT,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "admin2",
        Some(json!({"delegation": v(&d2)})),
    )
    .await;
    let rotated = w.held_token(&device).await;
    assert_ne!(rotated, token);
    {
        let conn = w.f.state.store.conn.lock().await;
        assert_eq!(token_device(&conn, &token), None);
    }
    let frame = frame_of(&mut p2, "relay.sandbox-token").await;
    assert_eq!(frame["token"], rotated.as_str());
    // Removing the provisioner rotates them again.
    let r = revocation(
        &w.org,
        RevocationKind::Provisioner,
        &records::provisioner_hash(&d2),
        now_ms(),
        "founder",
        2,
    );
    w.f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "founder",
        Some(json!({"revocation": v(&r)})),
    )
    .await;
    assert_ne!(w.held_token(&device).await, rotated);
}

#[tokio::test]
async fn manual_sandboxes_and_owner_attachments_of_sandboxes_are_refused() {
    let w = World::new("sbx-m2").await;
    let (status, body) = w
        .f
        .call(
            Method::POST,
            &format!("/relay/orgs/{}/sandboxes", w.org),
            "founder",
            Some(json!({"id": b64(9), "name": "bare", "assigneeUserId": uid("member"), "provider": "manual"})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("bad_request"))
    );
    let (device, _, _) = w.sandbox(1, "outsider").await;
    crate::org_access::record_capabilities(&w.f.state, &device, &json!(["projects"])).await;
    let mut a = pockymoe_protocol::org::Attachment {
        version: 1,
        attachment_id: b64(50),
        device_id: device.clone(),
        owner_account_key_id: kid("outsider"),
        org_id: w.org.clone(),
        project_id: w.project.clone(),
        roster_pin: pin(&w.genesis),
        scope: pockymoe_protocol::org::AttachmentScope::Device,
        workspace_id: None,
        ceiling: Ceiling {
            thread_access: ThreadAccess::Read,
            workspace_access: WorkspaceAccess::None,
            can_create_threads: false,
        },
        require_approval: false,
        created_at: now_ms(),
        expires_at: None,
        signature: String::new(),
    };
    a.signature = sign(
        "outsider",
        &pockymoe_protocol::org::attachment_signing_input(&a),
    );
    let (status, body) =
        w.f.call(
            Method::POST,
            &format!("/relay/projects/{}/attachments", w.project),
            "outsider",
            Some(json!({"attachment": v(&a)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("sandbox_device"))
    );
}

#[tokio::test]
async fn state_frames_follow_the_designation_and_only_closed_or_deleted_after_deletion() {
    let w = World::new("sbx-l1").await;
    w.sandbox(1, "member").await;
    // The column names P, but the frame counts because P is designated.
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "UPDATE relay_org_sandboxes SET provisioner_device_id='old'",
            [],
        )
        .unwrap();
    }
    let frame =
        |state: &str| json!({"type": "relay.sandbox-state", "sandboxId": b64(1), "state": state});
    state_frame(&w.f.state, P, &frame("running")).await;
    let path = format!("/relay/sandboxes/{}", b64(1));
    let read = || w.f.ok(Method::GET, &path, "founder", None);
    assert_eq!(read().await["sandbox"]["providerState"], "running");
    let r = w.sandbox_revocation(1, 1, "founder");
    w.f.ok(
        Method::DELETE,
        &format!("/relay/sandboxes/{}", b64(1)),
        "founder",
        Some(json!({"revocation": v(&r)})),
    )
    .await;
    // A deleted sandbox takes no other state from P...
    state_frame(&w.f.state, P, &frame("stopped")).await;
    assert_eq!(read().await["sandbox"]["providerState"], "running");
    // ...nor closed or deleted from a device that does not provision the org...
    state_frame(&w.f.state, "not-the-provisioner", &frame("closed")).await;
    assert_eq!(read().await["sandbox"]["providerState"], "running");
    // ...but its provisioner's last word: closed (volumes kept), then deleted.
    state_frame(&w.f.state, P, &frame("closed")).await;
    assert_eq!(read().await["sandbox"]["providerState"], "closed");
    state_frame(&w.f.state, P, &frame("starting")).await;
    assert_eq!(read().await["sandbox"]["providerState"], "closed");
    state_frame(&w.f.state, P, &frame("deleted")).await;
    let after = read().await;
    assert_eq!(after["sandbox"]["providerState"], "deleted");
    assert!(after["audit"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["event"] == "sandbox.state" && e["detail"]["state"] == "deleted"));
}

#[tokio::test]
async fn sandboxes_are_left_out_of_the_upstream_catalog_and_pricing() {
    let w = World::new("sbx-l2").await;
    let (device, _, _) = w.sandbox(1, "member").await;
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES ('laptop',?1,'laptop','hl','test','now')",
            [uid("member")],
        )
        .unwrap();
        let catalog = |id: &str| {
            json!([{"id": Uuid::new_v4().to_string(), "name": id, "protocol": "anthropic",
            "revision": Uuid::new_v4().to_string()}])
        };
        crate::upstream_catalog::replace(&conn, "laptop", &catalog("laptop")).unwrap();
        crate::upstream_catalog::replace(&conn, &device, &catalog("sandbox")).unwrap();
    }
    let (laptop_conn, mut laptop) = fake_device(&w.f.state, "laptop").await;
    let (sandbox_conn, mut sandbox) = fake_device(&w.f.state, &device).await;
    crate::upstream_catalog::directory(
        &w.f.state,
        "laptop",
        laptop_conn,
        json!({"requestId": "a"}),
    )
    .await;
    let listed = frame_of(&mut laptop, "upstream.directory.result").await;
    let names: Vec<&str> = listed["connections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["laptop"]);
    crate::upstream_catalog::directory(
        &w.f.state,
        &device,
        sandbox_conn,
        json!({"requestId": "b"}),
    )
    .await;
    let refused = frame_of(&mut sandbox, "peer.response").await;
    assert_eq!(refused["payload"]["statusCode"], 403);
    crate::model_pricing::sync(
        &w.f.state,
        &device,
        sandbox_conn,
        &json!({"models": ["secret-model"]}),
    )
    .await;
    let unpriced: i64 = w.f.sql("SELECT COUNT(*) FROM relay_unpriced_models").await;
    assert_eq!(unpriced, 0);
}

#[tokio::test]
async fn hand_offs_and_redeliveries_are_rate_limited_and_the_state_is_capped() {
    let w = World::new("sbx-l3").await;
    let (device, _, r1) = w.sandbox(1, "outsider").await;
    let mut prev = r1;
    let people = ["admin2", "outsider"];
    for i in 0..HAND_OFFS_PER_HOUR as u64 {
        let (from, to) = (people[(i as usize + 1) % 2], people[i as usize % 2]);
        let next = w.record(1, &device, i + 2, Some(&prev), to, from);
        let (status, body) = w.put(1, from, &next).await;
        assert_eq!(status, StatusCode::OK, "{i}: {body}");
        prev = next;
    }
    let from =
        w.f.ok(
            Method::GET,
            &format!("/relay/sandboxes/{}", b64(1)),
            "founder",
            None,
        )
        .await["sandbox"]["assignee"]["userId"]
            .as_str()
            .unwrap()
            .to_string();
    let from = if from == uid("outsider") {
        "outsider"
    } else {
        "admin2"
    };
    let to = if from == "outsider" {
        "admin2"
    } else {
        "outsider"
    };
    let next = w.record(
        1,
        &device,
        HAND_OFFS_PER_HOUR as u64 + 2,
        Some(&prev),
        to,
        from,
    );
    let (status, body) = w.put(1, from, &next).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited"))
    );
    // Admins are not limited.
    let a = w.record(
        1,
        &device,
        HAND_OFFS_PER_HOUR as u64 + 2,
        Some(&prev),
        "member",
        "founder",
    );
    assert_eq!(w.put(1, "founder", &a).await.0, StatusCode::OK);
    for _ in 0..REDELIVERIES_PER_HOUR {
        w.f.ok(
            Method::POST,
            &format!("/relay/sandboxes/{}/device-token", b64(1)),
            "founder",
            None,
        )
        .await;
    }
    let (status, _) =
        w.f.call(
            Method::POST,
            &format!("/relay/sandboxes/{}/device-token", b64(1)),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    // Past the byte cap, records are left out and the state says so.
    {
        let conn = w.f.state.store.conn.lock().await;
        let big = json!(["x".repeat(MAX_STATE_RECORD_BYTES)]).to_string();
        conn.execute("UPDATE relay_org_sandboxes SET history_json=?1", [big])
            .unwrap();
    }
    let state =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "founder",
            None,
        )
        .await;
    assert_eq!(state["sandboxRecordsTruncated"], true);
    assert!(state["sandboxRecords"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_read_ceiling_needs_no_approval_and_anything_more_does() {
    let w = World::new("sbx-approval").await;
    let (device, _) = w.create(1, "outsider").await;
    let mut r = w.record(1, &device, 1, None, "outsider", "founder");
    r.projects[0].ceiling = Ceiling {
        thread_access: ThreadAccess::Read,
        workspace_access: WorkspaceAccess::Read,
        can_create_threads: false,
    };
    World::resign(&mut r, "founder");
    assert_eq!(w.put(1, "founder", &r).await.0, StatusCode::OK);
    assert_eq!(w.access("member", &device).await.1["source"], "project");
    // File writes alone need approval: the row says so too.
    for (thread, workspace, create) in [
        (ThreadAccess::Read, WorkspaceAccess::Write, false),
        (ThreadAccess::Control, WorkspaceAccess::None, false),
        (ThreadAccess::Control, WorkspaceAccess::Read, true),
    ] {
        let prev = w.put(1, "founder", &r).await.1["sandbox"]["record"].clone();
        let prev: SandboxRecord = serde_json::from_value(prev).unwrap();
        let mut next = w.record(
            1,
            &device,
            prev.revision + 1,
            Some(&prev),
            "outsider",
            "founder",
        );
        next.projects[0].ceiling = Ceiling {
            thread_access: thread,
            workspace_access: workspace,
            can_create_threads: create,
        };
        World::resign(&mut next, "founder");
        assert_eq!(w.put(1, "founder", &next).await.0, StatusCode::OK);
        let (status, body) = w.access("member", &device).await;
        assert_eq!(
            (status, code_of(&body)),
            (StatusCode::FORBIDDEN, Some("owner_approval_pending")),
            "{thread:?} {workspace:?} {create}"
        );
        let required: bool =
            w.f.sql("SELECT require_approval FROM relay_project_attachments")
                .await;
        assert!(required);
        r = next;
    }
}

/// A second provisioner device, owned by `owner`, with the capability.
async fn second_provisioner(w: &World, id: &str, owner: &str) {
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES (?1,?2,?1,?3,'test','now')",
            params![id, uid(owner), format!("h-{id}")],
        )
        .unwrap();
    }
    crate::org_access::record_capabilities(&w.f.state, id, &json!([PROVISIONER_CAPABILITY])).await;
}

#[tokio::test]
async fn deleting_the_provisioner_device_retires_it_and_rotates_its_tokens() {
    let w = World::new("sbx-p-deleted").await;
    let (device, token, _) = w.sandbox(1, "member").await;
    // Its owner deletes P: the designation goes in the same transaction,
    // with every token rotated.
    let (status, value) =
        w.f.call(
            Method::DELETE,
            &format!("/relay/devices/{P}"),
            "founder",
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let rotated = w.held_token(&device).await;
    assert_ne!(rotated, token);
    {
        let conn = w.f.state.store.conn.lock().await;
        assert_eq!(token_device(&conn, &token), None);
        assert!(designation(&conn, &w.org).is_none());
    }
    assert!(w
        .audit_events()
        .await
        .iter()
        .any(|e| e == "provisioner.lapsed"));
    // A new designation gets the tokens rotated for it.
    second_provisioner(&w, "p2", "admin2").await;
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    w.f.ok(
        Method::PUT,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "admin2",
        Some(json!({"delegation": v(&d2)})),
    )
    .await;
    assert_ne!(w.held_token(&device).await, rotated);
}

#[tokio::test]
async fn a_designation_that_vanished_by_cascade_is_rotated_by_the_next_one() {
    let w = World::new("sbx-p-cascade").await;
    let (device, token, _) = w.sandbox(1, "member").await;
    // The row disappears without the relay's code (a cascade elsewhere).
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute("DELETE FROM relay_devices WHERE id=?1", [P])
            .unwrap();
        assert!(designation(&conn, &w.org).is_none());
        assert_eq!(
            token_device(&conn, &token).as_deref(),
            Some(device.as_str())
        );
    }
    second_provisioner(&w, "p2", "admin2").await;
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    w.f.ok(
        Method::PUT,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "admin2",
        Some(json!({"delegation": v(&d2)})),
    )
    .await;
    let conn = w.f.state.store.conn.lock().await;
    assert_eq!(token_device(&conn, &token), None, "the copy P held is dead");
    let minted_for: String = conn
        .query_row(
            "SELECT provisioner_device_id FROM relay_org_sandbox_token_deliveries WHERE sandbox_id=?1",
            [b64(1)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(minted_for, "p2");
}

#[tokio::test]
async fn deleting_the_owners_account_retires_their_provisioner() {
    let w = World::new("sbx-p-owner-deleted").await;
    let (device, _, _) = w.sandbox(1, "member").await;
    second_provisioner(&w, "p2", "admin2").await;
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    w.f.ok(
        Method::PUT,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "admin2",
        Some(json!({"delegation": v(&d2)})),
    )
    .await;
    let token = w.held_token(&device).await;
    let conn = w.f.state.store.conn.lock().await;
    let tx = conn.unchecked_transaction().unwrap();
    let retired = retire_devices(&tx, &w.f.state.store.session_secret, &["p2".into()]).unwrap();
    tx.execute("DELETE FROM relay_users WHERE id=?1", [uid("admin2")])
        .unwrap();
    tx.commit().unwrap();
    assert_eq!(retired.len(), 1);
    assert_eq!(token_device(&conn, &token), None);
    assert!(device_tokens::get_or_create(&conn, &w.f.state.store.session_secret, &device).is_ok());
}

#[tokio::test]
async fn an_admin_revision_naming_a_new_provisioner_requeues_the_token_for_it() {
    let w = World::new("sbx-p-requeue").await;
    let (device, _, r1) = w.sandbox(1, "member").await;
    second_provisioner(&w, "p2", "admin2").await;
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    w.f.ok(
        Method::PUT,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "admin2",
        Some(json!({"delegation": v(&d2)})),
    )
    .await;
    let mut r2 = w.record(1, &device, 2, Some(&r1), "member", "founder");
    r2.provisioner_device_id = Some("p2".into());
    World::resign(&mut r2, "founder");
    let (status, value) = w.put(1, "founder", &r2).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    assert_eq!(value["reassigned"], false);
    let conn = w.f.state.store.conn.lock().await;
    let (hash, minted_for): (String, String) = conn
        .query_row(
            "SELECT record_hash,provisioner_device_id FROM relay_org_sandbox_token_deliveries WHERE sandbox_id=?1",
            [b64(1)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(hash, records::sandbox_record_hash(&r2));
    assert_eq!(minted_for, "p2");
}

#[tokio::test]
async fn sandbox_devices_are_never_deleted_directly_and_get_no_member_list() {
    let w = World::new("sbx-l1").await;
    let (device, _, _) = w.sandbox(1, "member").await;
    for who in ["member", "founder"] {
        let (status, value) =
            w.f.call(
                Method::DELETE,
                &format!("/relay/devices/{device}"),
                who,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{who}: {value}");
        assert_eq!(code_of(&value), Some("sandbox_device"));
    }
    let conn = w.f.state.store.conn.lock().await;
    let frame: Value = serde_json::from_str(
        &crate::org_access::device_frame(&conn, &device)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(frame["orgs"][0]["members"], json!([]));
    let frame: Value =
        serde_json::from_str(&crate::org_access::device_frame(&conn, P).unwrap().unwrap()).unwrap();
    assert!(!frame["orgs"][0]["members"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_disabled_owners_provisioner_is_not_honoured() {
    let w = World::new("sbx-l6").await;
    let conn = w.f.state.store.conn.lock().await;
    assert!(designation(&conn, &w.org).is_some());
    conn.execute(
        "UPDATE relay_users SET enabled=0 WHERE id=?1",
        [uid("founder")],
    )
    .unwrap();
    assert!(designation(&conn, &w.org).is_none());
}

#[tokio::test]
async fn a_stale_session_spends_no_hand_off_allowance() {
    let w = World::new("sbx-l6-rate").await;
    let (device, _, r1) = w.sandbox(1, "member").await;
    let hand_off = w.record(1, &device, 2, Some(&r1), "outsider", "member");
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute("UPDATE relay_auth_sessions SET strong_auth_at=0", [])
            .unwrap();
    }
    for _ in 0..(HAND_OFFS_PER_HOUR + 2) {
        let (status, value) = w.put(1, "member", &hand_off).await;
        assert_eq!(
            code_of(&value),
            Some("reauthentication_required"),
            "{status}"
        );
    }
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "UPDATE relay_auth_sessions SET strong_auth_at=?1",
            [now_ms()],
        )
        .unwrap();
    }
    let (status, value) = w.put(1, "member", &hand_off).await;
    assert_eq!(status, StatusCode::OK, "{value}");
}

#[tokio::test]
async fn a_replaced_provisioner_gets_the_stand_down_again_when_it_connects() {
    let w = World::new("sbx-l3").await;
    second_provisioner(&w, "p2", "admin2").await;
    let d2 = delegation(&w.org, "p2", "admin2", &w.r2, now_ms() + 10);
    w.f.ok(
        Method::PUT,
        &format!("/relay/orgs/{}/provisioner", w.org),
        "admin2",
        Some(json!({"delegation": v(&d2)})),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    // P was offline; it connects later.
    let (_, mut frames) = fake_device(&w.f.state, P).await;
    {
        let conn = w.f.state.store.conn.lock().await;
        resend_stand_down(&w.f.state, &conn, P);
    }
    let frame = frame_of(&mut frames, "relay.org-state").await;
    assert_eq!(
        frame["orgs"][0]["provisioner"]["delegation"]["deviceId"],
        "p2"
    );
}

#[tokio::test]
async fn org_managed_attachments_carry_no_project_messaging() {
    let w = World::new("sbx-l7").await;
    let (device, _, _) = w.sandbox(1, "member").await;
    let conn = w.f.state.store.conn.lock().await;
    assert!(crate::project_peer::endpoints(&conn, Some(&device), None).is_empty());
}

#[tokio::test]
async fn a_removed_assignee_cannot_detach_the_org_managed_attachment() {
    let w = World::new("sbx-l2").await;
    let (_, _, _) = w.sandbox(1, "outsider").await;
    w.f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/members/{}", w.org, uid("outsider")),
        "founder",
        Some(json!({})),
    )
    .await;
    let (status, value) =
        w.f.call(
            Method::DELETE,
            &format!("/relay/attachments/{}", b64(101)),
            "outsider",
            Some(json!({})),
        )
        .await;
    assert!(!status.is_success(), "{status} {value}");
}

#[tokio::test]
async fn disabling_the_provisioners_owner_rotates_the_tokens_at_once() {
    let w = World::new("sbx-disable").await;
    let (_, token, _) = w.sandbox(1, "member").await;
    let (status, value) =
        w.f.call(
            Method::PATCH,
            &format!("/relay/admin/users/{}", uid("founder")),
            "op",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let conn = w.f.state.store.conn.lock().await;
    assert_eq!(token_device(&conn, &token), None);
    let raw: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_provisioners WHERE org_id=?1)",
            [&w.org],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!raw, "retired, not just ignored");
}
