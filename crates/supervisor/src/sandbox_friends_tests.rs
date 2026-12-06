use super::*;
use crate::projects::tests::{account, env, member_browser, owner_call, principal, register, Env};
use p256::ecdsa::SigningKey;
use pockymoe_protocol::{
    ConnectionPurpose, CreateStandaloneSandboxRequest, SandboxResourceState,
    UpdateEnvironmentConnectionRequest,
};
use pockymoe_runtime::environment::fixture::api_fixture;
use std::time::Duration;

const SECRET: &str = "enroll-secret-should-not-escape-0123456789abcdef";
const TOKEN: &str = "rcd_friend-token-should-not-escape";

struct Lab {
    env: Env,
    _task: tokio::task::JoinHandle<()>,
    connection: String,
}

fn friend(name: &str) -> SandboxFriendInput {
    let a = account(name);
    SandboxFriendInput {
        user_id: a.user_id,
        username: name.into(),
        account_key_id: a.account_key_id,
        account_public_key: a.account_public_key,
    }
}

fn accept_body(name: &str) -> Value {
    json!({
        "deviceId": "dev-friend-1",
        "relayServerUrl": "https://relay.example",
        "relayAgentToken": TOKEN,
        "webOrigin": "https://web.example",
        "accountKey": account(name).account_public_key,
        "enrollSecret": SECRET,
    })
}

impl Lab {
    async fn new() -> Self {
        let env = env().await;
        let (url, _fixture, task) = api_fixture().await;
        let connection = env
            .state
            .environments
            .save_connection(
                "new",
                &UpdateEnvironmentConnectionRequest {
                    name: "sandboxes".into(),
                    base_url: url,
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
                    sandbox_image_repositories: None,
                },
            )
            .await
            .unwrap()
            .id;
        Self {
            env,
            _task: task,
            connection,
        }
    }

    async fn offer(&self, name: &str) -> SandboxResourceDto {
        crate::environments::create(
            &self.env.state,
            &CreateStandaloneSandboxRequest {
                connection_id: self.connection.clone(),
                name: Some("dev-box".into()),
                friend: Some(friend(name)),
                ..Default::default()
            },
        )
        .await
        .unwrap()
    }

    async fn browser(&self, name: &str) -> ((BrowserPrincipal, SigningKey), u64) {
        let (cert, signing) = member_browser(name);
        let (status, _) = register(&self.env, &cert, &[]).await;
        ((principal(name, &cert), signing), status)
    }

    async fn call(
        &self,
        who: &(BrowserPrincipal, SigningKey),
        method: &str,
        path: &str,
        body: Value,
    ) -> (u64, Value) {
        crate::grants::tests::request(&self.env.state, Some(&who.0), &who.1, method, path, body)
            .await
    }

    fn resource(&self, id: &str) -> SandboxResourceDto {
        self.env.state.environments.sandboxes().get(id).unwrap()
    }

    async fn wait_running(&self, id: &str) -> SandboxResourceDto {
        for _ in 0..200 {
            let dto = self.resource(id);
            if dto.state == SandboxResourceState::Running {
                return dto;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never started: {:?}", self.resource(id));
    }
}

#[tokio::test]
async fn an_offer_keeps_the_sandbox_stopped_and_unregistered_until_the_friend_accepts() {
    let lab = Lab::new().await;
    let created = lab.offer("member").await;
    assert_eq!(created.state, SandboxResourceState::Stopped);
    assert!(!created.relay_configured);
    let f = created.friend.clone().unwrap();
    assert_eq!(f.state, SandboxFriendState::Waiting);
    assert_eq!(f.username, "member");
    // The owner cannot start or rebuild it while it waits.
    for path in ["start", "rebuild"] {
        let (status, body) = owner_call(
            &lab.env,
            "POST",
            &format!("/api/sandboxes/{}/{path}", created.id),
            json!({}),
        )
        .await;
        assert_eq!(status, 409, "{path}: {body}");
        assert_eq!(body["code"], "sandbox_waiting_for_friend");
    }
    let (status, listed) = owner_call(&lab.env, "GET", "/api/sandboxes", json!({})).await;
    assert_eq!(status, 200);
    assert_eq!(listed["sandboxes"][0]["friend"]["state"], "waiting");
}

#[tokio::test]
async fn only_the_named_friend_registers_reads_and_accepts_with_their_own_key() {
    let lab = Lab::new().await;
    let created = lab.offer("member").await;
    let offer = format!("/api/transport/sandbox-offers/{}", created.id);
    // Someone else cannot even register a browser here.
    let (_, status) = lab.browser("admin2").await;
    assert_ne!(status, 200);
    let (friend_browser, status) = lab.browser("member").await;
    assert_eq!(status, 200);
    let (status, body) = lab.call(&friend_browser, "GET", &offer, json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["offer"]["name"], "dev-box");
    assert_eq!(body["offer"]["state"], "waiting");
    // The friend reaches nothing else on the host.
    for (method, path) in [
        ("GET", "/api/threads"),
        ("GET", "/api/sandboxes"),
        ("GET", "/api/transport/sandboxes"),
    ] {
        let (status, _) = lab.call(&friend_browser, method, path, json!({})).await;
        assert_ne!(status, 200, "{method} {path}");
    }
    // An enrolment bound to another key is refused.
    let (status, body) = lab
        .call(
            &friend_browser,
            "POST",
            &format!("{offer}/accept"),
            accept_body("admin2"),
        )
        .await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["code"], "sandbox_offer_account_mismatch");
    assert!(!lab.resource(&created.id).relay_configured);

    let (status, body) = lab
        .call(
            &friend_browser,
            "POST",
            &format!("{offer}/accept"),
            accept_body("member"),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["offer"]["state"], "accepted");
    assert!(!body.to_string().contains(TOKEN) && !body.to_string().contains(SECRET));
    let running = lab.wait_running(&created.id).await;
    assert!(running.relay_configured);
    assert_eq!(running.account_key, account("member").account_public_key);
    let f = friend_of(&lab, &created.id);
    assert_eq!(f.state, SandboxFriendState::Accepted);
    assert_eq!(f.device_id.as_deref(), Some("dev-friend-1"));
    // The friend's registration ended with the offer.
    let (status, _) = lab.call(&friend_browser, "GET", &offer, json!({})).await;
    assert_ne!(status, 200);
}

fn friend_of(lab: &Lab, id: &str) -> SandboxFriendDto {
    super::friend(&lab.env.state, id).unwrap().unwrap()
}

#[tokio::test]
async fn cancelling_ends_the_friends_access_and_frees_the_sandbox() {
    let lab = Lab::new().await;
    let created = lab.offer("member").await;
    let (friend_browser, status) = lab.browser("member").await;
    assert_eq!(status, 200);
    let (status, body) = owner_call(
        &lab.env,
        "DELETE",
        &format!("/api/sandboxes/{}/friend", created.id),
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["friend"]["state"], "cancelled");
    let (status, _) = lab
        .call(
            &friend_browser,
            "POST",
            &format!("/api/transport/sandbox-offers/{}/accept", created.id),
            accept_body("member"),
        )
        .await;
    assert_ne!(status, 200);
    assert!(!lab.resource(&created.id).relay_configured);
    // A local-only sandbox now starts.
    let (status, body) = owner_call(
        &lab.env,
        "POST",
        &format!("/api/sandboxes/{}/start", created.id),
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
}

#[tokio::test]
async fn an_offer_refuses_relay_fields_a_start_and_a_key_that_is_not_its_id() {
    let lab = Lab::new().await;
    let base = CreateStandaloneSandboxRequest {
        connection_id: lab.connection.clone(),
        friend: Some(friend("member")),
        ..Default::default()
    };
    for bad in [
        CreateStandaloneSandboxRequest {
            start: true,
            ..base.clone()
        },
        CreateStandaloneSandboxRequest {
            relay_server_url: Some("https://relay.example".into()),
            relay_agent_token: Some(TOKEN.into()),
            ..base.clone()
        },
        CreateStandaloneSandboxRequest {
            friend: Some(SandboxFriendInput {
                account_key_id: account("admin2").account_key_id,
                ..friend("member")
            }),
            ..base.clone()
        },
    ] {
        assert!(crate::environments::create(&lab.env.state, &bad)
            .await
            .is_err());
    }
    assert!(lab
        .env
        .state
        .environments
        .sandboxes()
        .snapshot()
        .unwrap()
        .sandboxes
        .is_empty());
}

#[tokio::test]
async fn a_sandbox_that_ran_never_takes_a_friends_registration() {
    let lab = Lab::new().await;
    let sandboxes = lab.env.state.environments.sandboxes();
    let local = crate::environments::create(
        &lab.env.state,
        &CreateStandaloneSandboxRequest {
            connection_id: lab.connection.clone(),
            start: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let mut body = accept_body("member");
    body.as_object_mut().unwrap().remove("deviceId");
    let input: StandaloneRelayInput = serde_json::from_value(body).unwrap();
    assert!(sandboxes
        .configure_standalone_relay(&local.id, &input)
        .await
        .is_err());
}
