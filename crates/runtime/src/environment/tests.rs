use super::*;
use async_trait::async_trait;
use serde_json::{json, Value};

pub(crate) use super::fixture::{api_fixture, FixtureState};

struct FixtureDocker(Arc<Mutex<FixtureState>>);

struct WrongProofDocker(FixtureDocker);

struct UnavailableDocker;

#[async_trait]
impl EnvironmentDocker for UnavailableDocker {
    async fn host_info(&self, _: &LocalDockerContext) -> Result<DockerHostInfo> {
        bail!("fixture daemon unavailable")
    }
    async fn bind_sha256(
        &self,
        _: &LocalDockerContext,
        _: &Path,
        _: Option<&Path>,
    ) -> Result<String> {
        bail!("fixture daemon unavailable")
    }
    async fn inspect_environment(&self, _: &LocalDockerContext, _: &str) -> Result<Vec<Value>> {
        bail!("fixture daemon unavailable")
    }
}

#[async_trait]
impl EnvironmentDocker for WrongProofDocker {
    async fn host_info(&self, context: &LocalDockerContext) -> Result<DockerHostInfo> {
        self.0.host_info(context).await
    }
    async fn bind_sha256(
        &self,
        _: &LocalDockerContext,
        _: &Path,
        _: Option<&Path>,
    ) -> Result<String> {
        Ok("0".repeat(64))
    }
    async fn inspect_environment(
        &self,
        context: &LocalDockerContext,
        id: &str,
    ) -> Result<Vec<Value>> {
        self.0.inspect_environment(context, id).await
    }
}

#[async_trait]
impl EnvironmentDocker for FixtureDocker {
    async fn host_info(&self, _: &LocalDockerContext) -> Result<DockerHostInfo> {
        Ok(DockerHostInfo {
            daemon_id: self
                .0
                .lock()
                .unwrap()
                .daemon_id
                .clone()
                .unwrap_or_else(|| "fixture-daemon".into()),
            cpus: 8.0,
            memory_bytes: 16 * 1024 * 1024 * 1024,
            supervisor_container: None,
            host_namespace_verified: true,
        })
    }
    async fn bind_sha256(
        &self,
        _: &LocalDockerContext,
        source: &Path,
        relative: Option<&Path>,
    ) -> Result<String> {
        storage::file_sha256(
            &relative
                .map(|v| source.join(v))
                .unwrap_or_else(|| source.to_owned()),
        )
    }
    async fn bind_identity(
        &self,
        _: &LocalDockerContext,
        source: &Path,
    ) -> Result<(u64, u64, bool)> {
        let id = requests::source_identity(source)?;
        Ok((id.device, id.inode, id.directory))
    }
    async fn container_bind_identity(
        &self,
        _: &LocalDockerContext,
        _: &str,
        target: &str,
    ) -> Result<(u64, u64, bool)> {
        let mount = self
            .0
            .lock()
            .unwrap()
            .container
            .as_ref()
            .and_then(|c| c["Mounts"].as_array())
            .and_then(|mounts| mounts.iter().find(|m| m["Destination"] == target))
            .and_then(|m| m["Source"].as_str())
            .map(PathBuf::from)
            .context("fixture container mount missing")?;
        let id = requests::source_identity(&mount)?;
        Ok((id.device, id.inode, id.directory))
    }
    async fn inspect_environment(&self, _: &LocalDockerContext, id: &str) -> Result<Vec<Value>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .container
            .iter()
            .filter(|v| v["Config"]["Labels"][docker::ENVIRONMENT_LABEL] == id)
            .cloned()
            .collect())
    }
    async fn quiesce(&self, context: &LocalDockerContext, target: &QuiesceTarget) -> Result<()> {
        ensure!(
            self.host_info(context).await?.daemon_id == target.daemon_id,
            "fixture daemon identity differs"
        );
        let mut state = self.0.lock().unwrap();
        state.quiesce_calls.push(target.clone());
        let ignore = state.ignore_lifecycle || state.ignore_quiesce;
        if let Some(value) = state
            .container
            .as_mut()
            .filter(|value| value["Id"] == target.container_id)
        {
            if docker::verify_quiesce_target(value, target)? && !ignore {
                value["State"]["Running"] = json!(false);
            }
            ensure!(
                !docker::verify_quiesce_target(value, target)?,
                "fixture old writer is still running"
            );
        }
        Ok(())
    }
}

fn connection(base_url: &str, root: &Path) -> UpdateEnvironmentConnectionRequest {
    UpdateEnvironmentConnectionRequest {
        name: "fixture".into(),
        base_url: base_url.into(),
        api_key: Some("fixture-secret-should-not-escape".into()),
        dokploy_environment_id: "fixture-env".into(),
        image: "fixture-worker:1".into(),
        storage_node: "local".into(),
        docker_host: None,
        allowed_roots: vec![root.to_string_lossy().into_owned()],
        allowed_egress_hosts: Vec::new(),
        cpu_limit: 1.0,
        memory_limit_bytes: 256 * 1024 * 1024,
        pids_limit: 128,
        nofile_limit: 1024,
        purposes: None,
        dokploy_server_id: None,
        sandbox_image_repositories: None,
    }
}

fn fixture_project(root: &Path, name: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(&path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if path.metadata().unwrap().uid() == 0 {
            std::os::unix::fs::chown(&path, Some(1000), Some(1000)).unwrap();
        }
    }
    path
}

#[tokio::test]
async fn lifecycle_is_persistent_generation_fenced_and_retains_data() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    std::fs::write(project.join("sentinel"), "keep-project").unwrap();
    let (url, fixture, task) = api_fixture().await;
    let database = root.path().join("supervisor.sqlite");
    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let connection = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    assert!(manager.test_connection(&connection.id).await.unwrap().ok);
    let input = CreateEnvironmentRequest {
        connection_id: connection.id.clone(),
        thread_id: "thread".into(),
        name: None,
        ..Default::default()
    };
    let created = manager.create(&input, &project, &project).await.unwrap();
    assert!(manager.for_thread("thread").unwrap().is_none());
    manager.bind_thread("thread", Some(&created.id)).unwrap();
    manager.inherit_thread("thread", "child").unwrap();
    assert_eq!(manager.for_thread("child").unwrap().unwrap().id, created.id);
    assert_eq!(created.state, "stopped");
    let running = manager
        .action(&created.id, EnvironmentAction::Start)
        .await
        .unwrap();
    assert_eq!(running.state, "running");
    assert!(running.observed_limits.is_some());
    let record = manager.record(&running.id).unwrap();
    let actual_app_name = format!("{}-rg1o4a", record.app_name);
    assert_eq!(
        record.dokploy_app_name.as_deref(),
        Some(actual_app_name.as_str())
    );
    let original = fixture.lock().unwrap().container.as_ref().unwrap().clone();
    let bridge = running
        .mounts
        .iter()
        .find(|mount| mount.target == compose::BRIDGE_PATH)
        .unwrap();
    assert!(bridge.read_only);
    let mut writable_bridge = original.clone();
    writable_bridge["Mounts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|mount| mount["Destination"] == compose::BRIDGE_PATH)
        .unwrap()["RW"] = json!(true);
    assert!(docker::verify_container(&writable_bridge, &expected(&record)).is_err());
    let bad_fields = [
        ("/HostConfig/Privileged", json!(true)),
        ("/HostConfig/NetworkMode", json!("bridge")),
        ("/HostConfig/NetworkMode", json!("none")),
        ("/HostConfig/NetworkMode", json!("host")),
        ("/HostConfig/NetworkMode", json!("dokploy-network")),
        ("/HostConfig/PidMode", json!("host")),
        ("/HostConfig/IpcMode", json!("host")),
        ("/HostConfig/Init", json!(false)),
        ("/HostConfig/ReadonlyRootfs", json!(false)),
        ("/HostConfig/CapDrop", json!([])),
        ("/HostConfig/CapAdd", json!(["SYS_ADMIN"])),
        (
            "/HostConfig/SecurityOpt",
            json!(["no-new-privileges:true", "seccomp=unconfined"]),
        ),
        ("/HostConfig/Memory", json!(0)),
        ("/HostConfig/MemorySwap", json!(-1)),
        ("/HostConfig/PidsLimit", json!(0)),
        ("/HostConfig/Ulimits/0/Hard", json!(1048576)),
        (
            "/HostConfig/PortBindings",
            json!({"45680/tcp":[{"HostPort":"45680"}]}),
        ),
        ("/Config/User", json!("0:0")),
        ("/Config/Labels/ca.pockymoe.generation", json!("0")),
        ("/Mounts/0/Source", json!("/etc")),
        ("/Mounts/0/Propagation", json!("rshared")),
    ];
    for (pointer, value) in bad_fields {
        let mut container = original.clone();
        *container.pointer_mut(pointer).unwrap() = value;
        assert!(
            docker::verify_container(&container, &expected(&record)).is_err(),
            "accepted weakened field {pointer}"
        );
    }
    let mut extra_group = original.clone();
    extra_group["HostConfig"]["GroupAdd"] = json!(["0"]);
    assert!(docker::verify_container(&extra_group, &expected(&record)).is_err());
    let mut extra_mount = original.clone();
    extra_mount["Mounts"].as_array_mut().unwrap().push(json!({"Type":"bind","Source":"/var/run/docker.sock","Destination":"/socket","RW":true,"Propagation":"rprivate"}));
    assert!(docker::verify_container(&extra_mount, &expected(&record)).is_err());
    let mut attached_dokploy_net = original.clone();
    attached_dokploy_net["NetworkSettings"]["Networks"]["dokploy-network"] = json!({});
    assert!(docker::verify_container(&attached_dokploy_net, &expected(&record)).is_err());
    manager
        .validate_generation(&running.id, running.generation)
        .unwrap();
    let state = manager.directory.join("state").join(&running.id);
    std::fs::write(state.join("sentinel"), "keep-state").unwrap();
    let rebuilt = manager
        .action(&running.id, EnvironmentAction::Rebuild)
        .await
        .unwrap();
    assert!(rebuilt.generation > running.generation);
    assert!(manager
        .validate_generation(&running.id, running.generation)
        .is_err());
    assert_eq!(
        std::fs::read_to_string(state.join("sentinel")).unwrap(),
        "keep-state"
    );
    let snapshot = serde_json::to_string(&manager.snapshot().await.unwrap()).unwrap();
    assert!(!snapshot.contains("fixture-secret"));
    drop(manager);
    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let interrupted = manager.for_thread("thread").unwrap().unwrap();
    assert_eq!(interrupted.state, "interrupted");
    assert!(interrupted.generation > rebuilt.generation);
    assert!(manager
        .validate_generation(&running.id, rebuilt.generation)
        .is_err());
    let stopped = manager
        .action(&running.id, EnvironmentAction::Stop)
        .await
        .unwrap();
    assert_eq!(stopped.state, "stopped");
    let destroyed = manager
        .action(&running.id, EnvironmentAction::Destroy)
        .await
        .unwrap();
    assert_eq!(destroyed.state, "destroyed");
    {
        let state = fixture.lock().unwrap();
        assert!(state.calls.iter().any(|(_, body)| body["command"]
            == format!("compose -p {actual_app_name} -f docker-compose.yml stop")));
        assert!(state.calls.iter().any(|(_, body)| body["command"]
            == format!(
                "compose -p {actual_app_name} -f docker-compose.yml down --remove-orphans"
            )));
    }
    assert_eq!(
        std::fs::read_to_string(project.join("sentinel")).unwrap(),
        "keep-project"
    );
    assert_eq!(
        std::fs::read_to_string(state.join("sentinel")).unwrap(),
        "keep-state"
    );
    assert_eq!(
        manager.for_thread("thread").unwrap().unwrap().state,
        "destroyed"
    );
    assert!(manager
        .action(&running.id, EnvironmentAction::Start)
        .await
        .is_err());
    assert!(fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|(path, body)| path == "/api/compose.delete" && body["deleteVolumes"] == false));
    task.abort();
}

#[tokio::test]
async fn lost_create_response_recovers_exact_suffixed_identity_without_recreating() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let created = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    fixture.lock().unwrap().lose_create_response = true;
    assert!(manager
        .action(&created.id, EnvironmentAction::Start)
        .await
        .is_err());
    assert!(manager.record(&created.id).unwrap().create_pending);
    drop(manager);
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    assert!(manager.record(&created.id).unwrap().create_pending);
    fixture.lock().unwrap().hide_compose = true;
    assert!(manager
        .action(&created.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("uncertain"));
    assert!(manager.record(&created.id).unwrap().resource_active);
    fixture.lock().unwrap().hide_compose = false;
    let running = manager
        .action(&created.id, EnvironmentAction::Start)
        .await
        .unwrap();
    assert_eq!(running.state, "running");
    let record = manager.record(&created.id).unwrap();
    assert_eq!(
        record.dokploy_app_name,
        fixture.lock().unwrap().compose.as_ref().unwrap()["appName"]
            .as_str()
            .map(str::to_owned)
    );
    assert!(!record.create_pending);
    let mutations = fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .filter(|(route, _)| route == "/api/compose.create")
        .count();
    assert_eq!(mutations, 1);
    fixture.lock().unwrap().compose.as_mut().unwrap()["appName"] =
        json!(format!("{}-another", record.app_name));
    assert!(manager
        .action(&created.id, EnvironmentAction::Stop)
        .await
        .unwrap_err()
        .to_string()
        .contains("identity changed"));
    task.abort();
}

#[test]
fn compose_recovery_requires_exact_names_complete_listing_and_unchanged_ownership() {
    let name = "pockymoe-owned";
    let listing = json!({"environmentId":"env","compose":[{"name":name,"composeId":"owned"},{"name":"pockymoe-owned-other","composeId":"other"}]});
    assert_eq!(
        find_owned_compose(&listing, name, "env")
            .unwrap()
            .as_deref(),
        Some("owned")
    );
    assert!(find_owned_compose(&listing, name, "other-env").is_err());
    assert!(find_owned_compose(&json!({"environmentId":"env"}), name, "env").is_err());
    assert!(find_owned_compose(&json!({"environmentId":"env","compose":[{"name":name,"composeId":"a"},{"name":name,"composeId":"b"}]}), name, "env").is_err());
    let owned = json!({"name":name,"appName":"pockymoe-owned-rg1o4a","environmentId":"env","serverId":null,"sourceType":"raw","composeType":"docker-compose"});
    let actual = verify_owned_compose(&owned, name, "env", None).unwrap();
    assert!(verify_owned_compose(&owned, name, "env", Some(&actual)).is_ok());
    for (field, value) in [
        ("name", json!("another")),
        ("environmentId", json!("another")),
        ("serverId", json!("remote")),
        ("sourceType", json!("git")),
        ("composeType", json!("stack")),
        ("appName", json!("pockymoe-owned-renamed")),
    ] {
        let mut changed = owned.clone();
        changed[field] = value;
        assert!(
            verify_owned_compose(&changed, name, "env", Some(&actual)).is_err(),
            "accepted changed {field}"
        );
    }
}

#[tokio::test]
async fn budgets_and_inspect_reject_overcommit_or_weakened_container() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let first = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id.clone(),
                thread_id: "a".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    let second = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "b".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    manager
        .save_budget(&EnvironmentBudgetDto {
            max_running: 1,
            ..EnvironmentBudgetDto::default()
        })
        .await
        .unwrap();
    manager
        .action(&first.id, EnvironmentAction::Start)
        .await
        .unwrap();
    assert!(manager
        .action(&second.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("budget"));
    fixture.lock().unwrap().container.as_mut().unwrap()["HostConfig"]["NetworkMode"] =
        json!("host");
    assert!(manager
        .action(&first.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("network"));
    assert_eq!(manager.get(&first.id).unwrap().state, "error");
    assert!(manager
        .validate_generation(&first.id, manager.get(&first.id).unwrap().generation)
        .is_err());
    task.abort();
}

#[tokio::test]
async fn sidecar_is_private_locked_and_invalid_input_never_contacts_docker() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("db");
    let manager = EnvironmentManager::new(&database);
    let other = EnvironmentManager::new(&database);
    assert!(other.snapshot().await.is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            manager.directory.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            manager
                .directory
                .join("resources.json")
                .metadata()
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let mut input = connection("https://dokploy.invalid", root.path());
    input.storage_node = "remote".into();
    assert!(manager.save_connection("new", &input).await.is_err());
    input.storage_node = "local".into();
    input.docker_host = Some("tcp://127.0.0.1:2375".into());
    assert!(manager.save_connection("new", &input).await.is_err());
    input.docker_host = None;
    input.base_url = "https://secret@dokploy.invalid".into();
    assert!(manager.save_connection("new", &input).await.is_err());
    assert!(manager
        .save_budget(&EnvironmentBudgetDto {
            max_cpu: f64::NAN,
            ..EnvironmentBudgetDto::default()
        })
        .await
        .is_err());
}

#[tokio::test]
async fn wrong_storage_identity_never_reaches_a_dokploy_mutation() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(WrongProofDocker(FixtureDocker(fixture.clone()))))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("not the Supervisor storage"));
    assert_eq!(manager.get(&environment.id).unwrap().state, "error");
    assert!(fixture.lock().unwrap().calls.is_empty());
    assert!(!std::fs::read_dir(&project).unwrap().any(|entry| entry
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".pockymoe-storage-proof-")));
    task.abort();
}

#[tokio::test]
async fn upstream_error_bodies_and_credentials_are_not_public() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        let _ = socket.read(&mut request).await.unwrap();
        let body = "sensitive upstream body fixture-secret-should-not-escape";
        socket.write_all(format!("HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    });
    let manager = EnvironmentManager::new(&root.path().join("db"));
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let response = manager.test_connection(&conn.id).await.unwrap();
    assert!(!response.ok);
    assert!(response.detail.contains("401"));
    assert!(!response.detail.contains("sensitive"));
    assert!(!response.detail.contains("fixture-secret"));
    task.await.unwrap();
}

#[tokio::test]
async fn reconcile_fences_oom_exit_replacement_and_unreachable_daemon() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    for fault in ["oom", "exit", "replacement", "unreachable", "weakened"] {
        let running = manager
            .action(&environment.id, EnvironmentAction::Start)
            .await
            .unwrap();
        assert_eq!(
            manager.reconcile(&environment.id).await.unwrap().generation,
            running.generation
        );
        match fault {
            "oom" => {
                fixture.lock().unwrap().container.as_mut().unwrap()["State"] =
                    json!({"Running":false,"OOMKilled":true,"ExitCode":137})
            }
            "exit" => {
                fixture.lock().unwrap().container.as_mut().unwrap()["State"] =
                    json!({"Running":false,"OOMKilled":false,"ExitCode":42})
            }
            "replacement" => {
                fixture.lock().unwrap().container.as_mut().unwrap()["Id"] = json!("b".repeat(64))
            }
            "unreachable" => manager
                .set_docker_driver(Arc::new(UnavailableDocker))
                .unwrap(),
            "weakened" => {
                fixture.lock().unwrap().container.as_mut().unwrap()["HostConfig"]["Privileged"] =
                    json!(true)
            }
            _ => unreachable!(),
        }
        let snapshot = manager.reconcile_all().await.unwrap();
        let interrupted = snapshot
            .environments
            .iter()
            .find(|e| e.id == environment.id)
            .unwrap();
        assert_eq!(interrupted.state, "interrupted");
        assert!(interrupted.generation > running.generation);
        assert!(interrupted.container_id.is_none() && interrupted.observed_limits.is_none());
        assert!(interrupted.last_error.is_some());
        assert!(manager
            .validate_generation(&environment.id, running.generation)
            .is_err());
        assert_eq!(
            manager.reconcile(&environment.id).await.unwrap().generation,
            interrupted.generation
        );
        assert!(manager.record(&environment.id).unwrap().resource_active);
        if fault == "weakened" {
            let state = fixture.lock().unwrap();
            assert_eq!(state.container.as_ref().unwrap()["State"]["Running"], false);
            assert_eq!(
                state.quiesce_calls.last().unwrap().generation,
                running.generation
            );
            assert!(manager.record(&environment.id).unwrap().quiesce_confirmed);
        }
        manager
            .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
            .unwrap();
    }
    task.abort();
}

#[tokio::test]
async fn restart_quiescence_is_durable_blocks_new_writers_and_preserves_the_original_cause() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    std::fs::write(project.join("sentinel"), "keep-project").unwrap();
    let database = root.path().join("db");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    let running = manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap();
    drop(manager);

    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(UnavailableDocker))
        .unwrap();
    let interrupted = manager.get(&environment.id).unwrap();
    let target = manager
        .record(&environment.id)
        .unwrap()
        .pending_quiesce
        .unwrap();
    assert_eq!(target.container_id, running.container_id.unwrap());
    assert_eq!(target.generation, running.generation);
    assert_eq!(target.environment_id, environment.id);
    assert_eq!(target.daemon_id, "fixture-daemon");
    let call_count = fixture.lock().unwrap().calls.len();
    manager.reconcile_all().await.unwrap();
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .is_err());
    assert_eq!(fixture.lock().unwrap().calls.len(), call_count);
    assert_eq!(
        manager.get(&environment.id).unwrap().last_error,
        interrupted.last_error
    );
    assert!(manager.record(&environment.id).unwrap().resource_active);
    assert!(fixture.lock().unwrap().container.as_ref().unwrap()["State"]["Running"] == true);
    drop(manager);

    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    assert_eq!(
        manager.record(&environment.id).unwrap().pending_quiesce,
        Some(target.clone())
    );
    fixture.lock().unwrap().ignore_quiesce = true;
    manager.reconcile_all().await.unwrap();
    assert!(manager.quiesce(&environment.id).await.is_err());
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .is_err());
    assert_eq!(fixture.lock().unwrap().calls.len(), call_count);
    fixture.lock().unwrap().ignore_quiesce = false;
    fixture.lock().unwrap().daemon_id = Some("another-daemon".into());
    manager.reconcile_all().await.unwrap();
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .is_err());
    assert!(manager
        .record(&environment.id)
        .unwrap()
        .pending_quiesce
        .is_some());
    fixture.lock().unwrap().daemon_id = None;
    manager.reconcile_all().await.unwrap();
    let quiesced = manager.record(&environment.id).unwrap();
    assert!(quiesced.pending_quiesce.is_none() && quiesced.quiesce_confirmed);
    assert!(quiesced.resource_active);
    assert_eq!(quiesced.dto.state, "interrupted");
    assert_eq!(quiesced.dto.generation, interrupted.generation);
    assert_eq!(quiesced.dto.last_error, interrupted.last_error);
    assert_eq!(
        fixture.lock().unwrap().container.as_ref().unwrap()["State"]["Running"],
        false
    );
    drop(manager);

    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    manager.reconcile_all().await.unwrap();
    assert_eq!(manager.get(&environment.id).unwrap().state, "interrupted");
    let restarted = manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap();
    assert_eq!(restarted.state, "running");
    assert!(restarted.generation > interrupted.generation);
    assert_eq!(
        std::fs::read_to_string(project.join("sentinel")).unwrap(),
        "keep-project"
    );
    task.abort();
}

#[tokio::test]
async fn crash_after_deploy_before_container_id_requires_verified_owned_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let database = root.path().join("db");
    let (url, fixture, task) = api_fixture().await;
    let manager = Arc::new(EnvironmentManager::new(&database));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    fixture.lock().unwrap().hold_next_deploy_response = true;
    let starting_manager = manager.clone();
    let id = environment.id.clone();
    let start =
        tokio::spawn(async move { starting_manager.action(&id, EnvironmentAction::Start).await });
    // Mount proofs hash the test executable; allow the other fixture proofs
    // sharing this test process to finish before simulating the crash.
    tokio::time::timeout(Duration::from_secs(30), async {
        while fixture.lock().unwrap().container.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let deploying = manager.record(&environment.id).unwrap();
    assert_eq!(deploying.dto.state, "starting");
    assert!(deploying.dto.container_id.is_none());
    assert!(deploying.deploy_pending && !deploying.quiesce_confirmed);
    start.abort();
    assert!(start.await.unwrap_err().is_cancelled());
    drop(manager);

    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let interrupted = manager.get(&environment.id).unwrap();
    assert_eq!(interrupted.state, "interrupted");
    assert!(interrupted.generation > deploying.dto.generation);
    let calls = fixture.lock().unwrap().calls.len();
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .is_err());
    assert_eq!(fixture.lock().unwrap().calls.len(), calls);
    let pinned_name = fixture.lock().unwrap().compose.as_ref().unwrap()["appName"].clone();
    fixture.lock().unwrap().compose.as_mut().unwrap()["appName"] = json!("wrong-project");
    manager.reconcile_all().await.unwrap();
    let pending = manager.record(&environment.id).unwrap();
    assert!(pending.deploy_pending && !pending.quiesce_confirmed && pending.resource_active);
    assert_eq!(pending.dto.last_error, interrupted.last_error);
    assert!(fixture.lock().unwrap().container.as_ref().unwrap()["State"]["Running"] == true);
    fixture.lock().unwrap().compose.as_mut().unwrap()["appName"] = pinned_name;
    manager.reconcile_all().await.unwrap();
    let quiesced = manager.record(&environment.id).unwrap();
    assert!(!quiesced.deploy_pending && quiesced.quiesce_confirmed && quiesced.resource_active);
    assert_eq!(quiesced.dto.state, "interrupted");
    assert_eq!(quiesced.dto.last_error, interrupted.last_error);
    assert_eq!(quiesced.dto.generation, interrupted.generation);
    assert_eq!(
        fixture.lock().unwrap().container.as_ref().unwrap()["State"]["Running"],
        false
    );
    assert!(fixture.lock().unwrap().quiesce_calls.is_empty());
    assert_eq!(
        manager
            .action(&environment.id, EnvironmentAction::Start)
            .await
            .unwrap()
            .state,
        "running"
    );
    task.abort();
}

#[tokio::test]
async fn legacy_lost_writer_identity_requires_an_explicit_owned_stop() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    std::fs::write(project.join("sentinel"), "keep-project").unwrap();
    let database = root.path().join("db");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    let running = manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap();
    let path = manager.directory.join("resources.json");
    drop(manager);
    let mut store: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let record = &mut store["environments"][&environment.id];
    record.as_object_mut().unwrap().remove("pending_quiesce");
    record.as_object_mut().unwrap().remove("quiesce_confirmed");
    record.as_object_mut().unwrap().remove("resource_active");
    record["dto"]["containerId"] = Value::Null;
    record["dto"]["state"] = json!("interrupted");
    record["dto"]["generation"] = json!(running.generation + 1);
    record["dto"]["lastError"] = json!("legacy restart lost the writer ID");
    std::fs::write(&path, serde_json::to_vec(&store).unwrap()).unwrap();
    let manager = EnvironmentManager::new(&database);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let call_count = fixture.lock().unwrap().calls.len();
    manager.reconcile_all().await.unwrap();
    assert!(manager
        .quiesce(&environment.id)
        .await
        .unwrap_err()
        .to_string()
        .contains("explicit Dokploy-owned Stop"));
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("explicit Dokploy-owned Stop"));
    assert_eq!(fixture.lock().unwrap().calls.len(), call_count);
    let record = manager.record(&environment.id).unwrap();
    assert_eq!(record.dto.state, "interrupted");
    assert_eq!(
        record.dto.last_error.as_deref(),
        Some("legacy restart lost the writer ID")
    );
    assert!(record.resource_active && !record.quiesce_confirmed);
    let stopped = manager
        .action(&environment.id, EnvironmentAction::Stop)
        .await
        .unwrap();
    assert_eq!(stopped.state, "stopped");
    assert!(manager.record(&environment.id).unwrap().quiesce_confirmed);
    assert_eq!(
        fixture.lock().unwrap().container.as_ref().unwrap()["State"]["Running"],
        false
    );
    assert_eq!(
        std::fs::read_to_string(project.join("sentinel")).unwrap(),
        "keep-project"
    );
    task.abort();
}

#[tokio::test]
async fn incomplete_cleanup_retains_provider_record_and_capacity() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    let running = manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap();
    fixture.lock().unwrap().ignore_lifecycle = true;
    assert!(manager
        .action(&running.id, EnvironmentAction::Destroy)
        .await
        .is_err());
    assert!(fixture.lock().unwrap().compose.is_some());
    assert!(manager.record(&running.id).unwrap().resource_active);
    assert!(manager
        .validate_generation(&running.id, running.generation)
        .is_err());
    fixture.lock().unwrap().ignore_lifecycle = false;
    assert_eq!(
        manager
            .action(&running.id, EnvironmentAction::Destroy)
            .await
            .unwrap()
            .state,
        "destroyed"
    );
    assert!(!manager.record(&running.id).unwrap().resource_active);
    task.abort();
}

#[tokio::test]
async fn persistence_failure_disables_all_execution_authority() {
    let root = tempfile::tempdir().unwrap();
    let manager = EnvironmentManager::new(&root.path().join("db"));
    let path = manager.directory.join("resources.json");
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(path).unwrap();
    assert!(manager
        .save_budget(&EnvironmentBudgetDto {
            max_running: 3,
            ..EnvironmentBudgetDto::default()
        })
        .await
        .is_err());
    assert!(manager.snapshot().await.is_err());
    assert!(manager.for_thread("anything").is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn changed_git_closure_cannot_mount_private_control_plane_storage() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    // Even a broad explicit storage grant must not override the private DB/key
    // boundary when a checkout's .git pointer changes after creation.
    let conn = manager
        .save_connection("new", &connection(&url, root.path()))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    std::fs::write(
        project.join(".git"),
        format!("gitdir: {}", manager.directory.display()),
    )
    .unwrap();
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("private sidecar"));
    assert!(fixture.lock().unwrap().calls.is_empty());
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn replacing_the_canonical_checkout_path_is_not_silently_adopted() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "project");
    let replacement = fixture_project(root.path(), "replacement");
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, root.path()))
        .await
        .unwrap();
    let environment = manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id,
                thread_id: "thread".into(),
                name: None,
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();
    std::fs::rename(&project, root.path().join("original")).unwrap();
    std::os::unix::fs::symlink(&replacement, &project).unwrap();
    assert!(manager
        .action(&environment.id, EnvironmentAction::Start)
        .await
        .unwrap_err()
        .to_string()
        .contains("path changed"));
    assert!(fixture.lock().unwrap().calls.is_empty());
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn path_validation_distinguishes_all_cases_and_allow_root_extends_monotonically() {
    let root = tempfile::tempdir().unwrap();
    let allowed = root.path().join("allowed");
    let project = fixture_project(&allowed, "app");
    let outside = root.path().join("outside/extra-data");
    let file_path = allowed.join("notes.txt");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(&file_path, "plain file").unwrap();

    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let conn = manager
        .save_connection("new", &connection(&url, &allowed))
        .await
        .unwrap();

    // Create an environment so we also verify allow_root works while an env exists.
    manager
        .create(
            &CreateEnvironmentRequest {
                connection_id: conn.id.clone(),
                thread_id: "thread-1".into(),
                ..Default::default()
            },
            &project,
            &project,
        )
        .await
        .unwrap();

    assert_eq!(
        manager.validate_path(Some(&conn.id), "relative/dir").status,
        "invalid"
    );
    assert_eq!(
        manager
            .validate_path(Some(&conn.id), &allowed.join("missing").to_string_lossy())
            .status,
        "notFound"
    );
    assert_eq!(
        manager
            .validate_path(Some(&conn.id), &file_path.to_string_lossy())
            .status,
        "notDirectory"
    );
    assert_eq!(
        manager
            .validate_path(Some(&conn.id), &project.to_string_lossy())
            .status,
        "exists"
    );
    assert_eq!(
        manager.validate_path(Some(&conn.id), "/etc").status,
        "forbidden"
    );
    assert_eq!(
        manager
            .validate_path(Some(&conn.id), &manager.directory.to_string_lossy())
            .status,
        "forbidden"
    );

    let out = manager.validate_path(Some(&conn.id), &outside.to_string_lossy());
    assert_eq!(out.status, "outsideAllowedRoots");
    assert!(out.can_allow_root);

    let updated = manager
        .allow_root(&conn.id, &outside.to_string_lossy())
        .await
        .unwrap();
    assert!(updated.allowed_roots.contains(
        &outside
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    ));
    assert_eq!(
        manager
            .validate_path(Some(&conn.id), &outside.to_string_lossy())
            .status,
        "exists"
    );
    // Forbidden roots remain rejected by allow_root.
    assert!(manager.allow_root(&conn.id, "/etc").await.is_err());
    assert!(manager.allow_root(&conn.id, "/").await.is_err());
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn one_step_connect_creates_pockymoe_project_and_fills_defaults() {
    let root = tempfile::tempdir().unwrap();
    let workspace_root = root.path().join("dev/projects");
    std::fs::create_dir_all(&workspace_root).unwrap();
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));

    let secret_key = format!("dk-secret-{}", uuid::Uuid::new_v4());
    let connected = manager
        .connect_local_dokploy(
            &ConnectDokployRequest {
                api_key: secret_key.clone(),
                base_url: None,
                name: None,
                allowed_roots: None,
                image: None,
            },
            Some(&url),
            &[workspace_root.to_string_lossy().into_owned()],
            detect::default_limits_for_host(Some(4.0), Some(8 * 1024 * 1024 * 1024)),
        )
        .await
        .unwrap();

    assert_eq!(connected.name, "Local Dokploy");
    assert_eq!(connected.base_url, url);
    assert_eq!(connected.dokploy_environment_id, "env-pockymoe");
    assert_eq!(connected.image, detect::DEFAULT_HARNESS_IMAGE);
    assert!(connected.allowed_egress_hosts.is_empty());
    assert!(connected.configured);
    assert!(!serde_json::to_string(&connected)
        .unwrap()
        .contains(&secret_key));
    assert!(fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .any(|(route, _)| route == "/api/project.create"));
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn simplified_create_supports_blank_fields_partial_limits_extra_mounts_and_adoption() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "my-repo");
    let extra_rw = root.path().join("shared-rw");
    let extra_ro = root.path().join("shared-ro");
    std::fs::create_dir_all(&extra_rw).unwrap();
    std::fs::create_dir_all(&extra_ro).unwrap();

    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let _conn = manager
        .save_connection("new", &connection(&url, root.path()))
        .await
        .unwrap();

    // Blank connection_id, thread_id, name, limits all work with defaults.
    let standalone = manager
        .create_with_options(
            &CreateEnvironmentRequest::default(),
            &project,
            &project,
            "owner",
        )
        .await
        .unwrap();
    assert!(standalone.name.starts_with("my-repo-"));
    assert_eq!(standalone.thread_id, "");
    assert_eq!(standalone.created_by, "owner");
    assert_eq!(standalone.limits.cpu, 1.0);
    assert_eq!(standalone.limits.memory_bytes, 256 * 1024 * 1024);

    // A thread in the same workspace can adopt an unassigned environment.
    manager
        .adopt_unassigned_environment("thread-adopt", &project.to_string_lossy(), &standalone.id)
        .unwrap();
    assert_eq!(
        manager.get(&standalone.id).unwrap().thread_id,
        "thread-adopt"
    );

    // Partial CPU/memory override + extra RW & RO mounts + agent creator.
    let agent_env = manager
        .create_with_options(
            &CreateEnvironmentRequest {
                thread_id: "thread-agent".into(),
                limits: Some(PartialEnvironmentLimitsDto {
                    cpu: Some(2.0),
                    memory_bytes: Some(1024 * 1024 * 1024),
                    disk_bytes: None,
                    pids: None,
                    nofile: None,
                }),
                extra_mounts: vec![
                    ExtraMountSpec {
                        source: extra_rw.to_string_lossy().into_owned(),
                        read_only: false,
                    },
                    ExtraMountSpec {
                        source: extra_ro.to_string_lossy().into_owned(),
                        read_only: true,
                    },
                ],
                ..Default::default()
            },
            &project,
            &project,
            "agent",
        )
        .await
        .unwrap();
    assert_eq!(agent_env.created_by, "agent");
    assert_eq!(agent_env.limits.cpu, 2.0);
    assert_eq!(agent_env.limits.memory_bytes, 1024 * 1024 * 1024);
    assert_eq!(agent_env.extra_mounts.len(), 2);

    // Starting verifies both RW and RO extra mounts without writing to RO dir.
    let started = manager
        .action(&agent_env.id, EnvironmentAction::Start)
        .await
        .unwrap();
    assert_eq!(started.state, "running");
    assert!(started
        .mounts
        .iter()
        .any(|m| m.target == extra_rw.canonicalize().unwrap().to_string_lossy() && !m.read_only));
    assert!(started
        .mounts
        .iter()
        .any(|m| m.target == extra_ro.canonicalize().unwrap().to_string_lossy() && m.read_only));

    // Disk quota cap is honestly rejected because Docker bind storage cannot enforce it.
    let disk_err = manager
        .create_with_options(
            &CreateEnvironmentRequest {
                thread_id: "thread-disk".into(),
                limits: Some(PartialEnvironmentLimitsDto {
                    disk_bytes: Some(10 * 1024 * 1024 * 1024),
                    ..Default::default()
                }),
                ..Default::default()
            },
            &project,
            &project,
            "owner",
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(disk_err.contains("disk hard quotas are unsupported"));

    // list_for_thread shows only owned/inherited environments.
    let listed = manager.list_for_thread("thread-agent", &[]).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, agent_env.id);
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn one_step_connect_never_overwrites_sandbox_connection_and_status_ignores_sandbox_only() {
    let root = tempfile::tempdir().unwrap();
    let workspace_root = root.path().join("dev/projects");
    let extra_dir = root.path().join("extra");
    std::fs::create_dir_all(&workspace_root).unwrap();
    std::fs::create_dir_all(&extra_dir).unwrap();
    let (url, _fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("db"));

    // Save a sandbox-only connection occupying the default "dokploy-local" ID
    // and matching the local Dokploy URL.
    let sandbox_req = UpdateEnvironmentConnectionRequest {
        name: "Org sandboxes".into(),
        base_url: url.clone(),
        api_key: Some("sandbox-only-key".into()),
        dokploy_environment_id: "env-sandboxes-only".into(),
        image: String::new(),
        storage_node: "local".into(),
        docker_host: None,
        allowed_roots: Vec::new(),
        allowed_egress_hosts: Vec::new(),
        cpu_limit: 2.0,
        memory_limit_bytes: 512 * 1024 * 1024,
        pids_limit: 512,
        nofile_limit: 1024,
        purposes: Some(vec![ConnectionPurpose::Sandboxes]),
        dokploy_server_id: Some("srv-sandboxes".into()),
        sandbox_image_repositories: Some(vec!["ghcr.io/org/custom-sandbox".into()]),
    };
    let sandbox_conn = manager
        .save_connection("dokploy-local", &sandbox_req)
        .await
        .unwrap();
    assert_eq!(sandbox_conn.id, "dokploy-local");
    assert_eq!(sandbox_conn.purposes, [ConnectionPurpose::Sandboxes]);

    // Status detection must NOT count a sandbox-only connection as connected for environments.
    let before = manager.snapshot().await.unwrap();
    assert!(
        detect::select_connected_environment_connection(&before.connections, Some(&url)).is_none()
    );
    // allow_root must reject sandbox-only connections.
    assert!(manager
        .allow_root(&sandbox_conn.id, &extra_dir.to_string_lossy())
        .await
        .is_err());

    // One-step connect must allocate a separate connection instead of overwriting
    // the sandbox-only connection.
    let connected = manager
        .connect_local_dokploy(
            &ConnectDokployRequest {
                api_key: "env-connect-key".into(),
                base_url: None,
                name: None,
                allowed_roots: None,
                image: None,
            },
            Some(&url),
            &[workspace_root.to_string_lossy().into_owned()],
            detect::default_limits_for_host(Some(4.0), Some(8 * 1024 * 1024 * 1024)),
        )
        .await
        .unwrap();
    assert_ne!(connected.id, "dokploy-local");
    assert_eq!(connected.purposes, [ConnectionPurpose::Environments]);
    assert_eq!(connected.dokploy_environment_id, "env-pockymoe");

    let after = manager.snapshot().await.unwrap();
    let kept_sandbox = after
        .connections
        .iter()
        .find(|c| c.id == "dokploy-local")
        .unwrap();
    assert_eq!(kept_sandbox.name, "Org sandboxes");
    assert_eq!(kept_sandbox.dokploy_environment_id, "env-sandboxes-only");
    assert_eq!(kept_sandbox.purposes, [ConnectionPurpose::Sandboxes]);
    assert_eq!(
        kept_sandbox.dokploy_server_id.as_deref(),
        Some("srv-sandboxes")
    );
    assert_eq!(
        kept_sandbox.sandbox_image_repositories,
        vec!["ghcr.io/org/custom-sandbox"]
    );
    // Status detection now selects the environments connection.
    assert_eq!(
        detect::select_connected_environment_connection(&after.connections, Some(&url))
            .map(|c| c.id.as_str()),
        Some(connected.id.as_str())
    );

    // Calling one-step connect again reuses the environments-only connection
    // rather than creating duplicates, and still never touches the sandbox connection.
    let reconnected = manager
        .connect_local_dokploy(
            &ConnectDokployRequest {
                api_key: "env-connect-key-2".into(),
                base_url: None,
                name: Some("Local Dokploy Updated".into()),
                allowed_roots: None,
                image: None,
            },
            Some(&url),
            &[workspace_root.to_string_lossy().into_owned()],
            detect::default_limits_for_host(Some(4.0), Some(8 * 1024 * 1024 * 1024)),
        )
        .await
        .unwrap();
    assert_eq!(reconnected.id, connected.id);
    assert_eq!(reconnected.name, "Local Dokploy Updated");

    // Also verify a dual-purpose connection (environments + sandboxes) is never overwritten.
    let dual_manager = EnvironmentManager::new(&root.path().join("db-dual"));
    let mut dual_req = sandbox_req;
    dual_req.name = "Shared Dokploy".into();
    dual_req.image = detect::DEFAULT_HARNESS_IMAGE.into();
    dual_req.allowed_roots = vec![workspace_root.to_string_lossy().into_owned()];
    dual_req.purposes = Some(vec![
        ConnectionPurpose::Environments,
        ConnectionPurpose::Sandboxes,
    ]);
    let dual = dual_manager
        .save_connection("dokploy-local", &dual_req)
        .await
        .unwrap();
    let env_only = dual_manager
        .connect_local_dokploy(
            &ConnectDokployRequest {
                api_key: "env-connect-key-3".into(),
                base_url: None,
                name: None,
                allowed_roots: None,
                image: None,
            },
            Some(&url),
            &[workspace_root.to_string_lossy().into_owned()],
            detect::default_limits_for_host(Some(4.0), Some(8 * 1024 * 1024 * 1024)),
        )
        .await
        .unwrap();
    assert_ne!(env_only.id, dual.id);
    let dual_after = dual_manager.snapshot().await.unwrap();
    let kept_dual = dual_after
        .connections
        .iter()
        .find(|c| c.id == dual.id)
        .unwrap();
    assert_eq!(kept_dual.name, "Shared Dokploy");
    assert_eq!(kept_dual.dokploy_environment_id, "env-sandboxes-only");
    assert_eq!(
        kept_dual.purposes,
        [
            ConnectionPurpose::Environments,
            ConnectionPurpose::Sandboxes
        ]
    );
    task.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn existing_legacy_environment_upgrades_to_dedicated_bridge_network_on_next_start() {
    let root = tempfile::tempdir().unwrap();
    let project = fixture_project(root.path(), "legacy-repo");
    let db = root.path().join("db");
    let (url, fixture, task) = api_fixture().await;

    let env_id = {
        let manager = EnvironmentManager::new(&db);
        manager
            .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
            .unwrap();
        let conn = manager
            .save_connection("new", &connection(&url, root.path()))
            .await
            .unwrap();
        let created = manager
            .create(
                &CreateEnvironmentRequest {
                    connection_id: conn.id,
                    thread_id: "thread-legacy".into(),
                    name: Some("Legacy offline env".into()),
                    ..Default::default()
                },
                &project,
                &project,
            )
            .await
            .unwrap();
        created.id
    };

    // Simulate a pre-change persisted sidecar containing legacy egress fields.
    let store_path = db.with_extension("environments").join("resources.json");
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&store_path).unwrap()).unwrap();
    for conn in raw["connections"].as_object_mut().unwrap().values_mut() {
        conn["public"]["allowedEgressHosts"] = json!(["api.github.com"]);
    }
    raw["environments"][&env_id]["profile"]["egress_hosts"] = json!(["api.github.com"]);
    std::fs::write(&store_path, serde_json::to_vec_pretty(&raw).unwrap()).unwrap();

    // Reopen with zero migration and start: deploys with its dedicated bridge network.
    let manager = EnvironmentManager::new(&db);
    manager
        .set_docker_driver(Arc::new(FixtureDocker(fixture.clone())))
        .unwrap();
    let started = manager
        .action(&env_id, EnvironmentAction::Start)
        .await
        .unwrap();
    assert_eq!(started.state, "running");
    assert_eq!(started.name, "Legacy offline env");
    let calls = fixture.lock().unwrap().calls.clone();
    let (_, update) = calls
        .iter()
        .rev()
        .find(|(route, _)| route == "/api/compose.update")
        .unwrap();
    assert_eq!(
        update["serviceNetworks"],
        json!([{"serviceName":"worker","networkIds":[],"detachDokployNetwork":true}])
    );
    let yaml: Value = serde_yaml::from_str(update["composeFile"].as_str().unwrap()).unwrap();
    let expected_net = compose::network_name(&env_id);
    assert!(yaml["services"]["worker"].get("network_mode").is_none());
    assert_eq!(
        yaml["services"]["worker"]["networks"],
        json!(["environment"])
    );
    assert_eq!(
        yaml["networks"]["environment"],
        json!({"name": expected_net, "driver": "bridge"})
    );
    task.abort();
}
