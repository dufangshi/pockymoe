use super::*;
use crate::projects::tests::{
    account, env, key, member_browser, membership, owner_call, principal, push, register,
    revocation, Env, DEVICE, ORG, PROJECT,
};
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use pockymoe_protocol::org::{
    Ceiling, ProjectRole, Roster, RosterPin, SandboxPreset, SandboxProject, SandboxSpec,
    ThreadAccess, WorkspaceAccess,
};
use pockymoe_protocol::{ConnectionPurpose, UpdateEnvironmentConnectionRequest};
use pockymoe_runtime::environment::fixture::{api_fixture, FixtureState};
use std::sync::Mutex;
use std::time::Duration;

const T0: i64 = 1_760_000_000_000;
const IMAGE: &str = "ghcr.io/dufangshi/pockymoe-sandbox:0.0.1";
const SANDBOX_DEVICE: &str = "sbx-device-1";
const TOKEN: &str = "rcd_sandbox-token-should-not-escape";

fn kid(name: &str) -> String {
    account(name).account_key_id
}
fn sign(name: &str, input: &str) -> String {
    let signature: Signature = key(name).sign(input.as_bytes());
    B64.encode(signature.to_bytes())
}
fn roster(revision: u64, prev: Option<&Roster>, admins: &[&str], signer: &str) -> Roster {
    let mut admins: Vec<_> = admins.iter().map(|a| account(a)).collect();
    admins.sort_by(|a, b| a.account_key_id.cmp(&b.account_key_id));
    let mut r = Roster {
        version: 1,
        org_id: ORG.into(),
        revision,
        prev_hash: prev.map(org::roster_hash),
        admins,
        closed: false,
        created_at: T0 + revision as i64,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &org::roster_signing_input(&r));
    r
}
/// r1: the device owner and admin2 are admins.
fn genesis() -> Roster {
    roster(1, None, &["owner", "admin2"], "owner")
}
/// r2: the owner removes admin2.
fn admin2_removed() -> Roster {
    roster(2, Some(&genesis()), &["owner"], "owner")
}
fn pin(r: &Roster) -> RosterPin {
    RosterPin {
        revision: r.revision,
        roster_hash: org::roster_hash(r),
    }
}
fn delegation() -> ProvisionerDelegation {
    let mut d = ProvisionerDelegation {
        version: 1,
        org_id: ORG.into(),
        device_id: DEVICE.into(),
        owner_account_key_id: kid("owner"),
        roster_pin: pin(&genesis()),
        connection_label: "build server".into(),
        created_at: T0 + 100,
        signature: String::new(),
    };
    d.signature = sign("owner", &org::provisioner_signing_input(&d));
    d
}
fn sandbox_id() -> String {
    B64.encode([5u8; 16])
}
fn attachment_id() -> String {
    B64.encode([9u8; 16])
}
/// Revision 1 of the sandbox, signed by `signer` (an admin), for `assignee`.
fn record(assignee: &str, signer: &str, device: &str, provisioner: Option<&str>) -> SandboxRecord {
    let mut r = SandboxRecord {
        version: 1,
        org_id: ORG.into(),
        sandbox_id: sandbox_id(),
        device_id: device.into(),
        provisioner_device_id: provisioner.map(str::to_owned),
        revision: 1,
        prev_hash: None,
        roster_pin: pin(&genesis()),
        assignee: account(assignee),
        projects: vec![SandboxProject {
            attachment_id: attachment_id(),
            project_id: PROJECT.into(),
            ceiling: Ceiling {
                thread_access: ThreadAccess::Control,
                workspace_access: WorkspaceAccess::Write,
                can_create_threads: true,
            },
            require_approval: false,
        }],
        spec: provisioner.map(|_| SandboxSpec {
            preset: SandboxPreset::Small,
            cpu_millis: 2000,
            memory_bytes: 4 << 30,
            pids: 4096,
            nofile: 65536,
            image: IMAGE.into(),
            profile: None,
            allow_tun: None,
        }),
        keep_workspace: false,
        issued_at: T0 + 200,
        signer_account_key_id: kid(signer),
        signature: String::new(),
    };
    r.signature = sign(signer, &org::sandbox_signing_input(&r));
    r
}
/// `r` with a read-only ceiling, signed again by `signer`.
fn read_only(mut r: SandboxRecord, signer: &str) -> SandboxRecord {
    r.projects[0].ceiling = Ceiling {
        thread_access: ThreadAccess::Read,
        workspace_access: WorkspaceAccess::Read,
        can_create_threads: false,
    };
    r.signature = sign(signer, &org::sandbox_signing_input(&r));
    r
}
/// `next` with the signed choice to keep the repositories volume.
fn next_keeping(prev: &SandboxRecord, assignee: &str, signer: &str, keep: bool) -> SandboxRecord {
    let mut r = next(prev, assignee, signer);
    r.keep_workspace = keep;
    r.signature = sign(signer, &org::sandbox_signing_input(&r));
    r
}
/// Whether the fixture removed the work volume (a fresh reassignment).
fn work_removed(lab: &Lab) -> bool {
    lab.fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter_map(|(_, b)| b["command"].as_str().map(str::to_owned))
        .any(|c| c.starts_with("volume rm") && c.contains("-work"))
}
/// The next revision after `prev`, giving the sandbox to `assignee`, signed by
/// `signer`: an admin's revision, or the previous assignee's hand-off.
fn next(prev: &SandboxRecord, assignee: &str, signer: &str) -> SandboxRecord {
    let mut r = prev.clone();
    r.revision = prev.revision + 1;
    r.prev_hash = Some(org::sandbox_record_hash(prev));
    r.assignee = account(assignee);
    r.issued_at = prev.issued_at + 1;
    r.signer_account_key_id = kid(signer);
    r.signature = sign(signer, &org::sandbox_signing_input(&r));
    r
}
fn sandbox_revocation(revision: u64, signer: &str, roster_revision: u64) -> OrgRevocation {
    revocation(
        RevocationKind::Sandbox,
        &org::sandbox_subject(&sandbox_id(), revision),
        owner_trust::now() - 100,
        signer,
        roster_revision,
    )
}

struct Lab {
    env: Env,
    fixture: Arc<Mutex<FixtureState>>,
    url: String,
    _task: Option<tokio::task::JoinHandle<()>>,
    connection: String,
    frames: crate::bounded_channel::Receiver<Value>,
    _tunnel: crate::peer_link::TunnelConnection,
}

type Browser = (BrowserPrincipal, SigningKey);

impl Lab {
    async fn new() -> Self {
        let env = env().await;
        let (url, fixture, task) = api_fixture().await;
        let mut lab = Self::sharing(env, fixture, &url).await;
        lab._task = Some(task);
        lab
    }
    /// A provisioner database with a connection to `url`'s Dokploy.
    async fn sharing(env: Env, fixture: Arc<Mutex<FixtureState>>, url: &str) -> Self {
        let connection = env
            .state
            .environments
            .save_connection(
                "new",
                &UpdateEnvironmentConnectionRequest {
                    name: "sandboxes".into(),
                    base_url: url.into(),
                    api_key: Some("fixture-secret-should-not-escape".into()),
                    dokploy_environment_id: "fixture-env".into(),
                    image: String::new(),
                    storage_node: "local".into(),
                    docker_host: None,
                    allowed_roots: Vec::new(),
                    allowed_egress_hosts: Vec::new(),
                    cpu_limit: 8.0,
                    memory_limit_bytes: 16 << 30,
                    pids_limit: 128,
                    nofile_limit: 1024,
                    purposes: Some(vec![ConnectionPurpose::Sandboxes]),
                    dokploy_server_id: Some("srv-1".into()),
                    sandbox_image_repositories: Some(vec!["registry.example/org/sandbox".into()]),
                },
            )
            .await
            .unwrap()
            .id;
        let (tunnel, frames) = crate::peer_link::tests::connected(&env.state, DEVICE);
        Self {
            env,
            fixture,
            url: url.into(),
            _task: None,
            connection,
            frames,
            _tunnel: tunnel,
        }
    }
    async fn designate(&self) -> (u64, Value) {
        owner_call(
            &self.env,
            "PUT",
            "/api/transport/sandbox-provisioner",
            json!({"delegation": delegation(), "rosters": [genesis()], "connectionId": self.connection}),
        )
        .await
    }
    async fn browser(&self, name: &str) -> (Browser, u64) {
        let (cert, signing) = member_browser(name);
        let (status, _) = register(&self.env, &cert, &[]).await;
        ((principal(name, &cert), signing), status)
    }
    async fn call(&self, who: &Browser, method: &str, path: &str, body: Value) -> (u64, Value) {
        crate::grants::tests::request(&self.env.state, Some(&who.0), &who.1, method, path, body)
            .await
    }
    async fn create(&self, admin: &Browser, r: &SandboxRecord) -> (u64, Value) {
        self.call(
            admin,
            "POST",
            "/api/transport/sandboxes",
            json!({"record": r, "relayUrl": "wss://relay.example", "webOrigin": "https://web.example", "name": "api-bob"}),
        )
        .await
    }
    /// The relay delivers a device token over P's tunnel, for `head` (or at
    /// creation, `None`). Answers the delivery ID when P kept it.
    fn deliver(&self, token: &str, head: Option<&SandboxRecord>) -> Option<String> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let id = format!(
            "00000000-0000-4000-8000-{:012}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        );
        accept_token(
            &self.env.state,
            &json!({"type": "relay.sandbox-token", "deliveryId": id, "orgId": ORG,
                "sandboxId": sandbox_id(), "deviceId": SANDBOX_DEVICE, "token": token,
                "recordHash": head.map(org::sandbox_record_hash)}),
        )
        .then_some(id)
    }
    fn token(&self, token: &str) -> bool {
        self.deliver(token, None).is_some()
    }
    fn acks(&mut self) -> Vec<String> {
        self.frames_of("relay.sandbox-token.ack")
            .iter()
            .map(|f| f["deliveryId"].as_str().unwrap().to_owned())
            .collect()
    }
    fn resource(&self) -> Option<SandboxResourceDto> {
        self.env
            .state
            .environments
            .sandboxes()
            .get(&resource_id(&sandbox_id()).unwrap())
            .ok()
    }
    async fn wait(&self, want: SandboxResourceState) -> SandboxResourceDto {
        for _ in 0..200 {
            if let Some(dto) = self.resource().filter(|d| d.state == want) {
                return dto;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("sandbox never reached {want:?}: {:?}", self.resource());
    }
    /// Wait until the container is deployed for `name`'s key.
    async fn wait_assignee(&self, name: &str) {
        let key = account(name).account_public_key;
        for _ in 0..200 {
            if self
                .resource()
                .is_some_and(|d| d.account_key == key && d.state == SandboxResourceState::Running)
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never deployed for {name}: {:?}", self.resource());
    }
    fn volumes(&self) -> Vec<String> {
        self.fixture
            .lock()
            .unwrap()
            .volumes
            .iter()
            .cloned()
            .collect()
    }
    fn running_env(&self) -> Option<Value> {
        self.fixture.lock().unwrap().sandbox_running.clone()
    }
    fn held(&self) -> Held {
        self.env
            .state
            .db
            .with(|c| held(c, &sandbox_id()))
            .unwrap()
            .unwrap()
    }
    /// The `relay.sandbox-state` frames sent so far.
    fn states(&mut self) -> Vec<Value> {
        self.frames_of("relay.sandbox-state")
    }
    fn frames_of(&mut self, kind: &str) -> Vec<Value> {
        let mut out = Vec::new();
        while let Some(frame) = self.frames.try_recv() {
            if frame["type"] == kind {
                out.push(frame);
            }
        }
        out
    }
    /// A designated provisioner with a running sandbox of bob, created by admin2.
    async fn running() -> (Self, Browser, Browser) {
        let lab = Self::new().await;
        assert_eq!(lab.designate().await.0, 200);
        let (admin, status) = lab.browser("admin2").await;
        assert_eq!(status, 200);
        let (status, body) = lab
            .create(
                &admin,
                &record("bob", "admin2", SANDBOX_DEVICE, Some(DEVICE)),
            )
            .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["awaitingToken"], true, "{body}");
        assert!(
            lab.resource().is_none(),
            "nothing is deployed before the token"
        );
        assert!(lab.token(TOKEN));
        lab.wait(SandboxResourceState::Running).await;
        let (bob, status) = lab.browser("bob").await;
        assert_eq!(status, 200);
        (lab, admin, bob)
    }
}

fn path(suffix: &str) -> String {
    format!("/api/transport/sandboxes/{}{suffix}", sandbox_id())
}

// ---------------------------------------------------------------------------
// Provisioner

#[tokio::test]
async fn designation_needs_the_owner_its_device_and_a_sandboxes_connection() {
    let lab = Lab::new().await;
    // An admin who is not the owner cannot designate the owner's device.
    let (_, status) = lab.browser("admin2").await;
    assert_ne!(status, 200, "no delegation yet: admin2 is nobody here");
    let mut other = delegation();
    other.device_id = "another-device".into();
    other.signature = sign("owner", &org::provisioner_signing_input(&other));
    let (status, body) = owner_call(
        &lab.env,
        "PUT",
        "/api/transport/sandbox-provisioner",
        json!({"delegation": other, "rosters": [genesis()], "connectionId": lab.connection}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("attachment_wrong_device")),
        "{body}"
    );
    let (status, body) = owner_call(
        &lab.env,
        "PUT",
        "/api/transport/sandbox-provisioner",
        json!({"delegation": delegation(), "rosters": [genesis()], "connectionId": "missing"}),
    )
    .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (404, Some("connection_not_found"))
    );
    let (status, body) = lab.designate().await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["provisioner"]["active"], true);
    assert_eq!(body["provisioner"]["connectionLabel"], "build server");
    // Now admin2 is a sandbox principal here.
    let (_, status) = lab.browser("admin2").await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn admins_and_the_assignee_reach_only_the_sandbox_routes() {
    let (mut lab, admin, bob) = Lab::running().await;
    // Someone who is neither an admin nor an assignee cannot even register.
    let (_, status) = lab.browser("carol").await;
    assert_eq!(status, 403);

    // The route class confines both principals.
    for who in [&admin, &bob] {
        assert_eq!(lab.call(who, "GET", "/api/threads", json!({})).await.0, 403);
        assert_eq!(
            lab.call(who, "GET", "/api/transport/trust", json!({}))
                .await
                .0,
            403
        );
        let (status, body) = lab
            .call(who, "PUT", "/api/transport/sandbox-provisioner", json!({}))
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (403, Some("owner_required"))
        );
    }
    // Only admins create.
    let (status, body) = lab
        .create(&bob, &record("bob", "admin2", SANDBOX_DEVICE, Some(DEVICE)))
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (403, Some("sandbox_forbidden"))
    );

    // Both list it; the assignee stops and starts it.
    for who in [&admin, &bob] {
        let (status, body) = lab
            .call(who, "GET", "/api/transport/sandboxes", json!({}))
            .await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["sandboxes"].as_array().unwrap().len(), 1);
        assert_eq!(
            body["sandboxes"][0]["record"]["assignee"]["userId"],
            "user-bob"
        );
        assert!(
            !body.to_string().contains(TOKEN),
            "the token never leaves P"
        );
    }
    assert_eq!(
        lab.call(&bob, "POST", &path("/stop"), json!({})).await.0,
        200
    );
    lab.wait(SandboxResourceState::Stopped).await;
    assert_eq!(
        lab.call(&bob, "POST", &path("/start"), json!({})).await.0,
        200
    );
    lab.wait(SandboxResourceState::Running).await;
    // A rebuild deploys the record's image; another one needs a new record.
    let (status, body) = lab
        .call(
            &admin,
            "POST",
            &path("/rebuild"),
            json!({"image": "ghcr.io/x/y:2"}),
        )
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("sandbox_image_not_in_record"))
    );
    assert_eq!(
        lab.call(&admin, "POST", &path("/rebuild"), json!({}))
            .await
            .0,
        200
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    lab.wait(SandboxResourceState::Running).await;
    let states = lab.states();
    let operations: Vec<_> = states
        .iter()
        .map(|f| f["operation"].as_str().unwrap())
        .collect();
    assert!(
        operations.starts_with(&["create", "start", "stop", "start"]),
        "{states:?}"
    );
    assert!(states.iter().all(|f| f["sandboxId"] == sandbox_id()));
    assert!(!format!("{states:?}").contains(TOKEN));
}

#[tokio::test]
async fn a_removed_admin_and_a_former_assignee_are_refused() {
    let (lab, admin, bob) = Lab::running().await;
    // The owner, an admin, reassigns the sandbox to carol (a new record).
    let r1 = lab.held().history[0].clone();
    let r2 = next(&r1, "carol", "owner");
    let (status, body) = owner_call(&lab.env, "PUT", &path("/record"), json!({"record": r2})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["update"], "advanced");
    assert_eq!(body["reassigning"], true);
    // Nothing changes until the relay delivers the rotated token.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        lab.resource().unwrap().account_key,
        account("bob").account_public_key
    );
    assert!(lab.deliver("rcd_carol-token", Some(&r2)).is_some());
    // Fresh state for carol: the reassignment deploys her key and token.
    lab.wait_assignee("carol").await;
    let deployed = lab.running_env().unwrap();
    assert_eq!(deployed["POCKYMOE_RELAY_AGENT_TOKEN"], "rcd_carol-token");
    assert_eq!(
        deployed["POCKYMOE_ACCOUNT_KEY"],
        account("carol").account_public_key
    );

    // Bob lost it: his registration no longer counts.
    let (status, _) = lab
        .call(&bob, "GET", "/api/transport/sandboxes", json!({}))
        .await;
    assert_eq!(status, 401);
    let (_, status) = lab.browser("bob").await;
    assert_eq!(status, 403);
    let (carol, status) = lab.browser("carol").await;
    assert_eq!(status, 200);
    let (status, body) = lab
        .call(&carol, "GET", &path("/enrollment"), json!({}))
        .await;
    assert_eq!(status, 200, "{body}");

    // admin2 is removed from the roster: no longer a principal.
    let (status, body) = push(&lab.env, json!({"rosters": [genesis(), admin2_removed()]})).await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = lab
        .call(&admin, "GET", "/api/transport/sandboxes", json!({}))
        .await;
    assert_eq!(status, 401);
    let (_, status) = lab.browser("admin2").await;
    assert_eq!(status, 403);
    // The records admin2 signed stop verifying until another admin signs: the
    // owner's r2 stands, so carol keeps her sandbox.
    let (status, _) = lab
        .call(&carol, "GET", "/api/transport/sandboxes", json!({}))
        .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn hand_offs_check_the_target_and_a_fork_freezes_them_until_an_admin_signs() {
    let (lab, admin, bob) = Lab::running().await;
    let r1 = lab.held().history[0].clone();
    // Bob hands off to dave, whom this provisioner cannot vouch for.
    let to_dave = next(&r1, "dave", "bob");
    let (status, body) = lab
        .call(&bob, "PUT", &path("/record"), json!({"record": to_dave}))
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("sandbox_assignee_not_member")),
        "{body}"
    );
    // A membership certificate an admin signed vouches for carol.
    let carol_member = membership("carol", ProjectRole::Contributor, "admin2", 1, T0 + 10);
    let to_carol = next(&r1, "carol", "bob");
    let (status, body) = lab
        .call(
            &bob,
            "PUT",
            &path("/record"),
            json!({"record": to_carol, "memberships": [carol_member]}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["reassigning"], true);
    assert!(lab.deliver("rcd_carol", Some(&to_carol)).is_some());
    assert_eq!(lab.held().history.len(), 2);
    assert!(!lab.held().frozen);
    lab.wait_assignee("carol").await;

    // The relay delivers a rival hand-off bob also signed: P keeps its head
    // and freezes hand-offs, and the flag persists.
    let (status, body) = push(
        &lab.env,
        json!({"sandboxRecords": [{"sandboxId": sandbox_id(), "history": [r1], "handOffsFrozen": false, "handOffForks": [to_dave]}]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let held = lab.held();
    assert!(held.frozen);
    assert_eq!(held.history.last().unwrap().assignee.user_id, "user-carol");
    let (carol, _) = lab.browser("carol").await;
    let onward = next(held.history.last().unwrap(), "bob", "carol");
    let (status, body) = lab
        .call(&carol, "PUT", &path("/record"), json!({"record": onward}))
        .await;
    assert_eq!(body["code"], "sandbox_handoffs_frozen", "{status} {body}");

    // An admin's newer revision starts a new history and lifts the freeze.
    let r3 = next(held.history.last().unwrap(), "carol", "admin2");
    let (status, body) = lab
        .call(&admin, "PUT", &path("/record"), json!({"record": r3}))
        .await;
    assert_eq!(status, 200, "{body}");
    let held = lab.held();
    assert!(!held.frozen);
    assert_eq!(held.history.len(), 1);
    assert_eq!(held.history[0].revision, 3);
    // A stale revision is refused.
    let (status, body) = lab
        .call(&admin, "PUT", &path("/record"), json!({"record": r1}))
        .await;
    assert_eq!(body["code"], "sandbox_record_stale", "{status} {body}");
}

#[tokio::test]
async fn the_assignees_delete_stops_and_closes_and_keeps_the_volumes() {
    let (mut lab, admin, bob) = Lab::running().await;
    let volumes = lab.volumes();
    assert_eq!(volumes.len(), 2, "{volumes:?}");
    // A revocation by someone who lost nothing is refused; bob's own is taken.
    let forged = sandbox_revocation(1, "carol", 1);
    let (status, _) = lab
        .call(&bob, "DELETE", &path(""), json!({"revocation": forged}))
        .await;
    assert_ne!(status, 200);
    let (status, body) = lab
        .call(
            &bob,
            "DELETE",
            &path(""),
            json!({"revocation": sandbox_revocation(1, "bob", 1)}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["closed"], true);
    lab.wait(SandboxResourceState::Stopped).await;
    for _ in 0..100 {
        if lab.held().pending.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        lab.volumes(),
        volumes,
        "an assignee's delete keeps the data"
    );
    assert!(lab.held().closed_at.is_some());
    // The tombstone is keyed by (orgId, sandboxId): nothing for it is taken again.
    let tombstones = lab
        .env
        .state
        .db
        .with(|c| sandbox_tombstones(c, ORG))
        .unwrap();
    assert!(org::sandbox_revoked(&tombstones, ORG, &sandbox_id()));
    let (status, _) = lab.call(&bob, "POST", &path("/start"), json!({})).await;
    assert_ne!(status, 200, "a closed sandbox is no longer bob's");
    let (status, body) = lab.call(&admin, "POST", &path("/start"), json!({})).await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_revoked")));
    let r2 = next(&lab.held().history[0], "bob", "admin2");
    let (status, body) = lab
        .call(&admin, "PUT", &path("/record"), json!({"record": r2}))
        .await;
    assert_eq!((status, body["code"].as_str()), (409, Some("org_revoked")));
    // The assignee cannot delete the data; an admin confirms it.
    let (status, _) = lab
        .call(&bob, "DELETE", &path(""), json!({"deleteVolumes": true}))
        .await;
    assert_ne!(status, 200);
    let (status, body) = lab
        .call(&admin, "DELETE", &path(""), json!({"deleteVolumes": true}))
        .await;
    assert_eq!(status, 200, "{body}");
    lab.wait(SandboxResourceState::Deleted).await;
    assert!(lab.volumes().is_empty());
    let states = lab.states();
    let closed = states.iter().position(|f| f["state"] == "closed");
    let deleted = states.iter().position(|f| f["state"] == "deleted");
    assert!(closed.is_some() && closed < deleted, "{states:?}");
}

#[tokio::test]
async fn an_admin_revocation_deletes_the_volumes_and_ends_the_assignee() {
    let (lab, admin, bob) = Lab::running().await;
    // Delivered by the relay in `sandboxRevocations`.
    let (status, body) = push(
        &lab.env,
        json!({"sandboxRevocations": [sandbox_revocation(1, "admin2", 1)]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["accepted"], 1, "{body}");
    lab.wait(SandboxResourceState::Deleted).await;
    assert!(lab.volumes().is_empty());
    assert!(lab.held().volumes_deleted);
    let (status, _) = lab
        .call(&bob, "GET", "/api/transport/sandboxes", json!({}))
        .await;
    assert_eq!(
        status, 401,
        "the assignee of a closed sandbox is nobody here"
    );
    let (status, body) = lab
        .call(&admin, "GET", "/api/transport/sandboxes", json!({}))
        .await;
    assert_eq!(status, 200);
    assert_eq!(body["sandboxes"][0]["closed"], true);
}

#[tokio::test]
async fn the_enrolment_secret_goes_only_to_the_assignees_key() {
    let (lab, admin, bob) = Lab::running().await;
    for who in [&admin] {
        let (status, body) = lab.call(who, "GET", &path("/enrollment"), json!({})).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (403, Some("sandbox_forbidden"))
        );
    }
    let (status, body) = owner_call(&lab.env, "GET", &path("/enrollment"), json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (403, Some("sandbox_forbidden")),
        "the owner is not the assignee"
    );
    let (status, body) = lab.call(&bob, "GET", &path("/enrollment"), json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["deviceId"], SANDBOX_DEVICE);
    let secret = body["enrollSecret"].as_str().unwrap().to_string();
    assert_eq!(B64.decode(&secret).unwrap().len(), 32);
    assert_eq!(lab.running_env().unwrap()["POCKYMOE_ENROLL_SECRET"], secret);
    // Only the assignee says it is enrolled; then the secret is gone,
    // also from the Dokploy spec.
    assert_eq!(
        lab.call(&admin, "POST", &path("/enrolled"), json!({}))
            .await
            .0,
        403
    );
    let (status, body) = lab.call(&bob, "POST", &path("/enrolled"), json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["sandbox"]["enrollmentPending"], false);
    let (status, body) = lab.call(&bob, "GET", &path("/enrollment"), json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (404, Some("enrollment_missing"))
    );
    let compose = lab.fixture.lock().unwrap().compose.clone().unwrap();
    assert!(!compose.to_string().contains(&secret));
}

#[tokio::test]
async fn a_provisioner_revocation_ends_every_sandbox_principal() {
    let (lab, admin, bob) = Lab::running().await;
    let hash = org::provisioner_hash(&delegation());
    // Only an admin of the head ends it; a forged subject is refused.
    let wrong = revocation(
        RevocationKind::Provisioner,
        &B64.encode([1u8; 32]),
        owner_trust::now(),
        "admin2",
        1,
    );
    let (_, body) = push(&lab.env, json!({"provisionerRevocations": [wrong]})).await;
    assert_eq!(body["refused"][0]["code"], "revocation_mismatch", "{body}");
    let ended = revocation(
        RevocationKind::Provisioner,
        &hash,
        owner_trust::now(),
        "admin2",
        1,
    );
    let (_, body) = push(&lab.env, json!({"provisionerRevocations": [ended]})).await;
    assert_eq!(body["accepted"], 1, "{body}");
    for who in [&admin, &bob] {
        let (status, _) = lab
            .call(who, "GET", "/api/transport/sandboxes", json!({}))
            .await;
        assert_eq!(status, 401);
    }
    let (status, body) = owner_call(&lab.env, "GET", "/api/transport/sandboxes", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(body["provisioner"]["active"], false);
    // The running sandbox does not depend on P.
    assert_eq!(lab.resource().unwrap().state, SandboxResourceState::Running);
}

// ---------------------------------------------------------------------------
// Sandbox mode

/// The assignee's (the owner's) approval of `c` for the org-managed attachment.
fn approval_for(c: &MembershipCertificate) -> pockymoe_protocol::org::OwnerApproval {
    let mut a = pockymoe_protocol::org::OwnerApproval {
        version: 1,
        attachment_id: attachment_id(),
        org_id: ORG.into(),
        project_id: PROJECT.into(),
        member_account_key_id: c.member.account_key_id.clone(),
        certificate_hash: org::membership_hash(c),
        approved_at: T0 + 20,
        owner_account_key_id: kid("owner"),
        signature: String::new(),
    };
    a.signature = sign("owner", &org::approval_signing_input(&a));
    a
}

/// Org state as the relay's own `relay.org-state` frame delivers it.
async fn relay_frame(env: &Env, mut frame: Value) {
    frame["type"] = json!("relay.org-state");
    let (outgoing, _outbound) = crate::bounded_channel::channel();
    let mut clients = std::collections::HashMap::new();
    crate::tunnel::handle_relay_message(env.state.clone(), &mut clients, &outgoing, frame);
    tokio::time::sleep(Duration::from_millis(20)).await;
}

fn write_pending(env: &Env, r: &SandboxRecord) -> std::path::PathBuf {
    let path = pending_path(&env.state);
    std::fs::write(&path, json!({"record": r, "receivedAt": 1}).to_string()).unwrap();
    path
}

fn member_rows(env: &Env, name: &str) -> Vec<pockymoe_protocol::access::EffectiveAccess> {
    env.state
        .db
        .with(|c| {
            projects::member_access(c, &format!("user-{name}"), &kid(name), owner_trust::now())
        })
        .unwrap()
}

#[tokio::test]
async fn sandbox_mode_installs_the_pending_record_and_its_org_managed_attachments() {
    let env = env().await;
    // A record for someone else than the bound account is not installed.
    let path = write_pending(&env, &record("bob", "admin2", DEVICE, Some("prov")));
    assert!(install_pending_file(&env.state).is_err());
    assert!(!sandbox_mode(&env.state));
    std::fs::remove_file(&path).unwrap();

    let r1 = record("owner", "admin2", DEVICE, Some("prov"));
    let path = write_pending(&env, &r1);
    assert!(install_pending_file(&env.state).unwrap());
    assert!(!path.exists(), "the pending file is consumed");
    assert!(sandbox_mode(&env.state));
    assert_eq!(capabilities(&env.state), json!(["projects", "sandbox"]));

    // Without the org's chain the record grants nothing yet.
    let (status, body) = push(&env, json!({"memberships": [membership("member", ProjectRole::Contributor, "admin2", 1, T0 + 10)]})).await;
    assert_eq!(status, 200, "{body}");
    assert!(member_rows(&env, "member").is_empty());

    // The relay brings the chain (without any attachment here) and the member.
    let certificate = membership("member", ProjectRole::Contributor, "admin2", 1, T0 + 10);
    let (status, body) = push(
        &env,
        json!({"rosters": [genesis()], "memberships": [certificate]}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    // The ceiling is above read: sessions run on the assignee's own
    // subscriptions, so the assignee approves each member first.
    assert!(member_rows(&env, "member").is_empty());
    let (_, body) = push(&env, json!({"approvals": [approval_for(&certificate)]})).await;
    assert_eq!(body["accepted"], 1, "{body}");
    let rows = member_rows(&env, "member");
    assert_eq!(rows.len(), 1, "{body}");
    assert_eq!(rows[0].scope, "device");
    assert_eq!(rows[0].project_id.as_deref(), Some(PROJECT));
    assert_eq!(rows[0].thread_access, "control");

    // The owner's view of it.
    let (status, body) = owner_call(&env, "GET", "/api/sandbox", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["orgManagedAttachments"][0]["attachmentId"],
        attachment_id()
    );
    assert_eq!(body["enrolled"], false);

    // A later admin revision arrives as org state and is taken.
    let r2 = next(&r1, "owner", "admin2");
    let (_, body) = push(
        &env,
        json!({"sandboxRecords": [{"sandboxId": sandbox_id(), "history": [r2], "handOffsFrozen": false, "handOffForks": []}]}),
    )
    .await;
    assert_eq!(body["accepted"], 1, "{body}");
    let id = env.state.db.with(identity).unwrap().unwrap();
    assert_eq!(id.history.last().unwrap().revision, 2);

    // An admin's attachment revocation ends that project here.
    let detach = revocation(
        RevocationKind::Attachment,
        &attachment_id(),
        owner_trust::now(),
        "admin2",
        1,
    );
    let (_, body) = push(&env, json!({"revocations": [detach]})).await;
    assert_eq!(body["accepted"], 1, "{body}");
    assert!(member_rows(&env, "member").is_empty());
}

#[tokio::test]
async fn a_sandbox_tombstone_ends_the_org_managed_attachments() {
    let env = env().await;
    // A read-only ceiling needs no approval of the assignee.
    let r1 = read_only(record("owner", "admin2", DEVICE, Some("prov")), "admin2");
    write_pending(&env, &r1);
    install_pending_file(&env.state).unwrap();
    push(
        &env,
        json!({"rosters": [genesis()], "memberships": [membership("member", ProjectRole::Viewer, "admin2", 1, T0 + 10)]}),
    )
    .await;
    assert_eq!(member_rows(&env, "member").len(), 1);
    // The assignee (the owner) closes it, as the relay delivers it.
    let (_, body) = push(
        &env,
        json!({"sandboxRevocations": [sandbox_revocation(1, "owner", 1)]}),
    )
    .await;
    assert_eq!(body["accepted"], 1, "{body}");
    assert!(member_rows(&env, "member").is_empty());
    // A record for another device is not installed.
    let env = crate::projects::tests::env().await;
    write_pending(&env, &record("owner", "admin2", "elsewhere", Some("prov")));
    assert!(install_pending_file(&env.state).is_err());
    assert!(!sandbox_mode(&env.state));
}

#[tokio::test]
async fn a_sandbox_refuses_same_owner_peers_both_ways() {
    let env = env().await;
    write_pending(&env, &record("owner", "admin2", DEVICE, Some("prov")));
    install_pending_file(&env.state).unwrap();
    // As a caller.
    let error = crate::peer_link::directory(&env.state).await.unwrap_err();
    assert!(error.to_string().contains("org sandbox"), "{error}");
    assert!(
        crate::peer_link::relay_request(&env.state, "laptop", json!({}))
            .await
            .is_err()
    );
    // As a target.
    let (outgoing, mut outbound) = crate::bounded_channel::channel();
    let mut clients = std::collections::HashMap::new();
    crate::tunnel::handle_relay_message(
        env.state.clone(),
        &mut clients,
        &outgoing,
        json!({"type":"relay.request","requestId":"p1","peer":{"deviceId":"laptop","deviceName":"Laptop","userId":"user-owner"},"payload":{"method":"GET","path":"/api/peer/transport/key"}}),
    );
    let frame = tokio::time::timeout(Duration::from_secs(2), outbound.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(frame["requestId"], "p1");
    assert_eq!(frame["payload"]["statusCode"], 403);
    assert!(frame["payload"]["body"]
        .as_str()
        .unwrap()
        .contains("sandbox_peer_refused"));
}

#[tokio::test]
async fn the_heartbeat_summary_is_coarse_and_only_on_a_sandbox() {
    let env = env().await;
    assert!(heartbeat_status(&env.state).await.is_none());
    assert_eq!(
        capabilities(&env.state),
        json!(["projects", "sandbox-provisioner"])
    );
    write_pending(&env, &record("owner", "admin2", DEVICE, Some("prov")));
    install_pending_file(&env.state).unwrap();
    let status = heartbeat_status(&env.state).await.unwrap();
    assert_eq!(status["enrolled"], false);
    let harnesses = status["harnesses"].as_array().unwrap();
    assert!(!harnesses.is_empty());
    for h in harnesses {
        assert!(
            matches!(
                h["signIn"].as_str(),
                Some("signedIn" | "needed" | "unknown")
            ),
            "{h}"
        );
        assert_eq!(h.as_object().unwrap().len(), 2);
    }
    let git = status["git"].as_object().unwrap();
    let mut keys: Vec<_> = git.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["credentials", "identity", "repositories"]);
    assert_eq!(status.as_object().unwrap().len(), 3);
}

#[tokio::test]
async fn device_tokens_come_only_from_the_relay_frame_and_are_acknowledged_once_kept() {
    let (mut lab, _admin, _bob) = Lab::running().await;
    // The token reached the container and P acknowledged that delivery.
    assert_eq!(
        lab.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        TOKEN
    );
    let acks = lab.frames_of("relay.sandbox-token.ack");
    assert_eq!(acks.len(), 1, "{acks:?}");
    assert!(acks[0]["deliveryId"].is_string());
    assert!(!acks[0].to_string().contains(TOKEN));
    let (_, body) = owner_call(&lab.env, "GET", "/api/transport/sandboxes", json!({})).await;
    assert!(!body.to_string().contains(TOKEN), "never answered");
    // A delivery for another org is not P's.
    assert!(!accept_token(
        &lab.env.state,
        &json!({"type": "relay.sandbox-token", "deliveryId": "d", "orgId": "5d4c3b2a-1f0e-4d9c-8b7a-6f5e4d3c2b1a",
            "sandboxId": sandbox_id(), "deviceId": SANDBOX_DEVICE, "token": "x", "recordHash": null}),
    ));
    // A rotated token for the running head (a new provisioner, a
    // re-delivery) redeploys the container with it, volumes kept.
    let volumes = lab.volumes();
    let head = lab.held().history.last().cloned().unwrap();
    let again = lab.deliver("rcd_redelivered", Some(&head)).unwrap();
    let mut acked = Vec::new();
    for _ in 0..100 {
        acked.extend(lab.acks());
        if !acked.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(acked, [again]);
    assert_eq!(
        lab.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_redelivered"
    );
    assert_eq!(lab.volumes(), volumes);
}

#[tokio::test]
async fn a_token_that_arrives_before_the_create_waits_and_the_newest_delivery_wins() {
    let mut lab = Lab::new().await;
    assert_eq!(lab.designate().await.0, 200);
    let (admin, _) = lab.browser("admin2").await;
    // Two deliveries before the browser's create: the second supersedes.
    let old = lab.deliver("rcd_old", None).unwrap();
    let newest = lab.deliver("rcd_newest", None).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(lab.resource().is_none());
    assert!(
        lab.acks().is_empty(),
        "nothing is acknowledged before it is kept"
    );
    let (status, body) = lab
        .create(
            &admin,
            &record("bob", "admin2", SANDBOX_DEVICE, Some(DEVICE)),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    lab.wait(SandboxResourceState::Running).await;
    assert_eq!(
        lab.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_newest"
    );
    let acks = lab.acks();
    assert_eq!(acks, [newest], "only the current delivery: {acks:?}");
    assert!(!acks.contains(&old));
}

#[tokio::test]
async fn a_reassignment_token_waits_for_its_record_in_either_order() {
    let (mut lab, _admin, _bob) = Lab::running().await;
    lab.acks();
    let r1 = lab.held().history[0].clone();
    let r2 = next_keeping(&r1, "carol", "owner", true);
    // The rotated token first, minted for r2, which P does not hold yet.
    let delivery = lab.deliver("rcd_carol_first", Some(&r2)).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        lab.resource().unwrap().account_key,
        account("bob").account_public_key
    );
    assert!(lab.acks().is_empty());
    // Then the record, which says to keep the repositories.
    let (status, body) = owner_call(&lab.env, "PUT", &path("/record"), json!({"record": r2})).await;
    assert_eq!(status, 200, "{body}");
    lab.wait_assignee("carol").await;
    assert_eq!(
        lab.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_carol_first"
    );
    assert!(
        lab.volumes().iter().any(|v| v.ends_with("-work")),
        "the work volume was kept"
    );
    assert!(!work_removed(&lab), "the record kept it");
    let mut acks = Vec::new();
    for _ in 0..100 {
        acks.extend(lab.acks());
        if !acks.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(acks, [delivery]);
}

async fn hand_off(
    lab: &Lab,
    bob: &Browser,
    r1: &SandboxRecord,
    to: &str,
    certificates: Vec<MembershipCertificate>,
) -> (u64, Value) {
    let r = next(r1, to, "bob");
    lab.call(
        bob,
        "PUT",
        &path("/record"),
        json!({"record": r, "memberships": certificates}),
    )
    .await
}

fn member(name: &str) -> Value {
    let a = account(name);
    json!({"userId": a.user_id, "accountKeyId": a.account_key_id, "accountPublicKey": a.account_public_key})
}

#[tokio::test]
async fn the_relays_member_list_only_narrows_signed_evidence_and_comes_only_over_the_tunnel() {
    let (lab, _admin, bob) = Lab::running().await;
    let r1 = lab.held().history[0].clone();
    let stored = || {
        lab.env
            .state
            .db
            .with(|c| {
                Ok(
                    c.query_row("SELECT count(*) FROM sandbox_org_members", [], |r| {
                        r.get::<_, u64>(0)
                    })?,
                )
            })
            .unwrap()
    };
    // An encrypted org-state push from anyone cannot set it.
    push(
        &lab.env,
        json!({"orgs": [{"orgId": ORG, "members": [member("dave")]}]}),
    )
    .await;
    assert_eq!(stored(), 0);
    // The relay's frame does (a forged entry is dropped).
    let mut forged = member("erin");
    forged["accountKeyId"] = json!(kid("dave"));
    relay_frame(
        &lab.env,
        json!({"orgs": [{"orgId": ORG, "members": [member("bob"), member("dave"), forged]}]}),
    )
    .await;
    assert_eq!(stored(), 1);
    // On the list but without signed evidence: refused.
    let (status, body) = hand_off(&lab, &bob, &r1, "dave", vec![]).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("sandbox_assignee_not_member")),
        "{body}"
    );
    // Signed evidence but not on the list: refused.
    let carol = membership("carol", ProjectRole::Contributor, "admin2", 1, T0 + 10);
    let (status, body) = hand_off(&lab, &bob, &r1, "carol", vec![carol]).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (400, Some("sandbox_assignee_not_member")),
        "{body}"
    );
    // Both: taken.
    let dave = membership("dave", ProjectRole::Viewer, "admin2", 1, T0 + 10);
    let (status, body) = hand_off(&lab, &bob, &r1, "dave", vec![dave]).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["reassigning"], true);
}

#[tokio::test]
async fn only_allowed_images_are_deployed() {
    let lab = Lab::new().await;
    lab.designate().await;
    let (admin, _) = lab.browser("admin2").await;
    let with_image = |mut r: SandboxRecord, image: &str| {
        r.spec.as_mut().unwrap().image = image.into();
        r.signature = sign("admin2", &org::sandbox_signing_input(&r));
        r
    };
    let base = record("bob", "admin2", SANDBOX_DEVICE, Some(DEVICE));
    let (status, body) = lab
        .create(&admin, &with_image(base.clone(), "evil.example/x:1"))
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("sandbox_image_not_allowed"))
    );
    // The owner's allowlist on the connection, any tag or digest.
    let allowed = with_image(base, "registry.example/org/sandbox@sha256:0123");
    let (status, body) = lab.create(&admin, &allowed).await;
    assert_eq!(status, 200, "{body}");
    assert!(lab.token(TOKEN));
    lab.wait(SandboxResourceState::Running).await;
    // An admin's new revision with another image is refused; the image stays.
    let r2 = next(&allowed, "bob", "admin2");
    let r2 = with_image(r2, "evil.example/x:2");
    let (status, body) = lab
        .call(&admin, "PUT", &path("/record"), json!({"record": r2}))
        .await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("sandbox_image_not_allowed"))
    );
    let (_, body) = push(
        &lab.env,
        json!({"sandboxRecords": [{"sandboxId": sandbox_id(), "history": [r2], "handOffsFrozen": false, "handOffForks": []}]}),
    )
    .await;
    assert_eq!(
        body["refused"][0]["code"], "sandbox_image_not_allowed",
        "{body}"
    );
    assert_eq!(lab.held().history.len(), 1);
    assert_eq!(
        lab.resource().unwrap().image,
        "registry.example/org/sandbox@sha256:0123"
    );
}

#[tokio::test]
async fn the_signed_record_decides_whether_the_work_volume_stays() {
    let (mut lab, _admin, bob) = Lab::running().await;
    let r1 = lab.held().history[0].clone();
    let carol = membership("carol", ProjectRole::Viewer, "admin2", 1, T0 + 10);
    // A hand-off may choose to keep it; a request body cannot override it.
    let to_carol = next_keeping(&r1, "carol", "bob", true);
    let (status, body) = lab
        .call(
            &bob,
            "PUT",
            &path("/record"),
            json!({"record": to_carol, "keepWorkspace": false, "memberships": [carol]}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    lab.deliver("rcd_carol", Some(&to_carol)).unwrap();
    lab.wait_assignee("carol").await;
    assert!(!work_removed(&lab));
    let inherited = || async {
        let (_, body) = owner_call(&lab.env, "GET", "/api/transport/sandboxes", json!({})).await;
        body["sandboxes"][0]["workspaceInheritedFrom"].clone()
    };
    assert_eq!(
        inherited().await,
        json!({"userId": "user-bob", "accountKeyId": account("bob").account_key_id})
    );
    // An admin's reassignment that does not keep it starts fresh (the default).
    lab.acks();
    let to_dave = next_keeping(lab.held().history.last().unwrap(), "dave", "owner", false);
    let (status, body) = owner_call(
        &lab.env,
        "PUT",
        &path("/record"),
        json!({"record": to_dave, "keepWorkspace": true}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    lab.deliver("rcd_dave", Some(&to_dave)).unwrap();
    lab.wait_assignee("dave").await;
    assert!(work_removed(&lab));
    let (_, body) = owner_call(&lab.env, "GET", "/api/transport/sandboxes", json!({})).await;
    assert_eq!(
        body["sandboxes"][0]["workspaceInheritedFrom"],
        Value::Null,
        "cleared when fresh"
    );
}

#[tokio::test]
async fn a_reassignment_from_org_state_stops_the_container_and_waits_for_the_token() {
    let (lab, _admin, bob) = Lab::running().await;
    let r1 = lab.held().history[0].clone();
    let r2 = next(&r1, "carol", "admin2");
    let (_, body) = push(
        &lab.env,
        json!({"sandboxRecords": [{"sandboxId": sandbox_id(), "history": [r2], "handOffsFrozen": false, "handOffForks": []}]}),
    )
    .await;
    assert_eq!(body["accepted"], 1, "{body}");
    // The previous assignee's container stops at once.
    lab.wait(SandboxResourceState::Stopped).await;
    assert_eq!(lab.held().awaiting.as_deref(), Some("reassign"));
    let (carol, _) = lab.browser("carol").await;
    for (who, method, suffix) in [
        (&carol, "POST", "/start"),
        (&carol, "POST", "/rebuild"),
        (&carol, "GET", "/enrollment"),
        (&carol, "POST", "/enrolled"),
    ] {
        let (status, body) = lab.call(who, method, &path(suffix), json!({})).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (409, Some("sandbox_awaiting_token")),
            "{suffix}"
        );
    }
    assert_ne!(
        lab.call(&bob, "POST", &path("/start"), json!({})).await.0,
        200
    );
    lab.deliver("rcd_carol", Some(&r2)).unwrap();
    lab.wait_assignee("carol").await;
    // The record did not keep it: the same as through the browser.
    assert!(work_removed(&lab), "fresh by default");
    assert!(lab.held().awaiting.is_none());
}

#[tokio::test]
async fn a_closed_sandbox_is_never_started_and_an_admin_can_always_stop() {
    let (lab, _admin, bob) = Lab::running().await;
    // Remove admin2, who signed r1: the head no longer verifies.
    push(&lab.env, json!({"rosters": [genesis(), admin2_removed()]})).await;
    let (status, _) = lab.call(&bob, "POST", &path("/stop"), json!({})).await;
    assert_ne!(status, 200);
    let (status, body) = owner_call(&lab.env, "POST", &path("/stop"), json!({})).await;
    assert_eq!(status, 200, "{body}");
    lab.wait(SandboxResourceState::Stopped).await;
    // A start queued before a close finds it closed inside the lock.
    lab.env
        .state
        .db
        .with(|c| {
            c.execute(
                "UPDATE provisioned_sandboxes SET closed_at=1, pending_action='close'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    run(lab.env.state.clone(), Job::Start(sandbox_id())).await;
    assert_eq!(lab.resource().unwrap().state, SandboxResourceState::Stopped);
}

#[tokio::test]
async fn a_closed_org_stops_and_closes_every_sandbox() {
    let (lab, _admin, _bob) = Lab::running().await;
    let mut closing = roster(2, Some(&genesis()), &["owner", "admin2"], "owner");
    closing.closed = true;
    closing.signature = sign("owner", &org::roster_signing_input(&closing));
    let (_, body) = push(&lab.env, json!({"rosters": [genesis(), closing]})).await;
    assert!(body["accepted"].as_u64().unwrap() >= 1, "{body}");
    lab.wait(SandboxResourceState::Stopped).await;
    assert!(lab.held().closed_at.is_some());
    assert!(!lab.volumes().is_empty(), "volumes kept");
}

#[tokio::test]
async fn p_stands_down_when_the_relay_names_another_provisioner() {
    let (lab, admin, _bob) = Lab::running().await;
    let mut other = delegation();
    other.device_id = "new-provisioner".into();
    other.signature = sign("owner", &org::provisioner_signing_input(&other));
    // Only the relay's frame can say so.
    push(
        &lab.env,
        json!({"orgs": [{"orgId": ORG, "provisioner": {"delegation": other}}]}),
    )
    .await;
    assert_eq!(
        lab.call(&admin, "GET", "/api/transport/sandboxes", json!({}))
            .await
            .0,
        200
    );
    relay_frame(
        &lab.env,
        json!({"orgs": [{"orgId": ORG, "provisioner": {"delegation": other}}]}),
    )
    .await;
    let (status, _) = lab
        .call(&admin, "GET", "/api/transport/sandboxes", json!({}))
        .await;
    assert_eq!(status, 401, "no sandbox principal any more");
    let (status, body) = owner_call(&lab.env, "POST", &path("/stop"), json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("provisioner_inactive"))
    );
    assert_eq!(
        lab.resource().unwrap().state,
        SandboxResourceState::Running,
        "the container keeps running"
    );
    assert!(!lab.token("rcd_ignored"), "no tokens while standing down");
    // Named again: P resumes.
    relay_frame(
        &lab.env,
        json!({"orgs": [{"orgId": ORG, "provisioner": {"delegation": delegation()}}]}),
    )
    .await;
    let (_, status) = lab.browser("admin2").await;
    assert_eq!(status, 200);
    // `null`: no provisioner at all.
    relay_frame(
        &lab.env,
        json!({"orgs": [{"orgId": ORG, "provisioner": null}]}),
    )
    .await;
    let (status, body) = owner_call(&lab.env, "POST", &path("/stop"), json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("provisioner_inactive"))
    );
}

#[tokio::test]
async fn a_new_provisioner_adopts_an_existing_sandbox_with_the_rotated_token() {
    let (old, _admin, _bob) = Lab::running().await;
    let history = old.held().history.clone();
    let volumes = old.volumes();
    // Another provisioner database on the same Dokploy environment.
    let mut new = Lab::sharing(env().await, old.fixture.clone(), &old.url).await;
    assert_eq!(new.designate().await.0, 200);
    let (admin, _) = new.browser("admin2").await;
    let (status, body) = new
        .call(
            &admin,
            "POST",
            "/api/transport/sandboxes",
            json!({"record": history.last().unwrap(), "history": history, "relayUrl": "wss://relay.example", "name": "api-bob"}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let delivery = new
        .deliver("rcd_rotated_for_new_p", Some(history.last().unwrap()))
        .unwrap();
    new.wait(SandboxResourceState::Running).await;
    let running = new.running_env().unwrap();
    assert_eq!(
        running["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_rotated_for_new_p"
    );
    assert_ne!(running["POCKYMOE_RELAY_AGENT_TOKEN"], TOKEN);
    assert_eq!(new.volumes(), volumes, "adopted by name: same volumes");
    let creates = new
        .fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(r, _)| r == "/api/compose.create")
        .count();
    assert_eq!(creates, 1, "no second resource");
    for _ in 0..100 {
        if new.acks().contains(&delivery) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the delivery was not acknowledged");
}

#[tokio::test]
async fn sandbox_identity_comes_only_from_a_container_and_the_owner_can_remove_it() {
    let env = env().await;
    let path = write_pending(&env, &record("owner", "admin2", DEVICE, Some("prov")));
    // Not a container: the file is ignored.
    assert!(!install_pending(&env.state).unwrap());
    assert!(path.exists());
    assert!(!sandbox_mode(&env.state));
    // A record for another relay device is refused.
    std::fs::remove_file(&path).unwrap();
    write_pending(
        &env,
        &record("owner", "admin2", "another-device", Some("prov")),
    );
    let error = install_pending_file(&env.state).unwrap_err();
    assert_eq!(
        owner_trust::rejection_code(&error).1,
        "sandbox_device_mismatch"
    );
    std::fs::remove_file(pending_path(&env.state)).unwrap();
    write_pending(&env, &record("owner", "admin2", DEVICE, Some("prov")));
    assert!(install_pending_file(&env.state).unwrap());
    // The owner removes it on a device that is not a sandbox container.
    assert_eq!(
        owner_trust::rejection_code(&remove_identity(&env.state, true).unwrap_err()).1,
        "sandbox_container"
    );
    let (status, body) = owner_call(&env, "DELETE", "/api/sandbox", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert!(!sandbox_mode(&env.state));
    // `bind --reset` clears it too.
    write_pending(&env, &record("owner", "admin2", DEVICE, Some("prov")));
    install_pending_file(&env.state).unwrap();
    env.state.db.with(projects::reset_in).unwrap();
    assert!(!sandbox_mode(&env.state));
}

/// A second bound device of the same owner (an admin), `device-2`, with its
/// own database and Dokploy connection on the same Dokploy.
async fn other_provisioner(old: &Lab) -> Lab {
    let (dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
    let owner = crate::owner_trust::tests::live_owner_for_device(&state, "device-2");
    let env = Env {
        _dir: dir,
        state,
        owner,
    };
    Lab::sharing(env, old.fixture.clone(), &old.url).await
}

fn delegation_for(device: &str, created_at: i64) -> ProvisionerDelegation {
    let mut d = delegation();
    d.device_id = device.into();
    d.created_at = created_at;
    d.signature = sign("owner", &org::provisioner_signing_input(&d));
    d
}

#[tokio::test]
async fn the_org_moves_its_sandbox_to_another_provisioner_device() {
    let (old, _admin, _bob) = Lab::running().await;
    let r1 = old.held().history[0].clone();
    let volumes = old.volumes();
    // The owner designates another of their devices.
    let mut new = other_provisioner(&old).await;
    let d2 = delegation_for("device-2", T0 + 500);
    let (status, body) = owner_call(
        &new.env,
        "PUT",
        "/api/transport/sandbox-provisioner",
        json!({"delegation": d2, "rosters": [genesis()], "connectionId": new.connection}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    // The relay tells the old one, which stands down and keeps it running.
    relay_frame(
        &old.env,
        json!({"orgs": [{"orgId": ORG, "provisioner": {"delegation": d2}}]}),
    )
    .await;
    let (status, body) = owner_call(&old.env, "POST", &path("/stop"), json!({})).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (409, Some("provisioner_inactive"))
    );
    assert_eq!(old.resource().unwrap().state, SandboxResourceState::Running);
    // The relay rotated the token at the designation, for r1 (which names
    // the old device); then an admin signs r2 naming the new one.
    let mut r2 = next(&r1, "bob", "admin2");
    r2.provisioner_device_id = Some("device-2".into());
    r2.signature = sign("admin2", &org::sandbox_signing_input(&r2));
    let (admin, status) = new.browser("admin2").await;
    assert_eq!(status, 200);
    // A record naming the old provisioner is refused by the new one.
    let (status, _) = new
        .call(
            &admin,
            "POST",
            "/api/transport/sandboxes",
            json!({"record": r1, "relayUrl": "wss://relay.example"}),
        )
        .await;
    assert_eq!(status, 409);
    let (status, body) = new
        .call(
            &admin,
            "POST",
            "/api/transport/sandboxes",
            json!({"record": r2, "history": [r1, r2], "relayUrl": "wss://relay.example"}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    // The delivery names r1: a held revision with the same device and
    // assignee, so the new provisioner uses it.
    let delivery = new.deliver("rcd_for_device_2", Some(&r1)).unwrap();
    new.wait(SandboxResourceState::Running).await;
    assert_eq!(
        new.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_for_device_2"
    );
    assert_eq!(new.volumes(), volumes, "adopted by name, same volumes");
    let mut acked = Vec::new();
    for _ in 0..100 {
        acked.extend(new.acks());
        if !acked.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(acked, [delivery]);
    // A delivery for a revision naming another assignee is not taken.
    let stranger = next(&r1, "carol", "admin2");
    assert!(new.deliver("rcd_stranger", Some(&stranger)).is_some());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        new.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_for_device_2"
    );
}

#[test]
fn a_hand_off_cannot_keep_repositories_an_admin_chose_to_start_fresh() {
    let a = record("bob", "admin2", SANDBOX_DEVICE, Some(DEVICE));
    let key = |name: &str| account(name).account_public_key;
    // bob's volume; the admin gives it to carol fresh, carol hands to dave
    // keeping: bob's repositories must not reach dave.
    let to_carol = next_keeping(&a, "carol", "admin2", false);
    let to_dave = next_keeping(&to_carol, "dave", "carol", true);
    assert!(!keep_work_for(
        &[to_carol.clone(), to_dave.clone()],
        &key("bob")
    ));
    // Every revision since bob's keeps them: kept.
    let keep_carol = next_keeping(&a, "carol", "bob", true);
    let keep_dave = next_keeping(&keep_carol, "dave", "carol", true);
    assert!(keep_work_for(
        &[a.clone(), keep_carol.clone(), keep_dave.clone()],
        &key("bob")
    ));
    // carol's own volume (she was reassigned to before): only what follows her.
    assert!(keep_work_for(
        &[a.clone(), keep_carol.clone(), keep_dave],
        &key("carol")
    ));
    // The bound key is not in the history: every held revision must keep.
    assert!(!keep_work_for(&[a], &key("erin")));
}

#[tokio::test]
async fn an_admin_fresh_revision_then_a_keeping_hand_off_still_starts_fresh() {
    let (lab, _admin, _bob) = Lab::running().await;
    let r1 = lab.held().history[0].clone();
    // The admin gives it to carol, fresh; before the token arrives carol
    // hands it to dave, keeping.
    let to_carol = next_keeping(&r1, "carol", "admin2", false);
    let to_dave = next_keeping(&to_carol, "dave", "carol", true);
    let (status, body) = owner_call(
        &lab.env,
        "PUT",
        &path("/record"),
        json!({"record": to_carol}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (carol, status) = lab.browser("carol").await;
    assert_eq!(status, 200);
    let dave = membership("dave", ProjectRole::Viewer, "admin2", 1, T0 + 10);
    let (status, body) = lab
        .call(
            &carol,
            "PUT",
            &path("/record"),
            json!({"record": to_dave, "memberships": [dave]}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    lab.deliver("rcd_dave", Some(&to_dave)).unwrap();
    lab.wait_assignee("dave").await;
    assert!(work_removed(&lab), "bob's repositories do not reach dave");
}

#[tokio::test]
async fn org_sandbox_profile_and_tun_propagate_to_compose_and_standalone_http_api_is_owner_only() {
    let lab = Lab::new().await;
    assert_eq!(lab.designate().await.0, 200);
    let (admin, status) = lab.browser("admin2").await;
    assert_eq!(status, 200);

    // Org sandbox with standard profile + allowTun flows into Dokploy Compose.
    let mut rec = record("bob", "admin2", SANDBOX_DEVICE, Some(DEVICE));
    if let Some(spec) = &mut rec.spec {
        spec.profile = Some(SandboxPrivilegeProfile::Standard);
        spec.allow_tun = Some(true);
    }
    rec.signature = sign("admin2", &org::sandbox_signing_input(&rec));
    let (status, body) = lab.create(&admin, &rec).await;
    assert_eq!(status, 200, "{body}");
    lab.deliver(TOKEN, None).unwrap();
    lab.wait(SandboxResourceState::Running).await;
    let compose = lab.fixture.lock().unwrap().compose.clone().unwrap();
    let yaml = compose["composeFile"].as_str().unwrap();
    assert!(yaml.contains("NET_ADMIN"), "{yaml}");
    assert!(yaml.contains("/dev/net/tun:/dev/net/tun"), "{yaml}");
    assert!(yaml.contains("SETUID"), "{yaml}");
    assert!(!yaml.contains("no-new-privileges"), "{yaml}");

    // Non-owner org admin cannot request host mounts on org sandbox create.
    let (status, body) = lab
        .call(
            &admin,
            "POST",
            "/api/transport/sandboxes",
            json!({
                "record": rec,
                "relayUrl": "wss://relay.example",
                "signInPicks": [{"harness": "claude"}]
            }),
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "owner_required");

    // Non-owner cannot reach standalone sandbox management HTTP routes.
    let (status, body) = lab.call(&admin, "GET", "/api/sandboxes", json!({})).await;
    assert_eq!(status, 403, "{body}");

    // Owner can create, start, stop, rebuild, and delete a standalone persistent sandbox (no org!).
    let (status, created) = owner_call(
        &lab.env,
        "POST",
        "/api/sandboxes",
        json!({
            "connectionId": lab.connection,
            "name": "my-dev-box",
            "size": "small",
            "image": IMAGE,
            "profile": "standard",
            "allowTun": false,
            "start": true
        }),
    )
    .await;
    assert_eq!(status, 200, "{created}");
    assert_eq!(created["kind"], "standalone");
    assert_eq!(created["state"], "running");
    assert_eq!(created["profile"], "standard");
    let id = created["id"].as_str().unwrap().to_string();

    let (status, stopped) = owner_call(
        &lab.env,
        "POST",
        &format!("/api/sandboxes/{id}/stop"),
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "{stopped}");
    assert_eq!(stopped["state"], "stopped");

    let (status, deleted) = owner_call(
        &lab.env,
        "DELETE",
        &format!("/api/sandboxes/{id}"),
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "{deleted}");
    assert_eq!(deleted["state"], "deleted");
}
