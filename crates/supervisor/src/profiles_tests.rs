//! Personal profiles over the encrypted device channel: which profile a new
//! thread gets, who may drive it, revocation, and the owner's list and delete.
use crate::grants::tests::{fixture, grant, grantee_material, register, request};
use crate::grants::{Grant, RelayRef};
use crate::owner_trust::{tests::session_key, BrowserPrincipal};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use p256::ecdsa::SigningKey;
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) struct Device {
    pub(crate) _dir: tempfile::TempDir,
    pub(crate) state: Arc<Supervisor>,
    pub(crate) owner: BrowserPrincipal,
    pub(crate) owner_key: SigningKey,
    /// Bob: a device grant with control, new threads and his own profile.
    pub(crate) bob: BrowserPrincipal,
    pub(crate) bob_key: SigningKey,
    pub(crate) bob_grant: Grant,
    /// Carol: the same grant without a profile.
    pub(crate) carol: BrowserPrincipal,
    pub(crate) carol_key: SigningKey,
    pub(crate) workspace: String,
}

pub(crate) fn device_grant(mut g: Grant, id: u8, own_profile: bool) -> Grant {
    g.grant_id = B64.encode([id; 16]);
    g.relay_ref = RelayRef {
        kind: "grant".into(),
        id: format!("grant-{id}"),
    };
    g.scope = "device".into();
    g.thread_id = None;
    g.workspace_id = None;
    g.workspace_scope = "all".into();
    g.thread_access = "control".into();
    g.can_create_threads = true;
    g.own_profile = own_profile;
    g.version = if own_profile { 2 } else { 1 };
    g
}

pub(crate) async fn put_grant(d: &Device, g: &Grant) {
    let path = format!("/api/transport/grants/{}", g.grant_id);
    let (status, body) = request(
        &d.state,
        Some(&d.owner),
        &d.owner_key,
        "PUT",
        &path,
        serde_json::to_value(g).unwrap(),
    )
    .await;
    assert_eq!(status, 200, "{body}");
}

pub(crate) async fn device() -> Device {
    let (dir, state, owner, share, _cert, bob_key, bob) = fixture().await;
    let owner_key = session_key();
    let workspace = state
        .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
            abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
            git_url: None,
            label: Some("Shared".into()),
        })
        .unwrap()
        .id;
    let (pin, _account, cert, carol_key) = grantee_material();
    let mut carol_grant = grant(pin);
    carol_grant.grantee.user_id = "carol".into();
    carol_grant.grantee.label = "Carol".into();
    let mut d = Device {
        _dir: dir,
        state,
        owner,
        owner_key,
        bob,
        bob_key,
        bob_grant: device_grant(share.clone(), 7, true),
        carol: BrowserPrincipal {
            browser_id: String::new(),
            account_key_id: carol_grant.grantee.account_key_id.clone(),
            grantee_user_id: Some("carol".into()),
        },
        carol_key,
        workspace,
    };
    put_grant(&d, &d.bob_grant.clone()).await;
    put_grant(&d, &device_grant(carol_grant, 9, false)).await;
    let (status, body) = register(&d.state, &cert).await;
    assert_eq!(status, 200, "{body}");
    d.carol.browser_id = body["browserId"].as_str().unwrap().into();
    d
}

#[derive(Clone, Copy)]
pub(crate) enum Who {
    Owner,
    Bob,
    Carol,
}

pub(crate) async fn call(
    d: &Device,
    who: Who,
    method: &str,
    path: &str,
    body: Value,
) -> (u64, Value) {
    let (p, key) = match who {
        Who::Owner => (&d.owner, &d.owner_key),
        Who::Bob => (&d.bob, &d.bob_key),
        Who::Carol => (&d.carol, &d.carol_key),
    };
    request(&d.state, Some(p), key, method, path, body).await
}

pub(crate) async fn start(d: &Device, who: Who) -> Value {
    let (status, body) = call(
        d,
        who,
        "POST",
        "/api/threads/start",
        json!({"workspaceId":d.workspace,"provider":"codex","model":"ios-e2e-stream","approvalMode":"yolo"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    body
}

async fn prompt(d: &Device, who: Who, thread: &str) -> (u64, Value) {
    call(
        d,
        who,
        "POST",
        &format!("/api/threads/{thread}/prompt"),
        json!({"prompt":"hello"}),
    )
    .await
}

pub(crate) fn code(response: &(u64, Value)) -> (u64, &str) {
    (response.0, response.1["code"].as_str().unwrap_or_default())
}

#[tokio::test]
async fn new_threads_are_pinned_to_their_creators_profile() {
    let d = device().await;
    assert!(d.state.profile_records().unwrap().is_empty());
    let owner = start(&d, Who::Owner).await;
    assert!(owner.get("profileUserId").is_none());
    // Carol's grant has no profile: her thread uses the owner's, as before.
    let carol = start(&d, Who::Carol).await;
    assert!(carol.get("profileUserId").is_none());
    assert!(d.state.profile_records().unwrap().is_empty());
    // Bob's first thread creates his profile directory.
    let bob = start(&d, Who::Bob).await;
    assert_eq!(bob["profileUserId"], "recipient");
    let records = d.state.profile_records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].user_id, "recipient");
    assert_eq!(records[0].label, "Recipient");
    assert_eq!(records[0].account_key_id, d.bob.account_key_id);
    assert!(d.state.profile_dir("recipient").join("home").is_dir());
    // A body cannot choose a profile.
    let (status, chosen) = call(
        &d,
        Who::Carol,
        "POST",
        "/api/threads/start",
        json!({"workspaceId":d.workspace,"provider":"codex","model":"ios-e2e-stream","approvalMode":"yolo","profileUserId":"recipient"}),
    )
    .await;
    assert_eq!(status, 200);
    assert!(chosen.get("profileUserId").is_none());
    // A workspace grant with a profile pins threads started in its workspace.
    let mut workspace = d.bob_grant.clone();
    workspace.scope = "workspace".into();
    workspace.workspace_id = Some(d.workspace.clone());
    put_grant(&d, &workspace).await;
    let (status, in_workspace) = call(
        &d,
        Who::Bob,
        "POST",
        &format!("/api/workspaces/{}/threads", d.workspace),
        json!({"provider":"codex","model":"ios-e2e-stream","approvalMode":"yolo"}),
    )
    .await;
    assert_eq!(status, 200, "{in_workspace}");
    assert_eq!(in_workspace["profileUserId"], "recipient");
}

#[tokio::test]
async fn only_the_owner_and_the_holder_drive_a_profile_thread() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    let owners = start(&d, Who::Owner).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(prompt(&d, Who::Bob, &held).await.0, 200);
    // The owner may drive it; the turn runs with Bob's profile.
    assert_eq!(prompt(&d, Who::Owner, &held).await.0, 200);
    // Carol may read it but takes no control action on it.
    let refused = prompt(&d, Who::Carol, &held).await;
    assert_eq!(code(&refused), (403, "profile_mismatch"));
    assert!(refused.1["message"]
        .as_str()
        .unwrap()
        .contains("Recipient's sign-ins"));
    for (method, suffix, body) in [
        ("POST", "interrupt", json!({})),
        ("POST", "fork", json!({})),
        ("POST", "goal", json!({"objective":"x"})),
        ("PATCH", "settings", json!({"model":"ios-e2e-stream"})),
        ("POST", "automations", json!({})),
        ("POST", "requests/r/respond", json!({"allow":true})),
        ("POST", "pending-steers/s/steer", json!({})),
    ] {
        let response = call(
            &d,
            Who::Carol,
            method,
            &format!("/api/threads/{held}/{suffix}"),
            body,
        )
        .await;
        assert_eq!(code(&response), (403, "profile_mismatch"), "{suffix}");
    }
    // Reads pass the access check (the fake harness has no goal to show).
    for suffix in ["", "/fork-turns", "/goal"] {
        let path = format!("/api/threads/{held}{suffix}");
        let read = call(&d, Who::Carol, "GET", &path, Value::Null).await;
        assert_ne!(read.0, 403, "{suffix}: {}", read.1);
    }
    // Opening the encrypted stream is a read too.
    let path = format!("/api/threads/{held}/transport/session");
    let opened = call(&d, Who::Carol, "POST", &path, json!({})).await;
    assert_ne!(code(&opened).1, "profile_mismatch");
    // Owner-profile threads stay as they were for every grantee.
    assert_eq!(prompt(&d, Who::Bob, &owners).await.0, 200);
    assert_eq!(prompt(&d, Who::Carol, &owners).await.0, 200);
}

#[tokio::test]
async fn an_ended_grant_makes_the_profile_threads_read_only() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    assert_eq!(prompt(&d, Who::Bob, &held).await.0, 200);
    // Edited to drop the profile: Bob keeps his grant but not his threads.
    let mut plain = d.bob_grant.clone();
    plain.own_profile = false;
    plain.version = 1;
    put_grant(&d, &plain).await;
    assert_eq!(
        code(&prompt(&d, Who::Bob, &held).await),
        (409, "profile_disabled")
    );
    assert_eq!(
        code(&prompt(&d, Who::Owner, &held).await),
        (409, "profile_disabled")
    );
    // His new threads now use the owner's profile.
    assert!(start(&d, Who::Bob).await.get("profileUserId").is_none());
    // Given back, the same profile works again.
    put_grant(&d, &d.bob_grant).await;
    assert_eq!(prompt(&d, Who::Bob, &held).await.0, 200);
    // Expired.
    let mut expired = d.bob_grant.clone();
    expired.expires_at = Some(crate::owner_trust::now() - 1);
    d.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE device_grants SET grant_json=?2 WHERE grant_id=?1",
                rusqlite::params![expired.grant_id, serde_json::to_string(&expired)?],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        code(&prompt(&d, Who::Owner, &held).await),
        (409, "profile_disabled")
    );
    put_grant(&d, &d.bob_grant).await;
    let loaded = |d: &Device| {
        d.state
            .get_thread(&held)
            .unwrap()
            .provider_session_id
            .is_some_and(|session| {
                d.state
                    .runtime(pockymoe_protocol::Provider::Codex)
                    .unwrap()
                    .session_loaded(&session)
            })
    };
    assert_eq!(prompt(&d, Who::Bob, &held).await.0, 200);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !loaded(&d) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the profile thread's harness loads");
    // Removed: the files stay until someone deletes them.
    let (status, _) = call(
        &d,
        Who::Owner,
        "DELETE",
        &format!("/api/transport/grants/{}", d.bob_grant.grant_id),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        code(&prompt(&d, Who::Owner, &held).await),
        (409, "profile_disabled")
    );
    assert_eq!(prompt(&d, Who::Bob, &held).await.0, 403);
    assert!(d.state.profile_dir("recipient").join("home").is_dir());
    let thread = d.state.get_thread(&held).unwrap();
    assert_eq!(thread.profile_user_id.as_deref(), Some("recipient"));
    assert!(!loaded(&d), "the disabled profile's harness was released");
}

#[tokio::test]
async fn only_the_owner_lists_and_deletes_profiles() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    std::fs::create_dir_all(d.state.profile_dir("recipient").join("home/.codex")).unwrap();
    for who in [Who::Bob, Who::Carol] {
        assert_eq!(
            code(&call(&d, who, "GET", "/api/transport/profiles", Value::Null).await),
            (403, "owner_required")
        );
        assert_eq!(
            code(
                &call(
                    &d,
                    who,
                    "DELETE",
                    "/api/transport/profiles/recipient?force=true",
                    Value::Null
                )
                .await
            ),
            (403, "owner_required")
        );
    }
    let (status, listed) = call(
        &d,
        Who::Owner,
        "GET",
        "/api/transport/profiles",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    let row = &listed["profiles"][0];
    assert_eq!(listed["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(row["userId"], "recipient");
    assert_eq!(row["label"], "Recipient");
    assert_eq!(row["state"], "active");
    assert_eq!(row["harnessHomes"], json!(["codex"]));
    assert_eq!(row["pinnedThreads"], 1);
    assert!(row["createdAt"].is_i64());
    assert!(row["lastUsedAt"].is_i64());
    assert!(row["sizeBytes"].is_u64());
    assert!(row.get("accountKeyId").is_none());
    // While the grant gives the profile: refused, unless forced.
    assert_eq!(
        code(
            &call(
                &d,
                Who::Owner,
                "DELETE",
                "/api/transport/profiles/recipient",
                Value::Null
            )
            .await
        ),
        (409, "profile_enabled")
    );
    assert_eq!(
        code(
            &call(
                &d,
                Who::Owner,
                "DELETE",
                "/api/transport/profiles/nobody",
                Value::Null
            )
            .await
        ),
        (404, "profile_not_found")
    );
    // Never while one of its threads runs.
    d.state
        .db
        .with(|c| {
            c.execute("UPDATE threads SET status='running' WHERE id=?1", [&held])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        code(
            &call(
                &d,
                Who::Owner,
                "DELETE",
                "/api/transport/profiles/recipient?force=true",
                Value::Null
            )
            .await
        ),
        (409, "profile_busy")
    );
    d.state
        .db
        .with(|c| {
            c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&held])?;
            Ok(())
        })
        .unwrap();
    let (status, _) = call(
        &d,
        Who::Owner,
        "DELETE",
        "/api/transport/profiles/recipient?force=true",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    assert!(!d.state.profile_dir("recipient").exists());
    let (_, listed) = call(
        &d,
        Who::Owner,
        "GET",
        "/api/transport/profiles",
        Value::Null,
    )
    .await;
    assert_eq!(listed["profiles"], json!([]));
    // The pinned thread stays, read-only.
    assert_eq!(
        code(&prompt(&d, Who::Bob, &held).await),
        (409, "profile_disabled")
    );
    // A profile whose grant is gone needs no force.
    start(&d, Who::Bob).await;
    let (status, _) = call(
        &d,
        Who::Owner,
        "DELETE",
        &format!("/api/transport/grants/{}", d.bob_grant.grant_id),
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
    let (_, listed) = call(
        &d,
        Who::Owner,
        "GET",
        "/api/transport/profiles",
        Value::Null,
    )
    .await;
    assert_eq!(listed["profiles"][0]["state"], "disabled");
    let (status, _) = call(
        &d,
        Who::Owner,
        "DELETE",
        "/api/transport/profiles/recipient",
        Value::Null,
    )
    .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn encoded_or_unknown_thread_ids_never_skip_the_driving_rule() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    // The handler would decode `%xx`; the access check decodes it the same way.
    let encoded: String = held.bytes().map(|b| format!("%{b:02X}")).collect();
    let refused = prompt(&d, Who::Carol, &encoded).await;
    assert_eq!(refused.0, 403, "{}", refused.1);
    let first = format!("%{:02X}{}", held.as_bytes()[0], &held[1..]);
    assert_eq!(prompt(&d, Who::Carol, &first).await.0, 403);
    // A thread the device does not know is refused, not waved through.
    assert_eq!(
        code(&prompt(&d, Who::Carol, "no-such-thread").await),
        (404, "not_found")
    );
    assert_eq!(prompt(&d, Who::Bob, &held).await.0, 200);
}

#[tokio::test]
async fn recipients_cannot_name_a_parent_thread_when_starting_one() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    let body = json!({"workspaceId":d.workspace,"provider":"codex","model":"ios-e2e-stream","approvalMode":"yolo","parentThreadId":held});
    for who in [Who::Carol, Who::Bob] {
        let refused = call(&d, who, "POST", "/api/threads/start", body.clone()).await;
        assert_eq!(code(&refused), (403, "forbidden"));
    }
    let (status, child) = call(&d, Who::Owner, "POST", "/api/threads/start", body).await;
    assert_eq!(status, 200, "{child}");
    assert_eq!(child["profileUserId"], "recipient");
}

#[tokio::test]
async fn agents_message_a_profile_thread_only_from_the_same_profile() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    let owners = start(&d, Who::Owner).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let send = |caller: Option<String>, target: String| {
        let state = d.state.clone();
        async move {
            crate::interaction::run(
                &state,
                json!({"operation":"send","threadId":target,"text":"hello"}),
                caller,
            )
            .await
        }
    };
    let refused = send(Some(owners.clone()), held.clone()).await.unwrap_err();
    assert_eq!(
        refused
            .downcast_ref::<pockymoe_runtime::profiles::ProfileRefusal>()
            .map(|r| r.code),
        Some("profile_mismatch")
    );
    // The machine's own credential acts for the owner.
    send(None, held.clone()).await.unwrap();
    // A profile thread may still message owner threads.
    send(Some(held.clone()), owners.clone()).await.unwrap();
}

#[tokio::test]
async fn resetting_the_binding_disables_every_person_profile() {
    let d = device().await;
    let held = start(&d, Who::Bob).await["id"].as_str().unwrap().to_owned();
    assert!(d.state.profile_live("recipient").unwrap());
    crate::owner_trust::reset_account_trust(&d.state.config.database_url).unwrap();
    assert!(!d.state.profile_live("recipient").unwrap());
    let kept = d.state.profile_record("recipient").unwrap().unwrap();
    assert_eq!(kept.account_key_id, "");
    assert!(kept.deleted_at.is_none());
    assert!(d.state.profile_dir("recipient").join("home").is_dir());
    let refused = d
        .state
        .accept_prompt(
            &held,
            &serde_json::from_value(json!({"prompt":"hi"})).unwrap(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused
            .downcast_ref::<pockymoe_runtime::profiles::ProfileRefusal>()
            .map(|r| r.code),
        Some("profile_disabled")
    );
}

#[tokio::test]
async fn the_owner_list_reports_a_grant_for_another_account_key() {
    let d = device().await;
    start(&d, Who::Bob).await;
    d.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE identity_profiles SET account_key_id='older-key' WHERE user_id='recipient'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let (_, listed) = call(
        &d,
        Who::Owner,
        "GET",
        "/api/transport/profiles",
        Value::Null,
    )
    .await;
    assert_eq!(listed["profiles"][0]["keyMismatch"], true);
    assert_eq!(listed["profiles"][0]["state"], "disabled");
    // Bob's next thread is refused rather than run in a profile made for another key.
    let (status, body) = call(
        &d,
        Who::Bob,
        "POST",
        "/api/threads/start",
        json!({"workspaceId":d.workspace,"provider":"codex","model":"ios-e2e-stream","approvalMode":"yolo"}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("profile_key_mismatch"))
    );
}
