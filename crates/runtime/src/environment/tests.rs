pub(crate) use super::fixture::{api_fixture, FixtureState};
use super::*;

fn connection(base_url: &str, root: &Path) -> UpdateEnvironmentConnectionRequest {
    UpdateEnvironmentConnectionRequest {
        name: "fixture".into(),
        base_url: base_url.into(),
        api_key: Some("fixture-secret-should-not-escape".into()),
        dokploy_environment_id: "fixture-env".into(),
        image: "ghcr.io/dufangshi/pockymoe-sandbox:0.14.23".into(),
        storage_node: "local".into(),
        docker_host: None,
        allowed_roots: vec![root.to_string_lossy().into_owned()],
        allowed_egress_hosts: Vec::new(),
        cpu_limit: 4.0,
        memory_limit_bytes: 8 * 1024 * 1024 * 1024,
        pids_limit: 1024,
        nofile_limit: 65536,
        purposes: Some(vec![ConnectionPurpose::Sandboxes]),
        dokploy_server_id: None,
        sandbox_image_repositories: None,
    }
}

#[tokio::test]
async fn connection_save_test_redaction_and_allow_root_work() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let other = root.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let (url, _fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("supervisor.sqlite"));

    let saved = manager
        .save_connection("new", &connection(&url, &project))
        .await
        .unwrap();
    assert!(saved.configured);
    assert_eq!(saved.purposes, [ConnectionPurpose::Sandboxes]);
    assert!(manager.test_connection(&saved.id).await.unwrap().ok);

    // Public snapshot never leaks the API key.
    let public = serde_json::to_string(&manager.snapshot().await.unwrap()).unwrap();
    assert!(!public.contains("fixture-secret-should-not-escape"));

    // Path validation accepts paths inside allowed_roots and rejects paths outside.
    assert_eq!(
        manager
            .validate_path(Some(&saved.id), &project.to_string_lossy())
            .status,
        "exists"
    );
    assert_eq!(
        manager
            .validate_path(Some(&saved.id), &other.to_string_lossy())
            .status,
        "outsideAllowedRoots"
    );

    // allow_root appends a new root and then accepts it.
    let updated = manager
        .allow_root(&saved.id, &other.to_string_lossy())
        .await
        .unwrap();
    assert_eq!(updated.allowed_roots.len(), 2);
    assert_eq!(
        manager
            .validate_path(Some(&saved.id), &other.to_string_lossy())
            .status,
        "exists"
    );

    // Sensitive host paths are always rejected for mounts.
    let ssh = root.path().join(".ssh");
    std::fs::create_dir_all(&ssh).unwrap();
    assert!(manager.validate_extra_mount_source(&ssh).is_err());

    task.abort();
}

#[tokio::test]
async fn one_click_connect_creates_pockymoe_project_and_sandbox_connection() {
    let root = tempfile::tempdir().unwrap();
    let (url, fixture, task) = api_fixture().await;
    let manager = EnvironmentManager::new(&root.path().join("supervisor.sqlite"));

    let connected = manager
        .connect_local_dokploy(
            &ConnectDokployRequest {
                base_url: Some(url.clone()),
                api_key: "one-click-secret".into(),
                name: Some("Local Sandboxes".into()),
                allowed_roots: Some(vec![root.path().to_string_lossy().into_owned()]),
                image: None,
            },
            Some(&url),
            &[root.path().to_string_lossy().into_owned()],
            SandboxSize::Medium.limits(),
        )
        .await
        .unwrap();

    assert_eq!(connected.name, "Local Sandboxes");
    assert_eq!(connected.dokploy_environment_id, "env-pockymoe");
    assert_eq!(connected.purposes, [ConnectionPurpose::Sandboxes]);
    let calls: Vec<_> = fixture
        .lock()
        .unwrap()
        .calls
        .iter()
        .map(|(r, _)| r.clone())
        .collect();
    assert!(calls.iter().any(|c| c == "/api/project.create"));

    task.abort();
}

#[test]
fn host_sign_in_discovery_and_expansion_work_for_sandbox_mounts() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".claude")).unwrap();
    std::fs::write(home.path().join(".claude.json"), "{}").unwrap();
    std::fs::create_dir_all(home.path().join(".codex")).unwrap();
    std::fs::write(home.path().join(".codex/auth.json"), "{}").unwrap();
    std::fs::create_dir_all(home.path().join(".config/gh")).unwrap();
    std::fs::write(home.path().join(".config/gh/hosts.yml"), "github.com:").unwrap();
    let token_path = crate::antigravity_auth::token_file_path_for_home(home.path());
    std::fs::create_dir_all(token_path.parent().unwrap()).unwrap();
    std::fs::write(&token_path, "{}").unwrap();

    let installed = vec![
        ("claude".into(), "Claude Code".into()),
        ("codex".into(), "Codex".into()),
        ("github".into(), "GitHub CLI (gh)".into()),
        ("antigravity".into(), "Antigravity".into()),
        ("deepseek".into(), "DeepSeek".into()),
    ];
    let options = sign_in::discover_for_installed_with_options(home.path(), &installed, true);
    assert!(options.iter().find(|o| o.id == "claude").unwrap().available);
    assert!(options.iter().find(|o| o.id == "codex").unwrap().available);
    assert!(options.iter().find(|o| o.id == "github").unwrap().available);
    assert!(
        options
            .iter()
            .find(|o| o.id == "antigravity")
            .unwrap()
            .available
    );
    assert!(
        !options
            .iter()
            .find(|o| o.id == "deepseek")
            .unwrap()
            .available
    );

    let expanded = sign_in::expand_sign_in_picks(
        home.path(),
        &[
            SignInPickSpec {
                harness: "claude".into(),
                read_only: Some(false),
                key_path: None,
            },
            SignInPickSpec {
                harness: "antigravity".into(),
                read_only: Some(true),
                key_path: None,
            },
        ],
    )
    .unwrap();
    assert!(expanded
        .mounts
        .iter()
        .any(|m| m.target == "/credentials/claude" && !m.read_only));
    let claude = expanded
        .mounts
        .iter()
        .find(|m| m.harness == "claude")
        .unwrap();
    assert_eq!(
        claude
            .environment
            .get("CLAUDE_CONFIG_DIR")
            .map(String::as_str),
        Some("/credentials/claude")
    );
    let agy = expanded
        .mounts
        .iter()
        .find(|m| m.harness == "antigravity")
        .unwrap();
    assert!(agy.read_only);
    assert_eq!(
        agy.environment
            .get(crate::antigravity_auth::FORCE_FILE_STORAGE_ENV)
            .map(String::as_str),
        Some("true")
    );
}

#[test]
fn a_store_from_the_removed_execution_environments_keeps_its_connections() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join("supervisor.sqlite");
    let sidecar = root.path().join("supervisor.sqlite.environments");
    private_dir(&sidecar).unwrap();
    // The shape 0.14.23 saved: an environments-only connection, an environment
    // record and a thread binding, none of which this version reads.
    std::fs::write(
        sidecar.join("resources.json"),
        serde_json::json!({
            "version": 1,
            "connections": {"local": {"api_key": "kept-key", "public": {
                "id": "local", "name": "Local Dokploy", "baseUrl": "http://127.0.0.1:3000",
                "configured": true, "dokployEnvironmentId": "env", "image": "img:1",
                "storageNode": "local", "allowedRoots": ["/srv"], "cpuLimit": 2.0,
                "memoryLimitBytes": 2147483648_u64, "pidsLimit": 512, "nofileLimit": 4096,
                "purposes": ["environments"]
            }}},
            "environments": {"e1": {"id": "e1"}},
            "bindings": {"thread": "e1"},
            "budget": {"maxRunning": 2}
        })
        .to_string(),
    )
    .unwrap();
    let manager = EnvironmentManager::new(&database);
    let connection = manager.connection("local").unwrap();
    assert_eq!(connection.api_key, "kept-key");
    assert_eq!(connection.public.purposes, [ConnectionPurpose::Sandboxes]);
    assert_eq!(
        manager.default_sandbox_connection_id().unwrap(),
        "local",
        "the old connection can create persistent sandboxes"
    );
    let saved = std::fs::read_to_string(sidecar.join("resources.json")).unwrap();
    assert!(!saved.contains("\"environments\":{") && !saved.contains("bindings"));
}

#[cfg(unix)]
#[test]
fn only_the_ssh_sign_in_reaches_canonical_ssh_and_only_at_its_fixed_targets() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let manager = EnvironmentManager::new(&root.path().join("supervisor.sqlite"));
    let home = root.path().join("home");
    let dotfiles = root.path().join("dotfiles/ssh");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&dotfiles, home.join(".ssh")).unwrap();
    let ssh = dotfiles.canonicalize().unwrap();
    let key = ssh.join("id_ed25519");
    std::fs::write(&key, "-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::write(ssh.join("id_ed25519.pub"), "ssh-ed25519 AAAA\n").unwrap();
    TEST_HOME.with(|h| *h.borrow_mut() = Some(home.clone()));
    let mount = |purpose, source: &Path, target: &str, read_only| sign_in::ResolvedSignInMount {
        harness: "ssh".into(),
        source: source.to_string_lossy().into_owned(),
        target: target.into(),
        read_only,
        purpose,
        environment: Default::default(),
    };
    let ssh_purpose = CredentialMountPurpose::Ssh;
    let generic = CredentialMountPurpose::Generic;
    let refuse = |m: sign_in::ResolvedSignInMount| {
        manager
            .validate_sign_in_mount_policy(&m)
            .unwrap_err()
            .to_string()
    };
    if unsafe { libc::geteuid() } == 1000 {
        manager
            .validate_sign_in_mount_policy(&mount(ssh_purpose, &key, sign_in::SSH_KEY_TARGET, true))
            .unwrap();
    }
    assert!(refuse(mount(generic, &key, "/credentials/key", true))
        .contains("forbidden host secret store"));
    assert!(refuse(mount(generic, &ssh, "/credentials/dotfiles", true))
        .contains("forbidden host secret store"));
    assert!(manager.validate_credential_source_policy(&ssh).is_err());
    assert!(refuse(mount(ssh_purpose, &key, "/credentials/other", true)).contains("targets only"));
    assert!(refuse(mount(ssh_purpose, &key, sign_in::SSH_KEY_TARGET, false)).contains("read-only"));
    let elsewhere = root.path().join("project");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(refuse(mount(generic, &elsewhere, "/credentials/ssh/x", true)).contains("reserved"));
    let stray = root.path().join("id_ed25519");
    std::fs::copy(&key, &stray).unwrap();
    assert!(
        refuse(mount(ssh_purpose, &stray, sign_in::SSH_KEY_TARGET, true))
            .contains("only from ~/.ssh")
    );
    TEST_HOME.with(|h| *h.borrow_mut() = None);
}
