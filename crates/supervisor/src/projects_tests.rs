use super::*;
use crate::owner_trust::tests::{
    account_key, browser_certificate, decoded, encrypted, live_owner_for_device, session_key,
    vectors,
};
use crate::owner_trust::BrowserCertificate;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use p256::{
    ecdsa::{signature::Signer, Signature, SigningKey},
    pkcs8::EncodePublicKey,
};
use pockymoe_protocol::org::{
    AttachmentScope, Ceiling, OrgAccount, ProjectRole, ThreadAccess, WorkspaceAccess,
};
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};

// The ids, keys and times of the protocol vectors (`org` in the fixture files).
pub(crate) const ORG: &str = "0b6f3a52-6c1e-4d7a-9b1f-2c3d4e5f6a70";
const OTHER_ORG: &str = "5d4c3b2a-1f0e-4d9c-8b7a-6f5e4d3c2b1a";
pub(crate) const PROJECT: &str = "3c9d2e14-8a7b-4c6d-a5e4-f30112233445";
const PROJECT_B: &str = "7e1f0a2b-3c4d-4e5f-8a9b-0c1d2e3f4a5b";
pub(crate) const DEVICE: &str = "device-1";
pub(crate) const WORKSPACE: &str = "workspace-api";
const OTHER_WORKSPACE: &str = "workspace-private";
const T0: i64 = 1_760_000_000_000;

/// The device owner is the fixture account; everyone else has the protocol
/// tests' deterministic key.
pub(crate) fn key(name: &str) -> SigningKey {
    if name == "owner" {
        return account_key();
    }
    let seed = Sha256::digest(format!("pockymoe-org-test-key\n{name}").as_bytes());
    SigningKey::from_bytes(&seed).unwrap()
}
fn public(k: &SigningKey) -> String {
    B64.encode(k.verifying_key().to_public_key_der().unwrap().as_bytes())
}
pub(crate) fn account(name: &str) -> OrgAccount {
    let public = public(&key(name));
    OrgAccount {
        user_id: format!("user-{name}"),
        label: name.to_string(),
        account_key_id: org::account_key_id(&public).unwrap(),
        account_public_key: public,
    }
}
fn kid(name: &str) -> String {
    account(name).account_key_id
}
fn sign(name: &str, input: &str) -> String {
    let signature: Signature = key(name).sign(input.as_bytes());
    B64.encode(signature.to_bytes())
}
fn roster(
    org_id: &str,
    revision: u64,
    prev: Option<&Roster>,
    admins: &[&str],
    signer: &str,
    created_at: i64,
) -> Roster {
    let mut admins: Vec<_> = admins.iter().map(|a| account(a)).collect();
    admins.sort_by(|a, b| a.account_key_id.cmp(&b.account_key_id));
    let mut r = Roster {
        version: 1,
        org_id: org_id.into(),
        revision,
        prev_hash: prev.map(org::roster_hash),
        admins,
        closed: false,
        created_at,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &org::roster_signing_input(&r));
    r
}
/// r1 founder; r2 founder adds admin2; r3 admin2 removes founder (the vectors).
pub(crate) fn chain_records() -> Vec<Roster> {
    let r1 = roster(ORG, 1, None, &["founder"], "founder", T0);
    let r2 = roster(
        ORG,
        2,
        Some(&r1),
        &["founder", "admin2"],
        "founder",
        T0 + 1000,
    );
    let r3 = roster(ORG, 3, Some(&r2), &["admin2"], "admin2", T0 + 2000);
    vec![r1, r2, r3]
}
fn pin(r: &Roster) -> RosterPin {
    RosterPin {
        revision: r.revision,
        roster_hash: org::roster_hash(r),
    }
}
pub(crate) fn membership(
    member: &str,
    role: ProjectRole,
    signer: &str,
    revision: u64,
    issued_at: i64,
) -> MembershipCertificate {
    let mut c = MembershipCertificate {
        version: 1,
        org_id: ORG.into(),
        project_id: PROJECT.into(),
        member: account(member),
        role,
        issued_at,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    c.signature = sign(signer, &org::membership_signing_input(&c));
    c
}
/// A workspace attachment of `PROJECT` with a contributor ceiling, pinned at r3.
pub(crate) fn attachment_with(edit: impl FnOnce(&mut Attachment)) -> Attachment {
    let mut a = Attachment {
        version: 1,
        attachment_id: B64.encode([7u8; 16]),
        device_id: DEVICE.into(),
        owner_account_key_id: kid("owner"),
        org_id: ORG.into(),
        project_id: PROJECT.into(),
        roster_pin: pin(&chain_records()[2]),
        scope: AttachmentScope::Workspace,
        workspace_id: Some(WORKSPACE.into()),
        ceiling: Ceiling {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Write,
            can_create_threads: true,
        },
        require_approval: false,
        created_at: T0 + 4000,
        expires_at: None,
        signature: String::new(),
    };
    edit(&mut a);
    a.signature = sign("owner", &org::attachment_signing_input(&a));
    a
}
fn approval(a: &Attachment, c: &MembershipCertificate) -> OwnerApproval {
    let mut p = OwnerApproval {
        version: 1,
        attachment_id: a.attachment_id.clone(),
        org_id: a.org_id.clone(),
        project_id: a.project_id.clone(),
        member_account_key_id: c.member.account_key_id.clone(),
        certificate_hash: org::membership_hash(c),
        approved_at: T0 + 5000,
        owner_account_key_id: kid("owner"),
        signature: String::new(),
    };
    p.signature = sign("owner", &org::approval_signing_input(&p));
    p
}
pub(crate) fn revocation(
    kind: RevocationKind,
    subject: &str,
    revoked_at: i64,
    signer: &str,
    revision: u64,
) -> OrgRevocation {
    let mut r = OrgRevocation {
        version: 1,
        org_id: ORG.into(),
        kind,
        subject_id: subject.into(),
        revoked_at,
        roster_revision: revision,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &org::revocation_signing_input(&r));
    r
}
pub(crate) fn membership_subject(member: &str) -> String {
    org::membership_subject(PROJECT, &kid(member))
}
fn values<T: Serialize>(items: &[T]) -> Vec<Value> {
    items
        .iter()
        .map(|i| serde_json::to_value(i).unwrap())
        .collect()
}

pub(crate) struct Env {
    pub _dir: tempfile::TempDir,
    pub state: Arc<Supervisor>,
    pub owner: BrowserPrincipal,
}
/// A bound device `device-1` with the attachment's workspace and another one,
/// each holding one conversation.
pub(crate) async fn env() -> Env {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let owner = live_owner_for_device(&state, DEVICE);
    for (workspace, thread) in [(WORKSPACE, "in-project"), (OTHER_WORKSPACE, "outside")] {
        let path = state.config.workspace_root.join(workspace);
        std::fs::create_dir_all(&path).unwrap();
        state.db.with(|c| {
            c.execute("INSERT INTO workspaces(id,host_id,label,abs_path,created_at) VALUES(?1,?2,?1,?3,'now')", params![workspace, state.db.host_id, path.to_string_lossy()])?;
            c.execute("INSERT INTO threads(id,workspace_id,provider,title,source,status,created_at,updated_at) VALUES(?1,?2,'codex','Project','web','idle','now','now')", params![thread, workspace])?;
            Ok(())
        }).unwrap();
    }
    Env {
        _dir: dir,
        state,
        owner,
    }
}
pub(crate) async fn owner_call(env: &Env, method: &str, path: &str, body: Value) -> (u64, Value) {
    crate::grants::tests::request(
        &env.state,
        Some(&env.owner),
        &session_key(),
        method,
        path,
        body,
    )
    .await
}
pub(crate) async fn attach(
    env: &Env,
    a: &Attachment,
    rosters: &[Roster],
    resolve_fork: bool,
) -> (u64, Value) {
    owner_call(
        env,
        "PUT",
        &format!("/api/transport/project-attachments/{}", a.attachment_id),
        json!({"attachment":a,"rosters":rosters,"resolveFork":resolve_fork}),
    )
    .await
}
/// An encrypted, unsigned push, as the relay forwards it for anyone.
pub(crate) async fn push(env: &Env, body: Value) -> (u64, Value) {
    let (request, key, aad) = encrypted(&env.state, "PUT", "/api/transport/org-state", body, None);
    decoded(
        crate::tunnel::forward_local(&env.state, request, None).await,
        &key,
        &aad,
    )
}
pub(crate) fn member_browser(name: &str) -> (BrowserCertificate, SigningKey) {
    let browser = SigningKey::random(&mut OsRng);
    (browser_certificate(&key(name), &browser), browser)
}
pub(crate) async fn register(
    env: &Env,
    cert: &BrowserCertificate,
    memberships: &[MembershipCertificate],
) -> (u64, Value) {
    let mut body = serde_json::to_value(cert).unwrap();
    if !memberships.is_empty() {
        body["memberships"] = json!(memberships);
    }
    let (request, key, aad) = encrypted(&env.state, "POST", "/api/transport/browser", body, None);
    decoded(
        crate::tunnel::forward_local(&env.state, request, None).await,
        &key,
        &aad,
    )
}
pub(crate) fn principal(name: &str, cert: &BrowserCertificate) -> BrowserPrincipal {
    BrowserPrincipal {
        browser_id: cert.browser_id.clone(),
        account_key_id: kid(name),
        grantee_user_id: Some(format!("user-{name}")),
    }
}
async fn member_call(
    env: &Env,
    p: &BrowserPrincipal,
    browser: &SigningKey,
    method: &str,
    path: &str,
) -> u64 {
    crate::grants::tests::request(&env.state, Some(p), browser, method, path, json!({}))
        .await
        .0
}
fn access(env: &Env, name: &str) -> Vec<EffectiveAccess> {
    env.state
        .db
        .with(|c| member_access(c, &format!("user-{name}"), &kid(name), owner_trust::now()))
        .unwrap()
}
fn ingest_now(env: &Env, input: OrgStateInput) -> IngestReport {
    env.state
        .db
        .with(|c| ingest(c, &input, owner_trust::now()))
        .unwrap()
}
fn memberships(items: &[MembershipCertificate]) -> OrgStateInput {
    OrgStateInput {
        memberships: values(items),
        ..Default::default()
    }
}
fn refused_codes(report: &IngestReport) -> Vec<&'static str> {
    report.refused.iter().map(|r| r.code).collect()
}

#[test]
fn test_records_reproduce_the_protocol_vectors() {
    let org = &vectors()["org"];
    for (record, vector) in chain_records()
        .iter()
        .zip(org["rosters"].as_array().unwrap())
    {
        assert_eq!(serde_json::to_value(record).unwrap(), vector["record"]);
    }
    assert_eq!(org["keys"]["member"]["accountKeyId"], kid("member"));
    assert_eq!(
        org["attachment"]["record"]["ownerAccountKeyId"],
        kid("owner")
    );
}

#[tokio::test]
async fn protocol_vectors_give_a_member_project_access_end_to_end() {
    let env = env().await;
    let org = &vectors()["org"];
    let attachment: Attachment =
        serde_json::from_value(org["attachment"]["record"].clone()).unwrap();
    let rosters: Vec<Roster> = org["rosters"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| serde_json::from_value(r["record"].clone()).unwrap())
        .collect();
    let certificate: MembershipCertificate =
        serde_json::from_value(org["membership"]["record"].clone()).unwrap();
    let (cert, browser) = member_browser("member");

    // Nothing is attached: the certificate names an org this device does not serve.
    assert_eq!(
        register(&env, &cert, std::slice::from_ref(&certificate))
            .await
            .0,
        403
    );
    let (status, body) = attach(&env, &attachment, &rosters, false).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "live");
    // "New members need my approval": the certificate alone admits nobody.
    let (status, body) = register(&env, &cert, std::slice::from_ref(&certificate)).await;
    assert_eq!(
        (status, &body["code"]),
        (403, &json!("membership_not_valid"))
    );
    let (status, report) = push(&env, json!({"approvals":[org["approval"]["record"]]})).await;
    assert_eq!((status, &report["accepted"]), (200, &json!(1)), "{report}");
    let (status, body) = register(&env, &cert, &[]).await;
    assert_eq!((status, &body["role"]), (200, &json!("grantee")), "{body}");
    let p = principal("member", &cert);
    assert!(p.valid(&env.state));
    assert_eq!(p.actor(), "grantee:user-member");

    // The vector's effective access, attributed to the project.
    let row = crate::grants::effective_access(&env.state, &p, Some("in-project"), None)
        .unwrap()
        .unwrap();
    let expected = &org["effectiveAccess"];
    assert_eq!(row.thread_access, expected["threadAccess"]);
    assert_eq!(row.workspace_access, expected["workspaceAccess"]);
    assert_eq!(row.can_create_threads, expected["canCreateThreads"]);
    assert_eq!(row.project_id.as_deref(), Some(PROJECT));
    assert!(
        crate::grants::effective_access(&env.state, &p, Some("outside"), None)
            .unwrap()
            .is_none()
    );

    assert_eq!(
        member_call(&env, &p, &browser, "GET", "/api/threads/in-project").await,
        200
    );
    for (method, path) in [
        ("GET", "/api/threads/outside"),
        ("POST", "/api/threads/in-project/shell"),
        ("GET", "/api/transport/trust"),
        ("GET", "/api/transport/project-attachments"),
        (
            "DELETE",
            "/api/transport/project-attachments/BwcHBwcHBwcHBwcHBwcHBw",
        ),
        ("GET", "/api/transport/grants"),
    ] {
        assert_eq!(
            member_call(&env, &p, &browser, method, path).await,
            403,
            "{method} {path}"
        );
    }

    // The owner sees what the device will honour, independent of the relay.
    let (status, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(list["attachments"][0]["status"], "live");
    assert_eq!(list["orgs"][0]["revision"], 3);
    assert_eq!(list["orgs"][0]["frozen"], false);
    assert_eq!(list["memberships"][0]["live"], true);
    let (_, trust) = owner_call(&env, "GET", "/api/transport/trust", Value::Null).await;
    assert_eq!(
        trust["projects"]["attachments"][0]["attachment"]["projectId"],
        PROJECT
    );
    let status = owner_trust::binding_status(&env.state.config.database_url).unwrap();
    assert_eq!(status["projects"]["attachments"][0]["status"], "live");
    assert_eq!(status["projects"]["orgs"][0]["orgId"], ORG);
    assert!(owner_trust::hint(&env.state).unwrap()["capabilities"]
        .as_array()
        .unwrap()
        .contains(&json!("projects")));
    // The prompt sender's name comes from the certificate.
    assert_eq!(
        crate::grants::grantee_label(&env.state, "user-member").as_deref(),
        Some("member")
    );
}

#[tokio::test]
async fn an_installed_attachment_asks_the_relay_for_its_orgs_state() {
    let env = env().await;
    let (tx, mut frames) = crate::bounded_channel::channel::<Value>();
    let tunnel = crate::peer_link::TunnelConnection::new(&env.state, tx);
    tunnel.connected(None);
    // A refused install asks for nothing.
    let refused = attachment_with(|a| a.device_id = "another-device".into());
    assert_eq!(attach(&env, &refused, &chain_records(), false).await.0, 400);
    assert_eq!(frames.try_recv(), None);
    // An installed one asks for its org; so does a replacement under the same ID.
    let a = attachment_with(|_| {});
    let (status, body) = attach(&env, &a, &chain_records(), false).await;
    assert_eq!(status, 200, "{body}");
    let request = json!({"type": "relay.org-state.request", "orgId": ORG});
    assert_eq!(frames.try_recv(), Some(request.clone()));
    let replaced = attachment_with(|a| a.require_approval = true);
    assert_eq!(
        attach(&env, &replaced, &chain_records(), false).await.0,
        200
    );
    assert_eq!(frames.try_recv(), Some(request));
    assert_eq!(frames.try_recv(), None);
}

#[tokio::test]
async fn attachments_need_the_pinned_owner_this_device_and_a_chain_to_their_pin() {
    let env = env().await;
    let chain = chain_records();
    let forged = {
        let mut a = attachment_with(|_| {});
        a.signature = sign("outsider", &org::attachment_signing_input(&a));
        a
    };
    let cases = [
        (forged, chain.clone(), 400, "attachment_wrong_owner"),
        (
            {
                let mut a = attachment_with(|a| a.owner_account_key_id = kid("outsider"));
                a.signature = sign("outsider", &org::attachment_signing_input(&a));
                a
            },
            chain.clone(),
            400,
            "attachment_wrong_owner",
        ),
        (
            attachment_with(|a| a.device_id = "another-device".into()),
            chain.clone(),
            400,
            "attachment_wrong_device",
        ),
        (
            attachment_with(|a| a.roster_pin.roster_hash = B64.encode([3u8; 32])),
            chain.clone(),
            409,
            "roster_pin_mismatch",
        ),
        (
            attachment_with(|_| {}),
            chain[..2].to_vec(),
            409,
            "roster_below_pin",
        ),
        (attachment_with(|_| {}), Vec::new(), 400, "roster_gap"),
        (
            attachment_with(|a| a.expires_at = Some(T0 + 4001)),
            chain.clone(),
            400,
            "attachment_expired",
        ),
    ];
    for (a, rosters, status, code) in cases {
        let (got, body) = attach(&env, &a, &rosters, false).await;
        assert_eq!((got, body["code"].as_str()), (status, Some(code)), "{code}");
    }
    // Unsigned and non-owner requests never reach the store.
    let a = attachment_with(|_| {});
    let (request, key, aad) = encrypted(
        &env.state,
        "PUT",
        &format!("/api/transport/project-attachments/{}", a.attachment_id),
        json!({"attachment":a,"rosters":chain}),
        None,
    );
    assert_eq!(
        decoded(
            crate::tunnel::forward_local(&env.state, request, None).await,
            &key,
            &aad
        )
        .0,
        401
    );
    let member = principal("member", &member_browser("member").0);
    assert_eq!(
        state_install(&env, &a, &chain, &member),
        Err((403, "owner_required"))
    );
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"], json!([]));
    assert_eq!(list["orgs"], json!([]));
    // The path names the record it carries.
    let (status, body) = owner_call(
        &env,
        "PUT",
        &format!(
            "/api/transport/project-attachments/{}",
            B64.encode([1u8; 16])
        ),
        json!({"attachment":a,"rosters":chain}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("org_record_invalid"))
    );
    assert_eq!(attach(&env, &a, &chain, false).await.0, 200);
    // Re-sending is idempotent and keeps the creation time.
    let (_, first) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(attach(&env, &a, &chain, false).await.0, 200);
    let (_, second) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(first["attachments"], second["attachments"]);
}

fn state_install(
    env: &Env,
    a: &Attachment,
    rosters: &[Roster],
    p: &BrowserPrincipal,
) -> std::result::Result<(), (u16, &'static str)> {
    let input = AttachInput {
        attachment: serde_json::to_value(a).unwrap(),
        rosters: values(rosters),
        resolve_fork: false,
        revocations: Vec::new(),
    };
    env.state
        .db
        .with(|c| install(c, &a.attachment_id, &input, p, owner_trust::now()))
        .map(|_| ())
        .map_err(|e| owner_trust::rejection_code(&e))
}

#[tokio::test]
async fn a_device_serves_one_org_and_a_dead_attachment_gives_way() {
    let env = env().await;
    let chain = chain_records();
    let a = attachment_with(|_| {});
    let b = attachment_with(|b| {
        b.attachment_id = B64.encode([9u8; 16]);
        b.project_id = PROJECT_B.into();
    });
    assert_eq!(attach(&env, &a, &chain, false).await.0, 200);
    assert_eq!(attach(&env, &b, &chain, false).await.0, 200);
    let other_chain = vec![roster(
        OTHER_ORG,
        1,
        None,
        &["other-founder"],
        "other-founder",
        T0,
    )];
    let other = attachment_with(|o| {
        o.attachment_id = B64.encode([8u8; 16]);
        o.org_id = OTHER_ORG.into();
        o.roster_pin = pin(&other_chain[0]);
    });
    let (status, body) = attach(&env, &other, &other_chain, false).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("device_in_other_org"))
    );
    // An admin detaches both: the device may then join another org.
    let report = ingest_now(
        &env,
        OrgStateInput {
            revocations: values(&[
                revocation(
                    RevocationKind::Attachment,
                    &a.attachment_id,
                    T0 + 6000,
                    "admin2",
                    3,
                ),
                revocation(
                    RevocationKind::Attachment,
                    &b.attachment_id,
                    T0 + 6000,
                    "admin2",
                    3,
                ),
            ]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 2, "{:?}", report.refused);
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"][0]["status"], "revoked");
    // A detached attachment cannot simply be signed again under the same ID.
    let (status, body) = attach(&env, &a, &chain, false).await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_revoked")));
    assert_eq!(attach(&env, &other, &other_chain, false).await.0, 200);
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"].as_array().unwrap().len(), 1);
    assert_eq!(list["orgs"][0]["orgId"], OTHER_ORG);
    // The old org's tombstones stay.
    assert_eq!(list["revocations"], 2);
}

#[tokio::test]
async fn certificates_from_non_admins_stale_or_removed_admins_give_nothing() {
    let env = env().await;
    let chain = chain_records();
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain, false)
            .await
            .0,
        200
    );
    let mut tampered = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    tampered.role = ProjectRole::Viewer;
    let r4 = roster(
        ORG,
        4,
        Some(&chain[2]),
        &["admin2", "admin3"],
        "admin2",
        T0 + 7000,
    );
    let later = membership("member", ProjectRole::Contributor, "admin2", 4, T0 + 8000);
    let report = ingest_now(
        &env,
        memberships(&[
            membership("member", ProjectRole::Contributor, "outsider", 3, T0 + 3000),
            // The founder was an admin at r2 but was removed in r3.
            membership("member", ProjectRole::Contributor, "founder", 2, T0 + 3000),
            tampered,
            // r4 is not held yet.
            later.clone(),
        ]),
    );
    assert_eq!(report.accepted, 0);
    assert_eq!(
        refused_codes(&report),
        [
            "org_signer_not_admin",
            "org_signer_not_admin",
            "org_bad_signature",
            "roster_revision_unknown"
        ]
    );
    assert!(access(&env, "member").is_empty());
    let (cert, _) = member_browser("member");
    assert_eq!(register(&env, &cert, &[]).await.0, 403);
    // Out of order: the same certificate is accepted once its revision arrives.
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[chain[0].clone(), r4.clone()]),
            memberships: values(std::slice::from_ref(&later)),
            ..Default::default()
        },
    );
    assert_eq!(
        (report.accepted, report.unchanged),
        (2, 1),
        "{:?}",
        report.refused
    );
    assert_eq!(
        ingest_now(&env, memberships(std::slice::from_ref(&later))).unchanged,
        1
    );
    assert_eq!(register(&env, &cert, &[]).await.0, 200);
    let p = principal("member", &cert);
    assert!(p.valid(&env.state));
    // admin3 removes admin2: what admin2 signed stops verifying (re-signing keeps it).
    let r5 = roster(ORG, 5, Some(&r4), &["admin3"], "admin3", T0 + 9000);
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[r5]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 1);
    assert!(access(&env, "member").is_empty());
    assert!(!p.valid(&env.state));
    let resigned = membership("member", ProjectRole::Contributor, "admin3", 5, T0 + 9500);
    assert_eq!(ingest_now(&env, memberships(&[resigned])).accepted, 1);
    assert_eq!(access(&env, "member").len(), 1);
}

#[tokio::test]
async fn new_members_need_the_owners_approval_of_their_exact_certificate() {
    let env = env().await;
    let a = attachment_with(|a| a.require_approval = true);
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let contributor = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    let viewer = membership("member", ProjectRole::Viewer, "admin2", 3, T0 + 3500);
    assert_eq!(
        ingest_now(&env, memberships(std::slice::from_ref(&contributor))).accepted,
        1
    );
    assert!(access(&env, "member").is_empty());
    let (cert, browser) = member_browser("member");
    // The member is told their membership does not count here yet; a browser
    // that only claims their key, and an account the device has no
    // certificate for, are not.
    assert_eq!(
        register(&env, &cert, &[]).await,
        (403, json!({"code": "membership_not_valid"}))
    );
    let mut claimed = browser_certificate(&key("outsider"), &browser);
    claimed.account_key_id = kid("member");
    assert_eq!(
        register(&env, &claimed, &[]).await,
        (403, json!({"code": "account_mismatch"}))
    );
    let (unknown, _) = member_browser("outsider");
    assert_eq!(
        register(&env, &unknown, &[]).await,
        (403, json!({"code": "account_mismatch"}))
    );
    // An approval of another certificate does not count; a forged one is refused.
    let unsent = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3200);
    let mut forged = approval(&a, &contributor);
    forged.signature = sign("admin2", &org::approval_signing_input(&forged));
    let report = ingest_now(
        &env,
        OrgStateInput {
            approvals: values(&[approval(&a, &unsent), forged]),
            ..Default::default()
        },
    );
    assert_eq!(refused_codes(&report), ["org_bad_signature"]);
    assert!(access(&env, "member").is_empty());
    let report = ingest_now(
        &env,
        OrgStateInput {
            approvals: values(&[approval(&a, &contributor)]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 1);
    assert_eq!(access(&env, "member")[0].thread_access, "control");
    // A role change is a new certificate: it needs its own approval, and the
    // revocation dated at its issue time keeps the old one from coming back.
    let report = ingest_now(
        &env,
        OrgStateInput {
            memberships: values(std::slice::from_ref(&viewer)),
            revocations: values(&[revocation(
                RevocationKind::Membership,
                &membership_subject("member"),
                viewer.issued_at,
                "admin2",
                3,
            )]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 2, "{:?}", report.refused);
    assert!(access(&env, "member").is_empty());
    assert_eq!(register(&env, &cert, &[]).await.0, 403);
    let approve_viewer = OrgStateInput {
        approvals: values(&[approval(&a, &viewer)]),
        ..Default::default()
    };
    assert_eq!(ingest_now(&env, approve_viewer.clone()).accepted, 1);
    assert_eq!(ingest_now(&env, approve_viewer).unchanged, 1);
    assert_eq!(access(&env, "member")[0].thread_access, "read");
    // Out of order for a second member: approval first, certificate later.
    let second = membership("member2", ProjectRole::Contributor, "admin2", 3, T0 + 3600);
    assert_eq!(
        ingest_now(
            &env,
            OrgStateInput {
                approvals: values(&[approval(&a, &second)]),
                ..Default::default()
            }
        )
        .accepted,
        1
    );
    assert!(access(&env, "member2").is_empty());
    assert_eq!(ingest_now(&env, memberships(&[second])).accepted, 1);
    assert_eq!(access(&env, "member2").len(), 1);
}

#[tokio::test]
async fn viewer_approval_admits_read_access_only() {
    let env = env().await;
    let a = attachment_with(|a| a.require_approval = true);
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let viewer = membership("member", ProjectRole::Viewer, "admin2", 3, T0 + 3500);
    let report = ingest_now(
        &env,
        OrgStateInput {
            memberships: values(std::slice::from_ref(&viewer)),
            approvals: values(&[approval(&a, &viewer)]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 2);
    let (cert, browser) = member_browser("member");
    assert_eq!(register(&env, &cert, &[]).await.0, 200);
    let p = principal("member", &cert);
    let row = crate::grants::effective_access(&env.state, &p, Some("in-project"), None)
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.thread_access.as_str(), row.workspace_access.as_str()),
        ("read", "read")
    );
    assert!(!row.can_create_threads);
    assert_eq!(
        member_call(&env, &p, &browser, "GET", "/api/threads/in-project").await,
        200
    );
    assert_eq!(
        member_call(&env, &p, &browser, "POST", "/api/threads/in-project/prompt").await,
        403
    );
}

#[tokio::test]
async fn revocations_end_access_and_registrations_at_once() {
    let env = env().await;
    let a = attachment_with(|_| {});
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let first = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    let (cert, browser) = member_browser("member");
    assert_eq!(
        register(&env, &cert, std::slice::from_ref(&first)).await.0,
        200
    );
    let p = principal("member", &cert);
    assert_eq!(
        member_call(&env, &p, &browser, "GET", "/api/threads/in-project").await,
        200
    );
    let removal = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "admin2",
        3,
    );
    let (status, report) = push(&env, json!({"revocations":[removal]})).await;
    assert_eq!((status, &report["accepted"]), (200, &json!(1)));
    assert!(!p.valid(&env.state));
    assert_eq!(
        member_call(&env, &p, &browser, "GET", "/api/threads/in-project").await,
        401
    );
    // The revoked certificate cannot be replayed, and the push is idempotent.
    let report = ingest_now(&env, memberships(&[first]));
    assert_eq!(refused_codes(&report), ["org_revoked"]);
    let (_, again) = push(&env, json!({"revocations":[removal]})).await;
    assert_eq!(
        (&again["accepted"], &again["unchanged"]),
        (&json!(0), &json!(1))
    );
    assert_eq!(register(&env, &cert, &[]).await.0, 403);
    // A new invitation (a later certificate) brings the member back.
    let back = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 7000);
    assert_eq!(register(&env, &cert, &[back]).await.0, 200);
    assert!(p.valid(&env.state));
    // Closing the project ends every attachment and membership of it.
    let close = revocation(RevocationKind::Project, PROJECT, T0 + 8000, "admin2", 3);
    assert_eq!(
        push(&env, json!({"revocations":[close]})).await.1["accepted"],
        1
    );
    assert!(!p.valid(&env.state));
    assert!(access(&env, "member").is_empty());
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"][0]["status"], "revoked");
}

#[tokio::test]
async fn the_owner_detaching_ends_access_and_forgets_the_org() {
    let env = env().await;
    let a = attachment_with(|_| {});
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let (cert, _) = member_browser("member");
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(register(&env, &cert, &[m]).await.0, 200);
    let p = principal("member", &cert);
    let (status, _) = owner_call(
        &env,
        "DELETE",
        &format!("/api/transport/project-attachments/{}", a.attachment_id),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    assert!(!p.valid(&env.state));
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(
        (
            list["attachments"].clone(),
            list["orgs"].clone(),
            list["memberships"].clone()
        ),
        (json!([]), json!([]), json!([]))
    );
}

#[tokio::test]
async fn a_fork_freezes_the_org_until_the_owner_signs_a_branch() {
    let env = env().await;
    let chain = chain_records();
    // Attached at r2: r3 is not owner-attested, so a second r3 is a fork.
    let a = attachment_with(|a| a.roster_pin = pin(&chain[1]));
    assert_eq!(attach(&env, &a, &chain, false).await.0, 200);
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(ingest_now(&env, memberships(&[m])).accepted, 1);
    assert_eq!(access(&env, "member").len(), 1);
    // The founder, removed in r3, signs another r3 from r2.
    let fork = roster(
        ORG,
        3,
        Some(&chain[1]),
        &["founder", "outsider"],
        "founder",
        T0 + 2500,
    );
    // An unsigned alternative freezes nothing.
    let mut forged = fork.clone();
    forged.signature = sign("outsider", &org::roster_signing_input(&forged));
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[forged]),
            ..Default::default()
        },
    );
    assert!(report.frozen.is_empty());
    let (status, report) = push(&env, json!({"rosters":[fork]})).await;
    assert_eq!(
        (status, &report["frozen"]),
        (200, &json!([ORG])),
        "{report}"
    );
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(
        (&list["orgs"][0]["frozen"], &list["orgs"][0]["forkedAt"]),
        (&json!(true), &json!(3))
    );
    assert_eq!(
        list["orgs"][0]["fork"]["signerAccountKeyId"],
        kid("founder")
    );
    // Frozen: fails closed. admin2 is an admin only on one branch, so what
    // admin2 signed gives nothing, and nothing new is accepted.
    assert!(access(&env, "member").is_empty());
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[roster(
                ORG,
                4,
                Some(&chain[2]),
                &["admin2"],
                "admin2",
                T0 + 7000,
            )]),
            memberships: values(&[membership(
                "member2",
                ProjectRole::Viewer,
                "admin2",
                3,
                T0 + 3100,
            )]),
            ..Default::default()
        },
    );
    assert_eq!(refused_codes(&report), ["org_frozen", "org_frozen"]);
    // Signing an attachment on the other branch needs an explicit choice.
    let on_fork = attachment_with(|b| {
        b.attachment_id = B64.encode([9u8; 16]);
        b.roster_pin = pin(&fork);
    });
    let fork_chain = vec![chain[0].clone(), chain[1].clone(), fork.clone()];
    let (status, body) = attach(&env, &on_fork, &fork_chain, false).await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_fork")));
    // Choosing a pin below the fork resolves nothing.
    let low = attachment_with(|b| {
        b.attachment_id = B64.encode([10u8; 16]);
        b.roster_pin = pin(&chain[0]);
    });
    let (status, body) = attach(&env, &low, &fork_chain, true).await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_fork")));
    // The owner re-attaches with a pin on the branch they choose.
    let (status, body) = attach(&env, &on_fork, &fork_chain, true).await;
    assert_eq!(status, 200, "{body}");
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["orgs"][0]["frozen"], false);
    assert_eq!(list["orgs"][0]["rosterHash"], org::roster_hash(&fork));
    assert_eq!(list["orgs"][0]["ownerPin"]["revision"], 3);
    // admin2 is no admin on the chosen branch: what admin2 signed gives nothing.
    assert!(access(&env, "member").is_empty());
    // Replaying the other branch at or below the owner's pin does not freeze again.
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[chain[2].clone()]),
            ..Default::default()
        },
    );
    assert_eq!(refused_codes(&report), ["roster_not_owner_branch"]);
    assert!(report.frozen.is_empty());
    let resigned = membership("member", ProjectRole::Contributor, "outsider", 3, T0 + 9000);
    assert_eq!(ingest_now(&env, memberships(&[resigned])).accepted, 1);
    // Both attachments (pins r2 and r3') hold on the chosen branch.
    assert_eq!(access(&env, "member").len(), 2);
}

#[tokio::test]
async fn an_unbound_device_stores_nothing_and_the_relay_decides() {
    let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    owner_trust::remember_device(&state, DEVICE).unwrap();
    let chain = chain_records();
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    let report = state
        .db
        .with(|c| {
            ingest(
                c,
                &OrgStateInput {
                    rosters: values(&chain),
                    memberships: values(&[m]),
                    ..Default::default()
                },
                owner_trust::now(),
            )
        })
        .unwrap();
    assert!(report.ignored && !report.changed);
    let a = attachment_with(|_| {});
    let (request, key, aad) = encrypted(
        &state,
        "PUT",
        &format!("/api/transport/project-attachments/{}", a.attachment_id),
        json!({"attachment":a,"rosters":chain}),
        None,
    );
    let (status, body) = decoded(
        crate::tunnel::forward_local(&state, request, None).await,
        &key,
        &aad,
    );
    assert_eq!(
        (status, &body["code"]),
        (401, &json!("browser_registration_required"))
    );
    state
        .db
        .with(|c| {
            for table in ["org_rosters", "project_attachments", "project_memberships"] {
                assert_eq!(
                    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, u64>(0))?,
                    0
                );
            }
            assert_eq!(summary(c, owner_trust::now())?["attachments"], json!([]));
            Ok(())
        })
        .unwrap();
    assert!(owner_trust::binding_status(&state.config.database_url)
        .unwrap()
        .get("projects")
        .is_none());
}

#[tokio::test]
async fn bind_reset_forgets_attachments_but_keeps_org_tombstones() {
    let env = env().await;
    let a = attachment_with(|_| {});
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    let (cert, _) = member_browser("member");
    assert_eq!(register(&env, &cert, &[m]).await.0, 200);
    let other = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "admin2",
        3,
    );
    assert_eq!(
        ingest_now(
            &env,
            OrgStateInput {
                revocations: values(&[other]),
                ..Default::default()
            }
        )
        .accepted,
        1
    );
    owner_trust::reset_account_trust(&env.state.config.database_url).unwrap();
    env.state
        .db
        .with(|c| {
            for table in [
                "org_rosters",
                "org_trust_state",
                "project_attachments",
                "project_memberships",
                "project_approvals",
                "browser_registrations",
            ] {
                assert_eq!(
                    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                        .get::<_, u64>(0))?,
                    0,
                    "{table}"
                );
            }
            assert_eq!(
                c.query_row("SELECT count(*) FROM org_revocations", [], |r| r
                    .get::<_, u64>(0))?,
                1
            );
            Ok(())
        })
        .unwrap();
    assert!(access(&env, "member").is_empty());
}

#[tokio::test]
async fn org_state_pushes_are_bounded_and_unknown_orgs_refused() {
    let env = env().await;
    let too_many = vec![json!({}); MAX_PUSH_ITEMS + 1];
    let (status, body) = push(&env, json!({"revocations":too_many})).await;
    assert_eq!((status, &body["code"]), (429, &json!("org_state_limit")));
    let (status, body) = push(&env, json!({"memberships":[membership("member", ProjectRole::Viewer, "admin2", 3, T0)], "rosters":[{"bad":true}]})).await;
    assert_eq!(status, 200);
    assert_eq!(body["refused"][0]["code"], "org_record_malformed");
    assert_eq!(body["refused"][1]["code"], "org_unknown");
    // A full table refuses single records; a revocation in the same push
    // still ends access, however many tombstones the device holds.
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let m = membership("member", ProjectRole::Viewer, "admin2", 3, T0 + 3000);
    assert_eq!(ingest_now(&env, memberships(&[m])).accepted, 1);
    assert_eq!(access(&env, "member").len(), 1);
    env.state
        .db
        .with(|c| {
            for n in 0..5000 {
                c.execute(
                    "INSERT INTO org_revocations VALUES(?1,'channel',?2,1,'{}')",
                    params![ORG, format!("seed-{n}")],
                )?;
            }
            for n in 0..MAX_MEMBERSHIPS {
                c.execute(
                    "INSERT INTO project_memberships VALUES(?1,?2,?3,?3,'{}',1)",
                    params![ORG, PROJECT, format!("seed-{n}")],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let r = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "admin2",
        3,
    );
    let m2 = membership("member2", ProjectRole::Viewer, "admin2", 3, T0 + 3000);
    let (status, body) = push(&env, json!({"memberships":[m2],"revocations":[r]})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["accepted"], 1);
    assert_eq!(body["refused"][0]["code"], "org_state_limit");
    assert!(access(&env, "member").is_empty());
    assert!(access(&env, "member2").is_empty());
}

#[tokio::test]
async fn the_relays_org_state_object_is_accepted_as_is() {
    let env = env().await;
    let chain = chain_records();
    let a = attachment_with(|a| a.roster_pin = pin(&chain[1]));
    assert_eq!(attach(&env, &a, &chain, false).await.0, 200);
    let fork = roster(
        ORG,
        3,
        Some(&chain[1]),
        &["founder", "outsider"],
        "founder",
        T0 + 2500,
    );
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    // `GET /relay/orgs/{orgId}/state`, verbatim, in the frame's `orgs` list.
    let state = json!({
        "orgId": ORG, "state": "frozen", "frozenAtRevision": 3,
        "rosters": chain, "forks": [fork], "revocations": [], "memberships": [m],
    });
    let report = ingest_now(
        &env,
        serde_json::from_value(json!({"type":"relay.org-state","orgs":[state.clone()]})).unwrap(),
    );
    // The certificate is offered after the fork froze the org, so it is refused.
    assert_eq!(report.frozen, [ORG]);
    assert_eq!(refused_codes(&report), ["org_fork", "org_frozen"]);
    // The same object also works flat, as the body of `PUT /api/transport/org-state`.
    let (status, again) = push(&env, state).await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["refusedCount"], 2);
}

// ---------------------------------------------------------------------------
// Review regressions (#202)

fn tombstones(env: &Env) -> u64 {
    env.state
        .db
        .with(|c| Ok(c.query_row("SELECT count(*) FROM org_revocations", [], |r| r.get(0))?))
        .unwrap()
}
fn generation(env: &Env) -> i64 {
    env.state
        .db
        .with(|c| {
            Ok(
                c.query_row("SELECT generation FROM org_trust_generation", [], |r| {
                    r.get(0)
                })?,
            )
        })
        .unwrap()
}
fn revocations(items: &[OrgRevocation]) -> OrgStateInput {
    OrgStateInput {
        revocations: values(items),
        ..Default::default()
    }
}

#[tokio::test]
async fn removed_admins_irrelevant_subjects_and_future_dates_cannot_fill_or_misuse_tombstones() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(ingest_now(&env, memberships(&[m])).accepted, 1);
    // The founder, removed in r3, still verifies at r2 but is no admin now.
    let stale = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "founder",
        2,
    );
    assert_eq!(
        refused_codes(&ingest_now(&env, revocations(&[stale]))),
        ["org_signer_not_admin"]
    );
    assert_eq!(access(&env, "member").len(), 1);
    // A flood of subjects this device never held stores nothing.
    let flood: Vec<_> = (0..MAX_PUSH_ITEMS)
        .map(|n| {
            let key = B64.encode(Sha256::digest(format!("junk-{n}").as_bytes()));
            revocation(
                RevocationKind::Membership,
                &org::membership_subject(PROJECT, &key),
                T0 + 6000,
                "founder",
                2,
            )
        })
        .collect();
    let report = ingest_now(&env, revocations(&flood));
    assert_eq!(report.accepted, 0);
    assert_eq!(report.refused_count, MAX_PUSH_ITEMS as u64);
    assert!(refused_codes(&report)
        .iter()
        .all(|c| *c == "org_signer_not_admin"));
    let irrelevant = [
        revocation(
            RevocationKind::Membership,
            &membership_subject("stranger"),
            T0 + 6000,
            "admin2",
            3,
        ),
        revocation(
            RevocationKind::Attachment,
            &B64.encode([5u8; 16]),
            T0 + 6000,
            "admin2",
            3,
        ),
        revocation(RevocationKind::Project, PROJECT_B, T0 + 6000, "admin2", 3),
        revocation(
            RevocationKind::Channel,
            "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d",
            T0 + 6000,
            "admin2",
            3,
        ),
    ];
    // A current admin may end what this device does not hold yet: kept.
    assert_eq!(ingest_now(&env, revocations(&irrelevant)).accepted, 4);
    assert_eq!(tombstones(&env), 4);
    // A revocation dated after now would also end certificates not issued yet.
    let future = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        owner_trust::now() + 24 * 3600 * 1000,
        "admin2",
        3,
    );
    assert_eq!(
        refused_codes(&ingest_now(&env, revocations(&[future]))),
        ["org_revocation_future"]
    );
    assert_eq!(access(&env, "member").len(), 1);
    // A current admin's revocation always lands.
    let real = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "admin2",
        3,
    );
    assert_eq!(ingest_now(&env, revocations(&[real])).accepted, 1);
    assert!(access(&env, "member").is_empty());
    assert_eq!(tombstones(&env), 5);
}

#[tokio::test]
async fn the_branch_seen_first_gives_nothing_once_the_fork_is_known() {
    let env = env().await;
    let chain = chain_records();
    let a = attachment_with(|a| a.roster_pin = pin(&chain[1]));
    assert_eq!(attach(&env, &a, &chain[..2], false).await.0, 200);
    // The relay delivers the removed founder's r3 first and withholds the real one.
    let attacker = roster(
        ORG,
        3,
        Some(&chain[1]),
        &["founder", "outsider"],
        "founder",
        T0 + 2500,
    );
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[attacker]),
            memberships: values(&[membership(
                "member",
                ProjectRole::Contributor,
                "outsider",
                3,
                T0 + 3000,
            )]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 2, "{:?}", report.refused);
    let (cert, browser) = member_browser("member");
    assert_eq!(register(&env, &cert, &[]).await.0, 200);
    let p = principal("member", &cert);
    assert_eq!(
        member_call(&env, &p, &browser, "GET", "/api/threads/in-project").await,
        200
    );
    // The real r3 proves the fork: the member's access ends at once.
    let (status, report) = push(&env, json!({"rosters":[chain[2]]})).await;
    assert_eq!((status, &report["frozen"]), (200, &json!([ORG])));
    assert!(access(&env, "member").is_empty());
    assert!(!p.valid(&env.state));
    assert_eq!(
        member_call(&env, &p, &browser, "GET", "/api/threads/in-project").await,
        401
    );
}

#[tokio::test]
async fn admins_of_both_branches_keep_what_they_signed_through_a_fork() {
    let env = env().await;
    let r1 = roster(ORG, 1, None, &["founder"], "founder", T0);
    let r2 = roster(
        ORG,
        2,
        Some(&r1),
        &["founder", "admin2", "keeper"],
        "founder",
        T0 + 1000,
    );
    let r3 = roster(
        ORG,
        3,
        Some(&r2),
        &["admin2", "keeper"],
        "admin2",
        T0 + 2000,
    );
    let fork = roster(
        ORG,
        3,
        Some(&r2),
        &["founder", "keeper"],
        "founder",
        T0 + 2500,
    );
    let a = attachment_with(|a| a.roster_pin = pin(&r2));
    assert_eq!(attach(&env, &a, &[r1, r2, r3], false).await.0, 200);
    let report = ingest_now(
        &env,
        memberships(&[
            membership("member", ProjectRole::Contributor, "keeper", 3, T0 + 3000),
            membership("member2", ProjectRole::Contributor, "admin2", 3, T0 + 3000),
        ]),
    );
    assert_eq!(report.accepted, 2);
    assert_eq!(
        ingest_now(
            &env,
            OrgStateInput {
                rosters: values(&[fork]),
                ..Default::default()
            }
        )
        .frozen,
        [ORG]
    );
    assert_eq!(access(&env, "member").len(), 1);
    assert!(access(&env, "member2").is_empty());
}

#[tokio::test]
async fn certificates_are_kept_only_for_attached_projects_and_the_newest_replaces_older() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let mut elsewhere = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    elsewhere.project_id = PROJECT_B.into();
    elsewhere.signature = sign("admin2", &org::membership_signing_input(&elsewhere));
    assert_eq!(
        refused_codes(&ingest_now(&env, memberships(&[elsewhere]))),
        ["project_not_attached"]
    );
    let held = |env: &Env| -> u64 {
        env.state
            .db
            .with(
                |c| Ok(c.query_row("SELECT count(*) FROM project_memberships", [], |r| r.get(0))?),
            )
            .unwrap()
    };
    assert_eq!(held(&env), 0);
    let newer = membership("member", ProjectRole::Viewer, "admin2", 3, T0 + 5000);
    let older = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 4000);
    assert_eq!(ingest_now(&env, memberships(&[newer])).accepted, 1);
    let report = ingest_now(&env, memberships(&[older]));
    assert_eq!((report.accepted, report.unchanged), (0, 1));
    let newest = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 6000);
    assert_eq!(ingest_now(&env, memberships(&[newest])).accepted, 1);
    assert_eq!(held(&env), 1);
    assert_eq!(access(&env, "member")[0].thread_access, "control");
}

#[tokio::test]
async fn a_push_of_bad_signatures_is_cut_off_and_duplicates_cost_nothing() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let junk: Vec<_> = (0..MAX_PUSH_ITEMS as i64)
        .map(|n| {
            let mut m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
            m.issued_at = T0 + 3000 + n;
            m
        })
        .collect();
    // Each record is distinct (issuedAt changed after signing) and fails to verify.
    let junk: Vec<_> = junk.into_iter().skip(1).collect();
    let (cert, _) = member_browser("member");
    let mut body = serde_json::to_value(&cert).unwrap();
    body["memberships"] = json!(junk);
    let started = std::time::Instant::now();
    let report = ingest_now(&env, memberships(&junk));
    assert_eq!(report.refused_count, junk.len() as u64);
    let codes = refused_codes(&report);
    assert!(codes[..MAX_BAD_SIGNATURES as usize]
        .iter()
        .all(|c| *c == "org_bad_signature"));
    assert!(codes[MAX_BAD_SIGNATURES as usize..]
        .iter()
        .all(|c| *c == "org_state_budget"));
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    // The browser registration path carries the same limit.
    let (request, key, aad) = encrypted(&env.state, "POST", "/api/transport/browser", body, None);
    let (status, _) = decoded(
        crate::tunnel::forward_local(&env.state, request, None).await,
        &key,
        &aad,
    );
    assert_eq!(status, 403);
    // The same valid record many times is verified once.
    let good = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 2000);
    let report = ingest_now(&env, memberships(&vec![good; 500]));
    assert_eq!((report.accepted, report.unchanged), (1, 499));
}

#[tokio::test]
async fn widening_an_attachment_under_its_id_needs_the_members_approved_again() {
    let env = env().await;
    let read = Ceiling {
        thread_access: ThreadAccess::Read,
        workspace_access: WorkspaceAccess::Read,
        can_create_threads: false,
    };
    let a = attachment_with(|a| {
        a.require_approval = true;
        a.ceiling = read;
    });
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    let approved = OrgStateInput {
        memberships: values(std::slice::from_ref(&m)),
        approvals: values(&[approval(&a, &m)]),
        ..Default::default()
    };
    assert_eq!(ingest_now(&env, approved).accepted, 2);
    assert_eq!(access(&env, "member")[0].thread_access, "read");
    let wider = attachment_with(|a| a.require_approval = true);
    assert_eq!(attach(&env, &wider, &chain_records(), false).await.0, 200);
    assert!(access(&env, "member").is_empty());
    let again = OrgStateInput {
        approvals: values(&[approval(&wider, &m)]),
        ..Default::default()
    };
    assert_eq!(ingest_now(&env, again).accepted, 1);
    assert_eq!(access(&env, "member")[0].thread_access, "control");
    // Narrowing keeps the approvals.
    let narrower = attachment_with(|a| {
        a.require_approval = true;
        a.ceiling = read;
        a.created_at = T0 + 4500;
    });
    assert_eq!(
        attach(&env, &narrower, &chain_records(), false).await.0,
        200
    );
    assert_eq!(access(&env, "member")[0].thread_access, "read");
}

#[tokio::test]
async fn replayed_fork_evidence_and_refused_attaches_write_nothing() {
    let env = env().await;
    let chain = chain_records();
    let a = attachment_with(|a| a.roster_pin = pin(&chain[1]));
    assert_eq!(attach(&env, &a, &chain, false).await.0, 200);
    let fork = roster(
        ORG,
        3,
        Some(&chain[1]),
        &["founder", "outsider"],
        "founder",
        T0 + 2500,
    );
    // The owner signs an attachment on the other branch without choosing it:
    // refused, and nothing of it is kept.
    let on_fork = attachment_with(|b| {
        b.attachment_id = B64.encode([9u8; 16]);
        b.roster_pin = pin(&fork);
    });
    let before = generation(&env);
    let (status, body) = attach(
        &env,
        &on_fork,
        &[chain[0].clone(), chain[1].clone(), fork.clone()],
        false,
    )
    .await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_fork")));
    assert_eq!(generation(&env), before);
    let push_fork = || OrgStateInput {
        rosters: values(std::slice::from_ref(&fork)),
        ..Default::default()
    };
    assert_eq!(ingest_now(&env, push_fork()).frozen, [ORG]);
    let frozen = generation(&env);
    let replay = ingest_now(&env, push_fork());
    assert!(!replay.changed && replay.frozen.is_empty());
    assert_eq!(generation(&env), frozen);
}

// ---------------------------------------------------------------------------
// Second review (#202)

fn bad_signature(mut r: OrgRevocation) -> OrgRevocation {
    r.signature = sign("outsider", &org::revocation_signing_input(&r));
    r
}

#[tokio::test]
async fn a_member_removed_before_this_device_saw_them_cannot_come_back() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let old = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    // The revocation arrives before the certificate it ends.
    let removal = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "admin2",
        3,
    );
    assert_eq!(ingest_now(&env, revocations(&[removal])).accepted, 1);
    let (cert, _) = member_browser("member");
    assert_eq!(
        register(&env, &cert, std::slice::from_ref(&old)).await.0,
        403
    );
    assert_eq!(
        refused_codes(&ingest_now(&env, memberships(&[old]))),
        ["org_revoked"]
    );
    assert!(access(&env, "member").is_empty());
}

#[tokio::test]
async fn a_project_closed_or_a_member_removed_before_attaching_is_never_honoured() {
    let env = env().await;
    let chain = chain_records();
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain, false)
            .await
            .0,
        200
    );
    // Another project of the same org, closed before the owner attached it.
    let closed = revocation(RevocationKind::Project, PROJECT_B, T0 + 6000, "admin2", 3);
    assert_eq!(ingest_now(&env, revocations(&[closed])).accepted, 1);
    let b = attachment_with(|b| {
        b.attachment_id = B64.encode([9u8; 16]);
        b.project_id = PROJECT_B.into();
    });
    let (status, body) = attach(&env, &b, &chain, false).await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_revoked")));

    // A device that never knew the org: the attach request carries the org's
    // revocations, applied before anyone can register.
    let fresh = env_without_attachment().await;
    let a = attachment_with(|_| {});
    let close = revocation(RevocationKind::Project, PROJECT, T0 + 6000, "admin2", 3);
    let (status, body) = owner_call(
        &fresh,
        "PUT",
        &format!("/api/transport/project-attachments/{}", a.attachment_id),
        json!({"attachment":a,"rosters":chain,"revocations":[close]}),
    )
    .await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_revoked")));
    let removal = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 6000,
        "admin2",
        3,
    );
    let (status, _) = owner_call(
        &fresh,
        "PUT",
        &format!("/api/transport/project-attachments/{}", a.attachment_id),
        json!({"attachment":a,"rosters":chain,"revocations":[removal]}),
    )
    .await;
    assert_eq!(status, 200);
    let old = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    let (cert, _) = member_browser("member");
    assert_eq!(register(&fresh, &cert, &[old]).await.0, 403);
}

async fn env_without_attachment() -> Env {
    self::env().await
}

#[tokio::test]
async fn a_former_admins_revocation_is_refused_and_the_remaining_admins_resign_it() {
    let env = env().await;
    let chain = chain_records();
    let r4 = roster(
        ORG,
        4,
        Some(&chain[2]),
        &["admin2", "admin3"],
        "admin2",
        T0 + 7000,
    );
    let r5 = roster(ORG, 5, Some(&r4), &["admin3"], "admin3", T0 + 9000);
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain, false)
            .await
            .0,
        200
    );
    let m = membership("member", ProjectRole::Contributor, "admin3", 4, T0 + 7500);
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[r4]),
            memberships: values(&[m]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 2, "{:?}", report.refused);
    // admin2 is removed in the same push; its revocation is dated before that,
    // but its own date is no evidence: refused.
    let by_admin2 = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 8000,
        "admin2",
        4,
    );
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[r5]),
            revocations: values(std::slice::from_ref(&by_admin2)),
            ..Default::default()
        },
    );
    assert_eq!(refused_codes(&report), ["org_signer_not_admin"]);
    assert_eq!(access(&env, "member").len(), 1);
    // The device already had the removal: still refused.
    assert_eq!(
        refused_codes(&ingest_now(&env, revocations(&[by_admin2]))),
        ["org_signer_not_admin"]
    );
    // The remaining admin re-signs it.
    let resigned = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 9500,
        "admin3",
        5,
    );
    assert_eq!(ingest_now(&env, revocations(&[resigned])).accepted, 1);
    assert!(access(&env, "member").is_empty());
}

#[tokio::test]
async fn a_former_admin_cannot_backdate_a_project_closure() {
    let env = env().await;
    let a = attachment_with(|_| {});
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(ingest_now(&env, memberships(&[m])).accepted, 1);
    // The founder was an admin at r2 (removed at r3, T0 + 2000) and dates the
    // closure before the removal.
    let closure = revocation(RevocationKind::Project, PROJECT, T0 + 1500, "founder", 2);
    assert_eq!(
        refused_codes(&ingest_now(&env, revocations(&[closure]))),
        ["org_signer_not_admin"]
    );
    assert_eq!(tombstones(&env), 0);
    assert_eq!(access(&env, "member").len(), 1);
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"][0]["status"], "live");
}

#[tokio::test]
async fn a_removed_admins_unheld_tombstones_never_crowd_out_a_current_admin() {
    let env = env().await;
    let chain = chain_records();
    let r4 = roster(
        ORG,
        4,
        Some(&chain[2]),
        &["admin2", "admin3"],
        "admin2",
        T0 + 7000,
    );
    let r5 = roster(ORG, 5, Some(&r4), &["admin3"], "admin3", T0 + 9000);
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain, false)
            .await
            .0,
        200
    );
    assert_eq!(
        ingest_now(
            &env,
            OrgStateInput {
                rosters: values(&[r4]),
                ..Default::default()
            }
        )
        .accepted,
        1
    );
    let unheld = |n: usize, signer: &str, revision: u64| {
        let key = B64.encode(Sha256::digest(format!("unseen-{signer}-{n}").as_bytes()));
        revocation(
            RevocationKind::Membership,
            &org::membership_subject(PROJECT, &key),
            T0 + 8000,
            signer,
            revision,
        )
    };
    let seed = |env: &Env, from: usize, to: usize| {
        let template = serde_json::to_value(unheld(0, "admin2", 4)).unwrap();
        env.state
            .db
            .with(|c| {
                for n in from..to {
                    let mut r = template.clone();
                    let subject = format!("{PROJECT}/seed-{n}");
                    r["subjectId"] = json!(subject);
                    c.execute(
                        "INSERT INTO org_revocations VALUES(?1,'membership',?2,?3,?4)",
                        params![ORG, subject, T0 + 8000, r.to_string()],
                    )?;
                }
                Ok(())
            })
            .unwrap();
    };
    // Two admins: each has half of the cap for subjects this device does not
    // hold; past it, the signer's own oldest one gives way.
    seed(&env, 0, (MAX_REVOCATIONS / 2) as usize);
    let report = ingest_now(&env, revocations(&[unheld(1, "admin2", 4)]));
    assert_eq!(report.accepted, 1, "{:?}", refused_codes(&report));
    assert_eq!(tombstones(&env), MAX_REVOCATIONS / 2);
    assert_eq!(
        ingest_now(&env, revocations(&[unheld(1, "admin3", 4)])).accepted,
        1
    );
    // The table full of a removed admin's tombstones: theirs give way.
    seed(
        &env,
        (MAX_REVOCATIONS / 2) as usize,
        MAX_REVOCATIONS as usize - 1,
    );
    assert_eq!(tombstones(&env), MAX_REVOCATIONS);
    assert_eq!(
        ingest_now(
            &env,
            OrgStateInput {
                rosters: values(&[r5]),
                ..Default::default()
            }
        )
        .accepted,
        1
    );
    let unseen = membership("member", ProjectRole::Contributor, "admin3", 5, T0 + 3000);
    let removal = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 9500,
        "admin3",
        5,
    );
    assert_eq!(ingest_now(&env, revocations(&[removal])).accepted, 1);
    assert_eq!(tombstones(&env), MAX_REVOCATIONS);
    // The member removed before this device saw them stays out.
    assert_eq!(
        refused_codes(&ingest_now(&env, memberships(&[unseen]))),
        ["org_revoked"]
    );
}

#[tokio::test]
async fn an_attach_with_an_invalid_revocation_list_stores_nothing() {
    let env = env().await;
    let a = attachment_with(|_| {});
    let chain = chain_records();
    let before = generation(&env);
    let path = format!("/api/transport/project-attachments/{}", a.attachment_id);
    let put = |body: Value| owner_call(&env, "PUT", &path, body);
    let forged = bad_signature(revocation(
        RevocationKind::Project,
        PROJECT_B,
        T0 + 6000,
        "admin2",
        3,
    ));
    let (status, body) = put(json!({"attachment":a,"rosters":chain,"revocations":[forged]})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("org_bad_signature"))
    );
    let (status, body) = put(
        json!({"attachment":a,"rosters":chain,"revocations":vec![json!({}); MAX_PUSH_ITEMS + 1]}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (429, Some("org_state_limit"))
    );
    let (status, _) =
        put(json!({"attachment":a,"rosters":chain,"revocations":[{"bad":true}]})).await;
    assert_eq!(status, 400);
    assert_eq!(generation(&env), before);
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"], json!([]));
}

#[tokio::test]
async fn future_dated_certificates_and_channels_are_refused_and_revocations_win() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let now = owner_trust::now();
    let far = membership(
        "member",
        ProjectRole::Contributor,
        "admin2",
        3,
        now + 3600 * 1000,
    );
    assert_eq!(
        refused_codes(&ingest_now(&env, memberships(&[far]))),
        ["org_record_future"]
    );
    let mut ch = ProjectChannel {
        version: 1,
        channel_id: "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d".into(),
        org_id: ORG.into(),
        project_a: PROJECT.into(),
        project_b: PROJECT_B.into(),
        direction: pockymoe_protocol::org::ChannelDirection::Both,
        created_at: now + 3600 * 1000,
        roster_revision: 3,
        signer_account_key_id: kid("admin2"),
        signature: String::new(),
    };
    ch.signature = sign("admin2", &org::channel_signing_input(&ch));
    let report = ingest_now(
        &env,
        OrgStateInput {
            channels: values(&[ch]),
            ..Default::default()
        },
    );
    assert_eq!(refused_codes(&report), ["org_record_future"]);
    // Within the clock skew a certificate is taken, and a revocation dated
    // after it ends it.
    let near = membership(
        "member",
        ProjectRole::Contributor,
        "admin2",
        3,
        now + 60 * 1000,
    );
    assert_eq!(ingest_now(&env, memberships(&[near])).accepted, 1);
    assert_eq!(access(&env, "member").len(), 1);
    let removal = revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        now + 120 * 1000,
        "admin2",
        3,
    );
    assert_eq!(ingest_now(&env, revocations(&[removal])).accepted, 1);
    assert!(access(&env, "member").is_empty());
}

#[tokio::test]
async fn forged_records_cost_a_few_checks_per_subject_and_never_the_shared_budget() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(ingest_now(&env, memberships(&[m])).accepted, 1);
    let subject = membership_subject("member");
    // More than the shared budget of forgeries on a held subject, plus a
    // forged certificate: only a few per subject are checked, and the
    // certificate is still verified (the budget is untouched).
    let forged: Vec<_> = (0..2 * MAX_BAD_SIGNATURES as i64)
        .map(|n| {
            bad_signature(revocation(
                RevocationKind::Membership,
                &subject,
                T0 + 7000 + n,
                "admin2",
                3,
            ))
        })
        .collect();
    let mut cert = membership("member2", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    cert.signature = sign("outsider", &org::membership_signing_input(&cert));
    let report = ingest_now(
        &env,
        OrgStateInput {
            revocations: values(&forged),
            memberships: values(&[cert]),
            ..Default::default()
        },
    );
    let codes = refused_codes(&report);
    assert_eq!(
        codes.iter().filter(|c| **c == "org_bad_signature").count(),
        5,
        "{codes:?}"
    );
    assert_eq!(report.unchanged, forged.len() as u64 - 4);
    assert_eq!(access(&env, "member").len(), 1);
    // The real revocation, from another delivery, is not held back.
    let real = revocation(RevocationKind::Membership, &subject, T0 + 6000, "admin2", 3);
    assert_eq!(ingest_now(&env, revocations(&[real])).accepted, 1);
    assert!(access(&env, "member").is_empty());
}

#[tokio::test]
async fn unheld_revocations_past_the_cap_replace_the_signers_oldest_and_held_ones_land() {
    let env = env().await;
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain_records(), false)
            .await
            .0,
        200
    );
    let m = membership("member", ProjectRole::Contributor, "admin2", 3, T0 + 3000);
    assert_eq!(ingest_now(&env, memberships(&[m])).accepted, 1);
    // A current admin's own unheld tombstones fill the cap.
    let template = serde_json::to_value(revocation(
        RevocationKind::Channel,
        PROJECT_B,
        1,
        "admin2",
        3,
    ))
    .unwrap();
    env.state
        .db
        .with(|c| {
            for n in 0..MAX_REVOCATIONS {
                c.execute(
                    "INSERT INTO org_revocations VALUES(?1,'channel',?2,1,?3)",
                    params![ORG, format!("seed-{n}"), template.to_string()],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let subject = membership_subject("member");
    let report = ingest_now(
        &env,
        revocations(&[
            revocation(
                RevocationKind::Membership,
                &membership_subject("stranger"),
                T0 + 6000,
                "admin2",
                3,
            ),
            revocation(RevocationKind::Membership, &subject, T0 + 6000, "admin2", 3),
        ]),
    );
    // The signer's own oldest unheld tombstone made room.
    assert_eq!(report.accepted, 2, "{:?}", refused_codes(&report));
    assert_eq!(tombstones(&env), MAX_REVOCATIONS + 1);
    assert!(access(&env, "member").is_empty());
}

// ---------------------------------------------------------------------------
// Fourth review (#202)

/// Seed tombstones signed by `signer`; `held` ones also get a stored
/// certificate for their subject.
fn seed_tombstones(env: &Env, signer: &str, from: usize, to: usize, held: bool) {
    let template = serde_json::to_value(revocation(
        RevocationKind::Membership,
        &membership_subject("member"),
        T0 + 8000,
        signer,
        4,
    ))
    .unwrap();
    env.state
        .db
        .with(|c| {
            for n in from..to {
                let key = format!("{signer}-{n}");
                let subject = format!("{PROJECT}/{key}");
                let mut r = template.clone();
                r["subjectId"] = json!(subject);
                c.execute(
                    "INSERT INTO org_revocations VALUES(?1,'membership',?2,?3,?4)",
                    params![ORG, subject, T0 + 8000, r.to_string()],
                )?;
                if held {
                    c.execute(
                        "INSERT INTO project_memberships VALUES(?1,?2,?3,?3,'{}',?4)",
                        params![ORG, PROJECT, key, T0 + 9000],
                    )?;
                }
            }
            Ok(())
        })
        .unwrap();
}

fn tombstones_of(env: &Env, signer: &str) -> u64 {
    env.state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM org_revocations WHERE json_extract(revocation_json,'$.signerAccountKeyId')=?1",
                [kid(signer)],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}

async fn two_admin_env() -> Env {
    let env = env().await;
    let chain = chain_records();
    let r4 = roster(
        ORG,
        4,
        Some(&chain[2]),
        &["admin2", "admin3"],
        "admin2",
        T0 + 7000,
    );
    assert_eq!(
        attach(&env, &attachment_with(|_| {}), &chain, false)
            .await
            .0,
        200
    );
    let report = ingest_now(
        &env,
        OrgStateInput {
            rosters: values(&[r4]),
            ..Default::default()
        },
    );
    assert_eq!(report.accepted, 1);
    env
}

fn unheld(n: usize, signer: &str) -> OrgRevocation {
    let key = B64.encode(Sha256::digest(format!("unseen-{signer}-{n}").as_bytes()));
    revocation(
        RevocationKind::Membership,
        &org::membership_subject(PROJECT, &key),
        T0 + 8000,
        signer,
        4,
    )
}

#[tokio::test]
async fn tombstones_of_held_subjects_do_not_use_an_admins_share() {
    let env = two_admin_env().await;
    // 2100 revocations of members this device holds, more than admin2's share
    // (2048 now that admin3 joined): a new unheld one is still taken.
    seed_tombstones(&env, "admin2", 0, 2100, true);
    let report = ingest_now(&env, revocations(&[unheld(0, "admin2")]));
    assert_eq!(report.accepted, 1, "{:?}", refused_codes(&report));
}

#[tokio::test]
async fn past_its_share_an_admins_own_oldest_unheld_tombstone_gives_way() {
    let env = two_admin_env().await;
    let share = (MAX_REVOCATIONS / 2) as usize;
    let report = ingest_now(
        &env,
        revocations(&(0..share).map(|n| unheld(n, "admin2")).collect::<Vec<_>>()),
    );
    assert_eq!(
        report.accepted,
        share as u64,
        "{:?}",
        refused_codes(&report)
    );
    let oldest: String = env
        .state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT subject_id FROM org_revocations ORDER BY rowid LIMIT 1",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    let report = ingest_now(&env, revocations(&[unheld(99_999, "admin2")]));
    assert_eq!(report.accepted, 1, "{:?}", refused_codes(&report));
    assert_eq!(tombstones_of(&env, "admin2"), share as u64);
    let gone: bool = env
        .state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM org_revocations WHERE subject_id=?1)",
                [&oldest],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert!(gone);
}

#[tokio::test]
async fn an_attach_skips_a_former_admins_revocation_and_still_refuses_other_orgs() {
    let env = env().await;
    let a = attachment_with(|_| {});
    let chain = chain_records();
    let path = format!("/api/transport/project-attachments/{}", a.attachment_id);
    let stale = revocation(RevocationKind::Project, PROJECT, T0 + 1500, "founder", 2);
    let (status, body) = owner_call(
        &env,
        "PUT",
        &path,
        json!({"attachment":a,"rosters":chain,"revocations":[stale]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(tombstones(&env), 0);
    let (_, list) = owner_call(
        &env,
        "GET",
        "/api/transport/project-attachments",
        Value::Null,
    )
    .await;
    assert_eq!(list["attachments"][0]["status"], "live");
    let mut other = revocation(RevocationKind::Project, PROJECT, T0 + 6000, "admin2", 3);
    other.org_id = OTHER_ORG.into();
    other.signature = sign("admin2", &org::revocation_signing_input(&other));
    let (status, body) = owner_call(
        &env,
        "PUT",
        &path,
        json!({"attachment":a,"rosters":chain,"revocations":[other]}),
    )
    .await;
    assert_eq!((status, body["code"].as_str()), (400, Some("org_mismatch")));
}

#[tokio::test]
async fn sandbox_and_provisioner_revocations_are_refused_on_devices() {
    let env = env().await;
    let a = attachment_with(|_| {});
    assert_eq!(attach(&env, &a, &chain_records(), false).await.0, 200);
    let sandbox = revocation(
        RevocationKind::Sandbox,
        "CQkJCQkJCQkJCQkJCQkJCQ/1",
        T0 + 6000,
        "admin2",
        3,
    );
    let provisioner = revocation(
        RevocationKind::Provisioner,
        "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk",
        T0 + 6000,
        "admin2",
        3,
    );
    let (status, report) = push(&env, json!({"revocations":[sandbox, provisioner]})).await;
    assert_eq!((status, &report["accepted"]), (200, &json!(0)));
    let codes: Vec<_> = report["refused"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["code"].clone())
        .collect();
    assert_eq!(
        codes,
        [json!("org_record_invalid"), json!("org_record_invalid")]
    );
}

#[tokio::test]
async fn org_device_install_policy_clamping_terminal_acl_and_revocation() {
    use pockymoe_protocol::org::{OrgDeviceAccess, OrgDeviceMemberOverride, OrgDeviceVisibility};

    let env = env().await;
    // The thread the terminal checks below name (a control action on a thread
    // the device does not know is refused).
    env.state
        .db
        .with(|c| {
            c.execute("INSERT INTO threads(id,workspace_id,provider,title,source,status,created_at,updated_at) VALUES('t1','w','codex','T','web','idle','now','now')", [])?;
            Ok(())
        })
        .unwrap();
    let chain = chain_records();
    let head_pin = pin(chain.last().unwrap());
    let now = owner_trust::now();
    let od_id = B64.encode([77u8; 16]);

    // 1. Owner installs OrgDeviceRecord with allowTerminal: false via PUT /api/transport/org-devices/{id}.
    let mut rec = OrgDeviceRecord {
        version: 1,
        org_device_id: od_id.clone(),
        org_id: ORG.into(),
        device_id: DEVICE.into(),
        scope: AttachmentScope::Device,
        workspace_id: None,
        ceiling: OrgDeviceAccess {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Write,
            can_create_threads: true,
            allow_terminal: false,
        },
        roster_pin: head_pin.clone(),
        created_at: now,
        expires_at: None,
        owner_account_key_id: kid("owner"),
        signature: String::new(),
    };
    rec.signature = sign("owner", &org::org_device_signing_input(&rec));

    let path = format!("/api/transport/org-devices/{od_id}");
    let (status, body) = owner_call(
        &env,
        "PUT",
        &path,
        json!({"orgDevice": rec, "rosters": chain}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "live");

    // 2. Deliver confirmed org members over internal ingest (simulating relay.org-state tunnel frame).
    let member_acct = account("member");
    let outsider_acct = account("outsider");
    let member_state = OrgStateInput {
        org_id: Some(ORG.into()),
        members: Some(vec![
            json!({
                "userId": member_acct.user_id,
                "label": member_acct.label,
                "accountKeyId": member_acct.account_key_id,
                "accountPublicKey": member_acct.account_public_key,
            }),
            json!({
                "userId": outsider_acct.user_id,
                "label": outsider_acct.label,
                "accountKeyId": outsider_acct.account_key_id,
                "accountPublicKey": outsider_acct.account_public_key,
            }),
        ]),
        ..Default::default()
    };
    let rep = env
        .state
        .db
        .with(|c| ingest(c, &member_state, now))
        .unwrap();
    assert!(rep.changed);

    // Before any policy: confirmed org member gets allMembers read-only, never terminal.
    let member_principal = BrowserPrincipal {
        browser_id: "b-member".into(),
        account_key_id: member_acct.account_key_id.clone(),
        grantee_user_id: Some(member_acct.user_id.clone()),
    };
    let eff = crate::grants::effective_access(&env.state, &member_principal, None, None)
        .unwrap()
        .expect("default read-only access");
    assert_eq!(eff.thread_access, "read");
    assert!(!eff.allow_terminal);
    assert!(crate::grants::authorize_path(
        &env.state,
        &member_principal,
        "POST",
        "/api/threads/t1/shell"
    )
    .is_err());

    // 3. Push admin policy granting control + allowTerminal: true to member, denying outsider.
    let mut member_ids = vec![member_acct.user_id.clone(), outsider_acct.user_id.clone()];
    member_ids.sort();
    let mut pol = OrgDevicePolicyRecord {
        version: 1,
        org_id: ORG.into(),
        org_device_id: od_id.clone(),
        visibility: OrgDeviceVisibility::Members,
        project_ids: vec![],
        member_user_ids: member_ids,
        default_access: OrgDeviceAccess {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Read,
            can_create_threads: true,
            allow_terminal: true,
        },
        overrides: vec![OrgDeviceMemberOverride {
            user_id: outsider_acct.user_id.clone(),
            deny: true,
            thread_access: None,
            workspace_access: None,
            can_create_threads: None,
            allow_terminal: None,
        }],
        issued_at: now + 10,
        roster_revision: 3,
        signer_account_key_id: kid("admin2"),
        signature: String::new(),
    };
    pol.signature = sign("admin2", &org::org_device_policy_signing_input(&pol));
    let (status, rep) = push(&env, json!({"orgDevicePolicies": [pol]})).await;
    assert_eq!((status, rep["accepted"].as_u64()), (200, Some(1)), "{rep}");

    // Ceiling still has allowTerminal: false -> member gets control, NOT terminal!
    let eff = crate::grants::effective_access(&env.state, &member_principal, None, None)
        .unwrap()
        .unwrap();
    assert_eq!(eff.thread_access, "control");
    assert!(!eff.allow_terminal);
    assert!(crate::grants::authorize_path(
        &env.state,
        &member_principal,
        "POST",
        "/api/threads/t1/shell"
    )
    .is_err());

    // Outsider is denied by override.
    let outsider_principal = BrowserPrincipal {
        browser_id: "b-outsider".into(),
        account_key_id: outsider_acct.account_key_id.clone(),
        grantee_user_id: Some(outsider_acct.user_id.clone()),
    };
    assert!(
        crate::grants::effective_access(&env.state, &outsider_principal, None, None)
            .unwrap()
            .is_none()
    );

    // 4. Owner widens ceiling to allowTerminal: true -> now BOTH ceiling AND policy allow terminal!
    let mut rec2 = rec.clone();
    rec2.ceiling.allow_terminal = true;
    rec2.created_at = now + 20;
    rec2.signature = sign("owner", &org::org_device_signing_input(&rec2));
    let (status, rep) = push(&env, json!({"orgDevices": [rec2]})).await;
    assert_eq!((status, rep["accepted"].as_u64()), (200, Some(1)), "{rep}");

    let eff = crate::grants::effective_access(&env.state, &member_principal, None, None)
        .unwrap()
        .unwrap();
    assert!(eff.allow_terminal);
    assert!(crate::grants::authorize_path(
        &env.state,
        &member_principal,
        "POST",
        "/api/threads/t1/shell"
    )
    .is_ok());
    // Sign-in shell remains strictly owner-only!
    assert!(crate::grants::authorize_path(
        &env.state,
        &member_principal,
        "POST",
        "/api/shells/sign-in"
    )
    .is_err());

    // 5. GET /api/transport/org-devices shows the installed org device & policy.
    let (status, summary) =
        owner_call(&env, "GET", "/api/transport/org-devices", Value::Null).await;
    assert_eq!(status, 200);
    assert_eq!(summary["orgDevices"].as_array().unwrap().len(), 1);
    assert_eq!(summary["orgDevices"][0]["status"], "live");
    assert!(summary["orgDevices"][0]["policy"].is_object());

    // 6. Admin revokes the orgDevice -> access drops immediately!
    let rev = revocation(RevocationKind::OrgDevice, &od_id, now + 30, "admin2", 3);
    let (status, rep) = push(&env, json!({"revocations": [rev]})).await;
    assert_eq!((status, rep["accepted"].as_u64()), (200, Some(1)), "{rep}");
    assert!(
        crate::grants::effective_access(&env.state, &member_principal, None, None)
            .unwrap()
            .is_none()
    );

    // 7. Owner DELETE cleans up org_devices and org_device_policies.
    let (status, _) = owner_call(&env, "DELETE", &path, Value::Null).await;
    assert_eq!(status, 200);
    let (_, summary) = owner_call(&env, "GET", "/api/transport/org-devices", Value::Null).await;
    assert_eq!(summary["orgDevices"].as_array().unwrap().len(), 0);
}

#[test]
fn org_device_tables_reach_a_database_from_before_them_and_a_new_one() {
    use pockymoe_runtime::db::Database;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("org-devices.sqlite");
    let tables = [
        "org_devices",
        "org_device_policies",
        "org_confirmed_members",
    ];
    let check = |db: &Database| {
        db.with(|c| {
            assert_eq!(
                c.query_row(
                    "SELECT name FROM __remote_codex_runtime_migrations WHERE version=35",
                    [],
                    |r| r.get::<_, String>(0)
                )?,
                "device_org_devices"
            );
            for table in tables {
                let n: u64 =
                    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))?;
                assert_eq!(n, 0, "{table}");
            }
            // Writes move the generation that invalidates cached access.
            let generation = |c: &rusqlite::Connection| {
                c.query_row("SELECT generation FROM org_trust_generation", [], |r| {
                    r.get::<_, i64>(0)
                })
            };
            let before = generation(c)?;
            c.execute(
                "INSERT INTO org_confirmed_members VALUES('org','key','user','label','spki',1)",
                [],
            )?;
            c.execute("DELETE FROM org_confirmed_members", [])?;
            assert_eq!(generation(c)?, before + 2);
            Ok(())
        })
        .unwrap();
    };
    // A new database.
    let db = Database::open(&path).unwrap();
    check(&db);
    // A bound device from before org devices (version 34), with org trust rows.
    db.with(|c| {
        c.execute_batch(
            "DROP TABLE org_devices; DROP TABLE org_device_policies; DROP TABLE org_confirmed_members;
             DELETE FROM __remote_codex_runtime_migrations WHERE version>=35;",
        )?;
        c.execute(
            "INSERT INTO org_revocations VALUES('org','project','p',1,'{}')",
            [],
        )?;
        Ok(())
    })
    .unwrap();
    drop(db);
    for _ in 0..2 {
        let db = Database::open(&path).unwrap();
        check(&db);
        db.with(|c| {
            assert_eq!(
                c.query_row("SELECT count(*) FROM org_revocations", [], |r| r
                    .get::<_, u64>(0))?,
                1
            );
            Ok(())
        })
        .unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn org_device_terminals_reach_thread_shells_only_and_end_with_membership() {
    use crate::grants::{
        authorize_path, effective_access, websocket_event_allowed, websocket_message_allowed,
    };
    use pockymoe_protocol::org::{OrgDeviceAccess, OrgDeviceVisibility};

    let env = env().await;
    let chain = chain_records();
    let now = owner_trust::now();
    let od_id = B64.encode([78u8; 16]);
    let full = OrgDeviceAccess {
        thread_access: ThreadAccess::Control,
        workspace_access: WorkspaceAccess::Write,
        can_create_threads: true,
        allow_terminal: true,
    };
    let mut rec = OrgDeviceRecord {
        version: 1,
        org_device_id: od_id.clone(),
        org_id: ORG.into(),
        device_id: DEVICE.into(),
        scope: AttachmentScope::Device,
        workspace_id: None,
        ceiling: full,
        roster_pin: pin(chain.last().unwrap()),
        created_at: now,
        expires_at: None,
        owner_account_key_id: kid("owner"),
        signature: String::new(),
    };
    rec.signature = sign("owner", &org::org_device_signing_input(&rec));
    let mut policy = OrgDevicePolicyRecord {
        version: 1,
        org_id: ORG.into(),
        org_device_id: od_id.clone(),
        visibility: OrgDeviceVisibility::AllMembers,
        project_ids: vec![],
        member_user_ids: vec![],
        default_access: full,
        overrides: vec![],
        issued_at: now,
        roster_revision: 3,
        signer_account_key_id: kid("admin2"),
        signature: String::new(),
    };
    policy.signature = sign("admin2", &org::org_device_policy_signing_input(&policy));
    let (status, body) = owner_call(
        &env,
        "PUT",
        &format!("/api/transport/org-devices/{od_id}"),
        json!({"orgDevice": rec, "policy": policy, "rosters": chain}),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    let who = |name: &str| BrowserPrincipal {
        browser_id: format!("browser-{name}"),
        account_key_id: kid(name),
        grantee_user_id: Some(account(name).user_id),
    };
    let member = who("member");
    let members = |names: &[&str]| OrgStateInput {
        org_id: Some(ORG.into()),
        members: Some(
            names
                .iter()
                .map(|name| {
                    let a = account(name);
                    json!({
                        "userId": a.user_id,
                        "label": a.label,
                        "accountKeyId": a.account_key_id,
                        "accountPublicKey": a.account_public_key,
                    })
                })
                .collect(),
        ),
        ..Default::default()
    };
    let reaches = |p: &BrowserPrincipal| {
        effective_access(&env.state, p, Some("in-project"), None)
            .unwrap()
            .is_some()
    };
    // Before the relay names any member, only the roster's admins count.
    assert!(!reaches(&member));
    assert!(reaches(&who("admin2")));
    ingest_now(&env, members(&["member"]));
    assert!(reaches(&member));
    let access = effective_access(&env.state, &member, Some("in-project"), None)
        .unwrap()
        .unwrap();
    assert!(access.allow_terminal);

    // A thread's terminal is reachable; a harness sign-in terminal, which
    // belongs to no thread, stays the owner's on every path.
    let cwd = env.state.config.workspace_root.join(WORKSPACE);
    let cwd = cwd.to_str().unwrap();
    let (thread_shell, _) = crate::shells::hub()
        .create("in-project", WORKSPACE, cwd, 80, 24, None)
        .unwrap();
    let (sign_in_shell, _) = crate::shells::hub()
        .create_sign_in(
            crate::shells::ShellProgram {
                program: "/bin/sh".into(),
                args: vec!["-c".into(), "sleep 30".into()],
                env: Vec::new(),
                env_remove: Vec::new(),
                sign_in: "org-device-test".into(),
                profile: None,
                full_env: None,
            },
            cwd,
            80,
            24,
            Box::new(|_| {}),
        )
        .unwrap();
    for (shell, allowed) in [(&thread_shell, true), (&sign_in_shell, false)] {
        for (method, path) in [
            ("PATCH", format!("/api/shells/{shell}")),
            ("POST", format!("/api/shells/{shell}/terminate")),
        ] {
            assert_eq!(
                authorize_path(&env.state, &member, method, &path).is_ok(),
                allowed,
                "{method} {path}"
            );
        }
        for kind in ["shell.attach", "shell.input", "shell.resize"] {
            assert_eq!(
                websocket_message_allowed(
                    &env.state,
                    &member,
                    None,
                    &json!({"type": kind, "shellId": shell})
                ),
                allowed,
                "{kind}"
            );
        }
        assert_eq!(
            websocket_event_allowed(
                &env.state,
                &member,
                None,
                &json!({"type": "shell.output", "shellId": shell, "payload": {"data": "x"}})
            ),
            allowed
        );
    }
    crate::shells::hub().terminate(&sign_in_shell).unwrap();

    // The relay's next list without the member (or an empty one) ends access
    // at once; it does not fall back to anything else.
    ingest_now(&env, members(&["outsider"]));
    assert!(!reaches(&member));
    assert!(authorize_path(
        &env.state,
        &member,
        "PATCH",
        &format!("/api/shells/{thread_shell}")
    )
    .is_err());
    ingest_now(&env, members(&["member"]));
    assert!(reaches(&member));
    ingest_now(&env, members(&[]));
    assert!(!reaches(&member));
    crate::shells::hub().terminate(&thread_shell).unwrap();
}
