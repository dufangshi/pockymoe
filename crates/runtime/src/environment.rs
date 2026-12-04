//! Dokploy connection management, host mount path validation, host AI sign-in
//! discovery, and private sidecar storage shared by standalone and org
//! persistent sandboxes.
pub mod detect;
#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
pub mod sign_in;
pub(crate) mod storage;

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{bail, ensure, Context, Result};
use pockymoe_protocol::*;
use serde::{Deserialize, Serialize};

use crate::dokploy::DokployClient;

/// Shared credential store for Dokploy connections.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ConnectionRecord {
    pub(crate) public: EnvironmentConnectionDto,
    pub(crate) api_key: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Store {
    version: u32,
    pub(crate) connections: BTreeMap<String, ConnectionRecord>,
    /// Persistent sandboxes (`crate::sandbox`), both org and standalone.
    #[serde(default)]
    pub(crate) sandboxes: BTreeMap<String, crate::sandbox::SandboxResource>,
    #[serde(default)]
    pub(crate) sandbox_budget: SandboxBudgetDto,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            version: 1,
            connections: BTreeMap::new(),
            sandboxes: BTreeMap::new(),
            sandbox_budget: SandboxBudgetDto::default(),
        }
    }
}

/// One manager per Supervisor database. The sidecar is process-locked, private,
/// and atomically replaced; initialization errors remain fail-closed.
pub struct EnvironmentManager {
    directory: PathBuf,
    store: Mutex<std::result::Result<Store, String>>,
    _process_lock: Option<crate::owner_lock::OwnerLock>,
    operation: tokio::sync::Mutex<()>,
    /// Per-sandbox operation locks (`crate::sandbox`), so one sandbox deploy
    /// never blocks other sandboxes.
    pub(crate) sandbox_locks: Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// The home whose private stores the mount policy protects. Tests set a
/// per-thread home instead of changing the process environment.
pub(crate) fn policy_home() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(home) = TEST_HOME.with(|h| h.borrow().clone()) {
        return Some(home);
    }
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

impl EnvironmentManager {
    pub fn host_process_context(
        &self,
        thread_id: &str,
    ) -> crate::execution::host_process::HostProcessContext {
        crate::execution::host_process::HostProcessContext {
            directory: self.directory.join("host-processes"),
            thread_id: thread_id.into(),
        }
    }

    /// Deletes Host guardian receipts that no longer prove anything (see
    /// `host_process::prune_receipts`). Returns how many were removed.
    pub fn prune_host_receipts(&self) -> anyhow::Result<usize> {
        crate::execution::host_process::prune_receipts(&self.directory.join("host-processes"))
    }

    pub fn new(database_path: &Path) -> Self {
        let mut name = database_path.as_os_str().to_os_string();
        name.push(".environments");
        let directory = PathBuf::from(name);
        let (store, process_lock) = match open_store(&directory) {
            Ok((store, lock)) => (Ok(store), Some(lock)),
            Err(_) => (
                Err("Dokploy private sidecar could not be opened or is already owned by another Supervisor".into()),
                None,
            ),
        };
        let directory = directory.canonicalize().unwrap_or(directory);
        Self {
            directory,
            store: Mutex::new(store),
            _process_lock: process_lock,
            operation: tokio::sync::Mutex::new(()),
            sandbox_locks: Mutex::new(Default::default()),
        }
    }

    pub(crate) fn read<T>(&self, f: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        let guard = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("Dokploy store lock is unavailable"))?;
        match &*guard {
            Ok(store) => f(store),
            Err(message) => bail!("{message}"),
        }
    }

    pub(crate) fn write<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        let mut guard = self
            .store
            .lock()
            .map_err(|_| anyhow::anyhow!("Dokploy store lock is unavailable"))?;
        let store = guard
            .as_ref()
            .map_err(|message| anyhow::anyhow!("{message}"))?;
        let mut next = store.clone();
        let result = f(&mut next)?;
        if persist(&self.directory, &next).is_err() {
            let message = "Dokploy state could not be persisted; this manager is unavailable until Supervisor recovery";
            *guard = Err(message.into());
            bail!("{message}");
        }
        *guard = Ok(next);
        Ok(result)
    }

    pub async fn snapshot(&self) -> Result<EnvironmentsDto> {
        self.read(|store| {
            Ok(EnvironmentsDto {
                connections: store
                    .connections
                    .values()
                    .map(|c| c.public.clone())
                    .collect(),
                sandboxes: store.sandboxes.values().map(|s| s.dto.clone()).collect(),
                budget: store.sandbox_budget.clone(),
            })
        })
    }

    pub fn get_connection(&self, id: &str) -> Result<EnvironmentConnectionDto> {
        Ok(self.connection(id)?.public)
    }

    pub(crate) fn connection(&self, id: &str) -> Result<ConnectionRecord> {
        self.read(|store| {
            store
                .connections
                .get(id)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("Dokploy connection not found"))
        })
    }

    pub fn default_sandbox_connection_id(&self) -> Result<String> {
        self.read(|store| {
            let configured: Vec<&EnvironmentConnectionDto> = store
                .connections
                .values()
                .filter(|c| c.public.configured && c.public.serves(ConnectionPurpose::Sandboxes))
                .map(|c| &c.public)
                .collect();
            if configured.len() == 1 {
                return Ok(configured[0].id.clone());
            }
            if configured.is_empty() {
                bail!("no Dokploy connection is configured for sandboxes on this device");
            }
            bail!("multiple Dokploy connections exist; specify connectionId explicitly")
        })
    }

    pub fn validate_path(
        &self,
        connection_id: Option<&str>,
        raw_path: &str,
    ) -> ValidateEnvironmentPathResponse {
        let trimmed = raw_path.trim();
        if trimmed.is_empty()
            || !Path::new(trimmed).is_absolute()
            || trimmed.contains([',', '\0', '\n', '\r'])
        {
            return ValidateEnvironmentPathResponse {
                status: "invalid".into(),
                canonical_path: None,
                can_allow_root: false,
                detail: Some("Enter an absolute directory path without commas.".into()),
            };
        }
        let path = Path::new(trimmed);
        if path.symlink_metadata().is_err() && !path.exists() {
            return ValidateEnvironmentPathResponse {
                status: "notFound".into(),
                canonical_path: None,
                can_allow_root: false,
                detail: None,
            };
        }
        let Ok(canonical) = path.canonicalize() else {
            return ValidateEnvironmentPathResponse {
                status: "notFound".into(),
                canonical_path: None,
                can_allow_root: false,
                detail: None,
            };
        };
        let canonical_str = canonical.to_string_lossy().into_owned();
        if !canonical.is_dir() {
            return ValidateEnvironmentPathResponse {
                status: "notDirectory".into(),
                canonical_path: Some(canonical_str),
                can_allow_root: false,
                detail: None,
            };
        }
        if let Err(error) = self.validate_extra_mount_source(&canonical) {
            return ValidateEnvironmentPathResponse {
                status: "forbidden".into(),
                canonical_path: Some(canonical_str),
                can_allow_root: false,
                detail: Some(error.to_string()),
            };
        }
        let roots = self
            .read(|store| {
                let conn = connection_id
                    .and_then(|id| store.connections.get(id))
                    .or_else(|| {
                        store.connections.values().find(|c| {
                            c.public.configured && c.public.serves(ConnectionPurpose::Sandboxes)
                        })
                    })
                    .or_else(|| store.connections.values().find(|c| c.public.configured));
                Ok(conn
                    .map(|c| c.public.allowed_roots.clone())
                    .unwrap_or_default())
            })
            .unwrap_or_default();
        if roots
            .iter()
            .any(|root| canonical.starts_with(Path::new(root)))
        {
            return ValidateEnvironmentPathResponse {
                status: "exists".into(),
                canonical_path: Some(canonical_str),
                can_allow_root: false,
                detail: None,
            };
        }
        let can_allow_root = storage::allowed_roots(std::slice::from_ref(&canonical_str)).is_ok();
        ValidateEnvironmentPathResponse {
            status: "outsideAllowedRoots".into(),
            canonical_path: Some(canonical_str),
            can_allow_root,
            detail: (!can_allow_root).then(|| {
                "This path is too broad or forbidden to be added as an allowed mount root.".into()
            }),
        }
    }

    /// Monotonically add a validated directory to `allowedRoots` after explicit owner
    /// confirmation. Never removes existing roots.
    pub async fn allow_root(
        &self,
        connection_id: &str,
        raw_path: &str,
    ) -> Result<EnvironmentConnectionDto> {
        let _operation = self.operation.lock().await;
        let canonical = storage::allowed_roots(&[raw_path.trim().to_owned()])?
            .into_iter()
            .next()
            .context("invalid allowed root")?;
        self.validate_extra_mount_source(&canonical)?;
        let text = canonical
            .to_str()
            .filter(|p| !p.contains([',', '\0', '\n', '\r']))
            .context("allowed root cannot be represented by Docker")?
            .to_owned();
        self.write(|store| {
            let record = store
                .connections
                .get_mut(connection_id)
                .context("Dokploy connection not found")?;
            if !record.public.allowed_roots.iter().any(|r| r == &text) {
                ensure!(
                    record.public.allowed_roots.len() < 64,
                    "allowedRoots limit reached"
                );
                record.public.allowed_roots.push(text);
            }
            Ok(record.public.clone())
        })
    }

    /// One-step local Dokploy connection: verifies the API key, finds or creates
    /// a dedicated "Pockymoe" project/environment, and saves sensible sandbox defaults.
    pub async fn connect_local_dokploy(
        &self,
        input: &ConnectDokployRequest,
        detected_url: Option<&str>,
        default_roots: &[String],
        default_limits: EnvironmentLimitsDto,
    ) -> Result<EnvironmentConnectionDto> {
        let _operation = self.operation.lock().await;
        let key = input.api_key.trim();
        ensure!(
            !key.is_empty() && key.len() <= 8192 && !key.contains(['\r', '\n', '\0']),
            "a valid Dokploy API key is required"
        );
        let base_url = input
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(detected_url)
            .context("no local Dokploy address was detected; specify a Dokploy URL")?
            .trim_end_matches('/')
            .to_owned();
        let url =
            url::Url::parse(&base_url).map_err(|_| anyhow::anyhow!("invalid Dokploy base URL"))?;
        ensure!(
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Dokploy base URL must be HTTP(S) without credentials, query or fragment"
        );
        let api = DokployClient::new(&base_url, key, "pockymoe-sandbox/1.0")?;
        let dokploy_environment_id = api
            .find_or_create_pockymoe_environment()
            .await
            .map_err(|error| anyhow::anyhow!("{}", public_error(&error, key)))?;

        let roots_input = input
            .allowed_roots
            .as_ref()
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| default_roots.to_vec());
        let roots = if roots_input.is_empty() {
            Vec::new()
        } else {
            storage::allowed_roots(&roots_input)?
        };
        let image = input
            .image
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(crate::sandbox::default_sandbox_image);
        validate_worker_image(&image)?;
        let name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Local Dokploy")
            .to_owned();

        self.write(|store| {
            let id = store
                .connections
                .values()
                .find(|c| {
                    c.public.base_url.trim_end_matches('/') == base_url
                        && c.public.dokploy_server_id.is_none()
                })
                .map(|c| c.public.id.clone())
                .unwrap_or_else(|| {
                    if !store.connections.contains_key("dokploy-local") {
                        "dokploy-local".into()
                    } else {
                        let mut index = 2usize;
                        let mut candidate = format!("dokploy-local-{index}");
                        while store.connections.contains_key(&candidate) {
                            index += 1;
                            candidate = format!("dokploy-local-{index}");
                        }
                        candidate
                    }
                });
            let has_active_sandboxes = store
                .sandboxes
                .values()
                .any(|s| s.dto.connection_id == id && s.dto.state != SandboxResourceState::Deleted);
            let public =
                if let Some(old) = store.connections.get(&id).filter(|_| has_active_sandboxes) {
                    let mut purposes = old.public.purposes.clone();
                    if !purposes.contains(&ConnectionPurpose::Sandboxes) {
                        purposes.push(ConnectionPurpose::Sandboxes);
                        purposes.sort();
                        purposes.dedup();
                    }
                    EnvironmentConnectionDto {
                        name,
                        configured: true,
                        purposes,
                        ..old.public.clone()
                    }
                } else {
                    let allowed_roots: Vec<String> = roots
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .collect();
                    let candidate = UpdateEnvironmentConnectionRequest {
                        name: name.clone(),
                        base_url: base_url.clone(),
                        api_key: Some(key.to_owned()),
                        dokploy_environment_id: dokploy_environment_id.clone(),
                        image: image.clone(),
                        storage_node: "local".into(),
                        docker_host: None,
                        allowed_roots: allowed_roots.clone(),
                        allowed_egress_hosts: Vec::new(),
                        cpu_limit: default_limits.cpu,
                        memory_limit_bytes: default_limits.memory_bytes,
                        pids_limit: default_limits.pids,
                        nofile_limit: default_limits.nofile,
                        purposes: Some(vec![ConnectionPurpose::Sandboxes]),
                        dokploy_server_id: None,
                        sandbox_image_repositories: None,
                    };
                    validate_connection(&candidate)?;
                    EnvironmentConnectionDto {
                        id: id.clone(),
                        name,
                        base_url,
                        configured: true,
                        dokploy_environment_id,
                        image,
                        storage_node: "local".into(),
                        docker_host: None,
                        allowed_roots,
                        allowed_egress_hosts: Vec::new(),
                        cpu_limit: default_limits.cpu,
                        memory_limit_bytes: default_limits.memory_bytes,
                        pids_limit: default_limits.pids,
                        nofile_limit: default_limits.nofile,
                        purposes: vec![ConnectionPurpose::Sandboxes],
                        dokploy_server_id: None,
                        sandbox_image_repositories: Vec::new(),
                    }
                };
            store.connections.insert(
                id.clone(),
                ConnectionRecord {
                    public: public.clone(),
                    api_key: key.to_owned(),
                },
            );
            Ok(public)
        })
    }

    pub async fn save_connection(
        &self,
        id: &str,
        input: &UpdateEnvironmentConnectionRequest,
    ) -> Result<EnvironmentConnectionDto> {
        let _operation = self.operation.lock().await;
        validate_connection(input)?;
        let id = if id == "new" {
            uuid::Uuid::new_v4().to_string()
        } else {
            ensure!(
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
                "invalid connection identity"
            );
            id.to_owned()
        };
        self.write(|store| {
            let old = store.connections.get(&id);
            let purposes = connection_purposes(input, old.map(|v| &v.public))?;
            if !input.image.trim().is_empty() {
                validate_worker_image(input.image.trim())?;
            }
            let roots = if !input.allowed_roots.is_empty() {
                storage::allowed_roots(&input.allowed_roots)?
            } else {
                Vec::new()
            };
            let server_id = match &input.dokploy_server_id {
                None => old.and_then(|v| v.public.dokploy_server_id.clone()),
                Some(id) if id.is_empty() => None,
                Some(id) => {
                    ensure!(
                        id.len() <= 256
                            && !id.contains(|c: char| c.is_control() || c.is_whitespace()),
                        "invalid Dokploy server identity"
                    );
                    Some(id.clone())
                }
            };
            let image_repositories = match &input.sandbox_image_repositories {
                None => old
                    .map(|v| v.public.sandbox_image_repositories.clone())
                    .unwrap_or_default(),
                Some(list) => {
                    ensure!(list.len() <= 32, "at most 32 sandbox image repositories");
                    let mut list: Vec<String> = list.iter().map(|r| r.trim().to_owned()).collect();
                    for repository in &list {
                        ensure!(
                            crate::sandbox::valid_repository(repository),
                            "a sandbox image repository is a registry path without tag or digest"
                        );
                    }
                    list.sort();
                    list.dedup();
                    list
                }
            };
            let key = input
                .api_key
                .as_ref()
                .or_else(|| old.map(|v| &v.api_key))
                .cloned()
                .unwrap_or_default();
            ensure!(
                !key.trim().is_empty() && key.len() <= 8192 && !key.contains(['\r', '\n', '\0']),
                "a valid Dokploy API key is required"
            );
            let public = EnvironmentConnectionDto {
                id: id.clone(),
                name: input.name.trim().into(),
                base_url: input.base_url.trim_end_matches('/').into(),
                configured: true,
                dokploy_environment_id: input.dokploy_environment_id.clone(),
                image: input.image.trim().into(),
                storage_node: "local".into(),
                docker_host: input.docker_host.clone(),
                allowed_roots: roots
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
                allowed_egress_hosts: Vec::new(),
                cpu_limit: input.cpu_limit,
                memory_limit_bytes: input.memory_limit_bytes,
                pids_limit: input.pids_limit,
                nofile_limit: input.nofile_limit,
                purposes,
                dokploy_server_id: server_id,
                sandbox_image_repositories: image_repositories,
            };
            if let Some(old) = old {
                crate::sandbox::ensure_connection_change_allowed(store, &old.public, &public)?;
            }
            store.connections.insert(
                id,
                ConnectionRecord {
                    public: public.clone(),
                    api_key: key,
                },
            );
            Ok(public)
        })
    }

    pub async fn test_connection(&self, id: &str) -> Result<TestEnvironmentConnectionResponse> {
        let connection = self.connection(id)?;
        let api = DokployClient::new(
            &connection.public.base_url,
            &connection.api_key,
            "pockymoe-sandbox/1.0",
        )?;
        let projects = api
            .projects()
            .await
            .map_err(|error| anyhow::anyhow!("{}", public_error(&error, &connection.api_key)))?;
        let env_id = &connection.public.dokploy_environment_id;
        let detail = api
            .environment(env_id)
            .await
            .map_err(|error| anyhow::anyhow!("{}", public_error(&error, &connection.api_key)))?;
        ensure!(
            detail["environmentId"] == *env_id || has_environment(&projects, env_id),
            "Dokploy environment {env_id} was not found"
        );
        Ok(TestEnvironmentConnectionResponse {
            ok: true,
            detail: "Dokploy REST API verified".into(),
        })
    }

    /// Block sensitive host paths from ever being mounted into a sandbox
    /// (for both AI sign-in mounts and host project directory mounts).
    pub(crate) fn validate_credential_source_policy(&self, source: &Path) -> Result<()> {
        self.validate_source_policy(source, false)
    }

    /// Policy for one resolved sign-in mount. Only the SSH sign-in may come
    /// from `~/.ssh`, and only as a read-only key or `known_hosts` file at its
    /// fixed target directly in the canonical `~/.ssh`; the rest of the
    /// policy still applies to it.
    pub(crate) fn validate_sign_in_mount_policy(
        &self,
        mount: &sign_in::ResolvedSignInMount,
    ) -> Result<()> {
        let source = Path::new(&mount.source);
        let reserved = storage::overlap(
            Path::new(&mount.target),
            Path::new(sign_in::SSH_TARGET_ROOT),
        );
        if mount.purpose != CredentialMountPurpose::Ssh {
            ensure!(
                !reserved,
                "/credentials/ssh is reserved for the SSH sign-in mount"
            );
            return self.validate_source_policy(source, false);
        }
        ensure!(mount.read_only, "the SSH sign-in mount is read-only");
        ensure!(
            mount.environment.keys().all(|k| k == "GIT_SSH_COMMAND"),
            "the SSH sign-in mount sets only GIT_SSH_COMMAND"
        );
        let directory = source
            .parent()
            .context("SSH sign-in source has no directory")?;
        ensure!(
            policy_home()
                .and_then(|home| sign_in::ssh_directory(&home))
                .as_deref()
                == Some(directory),
            "SSH sign-in mounts come only from ~/.ssh"
        );
        match mount.target.as_str() {
            sign_in::SSH_KEY_TARGET => sign_in::validate_ssh_key_file(source)?,
            sign_in::SSH_KNOWN_HOSTS_TARGET => sign_in::validate_ssh_known_hosts_file(source)?,
            _ => bail!(
                "the SSH sign-in mount targets only {} and {}",
                sign_in::SSH_KEY_TARGET,
                sign_in::SSH_KNOWN_HOSTS_TARGET
            ),
        }
        self.validate_source_policy(source, true)
    }

    fn validate_source_policy(&self, source: &Path, ssh_store: bool) -> Result<()> {
        let database = PathBuf::from(
            self.directory
                .to_string_lossy()
                .trim_end_matches(".environments"),
        );
        let executable = std::env::current_exe()?.canonicalize()?;
        let mut denied = vec![
            self.directory.clone(),
            database.clone(),
            database.with_extension("cli.json"),
            crate::upstreams::directory(&database),
            executable,
            PathBuf::from("/var/run/docker.sock"),
            PathBuf::from("/run/docker.sock"),
            PathBuf::from("/proc"),
            PathBuf::from("/sys"),
            PathBuf::from("/dev"),
            PathBuf::from("/run"),
            PathBuf::from("/etc"),
            PathBuf::from("/root"),
        ];
        if let Some(home) = policy_home() {
            // Deny both the spelled and the resolved paths: a symlinked HOME or
            // ~/.ssh must not be reachable through its target.
            let mut homes = vec![home.clone()];
            homes.extend(home.canonicalize().ok().filter(|c| *c != home));
            for home in &homes {
                ensure!(
                    source != home && !home.starts_with(source),
                    "an entire host home or its parent cannot be mounted into a sandbox"
                );
                for name in [
                    ".ssh",
                    ".gnupg",
                    ".aws",
                    ".kube",
                    ".docker",
                    ".remote-codex",
                    ".config/pockymoe",
                    ".config/remote-codex",
                    ".local/share/pockymoe",
                    ".local/share/remote-codex",
                ] {
                    if ssh_store && name == ".ssh" {
                        continue;
                    }
                    let entry = home.join(name);
                    if let Ok(resolved) = entry.canonicalize() {
                        denied.push(resolved);
                    }
                    denied.push(entry);
                }
            }
        }
        ensure!(
            !denied.iter().any(|p| storage::overlap(p, source)),
            "mount source exposes a private control plane, system directory, socket, or forbidden host secret store"
        );
        ensure!(
            !source.file_name().is_some_and(|s| s == "docker.sock"),
            "Docker sockets cannot be mounted into a sandbox"
        );
        ensure!(
            !source
                .to_string_lossy()
                .starts_with(database.to_string_lossy().as_ref()),
            "Supervisor database storage cannot be mounted into a sandbox"
        );
        Ok(())
    }

    /// Additional path guards for host project/extra directory mounts (on top
    /// of `validate_credential_source_policy`).
    pub(crate) fn validate_extra_mount_source(&self, canonical: &Path) -> Result<()> {
        self.validate_credential_source_policy(canonical)?;
        for component in canonical.components() {
            if let std::path::Component::Normal(segment) = component {
                if matches!(
                    segment.to_str(),
                    Some(".ssh" | ".docker" | ".kube" | ".aws" | ".gnupg" | ".remote-codex")
                ) {
                    bail!("sensitive host directory cannot be mounted into a sandbox");
                }
            }
        }
        if let Some(home) = policy_home().and_then(|home| home.canonicalize().ok()) {
            ensure!(
                canonical != home,
                "the host home directory cannot be mounted as a directory"
            );
            for name in [".config", ".codex", ".claude"] {
                ensure!(
                    !canonical.starts_with(home.join(name)),
                    "host harness configuration must be mounted through sign-in picks, not as a general directory"
                );
            }
        }
        ensure!(
            ![
                Path::new("/pockymoe"),
                Path::new("/opt/pockymoe"),
                Path::new("/credentials"),
            ]
            .iter()
            .any(|reserved| storage::overlap(canonical, reserved))
                && canonical != Path::new("/tmp")
                && !canonical.starts_with("/run"),
            "mount directory collides with reserved sandbox paths"
        );
        Ok(())
    }

    /// Validate optional host directory mounts against connection `allowedRoots`
    /// and forbidden paths, returning canonical deduplicated specs.
    pub(crate) fn validate_extra_mounts(
        &self,
        extra_mounts: &[ExtraMountSpec],
        allowed_roots: &[String],
    ) -> Result<Vec<ExtraMountSpec>> {
        ensure!(
            extra_mounts.len() <= 32,
            "at most 32 extra directory mounts are supported"
        );
        if extra_mounts.is_empty() {
            return Ok(Vec::new());
        }
        let roots = storage::allowed_roots(allowed_roots).context(
            "this Dokploy connection has no allowedRoots configured; allow a root directory before mounting host paths",
        )?;
        let mut normalized = Vec::with_capacity(extra_mounts.len());
        let mut seen: Vec<PathBuf> = Vec::with_capacity(extra_mounts.len());
        for mount in extra_mounts {
            let trimmed = mount.source.trim();
            ensure!(
                !trimmed.is_empty()
                    && Path::new(trimmed).is_absolute()
                    && !trimmed.contains([',', '\0', '\n', '\r', '$']),
                "extra mount path must be an absolute directory path without commas or $"
            );
            let canonical = storage::canonical_directory(Path::new(trimmed))?;
            self.validate_extra_mount_source(&canonical)?;
            ensure!(
                roots.iter().any(|root| canonical.starts_with(root)),
                "host directory {} is outside this connection's allowedRoots",
                canonical.display()
            );
            ensure!(
                !seen
                    .iter()
                    .any(|existing| storage::overlap(existing, &canonical)),
                "extra host directories must not duplicate or overlap each other"
            );
            seen.push(canonical.clone());
            normalized.push(ExtraMountSpec {
                source: canonical.to_string_lossy().into_owned(),
                read_only: mount.read_only,
            });
        }
        Ok(normalized)
    }
}

pub(crate) fn public_error(error: &anyhow::Error, key: &str) -> String {
    let message = error.to_string();
    if key.is_empty() {
        message
    } else {
        message.replace(key, "[redacted]")
    }
}

pub(crate) fn has_environment(value: &serde_json::Value, id: &str) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            value["environmentId"] == id || map.values().any(|value| has_environment(value, id))
        }
        serde_json::Value::Array(values) => values.iter().any(|value| has_environment(value, id)),
        _ => false,
    }
}

fn validate_connection(input: &UpdateEnvironmentConnectionRequest) -> Result<()> {
    ensure!(
        input.storage_node.is_empty() || input.storage_node == "local",
        "unsupported storageNode"
    );
    let url = url::Url::parse(&input.base_url)
        .map_err(|_| anyhow::anyhow!("invalid Dokploy base URL"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Dokploy base URL must be HTTP(S) without credentials, query or fragment"
    );
    ensure!(
        !input.name.trim().is_empty()
            && input.name.len() <= 200
            && !input.name.contains(['\0', '\r', '\n']),
        "invalid connection name"
    );
    ensure!(
        !input.dokploy_environment_id.is_empty()
            && input.dokploy_environment_id.len() <= 256
            && !input.dokploy_environment_id.contains(['\0', '\r', '\n']),
        "invalid Dokploy environment identity"
    );
    detect::validate_docker_host(input.docker_host.as_deref())?;
    validate_limits(&EnvironmentLimitsDto {
        cpu: input.cpu_limit,
        memory_bytes: input.memory_limit_bytes,
        pids: input.pids_limit,
        nofile: input.nofile_limit,
    })
}

fn connection_purposes(
    input: &UpdateEnvironmentConnectionRequest,
    old: Option<&EnvironmentConnectionDto>,
) -> Result<Vec<ConnectionPurpose>> {
    let mut purposes = match (&input.purposes, old) {
        (Some(purposes), _) => purposes.clone(),
        (None, Some(old)) => old.purposes.clone(),
        (None, None) => default_connection_purposes(),
    };
    normalize_purposes(&mut purposes);
    ensure!(
        !purposes.is_empty(),
        "a Dokploy connection needs at least one purpose"
    );
    Ok(purposes)
}

/// Thread execution environments are gone; a connection saved for them now
/// serves persistent sandboxes, so the owner keeps the connection and its key.
fn normalize_purposes(purposes: &mut Vec<ConnectionPurpose>) {
    for purpose in purposes.iter_mut() {
        if *purpose == ConnectionPurpose::Environments {
            *purpose = ConnectionPurpose::Sandboxes;
        }
    }
    purposes.sort();
    purposes.dedup();
}

pub(crate) fn validate_worker_image(image: &str) -> Result<()> {
    ensure!(
        !image.is_empty()
            && image.len() <= 512
            && !image.contains(|c: char| c.is_whitespace() || matches!(c, '$' | '\0')),
        "configure an explicit compatible Linux sandbox image"
    );
    ensure!(
        image.contains('@')
            || image
                .rsplit('/')
                .next()
                .is_some_and(|part| part.contains(':') && !part.ends_with(":latest")),
        "sandbox image must have an explicit version tag or digest"
    );
    Ok(())
}

pub(crate) fn validate_limits(limits: &EnvironmentLimitsDto) -> Result<()> {
    ensure!(
        limits.cpu.is_finite() && (0.1..=1024.0).contains(&limits.cpu),
        "CPU limit must be finite and between 0.1 and 1024"
    );
    ensure!(
        (64 * 1024 * 1024..=1024 * 1024 * 1024 * 1024_u64).contains(&limits.memory_bytes),
        "memory limit must be between 64 MiB and 1 TiB"
    );
    ensure!(
        (16..=65536).contains(&limits.pids),
        "PID limit must be between 16 and 65536"
    );
    ensure!(
        (64..=1048576).contains(&limits.nofile),
        "nofile limit must be between 64 and 1048576"
    );
    Ok(())
}

fn private_dir(path: &Path) -> Result<()> {
    if let Ok(metadata) = path.symlink_metadata() {
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "private Dokploy storage is not a real directory"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        bail!("private Dokploy storage requires Unix permissions");
    }
    Ok(())
}

fn open_store(directory: &Path) -> Result<(Store, crate::owner_lock::OwnerLock)> {
    private_dir(directory)?;
    let lock_path = directory.join("owner.lock");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let lock = crate::owner_lock::OwnerLock::try_acquire(options.open(&lock_path)?, &lock_path)
        .map_err(|(_, error)| error)?;
    let path = directory.join("resources.json");
    let mut store: Store = if path.exists() {
        ensure!(
            path.symlink_metadata()?.file_type().is_file(),
            "Dokploy store is not a regular private file"
        );
        serde_json::from_reader(File::open(path)?)?
    } else {
        Store::default()
    };
    ensure!(store.version == 1, "unsupported Dokploy store version");
    // Records of the removed thread execution environments are not read and
    // disappear with the next write; their connections become sandbox ones.
    for record in store.connections.values_mut() {
        normalize_purposes(&mut record.public.purposes);
    }
    crate::sandbox::recover_after_restart(&mut store.sandboxes);
    persist(directory, &store)?;
    Ok((store, lock))
}

fn persist(directory: &Path, store: &Store) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(file.as_file_mut(), store)?;
    file.as_file_mut().sync_all()?;
    file.persist(directory.join("resources.json"))
        .map_err(|_| anyhow::anyhow!("Dokploy store could not be replaced"))?;
    File::open(directory)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
