//! Project messaging on the relay: channels and routing, with the people and
//! keys of the org route tests (`orgs::tests`). The founder is the org's
//! admin; outsider owns device `x`, member owns device `y`.
use super::*;
use crate::orgs::tests::{certificate, code_of, kid, revocation, sign, uid, v, Fixture};
use pockymoe_protocol::org::{
    attachment_signing_input, channel_signing_input, Attachment, AttachmentScope, ChannelDirection,
    ProjectRole, Roster, RosterPin,
};
use reqwest::Method;

const X: &str = "x";
const Y: &str = "y";

struct World {
    f: Fixture,
    org: String,
    genesis: Roster,
    web: String,
    api: String,
    next: std::sync::atomic::AtomicU8,
}

fn time() -> i64 {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let now = orgs::now_ms();
    let previous = LAST.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
    if previous >= now {
        LAST.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    } else {
        now
    }
}

impl World {
    async fn new(name: &str) -> Self {
        let f = Fixture::new(name).await;
        let (org, genesis) = f.org().await;
        for who in ["member", "outsider", "admin2"] {
            f.join(&org, who).await;
        }
        let web = f.project(&org, "Web").await;
        let api = f.project(&org, "API").await;
        {
            let conn = f.state.store.conn.lock().await;
            for (id, owner, name) in [(X, "outsider", "Laptop"), (Y, "member", "Desk")] {
                conn.execute(
                    "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
                     VALUES (?1,?2,?3,?4,'test','now')",
                    params![id, uid(owner), name, hash_device_token(&format!("token-{id}"))],
                )
                .unwrap();
            }
        }
        for id in [X, Y] {
            crate::org_access::record_capabilities(&f.state, id, &json!(["projects"])).await;
        }
        Self {
            f,
            org,
            genesis,
            web,
            api,
            next: 1.into(),
        }
    }

    async fn member(
        &self,
        project: &str,
        who: &str,
    ) -> pockymoe_protocol::org::MembershipCertificate {
        let c = certificate(
            &self.org,
            project,
            who,
            ProjectRole::Viewer,
            "founder",
            1,
            time(),
        );
        self.f
            .ok(
                Method::PUT,
                &format!("/relay/projects/{project}/members/{}", uid(who)),
                "founder",
                Some(json!({"role": "viewer", "certificate": v(&c)})),
            )
            .await;
        c
    }

    async fn attach(
        &self,
        device: &str,
        owner: &str,
        project: &str,
        workspace: Option<&str>,
    ) -> String {
        self.attach_with(device, owner, project, workspace, false)
            .await
            .attachment_id
    }

    async fn attach_with(
        &self,
        device: &str,
        owner: &str,
        project: &str,
        workspace: Option<&str>,
        require_approval: bool,
    ) -> Attachment {
        let n = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut a = Attachment {
            version: 1,
            attachment_id: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([n; 16]),
            device_id: device.into(),
            owner_account_key_id: kid(owner),
            org_id: self.org.clone(),
            project_id: project.into(),
            roster_pin: RosterPin {
                revision: 1,
                roster_hash: records::roster_hash(&self.genesis),
            },
            scope: if workspace.is_some() {
                AttachmentScope::Workspace
            } else {
                AttachmentScope::Device
            },
            workspace_id: workspace.map(str::to_string),
            ceiling: serde_json::from_value(
                json!({"threadAccess":"read","workspaceAccess":"none","canCreateThreads":false}),
            )
            .unwrap(),
            require_approval,
            created_at: time(),
            expires_at: None,
            signature: String::new(),
        };
        a.signature = sign(owner, &attachment_signing_input(&a));
        self.f
            .ok(
                Method::POST,
                &format!("/relay/projects/{project}/attachments"),
                owner,
                Some(json!({"attachment": v(&a)})),
            )
            .await;
        a
    }

    fn channel(
        &self,
        a: &str,
        b: &str,
        direction: ChannelDirection,
        signer: &str,
    ) -> ProjectChannel {
        let (a, b) = if direction == ChannelDirection::Both && a > b {
            (b, a)
        } else {
            (a, b)
        };
        let mut c = ProjectChannel {
            version: 1,
            channel_id: Uuid::new_v4().to_string(),
            org_id: self.org.clone(),
            project_a: a.into(),
            project_b: b.into(),
            direction,
            created_at: time(),
            roster_revision: 1,
            signer_account_key_id: kid(signer),
            signature: String::new(),
        };
        c.signature = sign(signer, &channel_signing_input(&c));
        c
    }

    async fn open(&self, c: &ProjectChannel, who: &str) -> (StatusCode, Value) {
        self.f
            .call(
                Method::POST,
                &format!("/relay/orgs/{}/channels", self.org),
                who,
                Some(json!({"channel": v(c)})),
            )
            .await
    }

    async fn socket(&self, id: &str) -> (Uuid, crate::socket_queue::TestReceiver) {
        let connection_id = Uuid::new_v4();
        let (tx, rx) = crate::socket_queue::test_channel(64);
        self.f.state.sockets.write().await.insert(
            id.to_string(),
            DeviceSocket {
                tx,
                connection_id,
                connected_at: now_rfc3339(),
                last_seen_at: now_rfc3339(),
                clock_skew_ms: None,
            },
        );
        (connection_id, rx)
    }

    /// One project message request from `source`, answered `200` by the
    /// target when it is forwarded. Returns the source's answer and the
    /// forwarded frame, if any.
    async fn send(
        &self,
        source: &str,
        target: &str,
        from: &str,
        payload: Value,
    ) -> (Value, Option<Value>) {
        let (connection, mut source_rx) = self.socket(source).await;
        let (_, mut target_rx) = self.socket(target).await;
        let task = tokio::spawn(request_with_timeout(
            self.f.state.clone(),
            source.to_string(),
            connection,
            json!({"type":"project-peer.request","requestId":"r","targetDeviceId":target,"fromProjectId":from,"payload":payload}),
            Duration::from_secs(5),
        ));
        let forwarded = tokio::select! {
            frame = target_rx.recv() => {
                let frame: Value = serde_json::from_str(&frame.unwrap()).unwrap();
                let id = frame["requestId"].as_str().unwrap().to_string();
                let pending = self.f.state.pending.lock().unwrap().remove(&id).unwrap();
                pending.tx.send(json!({"statusCode":200,"headers":{"x-rcd-encrypted":"1"},"body":"sealed"})).unwrap();
                Some(frame)
            }
            _ = tokio::time::sleep(Duration::from_millis(300)) => None,
        };
        task.await.unwrap();
        let answer: Value = serde_json::from_str(&source_rx.recv().await.unwrap()).unwrap();
        assert_eq!(answer["type"], "project-peer.response");
        assert_eq!(answer["requestId"], "r");
        (answer["payload"].clone(), forwarded)
    }

    async fn directory(&self, source: &str) -> Value {
        let (connection, mut rx) = self.socket(source).await;
        directory(&self.f.state, source, connection, json!({"requestId":"d"})).await;
        serde_json::from_str(&rx.recv().await.unwrap()).unwrap()
    }
}

fn send_payload() -> Value {
    json!({"method":"POST","path":"/api/project-peer/send",
           "headers":{"content-type":"application/octet-stream","x-rcd-key":"k","x-rcd-request":"q",
                      "x-rcd-enc":"e","x-rcd-peer-device":"x","x-rcd-peer-signature":"s",
                      "x-rcd-session":"forged","x-rcd-resource":"threads/forged"},
           "body":"c2VhbGVk","bodyEncoding":"base64"})
}

fn error_code(payload: &Value) -> (u64, String) {
    let body: Value = serde_json::from_str(payload["body"].as_str().unwrap()).unwrap();
    (
        payload["statusCode"].as_u64().unwrap(),
        body["code"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn same_project_members_reach_each_other_and_the_target_gets_project_peer_only() {
    let w = World::new("project-peer-same").await;
    let x_web = w.attach(X, "outsider", &w.web, Some("wx")).await;
    let y_web = w.attach(Y, "member", &w.web, Some("wy")).await;
    // Neither owner is a project member yet: nothing routes.
    let (answer, forwarded) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(
        error_code(&answer),
        (404, "project_peer_unreachable".into())
    );
    assert!(forwarded.is_none());
    w.member(&w.web, "outsider").await;
    // The target's owner is no member: still nothing.
    let (answer, _) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(
        error_code(&answer),
        (404, "project_peer_unreachable".into())
    );
    w.member(&w.web, "member").await;
    let (answer, forwarded) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(answer["statusCode"], 200, "{answer}");
    let forwarded = forwarded.unwrap();
    assert!(forwarded.get("peer").is_none(), "never a same-owner peer");
    let identity = &forwarded["projectPeer"];
    assert_eq!(identity["deviceId"], X);
    assert_eq!(identity["deviceName"], "Laptop");
    assert_eq!(identity["userId"], uid("outsider"));
    assert_eq!(identity["ownerUsername"], "outsider");
    assert_eq!(identity["orgId"], w.org);
    assert_eq!(identity["fromProjectId"], w.web);
    assert_eq!(
        identity["targets"],
        json!([{"projectId": w.web, "attachmentId": y_web, "scope": "workspace", "workspaceId": "wy"}])
    );
    // The header filter of peer requests: no browser or resource headers.
    assert_eq!(
        forwarded["payload"]["headers"],
        json!({"content-type":"application/octet-stream","x-rcd-key":"k","x-rcd-request":"q",
               "x-rcd-enc":"e","x-rcd-peer-device":"x","x-rcd-peer-signature":"s"})
    );
    // The answer goes back: Y reaches X the same way.
    let (answer, _) = w.send(Y, X, &w.web, send_payload()).await;
    assert_eq!(answer["statusCode"], 200);
    // Another project the source does not send as: unreachable.
    let (answer, _) = w.send(X, Y, &w.api, send_payload()).await;
    assert_eq!(
        error_code(&answer),
        (404, "project_peer_unreachable".into())
    );
    // Detaching ends the route at once.
    w.f.ok(
        Method::DELETE,
        &format!("/relay/attachments/{x_web}"),
        "outsider",
        None,
    )
    .await;
    let (answer, _) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(
        error_code(&answer),
        (404, "project_peer_unreachable".into())
    );
}

#[tokio::test]
async fn only_the_three_project_routes_pass_encrypted_and_bounded() {
    let w = World::new("project-peer-paths").await;
    w.attach(X, "outsider", &w.web, None).await;
    w.attach(Y, "member", &w.web, None).await;
    w.member(&w.web, "outsider").await;
    w.member(&w.web, "member").await;
    for (method, path) in [
        ("POST", "/api/project-peer/cli"),
        ("POST", "/api/peer/cli"),
        ("POST", "/api/project-peer/files/uploads"),
        ("PUT", "/api/project-peer/send"),
        ("GET", "/api/project-peer/threads"),
        ("POST", "/api/project-peer/send?x=1"),
        ("POST", "/api/project-peer/../peer/cli"),
        ("POST", "/api/project-peer/%73end"),
        ("POST", "/api/threads"),
    ] {
        let mut payload = send_payload();
        payload["method"] = json!(method);
        payload["path"] = json!(path);
        let (answer, forwarded) = w.send(X, Y, &w.web, payload).await;
        assert_eq!(
            error_code(&answer),
            (403, "project_peer_forbidden".into()),
            "{method} {path}"
        );
        assert!(forwarded.is_none());
    }
    // Plaintext is refused except the key handshake.
    let mut plain = send_payload();
    plain["headers"] = json!({});
    assert_eq!(
        error_code(&w.send(X, Y, &w.web, plain).await.0).1,
        "project_peer_forbidden"
    );
    let key = json!({"method":"GET","path":"/api/project-peer/transport/key?challenge=abcdefgh","headers":{}});
    assert_eq!(w.send(X, Y, &w.web, key).await.0["statusCode"], 200);
    for path in ["/api/project-peer/threads", "/api/project-peer/send"] {
        let mut payload = send_payload();
        payload["path"] = json!(path);
        assert_eq!(
            w.send(X, Y, &w.web, payload).await.0["statusCode"],
            200,
            "{path}"
        );
    }
    let mut large = send_payload();
    large["body"] = json!("a".repeat(MAX_BODY + 1));
    assert_eq!(
        error_code(&w.send(X, Y, &w.web, large).await.0),
        (413, "payload_too_large".into())
    );
}

#[tokio::test]
async fn channels_open_other_projects_in_their_direction_until_revoked() {
    let w = World::new("project-peer-channels").await;
    w.attach(X, "outsider", &w.web, None).await;
    w.attach(Y, "member", &w.api, None).await;
    w.member(&w.web, "outsider").await;
    w.member(&w.api, "member").await;
    // Off by default between projects.
    assert_eq!(
        error_code(&w.send(X, Y, &w.web, send_payload()).await.0).1,
        "project_peer_unreachable"
    );
    // Only an admin opens a channel, signing it with their own key.
    let one_way = w.channel(&w.web, &w.api, ChannelDirection::AToB, "founder");
    let (status, body) = w.open(&one_way, "member").await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("org_admin_required"))
    );
    let forged = w.channel(&w.web, &w.api, ChannelDirection::AToB, "member");
    let (status, body) = w.open(&forged, "founder").await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::FORBIDDEN, Some("signer_not_caller"))
    );
    let mut foreign = w.channel(
        &w.web,
        &Uuid::new_v4().to_string(),
        ChannelDirection::AToB,
        "founder",
    );
    foreign.signature = sign("founder", &channel_signing_input(&foreign));
    assert_eq!(w.open(&foreign, "founder").await.0, StatusCode::NOT_FOUND);
    let (status, opened) = w.open(&one_way, "founder").await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(opened["status"], "live");
    assert_eq!(opened["projectAName"], "Web");
    let (status, body) = w.open(&one_way, "founder").await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::CONFLICT, Some("channel_exists"))
    );
    // Web reaches API; API does not reach Web.
    let (answer, forwarded) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(answer["statusCode"], 200);
    assert_eq!(
        forwarded.unwrap()["projectPeer"]["targets"][0]["projectId"],
        w.api
    );
    assert_eq!(
        error_code(&w.send(Y, X, &w.api, send_payload()).await.0).1,
        "project_peer_unreachable"
    );
    let directory = w.directory(X).await;
    assert_eq!(directory["type"], "project-peer.directory.result");
    assert_eq!(directory["projects"][0]["projectId"], w.web);
    assert_eq!(directory["routes"].as_array().unwrap().len(), 1);
    let route = &directory["routes"][0];
    assert_eq!(route["deviceId"], Y);
    assert_eq!(route["deviceName"], "Desk");
    // Across a channel: project and device names only.
    assert!(
        route.get("ownerUsername").is_none() && route.get("online").is_none(),
        "{route}"
    );
    assert_eq!(route["projectName"], "API");
    assert_eq!(route["fromProjectName"], "Web");
    assert_eq!(route["channelId"], one_way.channel_id);
    assert_eq!(w.directory(Y).await["routes"], json!([]));
    // Members see their projects' live channels without records; admins all.
    let listed =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/channels", w.org),
            "member",
            None,
        )
        .await;
    assert_eq!(listed["channels"][0]["channelId"], one_way.channel_id);
    assert!(listed["channels"][0].get("record").is_none());
    let listed =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/channels", w.org),
            "admin2",
            None,
        )
        .await;
    assert_eq!(listed["channels"], json!([]));
    let listed =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/channels", w.org),
            "founder",
            None,
        )
        .await;
    assert_eq!(
        listed["channels"][0]["record"]["signature"],
        json!(one_way.signature)
    );
    // Devices attached to either project get the channel in their org state,
    // and the membership revocations of the linked project.
    let removal = revocation(
        &w.org,
        RevocationKind::Membership,
        &records::membership_subject(&w.api, &kid("admin2")),
        time(),
        "founder",
        1,
    );
    w.f.ok(
        Method::POST,
        &format!("/relay/orgs/{}/revocations", w.org),
        "founder",
        Some(json!({"revocations": [v(&removal)]})),
    )
    .await;
    for device in [X, Y] {
        let frame: Value = serde_json::from_str(
            &crate::org_access::device_frame(&*w.f.state.store.conn.lock().await, device)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        let state = &frame["orgs"][0];
        assert_eq!(
            state["channels"][0]["channelId"], one_way.channel_id,
            "{device}"
        );
        assert!(
            state["revocations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["subjectId"] == removal.subject_id),
            "{device}"
        );
    }
    // A revocation ends the channel at once; the wrong subject is refused.
    let wrong = revocation(
        &w.org,
        RevocationKind::Channel,
        &Uuid::new_v4().to_string(),
        time(),
        "founder",
        1,
    );
    let (status, body) =
        w.f.call(
            Method::DELETE,
            &format!("/relay/orgs/{}/channels/{}", w.org, one_way.channel_id),
            "founder",
            Some(json!({"revocation": v(&wrong)})),
        )
        .await;
    assert_eq!(
        (status, code_of(&body)),
        (StatusCode::BAD_REQUEST, Some("revocation_mismatch"))
    );
    let end = revocation(
        &w.org,
        RevocationKind::Channel,
        &one_way.channel_id,
        time(),
        "founder",
        1,
    );
    w.f.ok(
        Method::DELETE,
        &format!("/relay/orgs/{}/channels/{}", w.org, one_way.channel_id),
        "founder",
        Some(json!({"revocation": v(&end)})),
    )
    .await;
    assert_eq!(
        error_code(&w.send(X, Y, &w.web, send_payload()).await.0).1,
        "project_peer_unreachable"
    );
    let listed =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/channels", w.org),
            "founder",
            None,
        )
        .await;
    assert_eq!(listed["channels"][0]["status"], "revoked");
    // A two-way channel opens both directions.
    let both = w.channel(&w.web, &w.api, ChannelDirection::Both, "founder");
    assert_eq!(w.open(&both, "founder").await.0, StatusCode::OK);
    assert_eq!(
        w.send(X, Y, &w.web, send_payload()).await.0["statusCode"],
        200
    );
    assert_eq!(
        w.send(Y, X, &w.api, send_payload()).await.0["statusCode"],
        200
    );
    let audit =
        w.f.ok(
            Method::GET,
            &format!("/relay/orgs/{}/audit", w.org),
            "founder",
            None,
        )
        .await;
    assert!(audit.to_string().contains("channel.opened"));
}

#[tokio::test]
async fn other_orgs_shared_sources_and_floods_are_refused() {
    let w = World::new("project-peer-refusals").await;
    w.attach(X, "outsider", &w.web, None).await;
    w.attach(Y, "member", &w.web, None).await;
    w.member(&w.web, "outsider").await;
    w.member(&w.web, "member").await;
    // A device of another org is never reachable, whatever its projects.
    let (other_org, _) = w.f.org().await;
    w.f.join(&other_org, "admin2").await;
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES ('z',?1,'Other',?2,'test','now')",
            params![uid("admin2"), hash_device_token("token-z")],
        )
        .unwrap();
    }
    assert_eq!(
        error_code(&w.send(X, "z", &w.web, send_payload()).await.0).1,
        "project_peer_unreachable"
    );
    // A source shared for control by a share is refused before anything is sent.
    {
        let conn = w.f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at)
             VALUES ('s',?1,?2,'x','t','control','now')",
            params![uid("outsider"), uid("admin2")],
        )
        .unwrap();
    }
    let (answer, forwarded) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(
        error_code(&answer),
        (403, "project_peer_source_shared".into())
    );
    assert!(forwarded.is_none());
    assert_eq!(w.directory(X).await["sourceShared"], true);
    w.f.state
        .store
        .conn
        .lock()
        .await
        .execute("DELETE FROM relay_shares", [])
        .unwrap();
    // 60 requests a minute per source device.
    let mut limited = false;
    for _ in 0..REQUESTS_PER_MINUTE + 1 {
        let (answer, _) = w.send(X, Y, &w.web, send_payload()).await;
        if answer["statusCode"] == 429 {
            assert_eq!(error_code(&answer).1, "rate_limited");
            limited = true;
            break;
        }
    }
    assert!(limited);
    // A disabled owner's device sends nothing.
    w.f.state
        .store
        .conn
        .lock()
        .await
        .execute(
            "UPDATE relay_users SET enabled=0 WHERE id=?1",
            [uid("member")],
        )
        .unwrap();
    assert_eq!(
        error_code(&w.send(Y, X, &w.web, send_payload()).await.0).1,
        "project_peer_forbidden"
    );
}

#[tokio::test]
async fn an_attachment_needing_approval_takes_mail_only_from_approved_members_of_its_project() {
    use pockymoe_protocol::org::{approval_signing_input, OwnerApproval};
    let w = World::new("project-peer-approval").await;
    w.attach(X, "outsider", &w.web, None).await;
    let y = w.attach_with(Y, "member", &w.web, None, true).await;
    let sender = w.member(&w.web, "outsider").await;
    w.member(&w.web, "member").await;
    // Not approved: unreachable, and the directory shows nothing.
    assert_eq!(
        error_code(&w.send(X, Y, &w.web, send_payload()).await.0).1,
        "project_peer_unreachable"
    );
    assert_eq!(w.directory(X).await["routes"], json!([]));
    // The owner approves the sender's exact certificate for that attachment.
    let mut p = OwnerApproval {
        version: 1,
        attachment_id: y.attachment_id.clone(),
        org_id: w.org.clone(),
        project_id: w.web.clone(),
        member_account_key_id: kid("outsider"),
        certificate_hash: records::membership_hash(&sender),
        approved_at: time(),
        owner_account_key_id: kid("member"),
        signature: String::new(),
    };
    p.signature = sign("member", &approval_signing_input(&p));
    w.f.ok(
        Method::PUT,
        &format!("/relay/attachments/{}/approvals", y.attachment_id),
        "member",
        Some(json!({"approvals": [v(&p)]})),
    )
    .await;
    assert_eq!(
        w.send(X, Y, &w.web, send_payload()).await.0["statusCode"],
        200
    );
    assert_eq!(w.directory(X).await["routes"].as_array().unwrap().len(), 1);
    // The answer is checked against X's attachment, which needs no approval.
    assert_eq!(
        w.send(Y, X, &w.web, send_payload()).await.0["statusCode"],
        200
    );
    // Over a channel, an attachment needing approval takes nothing.
    let q = w.attach_with(Y, "member", &w.api, Some("wq"), true).await;
    w.member(&w.api, "member").await;
    let both = w.channel(&w.web, &w.api, ChannelDirection::Both, "founder");
    assert_eq!(w.open(&both, "founder").await.0, StatusCode::OK);
    let (answer, forwarded) = w.send(X, Y, &w.web, send_payload()).await;
    assert_eq!(answer["statusCode"], 200);
    let targets = forwarded.unwrap()["projectPeer"]["targets"].clone();
    assert!(
        targets
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["attachmentId"] != json!(q.attachment_id)),
        "{targets}"
    );
}
