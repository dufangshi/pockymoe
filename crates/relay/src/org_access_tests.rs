//! Attachments, project access, org-state pushes and owner notifications,
//! with the people and keys of the org route tests (`orgs::tests`): founder is
//! the org's admin, outsider owns the device, member and admin2 are members.
use super::*;
use crate::orgs::tests::{
    certificate, code_of, kid, membership_revocation, revocation, roster, sign, uid, v, Fixture,
};
use futures_util::{SinkExt, StreamExt};
use pockymoe_protocol::org::{
    approval_signing_input, attachment_signing_input, AttachmentScope, OrgAccount, OrgRevocation,
    Roster, RosterPin,
};
use reqwest::Method;
use std::sync::atomic::{AtomicI64, Ordering};
use tokio_tungstenite::tungstenite::Message as WsMessage;

const DEVICE: &str = "dev";
const DEVICE_TOKEN: &str = "device-token";

/// Increasing signing times, so a member's next certificate is always newer.
fn tick() -> i64 {
    static LAST: AtomicI64 = AtomicI64::new(0);
    let now = now_ms();
    let previous = LAST.fetch_max(now, Ordering::SeqCst);
    if previous >= now {
        LAST.fetch_add(1, Ordering::SeqCst) + 1
    } else {
        now
    }
}

fn attachment_id(n: u8) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([n; 16])
}

#[allow(clippy::too_many_arguments)]
fn attachment(
    org: &str,
    project: &str,
    owner: &str,
    n: u8,
    workspace: Option<&str>,
    ceiling: (&str, &str, bool),
    require_approval: bool,
    pin: &Roster,
) -> Attachment {
    let mut a = Attachment {
        version: 1,
        attachment_id: attachment_id(n),
        device_id: DEVICE.into(),
        owner_account_key_id: kid(owner),
        org_id: org.into(),
        project_id: project.into(),
        roster_pin: RosterPin {
            revision: pin.revision,
            roster_hash: records::roster_hash(pin),
        },
        scope: if workspace.is_some() {
            AttachmentScope::Workspace
        } else {
            AttachmentScope::Device
        },
        workspace_id: workspace.map(str::to_string),
        ceiling: serde_json::from_value(json!({
            "threadAccess": ceiling.0, "workspaceAccess": ceiling.1, "canCreateThreads": ceiling.2
        }))
        .unwrap(),
        require_approval,
        created_at: tick(),
        expires_at: None,
        signature: String::new(),
    };
    a.signature = sign(owner, &attachment_signing_input(&a));
    a
}

fn approval(a: &Attachment, c: &MembershipCertificate, owner: &str) -> OwnerApproval {
    let mut p = OwnerApproval {
        version: 1,
        attachment_id: a.attachment_id.clone(),
        org_id: a.org_id.clone(),
        project_id: a.project_id.clone(),
        member_account_key_id: c.member.account_key_id.clone(),
        certificate_hash: records::membership_hash(c),
        approved_at: tick(),
        owner_account_key_id: kid(owner),
        signature: String::new(),
    };
    p.signature = sign(owner, &approval_signing_input(&p));
    p
}

/// An org "Acme" (founder admin) with member, outsider and admin2 in it, a
/// project "Web" and outsider's device, which reports the `projects`
/// capability unless `capable` is false.
struct World {
    f: Fixture,
    org: String,
    genesis: Roster,
    project: String,
}

impl World {
    async fn new(name: &str, capable: bool) -> Self {
        let f = Fixture::new(name).await;
        let (org, genesis) = f.org().await;
        for who in ["member", "outsider", "admin2"] {
            f.join(&org, who).await;
        }
        let project = f.project(&org, "Web").await;
        {
            let conn = f.state.store.conn.lock().await;
            conn.execute(
                "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
                 VALUES (?1,?2,'mac',?3,'test','now')",
                params![DEVICE, uid("outsider"), hash_device_token(DEVICE_TOKEN)],
            )
            .unwrap();
        }
        if capable {
            record_capabilities(&f.state, DEVICE, &json!(["projects"])).await;
        }
        Self {
            f,
            org,
            genesis,
            project,
        }
    }

    async fn add(&self, who: &str, role: ProjectRole) -> MembershipCertificate {
        self.add_to(&self.project, who, role, None).await
    }

    async fn add_to(
        &self,
        project: &str,
        who: &str,
        role: ProjectRole,
        revocation: Option<OrgRevocation>,
    ) -> MembershipCertificate {
        let c = certificate(&self.org, project, who, role, "founder", 1, tick());
        let mut body = json!({"role": role.as_str(), "certificate": v(&c)});
        if let Some(r) = revocation {
            body["revocation"] = v(&r);
        }
        self.f
            .ok(
                Method::PUT,
                &format!("/relay/projects/{project}/members/{}", uid(who)),
                "founder",
                Some(body),
            )
            .await;
        c
    }

    fn record(&self, n: u8, workspace: Option<&str>, ceiling: (&str, &str, bool)) -> Attachment {
        attachment(
            &self.org,
            &self.project,
            "outsider",
            n,
            workspace,
            ceiling,
            false,
            &self.genesis,
        )
    }

    async fn attach(&self, a: &Attachment) -> (StatusCode, Value) {
        self.f
            .call(
                Method::POST,
                &format!("/relay/projects/{}/attachments", a.project_id),
                "outsider",
                Some(json!({"attachment": v(a), "workspaceLabel": "API"})),
            )
            .await
    }

    async fn access(&self, who: &str, query: &str) -> (StatusCode, Value) {
        self.f
            .call(
                Method::GET,
                &format!("/relay/access?deviceId={DEVICE}{query}"),
                who,
                None,
            )
            .await
    }

    /// A connected device whose relay requests are answered `200`; every
    /// other frame (pushed org state) comes out of the returned receiver.
    async fn fake_device(&self) -> tokio::sync::mpsc::Receiver<Value> {
        let (tx, mut rx) = crate::socket_queue::test_channel(64);
        let (out, frames) = tokio::sync::mpsc::channel(64);
        self.f.state.sockets.write().await.insert(
            DEVICE.into(),
            DeviceSocket {
                tx,
                connection_id: Uuid::new_v4(),
                connected_at: now_rfc3339(),
                last_seen_at: now_rfc3339(),
                clock_skew_ms: None,
            },
        );
        let state = self.f.state.clone();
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
                            "body": json!({"path": frame["payload"]["path"]}).to_string(),
                        }));
                    }
                } else if out.send(frame).await.is_err() {
                    break;
                }
            }
        });
        frames
    }

    /// What the device does once it installed an attachment: ask for the
    /// org's state. The answer goes to the device's socket, as the tunnel
    /// sends it.
    async fn installed(&self) {
        let request = json!({"type": "relay.org-state.request", "orgId": self.org});
        let frame = org_state_request(&self.f.state, DEVICE, &request)
            .await
            .expect("no org state for the request");
        let tx = self.f.state.sockets.read().await[DEVICE].tx.clone();
        tx.try_send(frame).unwrap();
    }

    /// A request through the relay to the device, encrypted like a browser's
    /// (`x-rcd-*` headers) when `encrypted`.
    async fn device(&self, who: &str, method: Method, path: &str, encrypted: bool) -> StatusCode {
        let mut request = self
            .f
            .client
            .request(
                method,
                format!("{}/relay/devices/{DEVICE}{path}", self.f.base),
            )
            .bearer_auth(&self.f.tokens[who]);
        if encrypted {
            request = request
                .header("x-rcd-key", "key")
                .header("x-rcd-request", "request")
                .header("x-rcd-enc", "enc");
        }
        request.body("{}").send().await.unwrap().status()
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn next(socket: &mut Ws) -> WsMessage {
    tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("no frame")
        .unwrap()
        .unwrap()
}

async fn next_frame(frames: &mut tokio::sync::mpsc::Receiver<Value>) -> Value {
    tokio::time::timeout(Duration::from_secs(3), frames.recv())
        .await
        .expect("no org state pushed")
        .unwrap()
}

async fn no_frame(frames: &mut tokio::sync::mpsc::Receiver<Value>) {
    assert!(
        tokio::time::timeout(Duration::from_millis(300), frames.recv())
            .await
            .is_err(),
        "unexpected frame"
    );
}

#[tokio::test]
async fn attaching_needs_the_device_owner_an_org_member_and_the_projects_capability() {
    let w = World::new("attach-rules", false).await;
    let a = w.record(1, None, ("read", "read", false));
    // An older Supervisor (no `projects` capability) has to update first.
    let (status, body) = w.attach(&a).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("device_update_required"))
    );
    record_capabilities(&w.f.state, DEVICE, &json!(["projects"])).await;

    // Only the device's owner, with a record signed by their own key.
    let (status, _) =
        w.f.call(
            Method::POST,
            &format!("/relay/projects/{}/attachments", w.project),
            "member",
            Some(json!({"attachment": v(&a)})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let mut forged = a.clone();
    forged.signature = sign("member", &attachment_signing_input(&forged));
    let (status, body) = w.attach(&forged).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("attachment_wrong_owner"))
    );
    let mut wrong_device = a.clone();
    wrong_device.device_id = "someone-elses".into();
    wrong_device.signature = sign("outsider", &attachment_signing_input(&wrong_device));
    assert_eq!(w.attach(&wrong_device).await.0, StatusCode::NOT_FOUND);
    // A pin the chain does not hold.
    let mut bad_pin = w.record(9, None, ("read", "read", false));
    bad_pin.roster_pin.roster_hash =
        records::roster_hash(&roster(&w.org, 1, None, &["admin2"], "admin2"));
    bad_pin.signature = sign("outsider", &attachment_signing_input(&bad_pin));
    let (status, body) = w.attach(&bad_pin).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("roster_pin_mismatch"))
    );

    let (status, body) = w.attach(&a).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["id"], a.attachment_id.as_str());
    assert_eq!(body["workspaceLabel"], "API");
    assert_eq!(body["record"], v(&a));
    // The same ID again, or the same device in the same project again.
    assert_eq!(code_of(&w.attach(&a).await.1), Some("attachment_exists"));
    let again = w.record(2, None, ("control", "write", true));
    assert_eq!(code_of(&w.attach(&again).await.1), Some("already_attached"));
    // A workspace of the device is a separate attachment.
    let workspace = w.record(3, Some("ws-api"), ("read", "read", false));
    assert_eq!(w.attach(&workspace).await.0, StatusCode::CREATED);

    // A person outside the org cannot attach their own device to it either.
    let f = &w.f;
    f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/members/{}", w.org, uid("outsider")),
        "founder",
        Some(json!({})),
    )
    .await;
    let fresh = w.record(4, Some("ws-other"), ("read", "read", false));
    assert_eq!(w.attach(&fresh).await.0, StatusCode::NOT_FOUND);

    // A downgraded device (no capability in its first heartbeat) cannot be
    // attached any more.
    record_capabilities(&w.f.state, DEVICE, &json!(null)).await;
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/devices/{DEVICE}/attachments"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(listed["projectsSupported"], false);
    assert_eq!(listed["attachments"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_device_serves_the_projects_of_one_org() {
    let w = World::new("attach-one-org", true).await;
    let f = &w.f;
    let a = w.record(1, Some("ws-a"), ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    // A second org, with outsider in it: another workspace of the same device
    // still cannot join it.
    let beta = f
        .ok(
            Method::POST,
            "/relay/admin/orgs",
            "op",
            Some(json!({"name": "Beta", "firstAdmin": "founder"})),
        )
        .await;
    let beta = beta["id"].as_str().unwrap().to_string();
    let beta_genesis = roster(&beta, 1, None, &["founder"], "founder");
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{beta}/rosters"),
        "founder",
        Some(json!({"roster": v(&beta_genesis)})),
    )
    .await;
    f.join(&beta, "outsider").await;
    let other = f.project(&beta, "Ops").await;
    let b = attachment(
        &beta,
        &other,
        "outsider",
        2,
        Some("ws-b"),
        ("read", "read", false),
        false,
        &beta_genesis,
    );
    let (status, body) = w.attach(&b).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("device_in_other_org"))
    );
    // Once the owner detaches from Acme, Beta may have it.
    f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{}", a.attachment_id),
        "outsider",
        None,
    )
    .await;
    assert_eq!(w.attach(&b).await.0, StatusCode::CREATED);
    // Now Acme cannot have it back.
    let (status, body) = w.attach(&a).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("device_in_other_org"))
    );
}

#[tokio::test]
async fn project_access_is_the_role_clamped_to_the_ceiling_and_a_union_with_shares() {
    let w = World::new("project-access", true).await;
    let f = &w.f;
    w.add("member", ProjectRole::Contributor).await;
    w.add("admin2", ProjectRole::Viewer).await;
    // Nothing before an attachment.
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    let read = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&read).await.0, StatusCode::CREATED);
    let (status, body) = w.access("member", "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["source"], "project");
    assert_eq!(body["projectId"], w.project.as_str());
    assert_eq!(body["via"]["projectName"], "Web");
    assert_eq!(body["via"]["orgName"], "Acme");
    assert_eq!(
        (
            &body["scope"],
            &body["threadAccess"],
            &body["workspaceAccess"],
            &body["canCreateThreads"]
        ),
        (
            &json!("device"),
            &json!("read"),
            &json!("read"),
            &json!(false)
        )
    );
    // The owner raises the ceiling: the contributor gets it all, the viewer
    // stays at read.
    let mut wide = w.record(1, None, ("control", "write", true));
    wide.attachment_id = read.attachment_id.clone();
    wide.signature = sign("outsider", &attachment_signing_input(&wide));
    f.ok(
        Method::PATCH,
        &format!("/relay/attachments/{}", read.attachment_id),
        "outsider",
        Some(json!({"attachment": v(&wide)})),
    )
    .await;
    let body = w.access("member", "").await.1;
    assert_eq!(
        (
            &body["threadAccess"],
            &body["workspaceAccess"],
            &body["canCreateThreads"]
        ),
        (&json!("control"), &json!("write"), &json!(true))
    );
    let body = w.access("admin2", "").await.1;
    assert_eq!(
        (
            &body["threadAccess"],
            &body["workspaceAccess"],
            &body["canCreateThreads"]
        ),
        (&json!("read"), &json!("read"), &json!(false))
    );
    // A share adds to the project and the project to a share; neither narrows.
    {
        let conn = f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_access_grants
             (id,owner_user_id,target_user_id,device_id,scope,workspace_id,thread_access,workspace_access,created_at)
             VALUES ('g1',?1,?2,?3,'workspace','ws1','read','write','now')",
            params![uid("outsider"), uid("admin2"), DEVICE],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO relay_shares (id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at)
             VALUES ('s1',?1,?2,?3,'thread-1','control','now')",
            params![uid("outsider"), uid("admin2"), DEVICE],
        )
        .unwrap();
    }
    let body = w.access("admin2", "&workspaceId=ws1").await.1;
    assert_eq!(body["workspaceAccess"], "write", "{body}");
    assert_eq!(body["scope"], "device");
    assert_eq!(body["projectId"], w.project.as_str());
    let body = w.access("admin2", "&threadId=thread-1").await.1;
    assert_eq!(
        (&body["source"], &body["threadAccess"]),
        (&json!("share"), &json!("control"))
    );
    let body = w.access("admin2", "&threadId=thread-2").await.1;
    assert_eq!(
        (&body["source"], &body["threadAccess"]),
        (&json!("project"), &json!("read"))
    );

    // A workspace attachment reaches that workspace and its conversations only.
    f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{}", read.attachment_id),
        "outsider",
        None,
    )
    .await;
    let workspace = w.record(2, Some("ws-api"), ("control", "write", false));
    assert_eq!(w.attach(&workspace).await.0, StatusCode::CREATED);
    {
        let conn = f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_thread_lineage(device_id,thread_id,parent_thread_id,workspace_id)
             VALUES (?1,'in-api',NULL,'ws-api'),(?1,'elsewhere',NULL,'ws-web')",
            [DEVICE],
        )
        .unwrap();
        f.state.store.lineage.reload(&conn);
    }
    let body = w.access("member", "&workspaceId=ws-api").await.1;
    assert_eq!(
        (
            &body["scope"],
            &body["workspaceAccess"],
            &body["canCreateThreads"]
        ),
        (&json!("workspace"), &json!("write"), &json!(false))
    );
    assert_eq!(
        w.access("member", "&threadId=in-api").await.0,
        StatusCode::OK
    );
    assert_eq!(
        w.access("member", "&threadId=elsewhere").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        w.access("member", "&workspaceId=ws-web").await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    // The owner keeps owner access, and outsiders get nothing.
    assert_eq!(w.access("outsider", "").await.1["source"], "owner");
    assert_eq!(w.access("founder", "").await.0, StatusCode::FORBIDDEN);

    // Device lists name the project the device is reached through.
    let devices = f.ok(Method::GET, "/relay/devices", "member", None).await;
    assert_eq!(devices["devices"], json!([]));
    let listed = &devices["projectDevices"][0];
    assert_eq!(listed["deviceId"], DEVICE);
    assert_eq!(listed["deviceName"], "mac");
    assert_eq!(listed["ownerUsername"], "outsider");
    assert_eq!(listed["workspaceId"], "ws-api");
    assert_eq!(listed["via"]["projectName"], "Web");
    assert_eq!(listed["deviceConnected"], false);
    let portal = f.ok(Method::GET, "/relay/portal", "member", None).await;
    assert_eq!(portal["projectDevices"], devices["projectDevices"]);
}

#[tokio::test]
async fn approval_revocations_and_a_disabled_org_end_project_access_at_once() {
    let w = World::new("project-revocation", true).await;
    let f = &w.f;
    let first = w.add("member", ProjectRole::Contributor).await;
    let a = attachment(
        &w.org,
        &w.project,
        "outsider",
        1,
        None,
        ("control", "write", true),
        true,
        &w.genesis,
    );
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    let portal = || f.ok(Method::GET, "/relay/portal", "member", None);
    // "New members need my approval": nothing until the owner approves.
    let (status, body) = w.access("member", "").await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("owner_approval_pending"))
    );
    let review = f
        .ok(
            Method::GET,
            &format!("/relay/devices/{DEVICE}/attachments"),
            "outsider",
            None,
        )
        .await;
    let listed = &review["attachments"][0]["members"][0];
    assert_eq!(listed["username"], "member");
    assert_eq!(listed["approved"], false);
    assert_eq!(listed["certificateHash"], records::membership_hash(&first));
    assert_eq!(
        f.call(
            Method::GET,
            &format!("/relay/devices/{DEVICE}/attachments"),
            "member",
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let approve = format!("/relay/attachments/{}/approvals", a.attachment_id);
    // Only the owner approves, only the member's current certificate.
    let mut stale = approval(&a, &first, "outsider");
    stale.certificate_hash = records::membership_hash(&a_cert_for(&w, &first));
    stale.signature = sign("outsider", &approval_signing_input(&stale));
    assert_eq!(
        code_of(
            &f.call(
                Method::PUT,
                &approve,
                "outsider",
                Some(json!({"approvals": [v(&stale)]}))
            )
            .await
            .1
        ),
        Some("owner_approval_mismatch")
    );
    let good = approval(&a, &first, "outsider");
    assert_eq!(
        f.call(
            Method::PUT,
            &approve,
            "member",
            Some(json!({"approvals": [v(&good)]}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    f.ok(
        Method::PUT,
        &approve,
        "outsider",
        Some(json!({"approvals": [v(&good)]})),
    )
    .await;
    assert_eq!(w.access("member", "").await.1["threadAccess"], "control");
    assert_eq!(portal().await["projectDevices"][0]["deviceId"], DEVICE);
    // A role change is a new certificate and needs a new approval.
    let lower = membership_revocation(&w.org, &w.project, "member", tick(), "founder", 1);
    let second = w
        .add_to(&w.project, "member", ProjectRole::Viewer, Some(lower))
        .await;
    assert_eq!(
        code_of(&w.access("member", "").await.1),
        Some("owner_approval_pending")
    );
    let listed = portal().await;
    let waiting = &listed["projectDevices"][0];
    assert_eq!(waiting["approvalPending"], true);
    assert!(waiting.get("deviceId").is_none());
    f.ok(
        Method::PUT,
        &approve,
        "outsider",
        Some(json!({"approvals": [v(&approval(&a, &second, "outsider"))]})),
    )
    .await;
    assert_eq!(w.access("member", "").await.1["threadAccess"], "read");

    assert_eq!(portal().await["projectDevices"][0]["threadAccess"], "read");

    // The relay operator disables the org: forwarding stops, and resumes.
    let org_path = format!("/relay/admin/orgs/{}", w.org);
    f.ok(Method::POST, &format!("{org_path}/disable"), "op", None)
        .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    f.ok(Method::POST, &format!("{org_path}/enable"), "op", None)
        .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);

    // Removing the member ends it at once.
    let removal = membership_revocation(&w.org, &w.project, "member", tick(), "founder", 1);
    f.ok(
        Method::DELETE,
        &format!("/relay/projects/{}/members/{}", w.project, uid("member")),
        "founder",
        Some(json!({"revocation": v(&removal)})),
    )
    .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);

    assert_eq!(portal().await["projectDevices"], json!([]));

    // An admin detaches someone else's device only with a signed revocation;
    // the batch route does the same.
    w.add("admin2", ProjectRole::Viewer).await;
    let workspace = w.record(2, Some("ws-api"), ("read", "read", false));
    assert_eq!(w.attach(&workspace).await.0, StatusCode::CREATED);
    assert_eq!(
        w.access("admin2", "&workspaceId=ws-api").await.0,
        StatusCode::OK
    );
    let detach = format!("/relay/attachments/{}", workspace.attachment_id);
    assert_eq!(
        code_of(&f.call(Method::DELETE, &detach, "founder", None).await.1),
        Some("revocation_required")
    );
    assert_eq!(
        f.call(Method::DELETE, &detach, "member", None).await.0,
        StatusCode::NOT_FOUND
    );
    let cut = revocation(
        &w.org,
        RevocationKind::Attachment,
        &workspace.attachment_id,
        tick(),
        "founder",
        1,
    );
    f.ok(
        Method::DELETE,
        &detach,
        "founder",
        Some(json!({"revocation": v(&cut)})),
    )
    .await;
    assert_eq!(
        w.access("admin2", "&workspaceId=ws-api").await.0,
        StatusCode::FORBIDDEN
    );
    let third = w.record(3, Some("ws-web"), ("read", "read", false));
    assert_eq!(w.attach(&third).await.0, StatusCode::CREATED);
    assert_eq!(
        w.access("admin2", "&workspaceId=ws-web").await.0,
        StatusCode::OK
    );
    let cut = revocation(
        &w.org,
        RevocationKind::Attachment,
        &third.attachment_id,
        tick(),
        "founder",
        1,
    );
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/revocations", w.org),
        "founder",
        Some(json!({"revocations": [v(&cut)]})),
    )
    .await;
    assert_eq!(
        w.access("admin2", "&workspaceId=ws-web").await.0,
        StatusCode::FORBIDDEN
    );
    // Closing the project ends the rest.
    let fourth = w.record(4, Some("ws-x"), ("read", "read", false));
    assert_eq!(w.attach(&fourth).await.0, StatusCode::CREATED);
    assert_eq!(
        w.access("admin2", "&workspaceId=ws-x").await.0,
        StatusCode::OK
    );
    let close = revocation(
        &w.org,
        RevocationKind::Project,
        &w.project,
        tick(),
        "founder",
        1,
    );
    f.ok(
        Method::DELETE,
        &format!("/relay/projects/{}", w.project),
        "founder",
        Some(json!({"revocation": v(&close)})),
    )
    .await;
    assert_eq!(
        w.access("admin2", "&workspaceId=ws-x").await.0,
        StatusCode::FORBIDDEN
    );
    let review = f
        .ok(
            Method::GET,
            &format!("/relay/devices/{DEVICE}/attachments"),
            "outsider",
            None,
        )
        .await;
    let statuses: Vec<&str> = review["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["closed", "closed", "revoked", "revoked"]);
}

/// Another certificate for the same member, which an approval must not match.
fn a_cert_for(w: &World, c: &MembershipCertificate) -> MembershipCertificate {
    certificate(
        &w.org,
        &w.project,
        "member",
        c.role,
        "founder",
        1,
        c.issued_at + 1,
    )
}

#[tokio::test]
async fn project_control_makes_the_device_shared_for_control() {
    let w = World::new("project-peer", true).await;
    let shared = |w: &World| {
        let state = w.f.state.clone();
        async move {
            let conn = state.store.conn.lock().await;
            (
                peer::device_shared_for_control(&conn, DEVICE),
                peer::control_shares(&conn, DEVICE),
            )
        }
    };
    let a = w.record(1, Some("ws-api"), ("control", "write", true));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    // Nobody but the owner in the project yet, then only a viewer.
    assert!(!shared(&w).await.0);
    w.add("outsider", ProjectRole::Contributor).await;
    w.add("admin2", ProjectRole::Viewer).await;
    assert!(!shared(&w).await.0);
    w.add("member", ProjectRole::Contributor).await;
    let (on, rows) = shared(&w).await;
    assert!(on);
    assert_eq!(
        rows,
        json!([{
            "scope": "workspace", "threadId": null, "threadTitle": null,
            "workspaceId": "ws-api", "workspaceLabel": "API", "recipient": "member",
            "threadAccess": "control", "canCreateThreads": true,
            "projectId": w.project, "projectName": "Web",
        }])
        .as_array()
        .unwrap()
        .clone()
    );
    // A read-only ceiling does not count.
    let mut read = w.record(1, Some("ws-api"), ("read", "read", false));
    read.attachment_id = a.attachment_id.clone();
    read.signature = sign("outsider", &attachment_signing_input(&read));
    w.f.ok(
        Method::PATCH,
        &format!("/relay/attachments/{}", a.attachment_id),
        "outsider",
        Some(json!({"attachment": v(&read)})),
    )
    .await;
    assert!(!shared(&w).await.0);
}

#[tokio::test]
async fn the_route_acl_lets_members_register_and_anyone_attached_push_org_state() {
    let w = World::new("project-acl", true).await;
    let _frames = w.fake_device().await;
    w.add("member", ProjectRole::Contributor).await;
    let a = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    let browser = "/api/transport/browser";
    let org_state = "/api/transport/org-state";
    // A member registers their browser and pushes org state, encrypted only.
    assert_eq!(
        w.device("member", Method::POST, browser, true).await,
        StatusCode::OK
    );
    assert_eq!(
        w.device("member", Method::PUT, org_state, true).await,
        StatusCode::OK
    );
    assert_eq!(
        w.device("member", Method::PUT, org_state, false).await,
        StatusCode::FORBIDDEN
    );
    // Their ordinary requests follow the clamped access; terminals and the
    // owner's attachment routes stay the owner's.
    assert_eq!(
        w.device("member", Method::GET, "/api/threads", false).await,
        StatusCode::OK
    );
    assert_eq!(
        w.device("member", Method::GET, "/api/shells", false).await,
        StatusCode::FORBIDDEN
    );
    let install = format!("/api/transport/project-attachments/{}", a.attachment_id);
    assert_eq!(
        w.device("member", Method::PUT, &install, true).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        w.device("outsider", Method::PUT, &install, true).await,
        StatusCode::OK
    );
    // An admin of the attached org may deliver org state but gets nothing else.
    assert_eq!(
        w.device("founder", Method::PUT, org_state, true).await,
        StatusCode::OK
    );
    assert_eq!(
        w.device("founder", Method::POST, browser, true).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        w.device("founder", Method::GET, "/api/threads", false)
            .await,
        StatusCode::UNAUTHORIZED
    );
    // A member of the org outside the project gets nothing.
    assert_eq!(
        w.device("admin2", Method::POST, browser, true).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        w.device("admin2", Method::PUT, org_state, true).await,
        StatusCode::UNAUTHORIZED
    );
    // A removed member stops being forwarded at once.
    let removal = membership_revocation(&w.org, &w.project, "member", tick(), "founder", 1);
    w.f.ok(
        Method::DELETE,
        &format!("/relay/projects/{}/members/{}", w.project, uid("member")),
        "founder",
        Some(json!({"revocation": v(&removal)})),
    )
    .await;
    assert_eq!(
        w.device("member", Method::POST, browser, true).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        w.device("member", Method::GET, "/api/threads", false).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn org_state_is_pushed_on_connect_and_on_change_to_attached_devices_only() {
    let w = World::new("project-push", false).await;
    let f = &w.f;
    let url = f.base.replacen("http", "ws", 1) + "/supervisor/tunnel?deviceToken=" + DEVICE_TOKEN;
    let read = |m: WsMessage| serde_json::from_str::<Value>(m.to_text().unwrap()).unwrap();
    // Unattached: connected and revocations only. The first heartbeat
    // reports the capability.
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    assert_eq!(read(next(&mut socket).await)["type"], "relay.connected");
    assert_eq!(read(next(&mut socket).await)["type"], "relay.revocations");
    socket
        .send(WsMessage::Text(
            json!({"type": "relay.heartbeat", "capabilities": ["projects"]})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    for _ in 0..50 {
        if capabilities(&*f.state.store.conn.lock().await, DEVICE) == ["projects"] {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let first = w.add("member", ProjectRole::Contributor).await;
    let a = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    // Nothing yet: the owner's browser has not installed the record on the
    // device, which would refuse the org.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), socket.next())
            .await
            .is_err(),
        "pushed before the device installed the attachment"
    );
    // Once installed, the device asks; the relay answers on the tunnel.
    let request = |org: &str| {
        WsMessage::Text(
            json!({"type": "relay.org-state.request", "orgId": org})
                .to_string()
                .into(),
        )
    };
    socket.send(request(&w.org)).await.unwrap();
    let pushed = read(next(&mut socket).await);
    assert_eq!(pushed["type"], "relay.org-state");
    let state = &pushed["orgs"][0];
    assert_eq!(pushed["orgs"].as_array().unwrap().len(), 1);
    assert_eq!(state["orgId"], w.org.as_str());
    assert_eq!(state["rosters"], json!([v(&w.genesis)]));
    assert_eq!(state["memberships"], json!([v(&first)]));
    assert_eq!(state["approvals"], json!([]));
    // A new member of the attached project is pushed.
    let second = w.add("admin2", ProjectRole::Viewer).await;
    let pushed = read(next(&mut socket).await);
    assert_eq!(
        pushed["orgs"][0]["memberships"].as_array().unwrap().len(),
        2
    );
    assert!(pushed["orgs"][0]["memberships"]
        .as_array()
        .unwrap()
        .contains(&v(&second)));
    // Certificates of projects the device is not attached to are not sent,
    // but the change still pushes the org's records.
    let other = f.project(&w.org, "Other").await;
    let elsewhere = w.add_to(&other, "member", ProjectRole::Viewer, None).await;
    let pushed = read(next(&mut socket).await);
    assert!(!pushed["orgs"][0]["memberships"]
        .as_array()
        .unwrap()
        .contains(&v(&elsewhere)));
    // A removal arrives as its revocation.
    let removal = membership_revocation(&w.org, &w.project, "admin2", tick(), "founder", 1);
    f.ok(
        Method::DELETE,
        &format!("/relay/projects/{}/members/{}", w.project, uid("admin2")),
        "founder",
        Some(json!({"revocation": v(&removal)})),
    )
    .await;
    let pushed = read(next(&mut socket).await);
    assert_eq!(pushed["orgs"][0]["revocations"], json!([v(&removal)]));
    assert_eq!(pushed["orgs"][0]["memberships"], json!([v(&first)]));
    // Roster revisions too.
    let second_roster = roster(
        &w.org,
        2,
        Some(&w.genesis),
        &["founder", "admin2"],
        "founder",
    );
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/rosters", w.org),
        "founder",
        Some(json!({"roster": v(&second_roster)})),
    )
    .await;
    let pushed = read(next(&mut socket).await);
    assert_eq!(pushed["orgs"][0]["rosters"].as_array().unwrap().len(), 2);
    // An org the device is not attached to never reaches it.
    let beta = f
        .ok(
            Method::POST,
            "/relay/admin/orgs",
            "op",
            Some(json!({"name": "Beta", "firstAdmin": "founder"})),
        )
        .await;
    let beta = beta["id"].as_str().unwrap().to_string();
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{beta}/rosters"),
        "founder",
        Some(json!({"roster": v(&roster(&beta, 1, None, &["founder"], "founder"))})),
    )
    .await;
    assert!(
        tokio::time::timeout(Duration::from_millis(300), socket.next())
            .await
            .is_err(),
        "another org's change reached the device"
    );
    // Nor does asking for it, or for an org that does not exist.
    socket.send(request(&beta)).await.unwrap();
    socket.send(request("not-an-org")).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), socket.next())
            .await
            .is_err(),
        "a request for another org was answered"
    );
    socket.close(None).await.unwrap();

    // On every connect the device gets the state of its attachments; a first
    // heartbeat without capabilities (an older Supervisor) clears them.
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    assert_eq!(read(next(&mut socket).await)["type"], "relay.connected");
    assert_eq!(read(next(&mut socket).await)["type"], "relay.revocations");
    let pushed = read(next(&mut socket).await);
    assert_eq!(pushed["type"], "relay.org-state");
    assert_eq!(pushed["orgs"][0]["orgId"], w.org.as_str());
    socket
        .send(WsMessage::Text(
            json!({"type": "relay.heartbeat"}).to_string().into(),
        ))
        .await
        .unwrap();
    for _ in 0..50 {
        if capabilities(&*f.state.store.conn.lock().await, DEVICE).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(capabilities(&*f.state.store.conn.lock().await, DEVICE).is_empty());
    socket.close(None).await.unwrap();
}

#[tokio::test]
async fn an_admin_detach_still_reaches_the_device_and_an_owner_detach_ends_pushes() {
    let w = World::new("project-detach-push", true).await;
    let mut frames = w.fake_device().await;
    let a = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    w.installed().await;
    assert_eq!(next_frame(&mut frames).await["type"], "relay.org-state");
    let cut = revocation(
        &w.org,
        RevocationKind::Attachment,
        &a.attachment_id,
        tick(),
        "founder",
        1,
    );
    w.f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{}", a.attachment_id),
        "founder",
        Some(json!({"revocation": v(&cut)})),
    )
    .await;
    let pushed = next_frame(&mut frames).await;
    assert_eq!(pushed["orgs"][0]["revocations"], json!([v(&cut)]));
    // Once the owner's own attachment is detached by the owner, the device
    // gets no more of the org's records.
    let b = w.record(2, None, ("read", "read", false));
    let (status, body) = w.attach(&b).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    w.installed().await;
    next_frame(&mut frames).await;
    let c = w.record(3, Some("ws"), ("read", "read", false));
    assert_eq!(w.attach(&c).await.0, StatusCode::CREATED);
    w.installed().await;
    next_frame(&mut frames).await;
    {
        // Forget the admin-detached one, so only owner detaches remain.
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "DELETE FROM relay_project_attachments WHERE id=?1",
            [&a.attachment_id],
        )
        .unwrap();
    }
    for id in [&b.attachment_id, &c.attachment_id] {
        w.f.ok(
            Method::DELETE,
            &format!("/relay/attachments/{id}"),
            "outsider",
            None,
        )
        .await;
    }
    // The detach itself may still push what was there before it committed.
    while tokio::time::timeout(Duration::from_millis(300), frames.recv())
        .await
        .is_ok()
    {}
    w.add("member", ProjectRole::Viewer).await;
    no_frame(&mut frames).await;
}

#[tokio::test]
async fn attached_device_owners_read_the_org_state_and_are_told_who_was_added() {
    let w = World::new("project-notify", true).await;
    let f = &w.f;
    let a = w.record(1, None, ("control", "write", true));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    let added = w.add("member", ProjectRole::Contributor).await;
    // The founder adds themselves too.
    w.add("founder", ProjectRole::Viewer).await;
    // Adding the device's owner themselves is not news to them.
    w.add("outsider", ProjectRole::Viewer).await;
    let events: Vec<(String, String)> = {
        let conn = f.state.store.conn.lock().await;
        let mut stmt = conn
            .prepare("SELECT user_id,payload FROM relay_push_events ORDER BY created_at, id")
            .unwrap();
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        rows
    };
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(events.iter().all(|(user, _)| user == &uid("outsider")));
    let bodies: Vec<Value> = events
        .iter()
        .map(|(_, p)| serde_json::from_str(p).unwrap())
        .collect();
    assert_eq!(
        bodies[0]["body"],
        "founder added member to project Web as a contributor. The project can use mac."
    );
    assert_eq!(bodies[0]["kind"], "projectMember");
    assert_eq!(bodies[0]["memberUserId"], uid("member"));
    assert_eq!(
        bodies[1]["body"],
        "founder (admin) joined project Web as a viewer. The project can use mac."
    );
    // They show in the owner's notifications, nobody else's.
    let mine = f
        .ok(Method::GET, "/relay/account/workbench", "outsider", None)
        .await;
    let titles: Vec<&str> = mine["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles.len(), 2, "{mine}");
    assert!(titles.iter().any(|t| t.contains("(admin) joined")));
    assert_eq!(
        mine["notifications"][0]["href"],
        format!("/desktop/projects/{}", w.project)
    );
    // The parts, for the Web to word the entry in the reader's language.
    let entry = mine["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["memberUsername"] == "member")
        .unwrap();
    assert_eq!(entry["kind"], "projectMember");
    assert_eq!(entry["projectName"], "Web");
    assert_eq!(entry["actorUsername"], "founder");
    assert_eq!(entry["role"], "contributor");
    assert_eq!(entry["deviceNames"], json!(["mac"]));
    assert_eq!(entry["approvalRequired"], false);
    let theirs = f
        .ok(Method::GET, "/relay/account/workbench", "member", None)
        .await;
    assert_eq!(theirs["notifications"], json!([]));

    // The owner, a plain member of the org, reads the certificates of the
    // projects their devices are attached to.
    let state = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "outsider",
            None,
        )
        .await;
    assert!(state["memberships"]
        .as_array()
        .unwrap()
        .contains(&v(&added)));
    assert_eq!(state["memberships"].as_array().unwrap().len(), 3);
    // A member reads their own certificate only.
    let theirs = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "member",
            None,
        )
        .await;
    assert_eq!(theirs["memberships"], json!([v(&added)]));

    // The project's devices, for its members and the org's admins.
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "member",
            None,
        )
        .await;
    let item = &listed["attachments"][0];
    assert_eq!(item["deviceName"], "mac");
    assert_eq!(item["ownerUsername"], "outsider");
    assert_eq!(item["deviceConnected"], false);
    assert!(item.get("record").is_none());
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "founder",
            None,
        )
        .await;
    assert_eq!(listed["attachments"][0]["record"], v(&a));
    let (status, body) = f
        .call(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "admin2",
            None,
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("project_member_required"))
    );
    // After leaving the org, only what detaching needs.
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/leave", w.org),
        "outsider",
        Some(json!({})),
    )
    .await;
    let state = f
        .ok(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "outsider",
            None,
        )
        .await;
    assert_eq!(state["memberships"], json!([]));
    assert_eq!(state["attachments"][0]["id"], a.attachment_id.as_str());
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "member",
            None,
        )
        .await;
    assert_eq!(listed["attachments"], json!([]));
}

// ---------------------------------------------------------------------------
// Security review (#203): signer rules, key rotation, removed owners,
// information limits, expiry and cutting off live sessions.

/// A fresh account key, as after "Start over", stored as `who`'s vault key.
async fn rotate(w: &World, who: &str, seed: u8) -> (p256::ecdsa::SigningKey, OrgAccount) {
    use p256::pkcs8::EncodePublicKey;
    let key = p256::ecdsa::SigningKey::from_slice(&[seed; 32]).unwrap();
    let public = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(key.verifying_key().to_public_key_der().unwrap().as_bytes());
    let mut account = crate::orgs::tests::account(who);
    account.account_key_id = records::account_key_id(&public).unwrap();
    account.account_public_key = public;
    w.f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_account_vaults SET account_key_id=?2,account_public_key=?3 WHERE user_id=?1",
            params![uid(who), account.account_key_id, account.account_public_key],
        )
        .unwrap();
    (key, account)
}

fn sign_with(key: &p256::ecdsa::SigningKey, input: &str) -> String {
    use p256::ecdsa::{signature::Signer, Signature};
    let signature: Signature = key.sign(input.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.to_bytes())
}

fn roster_of(
    org: &str,
    revision: u64,
    prev: &Roster,
    mut admins: Vec<OrgAccount>,
    signer: &str,
) -> Roster {
    admins.sort_by(|a, b| a.account_key_id.cmp(&b.account_key_id));
    let mut r = Roster {
        version: 1,
        org_id: org.into(),
        revision,
        prev_hash: Some(records::roster_hash(prev)),
        admins,
        closed: false,
        created_at: prev.created_at.max(tick()),
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &pockymoe_protocol::org::roster_signing_input(&r));
    r
}

impl World {
    async fn submit_roster(&self, who: &str, r: &Roster) -> (StatusCode, Value) {
        self.f
            .call(
                Method::POST,
                &format!("/relay/orgs/{}/rosters", self.org),
                who,
                Some(json!({"roster": v(r)})),
            )
            .await
    }

    /// `signer` (an admin) adds `who` to the project at roster `revision`.
    async fn add_by(
        &self,
        signer: &str,
        who: &str,
        role: ProjectRole,
        revision: u64,
    ) -> MembershipCertificate {
        let c = certificate(
            &self.org,
            &self.project,
            who,
            role,
            signer,
            revision,
            tick(),
        );
        self.f
            .ok(
                Method::PUT,
                &format!("/relay/projects/{}/members/{}", self.project, uid(who)),
                signer,
                Some(json!({"role": role.as_str(), "certificate": v(&c)})),
            )
            .await;
        c
    }

    /// Roster revision 2: founder and admin2 are admins.
    async fn promote_admin2(&self) -> Roster {
        let r2 = roster(
            &self.org,
            2,
            Some(&self.genesis),
            &["founder", "admin2"],
            "founder",
        );
        assert_eq!(self.submit_roster("founder", &r2).await.0, StatusCode::OK);
        r2
    }

    async fn state(&self, who: &str) -> Value {
        self.f
            .ok(
                Method::GET,
                &format!("/relay/orgs/{}/state", self.org),
                who,
                None,
            )
            .await
    }
}

#[tokio::test]
async fn a_demoted_admins_certificates_stop_granting_until_an_admin_signs_them_again() {
    let w = World::new("review-demotion", true).await;
    let r2 = w.promote_admin2().await;
    let a = w.record(1, None, ("control", "write", true));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    let own = w
        .add_by("admin2", "admin2", ProjectRole::Contributor, 2)
        .await;
    let theirs = w
        .add_by("admin2", "member", ProjectRole::Contributor, 2)
        .await;
    assert_eq!(w.access("admin2", "").await.1["threadAccess"], "control");
    assert_eq!(w.access("member", "").await.1["threadAccess"], "control");
    // Two revocations admin2 signs while an admin: one dated now, one dated
    // after the revision that removes them.
    let timely = revocation(
        &w.org,
        RevocationKind::Attachment,
        &attachment_id(200),
        tick(),
        "admin2",
        2,
    );
    let late = revocation(
        &w.org,
        RevocationKind::Attachment,
        &attachment_id(201),
        now_ms() + 120_000,
        "admin2",
        2,
    );
    w.f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/revocations", w.org),
        "admin2",
        Some(json!({"revocations": [v(&timely), v(&late)]})),
    )
    .await;
    // The founder demotes admin2.
    let r3 = roster(&w.org, 3, Some(&r2), &["founder"], "founder");
    assert_eq!(w.submit_roster("founder", &r3).await.0, StatusCode::OK);
    // Like a device: the head's admins no longer include their signer.
    assert_eq!(w.access("admin2", "").await.0, StatusCode::FORBIDDEN);
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    let state = w.state("founder").await;
    for c in [&own, &theirs] {
        assert!(!state["memberships"].as_array().unwrap().contains(&v(c)));
    }
    // Stored revocations stay valid and are still sent, whoever signed them,
    // in a fixed order.
    let revocations = state["revocations"].as_array().unwrap();
    assert!(revocations.contains(&v(&timely)) && revocations.contains(&v(&late)));
    let order: Vec<(String, String)> = revocations
        .iter()
        .map(|r| {
            (
                r["kind"].as_str().unwrap().into(),
                r["subjectId"].as_str().unwrap().into(),
            )
        })
        .collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted);
    // A new revocation needs an admin of the head: admin2's old revision no
    // longer lets them sign one.
    {
        let conn = w.f.state.store.conn.lock().await;
        let org = orgs::load_org(&conn, &w.org).unwrap();
        let chain = orgs::chain(&conn, &org).unwrap();
        let admin2 = Caller {
            user: load_user_by_id(&conn, &uid("admin2")).unwrap(),
            key_id: kid("admin2"),
        };
        let stale = revocation(
            &w.org,
            RevocationKind::Attachment,
            &attachment_id(202),
            tick(),
            "admin2",
            2,
        );
        let (status, body) = orgs::verified_revocation(&chain, &admin2, &v(&stale)).unwrap_err();
        assert_eq!(
            (status, code_of(&body.0)),
            (StatusCode::FORBIDDEN, Some("org_signer_not_admin"))
        );
    }
    // The removing admin re-signs admin2's pending revocation: the newer one
    // for the same subject replaces it, and reaches devices.
    let mut frames = w.fake_device().await;
    let resigned = revocation(
        &w.org,
        RevocationKind::Attachment,
        &attachment_id(201),
        now_ms() + 180_000,
        "founder",
        3,
    );
    w.f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/revocations", w.org),
        "founder",
        Some(json!({"revocations": [v(&resigned)]})),
    )
    .await;
    let pushed = next_frame(&mut frames).await;
    let sent = pushed["orgs"][0]["revocations"].as_array().unwrap();
    assert!(sent.contains(&v(&resigned)) && !sent.contains(&v(&late)));
    let members =
        w.f.ok(
            Method::GET,
            &format!("/relay/projects/{}/members", w.project),
            "founder",
            None,
        )
        .await;
    let listed = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["username"] == "member")
        .unwrap()
        .clone();
    assert_eq!(listed["signerCurrent"], false);
    // Re-signing keeps the member: the newer certificate replaces the old one.
    let kept = certificate(
        &w.org,
        &w.project,
        "member",
        ProjectRole::Contributor,
        "founder",
        3,
        tick(),
    );
    w.f.ok(
        Method::PUT,
        &format!("/relay/projects/{}/members/{}", w.project, uid("member")),
        "founder",
        Some(json!({"role": "contributor", "certificate": v(&kept)})),
    )
    .await;
    assert_eq!(w.access("member", "").await.1["threadAccess"], "control");
    assert!(w.state("founder").await["memberships"]
        .as_array()
        .unwrap()
        .contains(&v(&kept)));
}

#[tokio::test]
async fn rotated_admin_member_and_owner_keys_end_what_the_old_keys_signed() {
    let w = World::new("review-rotation", true).await;
    let r2 = w.promote_admin2().await;
    let a = w.record(1, None, ("control", "write", true));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    w.add_by("admin2", "member", ProjectRole::Contributor, 2)
        .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    // admin2 starts over; the founder confirms the new key and signs it into
    // the roster: what the old key signed stops counting.
    let (_, admin2) = rotate(&w, "admin2", 7).await;
    w.f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/members/{}/confirm", w.org, uid("admin2")),
        "founder",
        Some(json!({"safetyCode": share_verification::safety_code(&admin2.account_key_id)})),
    )
    .await;
    let r3 = roster_of(
        &w.org,
        3,
        &r2,
        vec![crate::orgs::tests::account("founder"), admin2],
        "founder",
    );
    let (status, body) = w.submit_roster("founder", &r3).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    w.add_by("founder", "member", ProjectRole::Contributor, 3)
        .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    // The member starts over: their certificate names the old key.
    rotate(&w, "member", 8).await;
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn approvals_go_when_the_owner_key_changes_or_the_attachment_widens() {
    let w = World::new("review-approvals", true).await;
    let f = &w.f;
    let c = w.add("member", ProjectRole::Contributor).await;
    let mut a = attachment(
        &w.org,
        &w.project,
        "outsider",
        1,
        None,
        ("read", "read", false),
        true,
        &w.genesis,
    );
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    let approve = format!("/relay/attachments/{}/approvals", a.attachment_id);
    f.ok(
        Method::PUT,
        &approve,
        "outsider",
        Some(json!({"approvals": [v(&approval(&a, &c, "outsider"))]})),
    )
    .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    // The owner starts over: nothing their old key signed counts.
    let (key, owner) = rotate(&w, "outsider", 9).await;
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    let resign = |a: &mut Attachment| {
        a.owner_account_key_id = owner.account_key_id.clone();
        a.created_at = tick();
        a.signature = sign_with(&key, &attachment_signing_input(a));
    };
    let patch = format!("/relay/attachments/{}", a.attachment_id);
    resign(&mut a);
    f.ok(
        Method::PATCH,
        &patch,
        "outsider",
        Some(json!({"attachment": v(&a)})),
    )
    .await;
    // The old key's approval went with it.
    assert_eq!(
        code_of(&w.access("member", "").await.1),
        Some("owner_approval_pending")
    );
    let mut p = approval(&a, &c, "outsider");
    p.owner_account_key_id = owner.account_key_id.clone();
    p.signature = sign_with(&key, &approval_signing_input(&p));
    f.ok(
        Method::PUT,
        &approve,
        "outsider",
        Some(json!({"approvals": [v(&p)]})),
    )
    .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    // Narrowing keeps approvals; widening drops them.
    a.ceiling.workspace_access = WorkspaceAccess::None;
    resign(&mut a);
    f.ok(
        Method::PATCH,
        &patch,
        "outsider",
        Some(json!({"attachment": v(&a)})),
    )
    .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    a.ceiling.thread_access = ThreadAccess::Control;
    resign(&mut a);
    f.ok(
        Method::PATCH,
        &patch,
        "outsider",
        Some(json!({"attachment": v(&a)})),
    )
    .await;
    assert_eq!(
        code_of(&w.access("member", "").await.1),
        Some("owner_approval_pending")
    );
}

#[tokio::test]
async fn a_frozen_org_counts_only_certificates_both_branches_admins_signed() {
    let w = World::new("review-frozen", true).await;
    let r2 = w.promote_admin2().await;
    let a = w.record(1, None, ("control", "write", true));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    w.add_by("founder", "member", ProjectRole::Contributor, 2)
        .await;
    w.add_by("admin2", "admin2", ProjectRole::Contributor, 2)
        .await;
    // founder signs revision 3 with both admins, admin2 another revision 3
    // without the founder: a fork.
    let ours = roster(&w.org, 3, Some(&r2), &["founder", "admin2"], "founder");
    assert_eq!(w.submit_roster("founder", &ours).await.0, StatusCode::OK);
    let theirs = roster(&w.org, 3, Some(&r2), &["admin2"], "admin2");
    let (status, body) = w.submit_roster("admin2", &theirs).await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("org_fork"))
    );
    // The founder is not an admin of the other branch: their certificate no
    // longer counts; admin2 is an admin of both.
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    assert_eq!(w.access("admin2", "").await.0, StatusCode::OK);
}

#[tokio::test]
async fn an_owner_removed_from_the_org_stops_serving_it_and_can_still_detach() {
    let w = World::new("review-removed-owner", true).await;
    let f = &w.f;
    w.add("member", ProjectRole::Contributor).await;
    let a = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/members/{}", w.org, uid("outsider")),
        "founder",
        Some(json!({})),
    )
    .await;
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    // What they read is only what detaching needs.
    let state = w.state("outsider").await;
    for key in [
        "rosters",
        "forks",
        "revocations",
        "memberships",
        "approvals",
    ] {
        assert_eq!(state[key], json!([]), "{key}");
    }
    assert_eq!(state["attachments"][0]["id"], a.attachment_id.as_str());
    let review = f
        .ok(
            Method::GET,
            &format!("/relay/devices/{DEVICE}/attachments"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(review["attachments"][0]["members"], json!([]));
    f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{}", a.attachment_id),
        "outsider",
        None,
    )
    .await;
    assert_eq!(
        f.call(
            Method::GET,
            &format!("/relay/orgs/{}/state", w.org),
            "outsider",
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn members_see_only_their_projects_revocations_and_no_device_before_approval() {
    let w = World::new("review-visibility", true).await;
    let f = &w.f;
    w.add("member", ProjectRole::Viewer).await;
    let other = f.project(&w.org, "Other").await;
    w.add_to(&other, "admin2", ProjectRole::Viewer, None).await;
    let elsewhere = membership_revocation(&w.org, &other, "admin2", tick(), "founder", 1);
    f.ok(
        Method::DELETE,
        &format!("/relay/projects/{other}/members/{}", uid("admin2")),
        "founder",
        Some(json!({"revocation": v(&elsewhere)})),
    )
    .await;
    let here = membership_revocation(&w.org, &w.project, "outsider", tick(), "founder", 1);
    let cut = revocation(
        &w.org,
        RevocationKind::Attachment,
        &attachment_id(99),
        tick(),
        "founder",
        1,
    );
    f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/revocations", w.org),
        "founder",
        Some(json!({"revocations": [v(&here), v(&cut)]})),
    )
    .await;
    let mine = w.state("member").await["revocations"].clone();
    let mine = mine.as_array().unwrap();
    assert!(mine.contains(&v(&here)) && mine.contains(&v(&cut)));
    assert!(
        !mine.contains(&v(&elsewhere)),
        "another project's member key"
    );
    assert!(w.state("founder").await["revocations"]
        .as_array()
        .unwrap()
        .contains(&v(&elsewhere)));
    // The owner attaching gets the device's install body with every org
    // revocation the device should hold.
    let a = attachment(
        &w.org,
        &w.project,
        "outsider",
        1,
        None,
        ("read", "read", false),
        true,
        &w.genesis,
    );
    let (status, body) = w.attach(&a).await;
    assert_eq!(status, StatusCode::CREATED);
    let install = &body["deviceInstall"];
    assert_eq!(install["attachment"], v(&a));
    assert_eq!(install["rosters"], json!([v(&w.genesis)]));
    let sent = install["revocations"].as_array().unwrap();
    assert!(sent.contains(&v(&here)) && sent.contains(&v(&cut)));
    assert!(
        !sent.contains(&v(&elsewhere)),
        "another project's member key"
    );
    // Nor do they see it among the project's devices; admins do.
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "member",
            None,
        )
        .await;
    assert_eq!(listed["attachments"], json!([]));
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "founder",
            None,
        )
        .await;
    assert_eq!(listed["attachments"].as_array().unwrap().len(), 1);
    // Waiting for approval: the member learns that, not which device.
    let listed = f.ok(Method::GET, "/relay/devices", "member", None).await;
    let item = &listed["projectDevices"][0];
    assert_eq!(item["approvalPending"], true);
    assert_eq!(item["via"]["projectName"], "Web");
    for key in [
        "deviceId",
        "deviceName",
        "ownerUserId",
        "ownerUsername",
        "workspaceLabel",
    ] {
        assert!(item.get(key).is_none(), "{key} shown before approval");
    }
}

#[tokio::test]
async fn an_expired_attachment_stops_granting() {
    let w = World::new("review-expiry", true).await;
    w.add("member", ProjectRole::Viewer).await;
    let mut a = w.record(1, None, ("read", "read", false));
    a.expires_at = Some(now_ms() + 400);
    a.signature = sign("outsider", &attachment_signing_input(&a));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    assert_eq!(w.access("member", "").await.0, StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(w.access("member", "").await.0, StatusCode::FORBIDDEN);
    let review =
        w.f.ok(
            Method::GET,
            &format!("/relay/devices/{DEVICE}/attachments"),
            "outsider",
            None,
        )
        .await;
    assert_eq!(review["attachments"][0]["status"], "expired");
}

#[tokio::test]
async fn a_revocation_cuts_off_a_live_websocket_and_preview() {
    let w = World::new("review-live", true).await;
    let mut frames = w.fake_device().await;
    w.add("member", ProjectRole::Contributor).await;
    let a = w.record(1, None, ("control", "write", true));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    w.installed().await;
    next_frame(&mut frames).await;
    let url = format!(
        "{}/relay/devices/{DEVICE}/ws?token={}&threadId=thread-1",
        w.f.base.replacen("http", "ws", 1),
        w.f.tokens["member"]
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    let ping = || WsMessage::Text(json!({"type": "supervisor.ping"}).to_string().into());
    socket.send(ping()).await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(300), socket.next())
            .await
            .is_err(),
        "closed before the revocation"
    );
    // A port preview of the thread, still open to the member.
    let mapping = "a".repeat(32);
    preview::update(
        &w.f.state,
        DEVICE,
        Uuid::new_v4(),
        &json!([{"id": mapping, "port": 3000, "threadId": "thread-1"}]),
        None,
    );
    assert!(
        preview::session_keeps_mapping(&w.f.state, &mapping, DEVICE, &w.f.tokens["member"]).await
    );
    let removal = membership_revocation(&w.org, &w.project, "member", tick(), "founder", 1);
    w.f.ok(
        Method::DELETE,
        &format!("/relay/projects/{}/members/{}", w.project, uid("member")),
        "founder",
        Some(json!({"revocation": v(&removal)})),
    )
    .await;
    assert!(
        !preview::session_keeps_mapping(&w.f.state, &mapping, DEVICE, &w.f.tokens["member"]).await
    );
    let _ = socket.send(ping()).await;
    let ended = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("socket still open");
    assert!(
        matches!(ended, None | Some(Err(_)) | Some(Ok(WsMessage::Close(_)))),
        "{ended:?}"
    );
}

#[tokio::test]
async fn a_removed_owners_device_gets_no_member_data_and_the_owner_no_notices() {
    let w = World::new("review-removed-owner-push", true).await;
    let f = &w.f;
    let mut frames = w.fake_device().await;
    w.add("member", ProjectRole::Contributor).await;
    let a = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    w.installed().await;
    let pushed = next_frame(&mut frames).await;
    assert_eq!(
        pushed["orgs"][0]["memberships"].as_array().unwrap().len(),
        1
    );
    let notices = || async {
        f.sql::<i64>(&format!(
            "SELECT COUNT(*) FROM relay_push_events WHERE user_id='{}'",
            uid("outsider")
        ))
        .await
    };
    w.add("admin2", ProjectRole::Viewer).await;
    next_frame(&mut frames).await;
    assert_eq!(notices().await, 1);
    f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/members/{}", w.org, uid("outsider")),
        "founder",
        Some(json!({})),
    )
    .await;
    // The device still gets rosters and revocations to process a detach, but
    // no certificates or approvals.
    let pushed = next_frame(&mut frames).await;
    let state = &pushed["orgs"][0];
    assert_eq!(state["memberships"], json!([]));
    assert_eq!(state["approvals"], json!([]));
    assert_eq!(state["rosters"].as_array().unwrap().len(), 1);
    w.add("founder", ProjectRole::Viewer).await;
    assert_eq!(
        next_frame(&mut frames).await["orgs"][0]["memberships"],
        json!([])
    );
    assert_eq!(notices().await, 1, "a removed owner was notified");
    // Members no longer see the device among the project's.
    let listed = f
        .ok(
            Method::GET,
            &format!("/relay/projects/{}/attachments", w.project),
            "member",
            None,
        )
        .await;
    assert_eq!(listed["attachments"], json!([]));
}

#[tokio::test]
async fn an_org_state_request_is_answered_only_for_a_live_attachment_and_is_rate_limited() {
    let w = World::new("org-state-request", true).await;
    let ask = |org: &str| json!({"type": "relay.org-state.request", "orgId": org});
    // No attachment yet, a malformed request and an unknown org: nothing.
    assert!(org_state_request(&w.f.state, DEVICE, &ask(&w.org))
        .await
        .is_none());
    assert!(org_state_request(
        &w.f.state,
        DEVICE,
        &json!({"type": "relay.org-state.request"})
    )
    .await
    .is_none());
    let member = w.add("member", ProjectRole::Contributor).await;
    let a = w.record(1, None, ("read", "read", false));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    assert!(org_state_request(&w.f.state, DEVICE, &ask("other-org"))
        .await
        .is_none());
    assert!(
        org_state_request(&w.f.state, "another-device", &ask(&w.org))
            .await
            .is_none()
    );
    // A live attachment: that org's state, with the project's certificates.
    let frame: Value = serde_json::from_str(
        &org_state_request(&w.f.state, DEVICE, &ask(&w.org))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(frame["type"], "relay.org-state");
    assert_eq!(frame["orgs"].as_array().unwrap().len(), 1);
    assert_eq!(frame["orgs"][0]["orgId"], w.org.as_str());
    assert_eq!(frame["orgs"][0]["memberships"], json!([v(&member)]));
    // Detached: the regular push still carries an admin's revocation, but a
    // request is no longer answered.
    let cut = revocation(
        &w.org,
        RevocationKind::Attachment,
        &a.attachment_id,
        tick(),
        "founder",
        1,
    );
    w.f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{}", a.attachment_id),
        "founder",
        Some(json!({"revocation": v(&cut)})),
    )
    .await;
    assert!(org_state_request(&w.f.state, DEVICE, &ask(&w.org))
        .await
        .is_none());
    // Every request counts toward the device's limit, answered or not.
    let b = w.record(2, None, ("read", "read", false));
    assert_eq!(w.attach(&b).await.0, StatusCode::CREATED);
    let mut answered = 0;
    for _ in 0..ORG_STATE_REQUESTS_PER_MINUTE {
        answered += usize::from(
            org_state_request(&w.f.state, DEVICE, &ask(&w.org))
                .await
                .is_some(),
        );
    }
    assert!(answered > 0 && answered < ORG_STATE_REQUESTS_PER_MINUTE as usize);
    assert!(org_state_request(&w.f.state, DEVICE, &ask(&w.org))
        .await
        .is_none());
}

#[tokio::test]
async fn an_expired_attachment_answers_no_org_state_request() {
    let w = World::new("org-state-request-expired", true).await;
    let mut a = w.record(1, None, ("read", "read", false));
    a.expires_at = Some(now_ms() + 400);
    a.signature = sign("outsider", &attachment_signing_input(&a));
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    let ask = json!({"type": "relay.org-state.request", "orgId": w.org});
    assert!(org_state_request(&w.f.state, DEVICE, &ask).await.is_some());
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(org_state_request(&w.f.state, DEVICE, &ask).await.is_none());
}

#[tokio::test]
async fn a_workspace_project_member_reads_the_device_owner_key() {
    let w = World::new("project-owner-account", true).await;
    let f = &w.f;
    let path = format!("/relay/devices/{DEVICE}/owner-account");
    let first = w.add("member", ProjectRole::Contributor).await;
    let a = attachment(
        &w.org,
        &w.project,
        "outsider",
        1,
        Some("ws-api"),
        ("control", "write", true),
        true,
        &w.genesis,
    );
    assert_eq!(w.attach(&a).await.0, StatusCode::CREATED);
    // Waiting for the owner's approval gives nothing, not even the key.
    assert_eq!(
        f.call(Method::GET, &path, "member", None).await.0,
        StatusCode::NOT_FOUND
    );
    f.ok(
        Method::PUT,
        &format!("/relay/attachments/{}/approvals", a.attachment_id),
        "outsider",
        Some(json!({"approvals": [v(&approval(&a, &first, "outsider"))]})),
    )
    .await;
    // A member with only a workspace-scope row reads the owner's public key.
    let (status, body) = f.call(Method::GET, &path, "member", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["accountKeyId"], kid("outsider"));
    // An org member outside the project, and anyone once it is detached, get nothing.
    assert_eq!(
        f.call(Method::GET, &path, "admin2", None).await.0,
        StatusCode::NOT_FOUND
    );
    f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{}", a.attachment_id),
        "outsider",
        None,
    )
    .await;
    assert_eq!(
        f.call(Method::GET, &path, "member", None).await.0,
        StatusCode::NOT_FOUND
    );
}
