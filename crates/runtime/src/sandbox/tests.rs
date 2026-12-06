use super::*;
use crate::environment::tests::{api_fixture, FixtureState};
use serde_json::{json, Value};
use std::sync::Mutex;

const TOKEN: &str = "relay-device-token-should-not-escape";

fn sandbox_connection(base_url: &str) -> UpdateEnvironmentConnectionRequest {
    UpdateEnvironmentConnectionRequest {
        name: "sandboxes".into(),
        base_url: base_url.into(),
        api_key: Some("fixture-secret-should-not-escape".into()),
        dokploy_environment_id: "fixture-env".into(),
        image: String::new(),
        storage_node: "local".into(),
        docker_host: None,
        allowed_roots: Vec::new(),
        allowed_egress_hosts: Vec::new(),
        cpu_limit: 8.0,
        memory_limit_bytes: 16 * 1024 * 1024 * 1024,
        pids_limit: 2048,
        nofile_limit: 65536,
        purposes: Some(vec![ConnectionPurpose::Sandboxes]),
        dokploy_server_id: Some("srv-1".into()),
        sandbox_image_repositories: None,
    }
}

fn local_sandbox_connection(base_url: &str, root: &Path) -> UpdateEnvironmentConnectionRequest {
    UpdateEnvironmentConnectionRequest {
        name: "local-sandboxes".into(),
        base_url: base_url.into(),
        api_key: Some("fixture-secret-should-not-escape".into()),
        dokploy_environment_id: "fixture-env".into(),
        image: String::new(),
        storage_node: "local".into(),
        docker_host: None,
        allowed_roots: vec![root.to_string_lossy().into_owned()],
        allowed_egress_hosts: Vec::new(),
        cpu_limit: 8.0,
        memory_limit_bytes: 16 * 1024 * 1024 * 1024,
        pids_limit: 2048,
        nofile_limit: 65536,
        purposes: Some(vec![ConnectionPurpose::Sandboxes]),
        dokploy_server_id: None,
        sandbox_image_repositories: None,
    }
}

fn deployment(account: &str) -> SandboxDeploymentInput {
    SandboxDeploymentInput {
        relay_server_url: "wss://relay.example".into(),
        relay_agent_token: format!("{TOKEN}-{account}"),
        web_origin: Some("https://web.example".into()),
        account_key: account.into(),
        sandbox_record: "eyJyZXZpc2lvbiI6MX0".into(),
    }
}

fn create_request(id: &str, connection_id: &str) -> CreateSandboxResourceRequest {
    CreateSandboxResourceRequest {
        sandbox_id: id.into(),
        connection_id: connection_id.into(),
        name: Some("Alice's sandbox".into()),
        size: None,
        limits: None,
        image: Some("ghcr.io/dufangshi/pockymoe-sandbox:0.0.1".into()),
        profile: SandboxPrivilegeProfile::Standard,
        allow_tun: false,
        extra_mounts: Vec::new(),
        sign_in_picks: Vec::new(),
        deployment: deployment("account-a"),
    }
}

struct Lab {
    root: tempfile::TempDir,
    fixture: Arc<Mutex<FixtureState>>,
    url: String,
    _task: tokio::task::JoinHandle<()>,
}

impl Lab {
    async fn new() -> Self {
        let (url, fixture, task) = api_fixture().await;
        Self {
            root: tempfile::tempdir().unwrap(),
            fixture,
            url,
            _task: task,
        }
    }

    async fn provisioner(&self, name: &str) -> (Arc<EnvironmentManager>, SandboxManager, String) {
        let environments = Arc::new(EnvironmentManager::new(
            &self.root.path().join(format!("{name}.sqlite")),
        ));
        let connection = environments
            .save_connection("new", &sandbox_connection(&self.url))
            .await
            .unwrap();
        let sandboxes = environments.sandboxes();
        (environments, sandboxes, connection.id)
    }

    async fn local_provisioner(
        &self,
        name: &str,
        allowed: &Path,
    ) -> (Arc<EnvironmentManager>, SandboxManager, String) {
        let environments = Arc::new(EnvironmentManager::new(
            &self.root.path().join(format!("{name}.sqlite")),
        ));
        let connection = environments
            .save_connection("new", &local_sandbox_connection(&self.url, allowed))
            .await
            .unwrap();
        let sandboxes = environments.sandboxes();
        (environments, sandboxes, connection.id)
    }

    fn calls(&self, route: &str) -> Vec<Value> {
        self.fixture
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(r, _)| r == route)
            .map(|(_, body)| body.clone())
            .collect()
    }

    fn commands(&self) -> Vec<String> {
        self.calls("/api/compose.update")
            .iter()
            .filter(|body| body.get("composeFile").is_none())
            .filter_map(|body| body["command"].as_str().map(str::to_owned))
            .collect()
    }

    fn running_env(&self) -> Option<Value> {
        self.fixture.lock().unwrap().sandbox_running.clone()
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
}

#[tokio::test]
async fn sandbox_lifecycle_uses_the_remote_server_named_volumes_and_its_own_network() {
    let lab = Lab::new().await;
    let (environments, sandboxes, connection) = lab.provisioner("p").await;
    let test = environments.test_connection(&connection).await.unwrap();
    assert!(test.ok, "{}", test.detail);
    let routes: Vec<_> = lab
        .fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .map(|(r, _)| r.clone())
        .collect();
    assert_eq!(routes, ["/api/project.all", "/api/environment.one"]);

    let created = sandboxes
        .create(&create_request("sbx-1", &connection))
        .await
        .unwrap();
    assert_eq!(created.state, SandboxResourceState::Stopped);
    assert_eq!(created.size, Some(SandboxSize::Small));
    assert_eq!(created.profile, SandboxPrivilegeProfile::Standard);
    assert!(!created.allow_tun);
    assert_eq!(created.server_id.as_deref(), Some("srv-1"));
    assert!(created.enrollment_pending);
    assert!(lab.calls("/api/compose.create").is_empty());
    let secret = sandboxes.enrollment_secret("sbx-1").unwrap().unwrap();
    assert_eq!(B64.decode(&secret).unwrap().len(), 32);
    let public = serde_json::to_string(&sandboxes.snapshot().unwrap()).unwrap();
    assert!(!public.contains(TOKEN) && !public.contains(&secret));

    let running = sandboxes.start("sbx-1").await.unwrap();
    assert_eq!(running.state, SandboxResourceState::Running);
    assert_eq!(running.compose_id.as_deref(), Some("fixture-compose"));
    let create = &lab.calls("/api/compose.create")[0];
    assert_eq!(create["name"], "pmsbx-sbx-1");
    assert_eq!(create["serverId"], "srv-1");
    let update = lab
        .calls("/api/compose.update")
        .into_iter()
        .find(|b| b.get("composeFile").is_some())
        .unwrap();
    assert_eq!(
        update["serviceNetworks"],
        json!([{"serviceName":"supervisor","networkIds":[],"detachDokployNetwork":true}])
    );
    compose::assert_safe_profile(
        update["composeFile"].as_str().unwrap(),
        SandboxPrivilegeProfile::Standard,
        false,
        false,
    );
    let env = lab.running_env().unwrap();
    assert_eq!(env["POCKYMOE_ENROLL_SECRET"], secret.as_str());
    assert_eq!(
        env["POCKYMOE_RELAY_AGENT_TOKEN"],
        format!("{TOKEN}-account-a")
    );
    assert_eq!(env["POCKYMOE_ACCOUNT_KEY"], "account-a");
    assert_eq!(env["POCKYMOE_HOST"], "127.0.0.1");
    assert_eq!(lab.volumes(), ["pmsbx-sbx-1-state", "pmsbx-sbx-1-work"]);

    let deploys = lab.calls("/api/compose.deploy").len();
    let enrolled = sandboxes.mark_enrolled("sbx-1").await.unwrap();
    assert!(!enrolled.enrollment_pending);
    assert!(sandboxes.enrollment_secret("sbx-1").unwrap().is_none());
    assert_eq!(lab.calls("/api/compose.deploy").len(), deploys);
    let spec = lab.fixture.lock().unwrap().compose.clone().unwrap();
    assert!(!spec["composeFile"].as_str().unwrap().contains(&secret));
    assert!(!spec["composeFile"]
        .as_str()
        .unwrap()
        .contains("POCKYMOE_ENROLL_SECRET"));

    let stopped = sandboxes.stop("sbx-1").await.unwrap();
    assert_eq!(stopped.state, SandboxResourceState::Stopped);
    assert!(lab.running_env().is_none());
    assert!(lab.commands().last().unwrap().ends_with(" stop"));
    assert!(lab
        .commands()
        .last()
        .unwrap()
        .starts_with("compose -p pmsbx-sbx-1-rg1o4a "));

    let rebuilt = sandboxes
        .rebuild(
            "sbx-1",
            &RebuildSandboxResourceRequest {
                image: Some("ghcr.io/dufangshi/pockymoe-sandbox:0.0.2".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(rebuilt.state, SandboxResourceState::Running);
    assert_eq!(rebuilt.image, "ghcr.io/dufangshi/pockymoe-sandbox:0.0.2");
    assert!(lab
        .commands()
        .last()
        .unwrap()
        .ends_with(" down --remove-orphans"));
    assert!(!lab.commands().iter().any(|c| c.starts_with("volume rm")));
    assert!(lab
        .running_env()
        .unwrap()
        .get("POCKYMOE_ENROLL_SECRET")
        .is_none());
    assert_eq!(lab.calls("/api/compose.create").len(), 1);

    let deleted = sandboxes.delete("sbx-1").await.unwrap();
    assert_eq!(deleted.state, SandboxResourceState::Deleted);
    assert_eq!(
        lab.commands().last().unwrap(),
        "volume rm -f pmsbx-sbx-1-state pmsbx-sbx-1-work"
    );
    assert_eq!(
        lab.calls("/api/compose.delete"),
        [json!({"composeId":"fixture-compose","deleteVolumes":true})]
    );
    assert!(lab.volumes().is_empty());
    assert!(lab.fixture.lock().unwrap().compose.is_none());
    assert_eq!(
        sandboxes.delete("sbx-1").await.unwrap().state,
        SandboxResourceState::Deleted
    );
    let sidecar =
        std::fs::read_to_string(lab.root.path().join("p.sqlite.environments/resources.json"))
            .unwrap();
    assert!(!sidecar.contains(TOKEN));
    assert!(sandboxes.start("sbx-1").await.is_err());
}

#[tokio::test]
async fn standalone_persistent_sandbox_supports_sudo_tun_host_mounts_and_survives_restart() {
    let lab = Lab::new().await;
    let projects = lab.root.path().join("projects");
    let app_dir = projects.join("demo-app");
    std::fs::create_dir_all(&app_dir).unwrap();
    let db = lab.root.path().join("standalone.sqlite");

    let created_id = {
        let environments = Arc::new(EnvironmentManager::new(&db));
        let connection = environments
            .save_connection("new", &local_sandbox_connection(&lab.url, &projects))
            .await
            .unwrap();
        let sandboxes = environments.sandboxes();

        // Locked profile with allowTun must be rejected.
        assert!(sandboxes
            .create_standalone(&CreateStandaloneSandboxRequest {
                connection_id: connection.id.clone(),
                name: Some("bad-locked-tun".into()),
                size: Some(SandboxSize::Small),
                limits: None,
                image: Some("ghcr.io/dufangshi/pockymoe-sandbox:0.14.23".into()),
                profile: SandboxPrivilegeProfile::Locked,
                allow_tun: true,
                extra_mounts: Vec::new(),
                sign_in_picks: Vec::new(),
                relay_server_url: None,
                relay_agent_token: None,
                web_origin: None,
                account_key: None,
                enroll_secret: None,
                start: false,
                friend: None,
            })
            .await
            .is_err());

        let created = sandboxes
            .create_standalone(&CreateStandaloneSandboxRequest {
                connection_id: connection.id.clone(),
                name: Some("dev-box".into()),
                size: Some(SandboxSize::Medium),
                limits: None,
                image: Some("ghcr.io/dufangshi/pockymoe-sandbox:0.14.23".into()),
                profile: SandboxPrivilegeProfile::Standard,
                allow_tun: true,
                extra_mounts: vec![ExtraMountSpec {
                    source: app_dir.to_string_lossy().into_owned(),
                    read_only: false,
                }],
                sign_in_picks: Vec::new(),
                relay_server_url: Some("wss://relay.example".into()),
                relay_agent_token: Some("rcd_standalone_secret".into()),
                web_origin: Some("https://web.example".into()),
                account_key: None,
                enroll_secret: None,
                start: true,
                friend: None,
            })
            .await
            .unwrap();
        assert_eq!(created.kind, SandboxKind::Standalone);
        assert_eq!(created.state, SandboxResourceState::Running);
        assert_eq!(created.profile, SandboxPrivilegeProfile::Standard);
        assert!(created.allow_tun);
        assert!(created.relay_configured);
        assert_eq!(created.extra_mounts.len(), 1);

        let update = lab
            .calls("/api/compose.update")
            .into_iter()
            .find(|b| b.get("composeFile").is_some())
            .unwrap();
        let yaml = update["composeFile"].as_str().unwrap();
        compose::assert_safe_profile(yaml, SandboxPrivilegeProfile::Standard, true, true);
        assert!(yaml.contains(
            &app_dir
                .canonicalize()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        ));
        assert!(yaml.contains("POCKYMOE_SANDBOX_MODE: standalone"));
        let public = serde_json::to_string(&sandboxes.snapshot().unwrap()).unwrap();
        assert!(!public.contains("rcd_standalone_secret"));

        created.id
    };

    // Simulated host Supervisor restart: running persistent sandbox stays Running
    // and no stop/redeploy is sent to Dokploy!
    let calls_before_restart = lab.fixture.lock().unwrap().calls.len();
    let restarted_envs = Arc::new(EnvironmentManager::new(&db));
    let restarted = restarted_envs.sandboxes();
    let dto = restarted.get(&created_id).unwrap();
    assert_eq!(dto.state, SandboxResourceState::Running);
    assert_eq!(dto.kind, SandboxKind::Standalone);
    assert_eq!(
        lab.fixture.lock().unwrap().calls.len(),
        calls_before_restart
    );
}

#[tokio::test]
async fn remote_server_sandboxes_refuse_host_mounts() {
    let lab = Lab::new().await;
    let projects = lab.root.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let (_envs, sandboxes, remote_conn) = lab.provisioner("remote").await;
    let err = sandboxes
        .create_standalone(&CreateStandaloneSandboxRequest {
            connection_id: remote_conn,
            name: Some("remote-mount".into()),
            size: Some(SandboxSize::Small),
            limits: None,
            image: Some("ghcr.io/dufangshi/pockymoe-sandbox:0.14.23".into()),
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: false,
            extra_mounts: vec![ExtraMountSpec {
                source: projects.to_string_lossy().into_owned(),
                read_only: true,
            }],
            sign_in_picks: Vec::new(),
            relay_server_url: None,
            relay_agent_token: None,
            web_origin: None,
            account_key: None,
            enroll_secret: None,
            start: false,
            friend: None,
        })
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("remote Dokploy server"), "{err}");
}

#[tokio::test]
async fn locked_profile_disables_sudo_with_read_only_root_and_no_new_privileges() {
    let lab = Lab::new().await;
    let projects = lab.root.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let (_envs, sandboxes, conn) = lab.local_provisioner("locked", &projects).await;
    let mut req = create_request("sbx-locked", &conn);
    req.profile = SandboxPrivilegeProfile::Locked;
    req.allow_tun = false;
    sandboxes.create(&req).await.unwrap();
    sandboxes.start("sbx-locked").await.unwrap();
    let update = lab
        .calls("/api/compose.update")
        .into_iter()
        .find(|b| b.get("composeFile").is_some())
        .unwrap();
    compose::assert_safe_profile(
        update["composeFile"].as_str().unwrap(),
        SandboxPrivilegeProfile::Locked,
        false,
        false,
    );
}

#[tokio::test]
async fn reassignment_drops_the_state_volume_and_keeps_work_only_on_request() {
    let lab = Lab::new().await;
    let (_environments, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .create(&create_request("sbx-2", &connection))
        .await
        .unwrap();
    sandboxes.start("sbx-2").await.unwrap();
    sandboxes.mark_enrolled("sbx-2").await.unwrap();

    let fresh = sandboxes
        .reassign(
            "sbx-2",
            &ReassignSandboxResourceRequest {
                deployment: deployment("account-b"),
                keep_work: false,
            },
        )
        .await
        .unwrap();
    assert_eq!(fresh.state, SandboxResourceState::Running);
    assert_eq!(fresh.account_key, "account-b");
    assert!(fresh.enrollment_pending);
    let commands = lab.commands();
    let n = commands.len();
    assert!(commands[n - 2].ends_with(" down --remove-orphans"));
    assert_eq!(
        commands[n - 1],
        "volume rm -f pmsbx-sbx-2-state pmsbx-sbx-2-work"
    );
    let secret = sandboxes.enrollment_secret("sbx-2").unwrap().unwrap();
    let env = lab.running_env().unwrap();
    assert_eq!(env["POCKYMOE_ACCOUNT_KEY"], "account-b");
    assert_eq!(
        env["POCKYMOE_RELAY_AGENT_TOKEN"],
        format!("{TOKEN}-account-b")
    );
    assert_eq!(env["POCKYMOE_ENROLL_SECRET"], secret.as_str());

    sandboxes
        .reassign(
            "sbx-2",
            &ReassignSandboxResourceRequest {
                deployment: deployment("account-c"),
                keep_work: true,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        lab.commands().last().unwrap(),
        "volume rm -f pmsbx-sbx-2-state"
    );
    assert_ne!(
        sandboxes.enrollment_secret("sbx-2").unwrap().unwrap(),
        secret,
        "every assignment escrows a new secret"
    );
    assert_eq!(lab.calls("/api/compose.create").len(), 1);
    let before = lab.fixture.lock().unwrap().calls.len();
    let mut invalid = deployment("account-d");
    invalid.sandbox_record = "not base64url!".into();
    assert!(sandboxes
        .reassign(
            "sbx-2",
            &ReassignSandboxResourceRequest {
                deployment: invalid,
                keep_work: false
            }
        )
        .await
        .is_err());
    assert_eq!(lab.fixture.lock().unwrap().calls.len(), before);
    assert_eq!(sandboxes.get("sbx-2").unwrap().account_key, "account-c");
}

#[tokio::test]
async fn a_new_provisioner_adopts_the_resource_by_its_deterministic_name() {
    let lab = Lab::new().await;
    let (_a_env, first, connection) = lab.provisioner("first").await;
    first
        .create(&create_request("sbx-3", &connection))
        .await
        .unwrap();
    first.start("sbx-3").await.unwrap();
    drop(first);

    let (_b_env, second, connection) = lab.provisioner("second").await;
    second
        .create(&create_request("sbx-3", &connection))
        .await
        .unwrap();
    let adopted = second.start("sbx-3").await.unwrap();
    assert_eq!(adopted.compose_id.as_deref(), Some("fixture-compose"));
    assert_eq!(lab.calls("/api/compose.create").len(), 1);
    assert!(!lab.commands().iter().any(|c| c.starts_with("volume rm")));
    assert_eq!(lab.volumes().len(), 2);
}

#[tokio::test]
async fn a_lost_create_response_is_recovered_and_never_duplicated() {
    let lab = Lab::new().await;
    let (_env, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .create(&create_request("sbx-4", &connection))
        .await
        .unwrap();
    lab.fixture.lock().unwrap().lose_create_response = true;
    lab.fixture.lock().unwrap().hide_compose = true;
    let error = sandboxes.start("sbx-4").await.unwrap_err().to_string();
    assert!(!error.contains("fixture-secret"), "{error}");
    assert_eq!(
        sandboxes.get("sbx-4").unwrap().state,
        SandboxResourceState::Error
    );
    assert!(sandboxes.start("sbx-4").await.is_err());
    assert_eq!(lab.calls("/api/compose.create").len(), 1);
    lab.fixture.lock().unwrap().hide_compose = false;
    let recovered = sandboxes.start("sbx-4").await.unwrap();
    assert_eq!(recovered.state, SandboxResourceState::Running);
    assert_eq!(lab.calls("/api/compose.create").len(), 1);
}

#[tokio::test]
async fn a_resource_on_another_server_is_not_adopted() {
    let lab = Lab::new().await;
    let (_env, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .create(&create_request("sbx-5", &connection))
        .await
        .unwrap();
    sandboxes.start("sbx-5").await.unwrap();
    lab.fixture.lock().unwrap().compose.as_mut().unwrap()["serverId"] = json!("elsewhere");
    let error = sandboxes.stop("sbx-5").await.unwrap_err().to_string();
    assert!(error.contains("different server"), "{error}");
    assert!(lab.running_env().is_some());
}

#[tokio::test]
async fn failed_deployments_are_errors_that_keep_capacity_reserved() {
    let lab = Lab::new().await;
    let (_env, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .save_budget(&SandboxBudgetDto {
            max_running: 1,
            max_cpu: 16.0,
            max_memory_bytes: 64 * 1024 * 1024 * 1024,
        })
        .await
        .unwrap();
    sandboxes
        .create(&create_request("sbx-6", &connection))
        .await
        .unwrap();
    sandboxes
        .create(&create_request("sbx-7", &connection))
        .await
        .unwrap();
    lab.fixture.lock().unwrap().fail_next_deploy = true;
    let error = sandboxes.start("sbx-6").await.unwrap_err().to_string();
    assert!(error.contains("deployment failed"), "{error}");
    let failed = sandboxes.get("sbx-6").unwrap();
    assert_eq!(failed.state, SandboxResourceState::Error);
    assert!(!failed.last_error.unwrap().contains(TOKEN));
    let error = sandboxes.start("sbx-7").await.unwrap_err().to_string();
    assert!(error.contains("budget"), "{error}");
    assert_eq!(lab.calls("/api/compose.create").len(), 1);
    assert_eq!(
        sandboxes.start("sbx-6").await.unwrap().state,
        SandboxResourceState::Running
    );
    sandboxes.stop("sbx-6").await.unwrap();
    assert_eq!(
        sandboxes.start("sbx-7").await.unwrap().state,
        SandboxResourceState::Running
    );
    assert!(sandboxes
        .save_budget(&SandboxBudgetDto {
            max_running: 1,
            max_cpu: 1.0,
            max_memory_bytes: 64 * 1024 * 1024 * 1024,
        })
        .await
        .is_err());
}

#[tokio::test]
async fn limits_are_mandatory_presets_or_explicit_and_capped_by_the_connection() {
    let lab = Lab::new().await;
    let (environments, sandboxes, connection) = lab.provisioner("p").await;
    let mut input = create_request("sbx-8", &connection);
    input.size = Some(SandboxSize::Large);
    let large = sandboxes.create(&input).await.unwrap();
    assert_eq!(large.limits, SandboxSize::Large.limits());

    let mut capped = sandbox_connection(&lab.url);
    capped.cpu_limit = 2.0;
    capped.memory_limit_bytes = 4 * 1024 * 1024 * 1024;
    let capped = environments.save_connection("new", &capped).await.unwrap();
    let mut input = create_request("sbx-9", &capped.id);
    input.size = Some(SandboxSize::Medium);
    assert!(sandboxes.create(&input).await.is_err());
    input.size = Some(SandboxSize::Small);
    input.limits = Some(SandboxSize::Small.limits());
    assert!(sandboxes.create(&input).await.is_err(), "size and limits");
    input.size = None;
    input.limits = Some(EnvironmentLimitsDto {
        cpu: 1.0,
        memory_bytes: 1024 * 1024 * 1024,
        pids: 1024,
        nofile: 4096,
    });
    assert_eq!(sandboxes.create(&input).await.unwrap().size, None);
    for (id, image) in [
        ("sbx-10", "ghcr.io/dufangshi/pockymoe-sandbox:latest"),
        ("sbx-11", "ghcr.io/dufangshi/pockymoe-sandbox"),
    ] {
        let mut input = create_request(id, &connection);
        input.image = Some(image.into());
        assert!(sandboxes.create(&input).await.is_err(), "{image}");
    }
    for id in ["", "UPPER", "-x", "a/b", &"a".repeat(37)] {
        assert!(sandboxes
            .create(&create_request(id, &connection))
            .await
            .is_err());
    }
    let mut input = create_request("sbx-12", &connection);
    input.image = None;
    assert_eq!(
        sandboxes.create(&input).await.unwrap().image,
        format!(
            "ghcr.io/dufangshi/pockymoe-sandbox:{}",
            env!("CARGO_PKG_VERSION")
        )
    );
    let custom = environments
        .sandboxes()
        .with_default_image("registry.example/sandbox:7")
        .unwrap();
    let mut input = create_request("sbx-13", &connection);
    input.image = None;
    assert_eq!(
        custom.create(&input).await.unwrap().image,
        "registry.example/sandbox:7"
    );
}

#[tokio::test]
async fn connection_server_and_purpose_are_locked_while_owning_sandboxes() {
    let lab = Lab::new().await;
    let (environments, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .create(&create_request("sbx-b", &connection))
        .await
        .unwrap();
    let mut rename = sandbox_connection(&lab.url);
    rename.name = "renamed".into();
    rename.purposes = None;
    rename.dokploy_server_id = None;
    rename.api_key = None;
    let renamed = environments
        .save_connection(&connection, &rename)
        .await
        .unwrap();
    assert_eq!(renamed.purposes, [ConnectionPurpose::Sandboxes]);
    assert_eq!(renamed.dokploy_server_id.as_deref(), Some("srv-1"));

    let mut moved = rename.clone();
    moved.dokploy_server_id = Some(String::new());
    assert!(environments
        .save_connection(&connection, &moved)
        .await
        .is_err());

    sandboxes.delete("sbx-b").await.unwrap();
    assert!(environments
        .save_connection(&connection, &moved)
        .await
        .is_ok());
}

#[tokio::test]
async fn an_interrupted_operation_becomes_an_error_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("p.sqlite");
    {
        let environments = Arc::new(EnvironmentManager::new(&database));
        let connection = environments
            .save_connection("new", &sandbox_connection("http://127.0.0.1:1"))
            .await
            .unwrap();
        let sandboxes = environments.sandboxes();
        sandboxes
            .create(&create_request("sbx-r", &connection.id))
            .await
            .unwrap();
        sandboxes
            .update("sbx-r", |record| {
                record.dto.state = SandboxResourceState::Starting;
                Ok(())
            })
            .unwrap();
    }
    let environments = Arc::new(EnvironmentManager::new(&database));
    let sandboxes = environments.sandboxes();
    let record = sandboxes.record("sbx-r").unwrap();
    assert_eq!(record.dto.state, SandboxResourceState::Error);
    assert!(record.resource_active);
    assert!(record.dto.last_error.unwrap().contains("restarted"));
    assert!(record.enroll_secret.is_some(), "escrow survives a restart");
}

#[test]
fn deployment_env_matches_the_image_contract() {
    let mut record = SandboxResource {
        dto: SandboxResourceDto {
            id: "sbx-e".into(),
            name: "n".into(),
            connection_id: "c".into(),
            provider: "dokploy".into(),
            kind: SandboxKind::Org,
            state: SandboxResourceState::Stopped,
            image: "i:1".into(),
            size: None,
            limits: SandboxSize::Small.limits(),
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: false,
            extra_mounts: Vec::new(),
            sign_in_mounts: Vec::new(),
            relay_configured: true,
            compose_id: None,
            server_id: None,
            volumes: SandboxVolumesDto {
                state: compose::state_volume("sbx-e"),
                work: compose::work_volume("sbx-e"),
            },
            account_key: "account-a".into(),
            enrollment_pending: true,
            last_error: None,
            disk_quota_supported: false,
            created_at: String::new(),
            updated_at: String::new(),
            friend: None,
        },
        app_name: compose::app_name("sbx-e"),
        dokploy_app_name: None,
        create_pending: false,
        deploy_pending: false,
        resource_active: false,
        deployment: Some(deployment("account-a")),
        standalone: None,
        bind_mounts: Vec::new(),
        sign_in_env: BTreeMap::new(),
        enroll_secret: Some(new_secret()),
    };
    let env = |record: &SandboxResource| {
        let value: Value = serde_yaml::from_str(&render(record).unwrap()).unwrap();
        value["services"]["supervisor"]["environment"].clone()
    };
    let full = env(&record);
    for required in [
        "POCKYMOE_RELAY_SERVER_URL",
        "POCKYMOE_RELAY_AGENT_TOKEN",
        "POCKYMOE_ACCOUNT_KEY",
        "POCKYMOE_ENROLL_SECRET",
        "POCKYMOE_WEB_ORIGIN",
        "POCKYMOE_WORKSPACE_ROOT",
        "POCKYMOE_SANDBOX_RECORD",
    ] {
        assert!(full[required].is_string(), "{required}");
    }
    record.deployment.as_mut().unwrap().web_origin = None;
    record.enroll_secret = None;
    let enrolled = env(&record);
    assert!(enrolled.get("POCKYMOE_WEB_ORIGIN").is_none());
    assert!(enrolled.get("POCKYMOE_ENROLL_SECRET").is_none());
    assert_eq!(
        enrolled["POCKYMOE_ACCOUNT_KEY"],
        full["POCKYMOE_ACCOUNT_KEY"]
    );

    for (relay, ok) in [
        ("wss://relay.example", true),
        ("https://relay.example/", true),
        ("ws://127.0.0.1:8080", true),
        ("ws://relay.example", false),
        ("wss://relay.example/path", false),
        ("wss://relay.example/?q=1", false),
    ] {
        let mut input = deployment("a");
        input.relay_server_url = relay.into();
        assert_eq!(validate_deployment(&input).is_ok(), ok, "{relay}");
    }
    let mut input = deployment("a");
    input.web_origin = Some("wss://web.example".into());
    assert!(validate_deployment(&input).is_err());
}

#[tokio::test]
async fn respec_changes_limits_profile_and_tun_for_next_deploy() {
    let lab = Lab::new().await;
    let (_, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .create(&create_request("sbx-respec", &connection))
        .await
        .unwrap();
    let medium = SandboxSize::Medium.limits();
    let image = "ghcr.io/dufangshi/pockymoe-sandbox:0.0.2";
    let dto = sandboxes
        .respec(
            "sbx-respec",
            &medium,
            image,
            SandboxPrivilegeProfile::Standard,
            true,
            "eyJyZXZpc2lvbiI6Mn0",
        )
        .await
        .unwrap();
    assert_eq!((dto.limits.clone(), dto.image.as_str()), (medium, image));
    assert_eq!(dto.profile, SandboxPrivilegeProfile::Standard);
    assert!(dto.allow_tun);
    assert_eq!(dto.size, None);
    assert!(lab.calls("/api/compose.update").is_empty());

    // Locked + allowTun is refused.
    assert!(sandboxes
        .respec(
            "sbx-respec",
            &SandboxSize::Small.limits(),
            image,
            SandboxPrivilegeProfile::Locked,
            true,
            "eyJ9",
        )
        .await
        .is_err());

    let mut huge = SandboxSize::Large.limits();
    huge.cpu = 16.0;
    assert!(sandboxes
        .respec(
            "sbx-respec",
            &huge,
            image,
            SandboxPrivilegeProfile::Standard,
            false,
            "eyJ9"
        )
        .await
        .is_err());
    assert!(sandboxes
        .respec(
            "sbx-respec",
            &SandboxSize::Small.limits(),
            "ghcr.io/x/y:latest",
            SandboxPrivilegeProfile::Standard,
            false,
            "eyJ9"
        )
        .await
        .is_err());
    sandboxes.start("sbx-respec").await.unwrap();
    assert!(lab.running_env().unwrap()["POCKYMOE_SANDBOX_RECORD"] == "eyJyZXZpc2lvbiI6Mn0");
    sandboxes
        .save_budget(&SandboxBudgetDto {
            max_running: 1,
            max_cpu: 4.0,
            max_memory_bytes: 8 * 1024 * 1024 * 1024,
        })
        .await
        .unwrap();
    assert!(sandboxes
        .respec(
            "sbx-respec",
            &SandboxSize::Large.limits(),
            image,
            SandboxPrivilegeProfile::Standard,
            false,
            "eyJ9"
        )
        .await
        .is_err());
}

#[tokio::test]
async fn a_rotated_token_redeploys_with_the_same_volumes() {
    let lab = Lab::new().await;
    let (_, sandboxes, connection) = lab.provisioner("p").await;
    sandboxes
        .create(&create_request("sbx-rotate", &connection))
        .await
        .unwrap();
    sandboxes.start("sbx-rotate").await.unwrap();
    let volumes = lab.volumes();
    assert!(sandboxes
        .rotate_token("sbx-rotate", "bad token")
        .await
        .is_err());
    let dto = sandboxes
        .rotate_token("sbx-rotate", "rcd_rotated")
        .await
        .unwrap();
    assert_eq!(dto.state, SandboxResourceState::Running);
    assert_eq!(
        lab.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_rotated"
    );
    assert_eq!(lab.volumes(), volumes);
    sandboxes.stop("sbx-rotate").await.unwrap();
    let deploys = lab.calls("/api/compose.deploy").len();
    sandboxes
        .rotate_token("sbx-rotate", "rcd_later")
        .await
        .unwrap();
    assert_eq!(lab.calls("/api/compose.deploy").len(), deploys);
    sandboxes.start("sbx-rotate").await.unwrap();
    assert_eq!(
        lab.running_env().unwrap()["POCKYMOE_RELAY_AGENT_TOKEN"],
        "rcd_later"
    );
    sandboxes.stop("sbx-rotate").await.unwrap();
    lab.fixture.lock().unwrap().fail_next_deploy = true;
    assert!(sandboxes.start("sbx-rotate").await.is_err());
    assert_eq!(
        sandboxes.get("sbx-rotate").unwrap().state,
        SandboxResourceState::Error
    );
    let deploys = lab.calls("/api/compose.deploy").len();
    sandboxes
        .rotate_token("sbx-rotate", "rcd_after_error")
        .await
        .unwrap();
    assert_eq!(lab.calls("/api/compose.deploy").len(), deploys);
}

#[tokio::test]
async fn a_standalone_sandbox_drops_its_enrolment_secret_after_the_first_start() {
    let lab = Lab::new().await;
    let (_environments, sandboxes, connection) = lab.provisioner("escrow").await;
    let secret = "c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3JldA";
    let created = sandboxes
        .create_standalone(&CreateStandaloneSandboxRequest {
            connection_id: connection.clone(),
            relay_server_url: Some("https://relay.example".into()),
            relay_agent_token: Some(TOKEN.into()),
            account_key: Some("account-key-of-a-friend".into()),
            enroll_secret: Some(secret.into()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(created.enrollment_pending);
    assert_eq!(created.account_key, "account-key-of-a-friend");

    let started = sandboxes.start(&created.id).await.unwrap();
    assert_eq!(started.state, SandboxResourceState::Running);
    assert!(!started.enrollment_pending);
    // The deploy carried the secret; the spec Dokploy keeps afterwards does not.
    let specs: Vec<String> = lab
        .calls("/api/compose.update")
        .iter()
        .filter_map(|body| body["composeFile"].as_str().map(str::to_owned))
        .collect();
    assert!(specs.first().unwrap().contains(secret));
    assert!(!specs.last().unwrap().contains(secret));
    assert!(specs.last().unwrap().contains("POCKYMOE_ACCOUNT_KEY"));
    let public = serde_json::to_string(&sandboxes.snapshot().unwrap()).unwrap();
    assert!(!public.contains(secret) && !public.contains(TOKEN));

    // The owner's standalone routes never reach an org sandbox.
    let org = sandboxes
        .create(&create_request("org-escrow", &connection))
        .await
        .unwrap();
    assert!(sandboxes.standalone(&created.id).is_ok());
    assert!(sandboxes.standalone(&org.id).is_err());
}

/// A home whose ~/.ssh is a symlink to a dotfiles directory with one key.
#[cfg(unix)]
fn ssh_home(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let home = root.join("home");
    let dotfiles = root.join("dotfiles/ssh");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&dotfiles, home.join(".ssh")).unwrap();
    let ssh = dotfiles.canonicalize().unwrap();
    let key = ssh.join("id_ed25519");
    std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\nprivate-body\n").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(ssh.join("id_ed25519.pub"), "ssh-ed25519 AAAA owner\n").unwrap();
    std::fs::write(ssh.join("known_hosts"), "github.com ssh-ed25519 AAAA\n").unwrap();
    (home, ssh)
}

#[cfg(unix)]
struct TestHome;
#[cfg(unix)]
impl TestHome {
    fn set(home: &Path) -> Self {
        crate::environment::TEST_HOME.with(|h| *h.borrow_mut() = Some(home.to_owned()));
        Self
    }
}
#[cfg(unix)]
impl Drop for TestHome {
    fn drop(&mut self) {
        crate::environment::TEST_HOME.with(|h| *h.borrow_mut() = None);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn standalone_ssh_sign_in_renders_read_only_key_known_hosts_and_git_ssh_command() {
    if unsafe { libc::geteuid() } != 1000 {
        eprintln!("skipped: the SSH sign-in requires the device user to be UID 1000");
        return;
    }
    let lab = Lab::new().await;
    let projects = lab.root.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let (home, ssh) = ssh_home(lab.root.path());
    let _home = TestHome::set(&home);
    // Every path in the lab is inside allowedRoots, so only the policy refuses.
    let (_environments, sandboxes, connection) =
        lab.local_provisioner("ssh", lab.root.path()).await;
    let names = std::sync::atomic::AtomicUsize::new(0);
    let request =
        |picks: Vec<SignInPickSpec>, mounts: Vec<ExtraMountSpec>| CreateStandaloneSandboxRequest {
            connection_id: connection.clone(),
            name: Some(format!(
                "ssh-box-{}",
                names.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            )),
            size: Some(SandboxSize::Small),
            limits: None,
            image: Some("ghcr.io/dufangshi/pockymoe-sandbox:0.14.24".into()),
            profile: SandboxPrivilegeProfile::Standard,
            allow_tun: false,
            extra_mounts: mounts,
            sign_in_picks: picks,
            relay_server_url: None,
            relay_agent_token: None,
            web_origin: None,
            account_key: None,
            enroll_secret: None,
            start: true,
            friend: None,
        };
    let pick = |key_path: Option<String>| SignInPickSpec {
        harness: "ssh".into(),
        read_only: None,
        key_path,
    };
    let created = sandboxes
        .create_standalone(&request(vec![pick(None)], Vec::new()))
        .await
        .unwrap();
    assert_eq!(created.sign_in_mounts.len(), 2);
    assert!(created
        .sign_in_mounts
        .iter()
        .all(|m| m.harness == "ssh" && m.read_only));

    let update = lab
        .calls("/api/compose.update")
        .into_iter()
        .find(|b| b.get("composeFile").is_some())
        .unwrap();
    let yaml = update["composeFile"].as_str().unwrap();
    compose::assert_safe_profile(yaml, SandboxPrivilegeProfile::Standard, false, true);
    assert!(!yaml.contains("private-body"));
    let value: Value = serde_yaml::from_str(yaml).unwrap();
    let service = &value["services"]["supervisor"];
    let volumes = service["volumes"].as_array().unwrap();
    let bind = |target: &str| {
        volumes
            .iter()
            .find(|v| v["target"] == target)
            .unwrap_or_else(|| panic!("{target} is not mounted"))
            .clone()
    };
    let key = bind(ssh::KEY_TARGET);
    assert_eq!(key["type"], "bind");
    assert_eq!(key["read_only"], true);
    assert_eq!(
        key["source"],
        ssh.join("id_ed25519").to_string_lossy().as_ref()
    );
    assert_eq!(bind(ssh::KNOWN_HOSTS_TARGET)["read_only"], true);
    assert_eq!(
        service["environment"]["GIT_SSH_COMMAND"],
        ssh::git_ssh_command(true).as_str()
    );
    assert!(service["environment"].get("SSH_AUTH_SOCK").is_none());

    // ~/.ssh stays closed to every other mount, by its spelled or resolved path.
    for source in [ssh.clone(), home.join(".ssh")] {
        let error = sandboxes
            .create_standalone(&request(
                Vec::new(),
                vec![ExtraMountSpec {
                    source: source.to_string_lossy().into_owned(),
                    read_only: true,
                }],
            ))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("forbidden host secret store")
                || error.contains("sensitive host directory"),
            "{error}"
        );
    }
    // Keys outside ~/.ssh, writable or with loose permissions are refused.
    let other = lab.root.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(ssh.join("id_ed25519"), other.join("id_ed25519")).unwrap();
    std::fs::copy(ssh.join("id_ed25519.pub"), other.join("id_ed25519.pub")).unwrap();
    for (picks, reason) in [
        (
            vec![pick(Some(
                other.join("id_ed25519").to_string_lossy().into_owned(),
            ))],
            "only from ~/.ssh",
        ),
        (
            vec![SignInPickSpec {
                read_only: Some(false),
                ..pick(None)
            }],
            "read-only",
        ),
    ] {
        let error = sandboxes
            .create_standalone(&request(picks, Vec::new()))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(reason), "{error}");
    }
}
