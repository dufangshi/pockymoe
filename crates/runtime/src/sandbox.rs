//! Provider-level lifecycle of persistent Dokploy sandboxes (both standalone
//! owner sandboxes without an Org, and Org-managed sandboxes).
//!
//! Each sandbox is a full, persistent Linux container (`container-run`,
//! `restart: unless-stopped`, fixed container name `pmsbx-<id>`, `state` &
//! `work` named volumes) running its own independent Pockymoe Supervisor.
//! Host Supervisor restarts/upgrades NEVER interrupt, stop, or rebuild running
//! sandboxes.
//!
//! Records live in the private Dokploy sidecar (`Store::sandboxes`) under a
//! process lock and atomic replacement. Each sandbox has its own operation
//! lock, so a slow deploy never blocks other sandboxes.
//!
//! Authorization is the caller's job. This module never returns relay tokens or
//! enrollment secrets except through [`SandboxManager::enrollment_secret`].
mod compose;
pub mod ssh;

use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use pockymoe_protocol::*;
use rand::RngCore;
use serde::{Deserialize, Serialize};

use crate::dokploy::{
    find_owned_compose, verify_owned_compose_on_server, CreateOptions, DokployClient,
    ServiceNetwork,
};
use crate::environment::{
    public_error, sign_in, validate_limits, validate_worker_image, ConnectionRecord,
    EnvironmentManager, Store,
};

fn now() -> String {
    now_rfc3339()
}

const DEPLOY_TIMEOUT: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_millis(500);
const ORG_DESCRIPTION: &str = "Pockymoe org sandbox; state and repositories are named volumes";
const STANDALONE_DESCRIPTION: &str =
    "Pockymoe persistent sandbox; state and repositories are named volumes";
const NETWORK: ServiceNetwork<'static> = ServiceNetwork {
    service_name: compose::SERVICE,
    // The sandbox gets its own bridge with outbound access, never Dokploy's
    // internal network with Traefik and other apps.
    detach_dokploy_network: true,
};

/// The image recipe published with each runtime release (linux/amd64 first).
pub fn default_sandbox_image() -> String {
    format!(
        "ghcr.io/dufangshi/pockymoe-sandbox:{}",
        env!("CARGO_PKG_VERSION")
    )
}

/// The repository of the published sandbox image; any tag or digest of it
/// may be deployed.
pub const SANDBOX_IMAGE_REPOSITORY: &str = "ghcr.io/dufangshi/pockymoe-sandbox";

/// An image reference's repository: without `@digest` and without `:tag`.
pub fn image_repository(image: &str) -> &str {
    let image = image.split('@').next().unwrap_or(image);
    match image.rfind(':') {
        Some(colon) if !image[colon..].contains('/') => &image[..colon],
        _ => image,
    }
}

pub(crate) fn valid_repository(repository: &str) -> bool {
    (1..=256).contains(&repository.len())
        && image_repository(repository) == repository
        && repository.bytes().all(|b| {
            b.is_ascii_lowercase()
                || b.is_ascii_digit()
                || matches!(b, b'.' | b'-' | b'_' | b'/' | b':')
        })
        && !repository.starts_with('/')
        && !repository.ends_with('/')
        && !repository.contains("//")
}

/// Whether a provisioner may deploy `image` through `connection`: the
/// published sandbox image, or a repository its owner allowed.
pub fn image_allowed(image: &str, connection: &EnvironmentConnectionDto) -> bool {
    let repository = image_repository(image);
    repository == SANDBOX_IMAGE_REPOSITORY
        || connection
            .sandbox_image_repositories
            .iter()
            .any(|allowed| allowed == repository)
}

/// Optional Relay bootstrap credentials for a standalone persistent sandbox.
/// Stored only in the private sidecar; never serialized into responses.
#[derive(Clone, Default, Serialize, Deserialize)]
struct StandaloneDeployment {
    #[serde(default)]
    relay_server_url: Option<String>,
    #[serde(default)]
    relay_agent_token: Option<String>,
    #[serde(default)]
    web_origin: Option<String>,
    #[serde(default)]
    account_key: Option<String>,
}

/// Private record in the Dokploy sidecar. Secrets stay here.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SandboxResource {
    pub(crate) dto: SandboxResourceDto,
    /// Exact deterministic resource name; Dokploy appends a suffix to appName.
    app_name: String,
    #[serde(default)]
    dokploy_app_name: Option<String>,
    /// Persist before create so a lost response cannot cause a duplicate.
    #[serde(default)]
    create_pending: bool,
    #[serde(default)]
    deploy_pending: bool,
    /// Counts against the budget: running, or a provider outcome is uncertain.
    #[serde(default)]
    resource_active: bool,
    /// Cleared on delete (Org sandboxes).
    #[serde(default)]
    deployment: Option<SandboxDeploymentInput>,
    /// Cleared on delete (Standalone sandboxes).
    #[serde(default)]
    standalone: Option<StandaloneDeployment>,
    /// Optional validated host bind mounts (sign-ins & allowedRoots dirs).
    #[serde(default)]
    bind_mounts: Vec<compose::SandboxBindMount>,
    /// Non-secret container env vars pointing to mounted sign-in paths.
    #[serde(default)]
    sign_in_env: BTreeMap<String, String>,
    /// Escrowed until the assignee's browser has enrolled the device (org), or
    /// until the first successful start (standalone).
    #[serde(default)]
    enroll_secret: Option<String>,
}

enum Operation {
    Start,
    Stop,
    Rebuild(Option<String>),
    Reassign(ReassignSandboxResourceRequest),
    Token(String),
    Delete,
}

pub struct SandboxManager {
    environments: Arc<EnvironmentManager>,
    default_image: String,
}

impl SandboxManager {
    pub fn new(environments: Arc<EnvironmentManager>) -> Self {
        Self {
            environments,
            default_image: default_sandbox_image(),
        }
    }

    /// Override the image used when a create request names none.
    pub fn with_default_image(mut self, image: &str) -> Result<Self> {
        validate_worker_image(image)?;
        self.default_image = image.into();
        Ok(self)
    }

    pub fn snapshot(&self) -> Result<SandboxResourcesDto> {
        self.environments.read(|store| {
            Ok(SandboxResourcesDto {
                sandboxes: store.sandboxes.values().map(|s| s.dto.clone()).collect(),
                budget: store.sandbox_budget.clone(),
            })
        })
    }

    pub fn get(&self, id: &str) -> Result<SandboxResourceDto> {
        Ok(self.record(id)?.dto)
    }

    /// The owner's standalone sandbox. Org sandboxes answer "not found" here:
    /// their lifecycle follows the org's signed records (`supervisor::sandboxes`).
    pub fn standalone(&self, id: &str) -> Result<SandboxResourceDto> {
        let dto = self.get(id)?;
        ensure!(dto.kind == SandboxKind::Standalone, "sandbox not found");
        Ok(dto)
    }

    pub async fn save_budget(&self, input: &SandboxBudgetDto) -> Result<SandboxBudgetDto> {
        // No operation lock: the check against current use and the save are
        // one atomic store write.
        ensure!(
            (1..=1024).contains(&input.max_running),
            "running sandbox budget must be between 1 and 1024"
        );
        ensure!(
            input.max_cpu.is_finite() && input.max_cpu > 0.0 && input.max_cpu <= 65536.0,
            "invalid sandbox CPU budget"
        );
        ensure!(
            (64 * 1024 * 1024..=1024 * 1024 * 1024 * 1024 * 1024_u64)
                .contains(&input.max_memory_bytes),
            "invalid sandbox memory budget"
        );
        self.environments.write(|store| {
            ensure_budget(store, None, None, input)?;
            store.sandbox_budget = input.clone();
            Ok(input.clone())
        })
    }

    /// Create a standalone persistent sandbox directly on a Dokploy connection
    /// (NO Org required). Nothing is sent to Dokploy until [`Self::start`].
    pub async fn create_standalone(
        &self,
        input: &CreateStandaloneSandboxRequest,
    ) -> Result<SandboxResourceDto> {
        let connection_id = if input.connection_id.trim().is_empty() {
            self.environments.default_sandbox_connection_id()?
        } else {
            input.connection_id.trim().to_owned()
        };
        let connection = self.environments.connection(&connection_id)?;
        ensure!(
            connection.public.serves(ConnectionPurpose::Sandboxes),
            "this Dokploy connection is not configured for sandboxes"
        );
        ensure!(
            !input.allow_tun || input.profile == SandboxPrivilegeProfile::Standard,
            "allowTun is only supported with the standard privilege profile"
        );
        let sandbox_id = new_standalone_id();
        let _operation = self.lock(&sandbox_id).await?;
        let name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("sandbox-{}", &sandbox_id[4..10]));
        ensure!(
            name.len() <= 200 && !name.contains(['\0', '\r', '\n']),
            "invalid sandbox name"
        );
        let (size, limits) =
            resolve_standalone_limits(input.size, input.limits.as_ref(), &connection)?;
        let image = input
            .image
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| self.default_image.clone());
        validate_worker_image(&image)?;

        let (bind_mounts, sign_in_env, extra_mounts, sign_in_mounts) = self.resolve_host_mounts(
            &connection,
            &input.extra_mounts,
            &input.sign_in_picks,
            &crate::environment::policy_home().unwrap_or_else(crate::config::home_dir),
        )?;

        let (standalone, enroll_secret) = validate_standalone_deployment(input)?;
        let relay_configured = standalone.relay_agent_token.is_some();
        let account_key = standalone.account_key.clone().unwrap_or_default();
        let now = now();
        let dto = SandboxResourceDto {
            id: sandbox_id.clone(),
            name,
            connection_id: connection_id.clone(),
            provider: "dokploy".into(),
            kind: SandboxKind::Standalone,
            state: SandboxResourceState::Stopped,
            image,
            size,
            limits,
            profile: input.profile,
            allow_tun: input.allow_tun,
            compose_id: None,
            server_id: connection.public.dokploy_server_id.clone(),
            volumes: SandboxVolumesDto {
                state: compose::state_volume(&sandbox_id),
                work: compose::work_volume(&sandbox_id),
            },
            extra_mounts,
            sign_in_mounts,
            account_key,
            relay_configured,
            enrollment_pending: enroll_secret.is_some(),
            last_error: None,
            disk_quota_supported: false,
            created_at: now.clone(),
            updated_at: now,
            friend: None,
        };
        let created = self.environments.write(|store| {
            ensure!(
                store
                    .connections
                    .get(&connection_id)
                    .is_some_and(|c| c.public.serves(ConnectionPurpose::Sandboxes)),
                "this Dokploy connection is not configured for sandboxes"
            );
            store.sandboxes.insert(
                sandbox_id.clone(),
                SandboxResource {
                    dto: dto.clone(),
                    app_name: compose::app_name(&sandbox_id),
                    dokploy_app_name: None,
                    create_pending: false,
                    deploy_pending: false,
                    resource_active: false,
                    deployment: None,
                    standalone: Some(standalone),
                    bind_mounts,
                    sign_in_env,
                    enroll_secret,
                },
            );
            Ok(dto)
        })?;
        drop(_operation);
        if input.start {
            self.start(&created.id).await
        } else {
            Ok(created)
        }
    }

    /// Give a standalone sandbox that was never deployed its Relay registration
    /// (a friend's device token and account-key enrolment, delivered when they
    /// accepted the offer). A sandbox that has run already keeps its state
    /// volume's binding, so it is refused; the same token again is a no-op.
    pub async fn configure_standalone_relay(
        &self,
        id: &str,
        input: &StandaloneRelayInput,
    ) -> Result<SandboxResourceDto> {
        let (standalone, enroll_secret) = standalone_relay_fields(
            Some(&input.relay_server_url),
            Some(&input.relay_agent_token),
            input.web_origin.as_deref(),
            Some(&input.account_key),
            Some(&input.enroll_secret),
        )?;
        let _operation = self.lock(id).await?;
        let record = self.record(id)?;
        ensure!(
            record.dto.kind == SandboxKind::Standalone,
            "sandbox not found"
        );
        let current = record.standalone.clone().unwrap_or_default();
        if record.dto.relay_configured {
            ensure!(
                current.relay_agent_token == standalone.relay_agent_token
                    && current.account_key == standalone.account_key,
                "this sandbox already has a Relay registration"
            );
            return Ok(record.dto);
        }
        ensure!(
            record.dto.state != SandboxResourceState::Deleted
                && record.dto.compose_id.is_none()
                && !record.create_pending,
            "this sandbox has already run; its state cannot join another account"
        );
        let account_key = standalone.account_key.clone().unwrap_or_default();
        self.update(id, |record| {
            record.standalone = Some(standalone);
            record.enroll_secret = enroll_secret;
            record.dto.account_key = account_key;
            record.dto.relay_configured = true;
            record.dto.enrollment_pending = true;
            record.dto.updated_at = now();
            Ok(())
        })?;
        self.get(id)
    }

    /// Record a stopped org sandbox and escrow a fresh enrolment secret. Nothing is
    /// sent to Dokploy until [`Self::start`]. Repeating a create for the same
    /// identity and connection returns the existing resource.
    pub async fn create(&self, input: &CreateSandboxResourceRequest) -> Result<SandboxResourceDto> {
        ensure!(valid_id(&input.sandbox_id), "invalid sandbox identity");
        ensure!(
            !input.allow_tun || input.profile == SandboxPrivilegeProfile::Standard,
            "allowTun is only supported with the standard privilege profile"
        );
        let _operation = self.lock(&input.sandbox_id).await?;
        let connection = self.environments.connection(&input.connection_id)?;
        ensure!(
            connection.public.serves(ConnectionPurpose::Sandboxes),
            "this Dokploy connection is not configured for sandboxes"
        );
        let name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Sandbox");
        ensure!(
            name.len() <= 200 && !name.contains(['\0', '\r', '\n']),
            "invalid sandbox name"
        );
        let (size, limits) = resolve_limits(input.size, input.limits.as_ref(), &connection)?;
        let image = input
            .image
            .clone()
            .unwrap_or_else(|| self.default_image.clone());
        validate_worker_image(&image)?;
        validate_deployment(&input.deployment)?;
        let (bind_mounts, sign_in_env, extra_mounts, sign_in_mounts) = self.resolve_host_mounts(
            &connection,
            &input.extra_mounts,
            &input.sign_in_picks,
            &crate::environment::policy_home().unwrap_or_else(crate::config::home_dir),
        )?;
        let now = now();
        let dto = SandboxResourceDto {
            id: input.sandbox_id.clone(),
            name: name.into(),
            connection_id: input.connection_id.clone(),
            provider: "dokploy".into(),
            kind: SandboxKind::Org,
            state: SandboxResourceState::Stopped,
            image,
            size,
            limits,
            profile: input.profile,
            allow_tun: input.allow_tun,
            compose_id: None,
            server_id: connection.public.dokploy_server_id.clone(),
            volumes: SandboxVolumesDto {
                state: compose::state_volume(&input.sandbox_id),
                work: compose::work_volume(&input.sandbox_id),
            },
            extra_mounts,
            sign_in_mounts,
            account_key: input.deployment.account_key.clone(),
            relay_configured: true,
            enrollment_pending: true,
            last_error: None,
            disk_quota_supported: false,
            created_at: now.clone(),
            updated_at: now,
            friend: None,
        };
        // Re-check under the store lock: a concurrent connection save may
        // have removed the purpose since it was read above.
        self.environments.write(|store| {
            ensure!(
                store
                    .connections
                    .get(&input.connection_id)
                    .is_some_and(|c| c.public.serves(ConnectionPurpose::Sandboxes)),
                "this Dokploy connection is not configured for sandboxes"
            );
            if let Some(existing) = store.sandboxes.get(&input.sandbox_id) {
                if existing.dto.state != SandboxResourceState::Deleted {
                    ensure!(
                        existing.dto.connection_id == input.connection_id,
                        "the sandbox already exists on another connection"
                    );
                    return Ok(existing.dto.clone());
                }
            }
            store.sandboxes.insert(
                input.sandbox_id.clone(),
                SandboxResource {
                    dto: dto.clone(),
                    app_name: compose::app_name(&input.sandbox_id),
                    dokploy_app_name: None,
                    create_pending: false,
                    deploy_pending: false,
                    resource_active: false,
                    deployment: Some(input.deployment.clone()),
                    standalone: None,
                    bind_mounts,
                    sign_in_env,
                    enroll_secret: Some(new_secret()),
                },
            );
            Ok(dto)
        })
    }

    fn resolve_host_mounts(
        &self,
        connection: &ConnectionRecord,
        extra_mounts: &[ExtraMountSpec],
        sign_in_picks: &[SignInPickSpec],
        home: &Path,
    ) -> Result<(
        Vec<compose::SandboxBindMount>,
        BTreeMap<String, String>,
        Vec<ExtraMountSpec>,
        Vec<EnvironmentSignInMountDto>,
    )> {
        if extra_mounts.is_empty() && sign_in_picks.is_empty() {
            return Ok((Vec::new(), BTreeMap::new(), Vec::new(), Vec::new()));
        }
        ensure!(
            connection.public.dokploy_server_id.is_none(),
            "host directory and AI sign-in mounts require a local Dokploy connection (not a remote Dokploy server)"
        );
        let validated_extra = self
            .environments
            .validate_extra_mounts(extra_mounts, &connection.public.allowed_roots)?;
        let expanded = sign_in::expand_sign_in_picks(home, sign_in_picks)?;
        let mut bind_mounts = Vec::with_capacity(validated_extra.len() + expanded.mounts.len());
        let mut sign_in_env = BTreeMap::new();
        for mount in &expanded.mounts {
            self.environments.validate_sign_in_mount_policy(mount)?;
            bind_mounts.push(compose::SandboxBindMount {
                source: mount.source.clone(),
                target: mount.target.clone(),
                read_only: mount.read_only,
            });
            for (k, v) in &mount.environment {
                sign_in_env.insert(k.clone(), v.clone());
            }
        }
        for mount in &validated_extra {
            bind_mounts.push(compose::SandboxBindMount {
                source: mount.source.clone(),
                target: mount.source.clone(),
                read_only: mount.read_only,
            });
        }
        Ok((bind_mounts, sign_in_env, validated_extra, expanded.summary))
    }

    /// Create or adopt the Dokploy resource by its deterministic name and deploy.
    pub async fn start(&self, id: &str) -> Result<SandboxResourceDto> {
        self.lifecycle(id, Operation::Start).await
    }

    pub async fn stop(&self, id: &str) -> Result<SandboxResourceDto> {
        self.lifecycle(id, Operation::Stop).await
    }

    /// Recreate the container, optionally from a newer image. Volumes stay.
    pub async fn rebuild(
        &self,
        id: &str,
        input: &RebuildSandboxResourceRequest,
    ) -> Result<SandboxResourceDto> {
        self.lifecycle(id, Operation::Rebuild(input.image.clone()))
            .await
    }

    /// Hand an org sandbox to a new assignee: a new state volume always, the
    /// work volume only if `keepWork`, then deploy with the new token, key,
    /// record and a newly escrowed enrolment secret.
    pub async fn reassign(
        &self,
        id: &str,
        input: &ReassignSandboxResourceRequest,
    ) -> Result<SandboxResourceDto> {
        self.lifecycle(id, Operation::Reassign(input.clone())).await
    }

    /// Remove the container, both volumes and the Dokploy resource. The
    /// record stays as `deleted` without its secrets.
    pub async fn delete(&self, id: &str) -> Result<SandboxResourceDto> {
        self.lifecycle(id, Operation::Delete).await
    }

    /// Replace the relay device token (the relay rotated it, for example for a
    /// new provisioner). A sandbox that runs is redeployed with it, adopting its
    /// Dokploy resource by name if this provisioner did not create it; volumes
    /// and state stay. A stopped one (or one in `error`) uses it at its next start.
    pub async fn rotate_token(&self, id: &str, token: &str) -> Result<SandboxResourceDto> {
        self.lifecycle(id, Operation::Token(token.into())).await
    }

    /// Replace the limits, image, privilege profile, TUN flag and boot record
    /// a later start, rebuild or reassignment deploys (a new admin-signed org
    /// sandbox record). Nothing is sent to Dokploy; a running sandbox keeps its
    /// container until rebuilt. The connection's caps apply, and a sandbox that
    /// holds capacity is checked against the budget with its new limits.
    pub async fn respec(
        &self,
        id: &str,
        limits: &EnvironmentLimitsDto,
        image: &str,
        profile: SandboxPrivilegeProfile,
        allow_tun: bool,
        sandbox_record: &str,
    ) -> Result<SandboxResourceDto> {
        ensure!(
            !allow_tun || profile == SandboxPrivilegeProfile::Standard,
            "allowTun is only supported with the standard privilege profile"
        );
        let _operation = self.lock(id).await?;
        let record = self.record(id)?;
        ensure!(
            record.dto.state != SandboxResourceState::Deleted,
            "sandbox has been deleted"
        );
        let connection = self.environments.connection(&record.dto.connection_id)?;
        let (_, limits) = resolve_limits(None, Some(limits), &connection)?;
        validate_worker_image(image)?;
        if let Some(deployment) = &record.deployment {
            let mut next = deployment.clone();
            next.sandbox_record = sandbox_record.into();
            validate_deployment(&next)?;
        }
        self.environments.write(|store| {
            if store
                .sandboxes
                .get(id)
                .is_some_and(|record| record.resource_active)
            {
                ensure_budget(store, Some(id), Some(&limits), &store.sandbox_budget)?;
            }
            let record = sandbox_mut(store, id)?;
            if record.dto.limits != limits || record.dto.image != image {
                record.dto.size = None;
            }
            record.dto.limits = limits;
            record.dto.image = image.into();
            record.dto.profile = profile;
            record.dto.allow_tun = allow_tun;
            if let Some(deployment) = &mut record.deployment {
                deployment.sandbox_record = sandbox_record.into();
            }
            record.dto.updated_at = now();
            Ok(record.dto.clone())
        })
    }

    /// The escrowed secret, for the caller to release to the assignee only.
    pub fn enrollment_secret(&self, id: &str) -> Result<Option<String>> {
        Ok(self.record(id)?.enroll_secret)
    }

    /// Drop the escrowed secret and remove it from the Dokploy spec with
    /// `compose.update` only. The running container is not redeployed; its
    /// keeper has already removed the variable from its own environment.
    pub async fn mark_enrolled(&self, id: &str) -> Result<SandboxResourceDto> {
        let _operation = self.lock(id).await?;
        let record = self.record(id)?;
        ensure!(
            record.dto.state != SandboxResourceState::Deleted,
            "sandbox has been deleted"
        );
        if record.enroll_secret.is_none() {
            return Ok(record.dto);
        }
        self.environments.write(|store| {
            let record = sandbox_mut(store, id)?;
            record.enroll_secret = None;
            record.dto.enrollment_pending = false;
            record.dto.updated_at = now();
            Ok(())
        })?;
        let record = self.record(id)?;
        if let Some(compose_id) = &record.dto.compose_id {
            let connection = self.environments.connection(&record.dto.connection_id)?;
            let api = client(&connection)?;
            let result = api.update(compose_id, &render(&record)?, &NETWORK).await;
            if let Err(error) = result {
                // The secret is already gone here; the spec still carries it
                // until the next successful update. Say so instead of hiding it.
                bail!(
                    "{}; the enrolment secret remains in the Dokploy spec until the next start or rebuild",
                    redact_error(&error, &connection, &record)
                );
            }
        }
        self.get(id)
    }

    fn record(&self, id: &str) -> Result<SandboxResource> {
        self.environments.read(|store| {
            store
                .sandboxes
                .get(id)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("sandbox not found"))
        })
    }

    fn update<T>(&self, id: &str, f: impl FnOnce(&mut SandboxResource) -> Result<T>) -> Result<T> {
        self.environments.write(|store| f(sandbox_mut(store, id)?))
    }

    /// The operation lock of one sandbox, shared by every manager of this sidecar.
    async fn lock(&self, id: &str) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let lock = self
            .environments
            .sandbox_locks
            .lock()
            .map_err(|_| anyhow::anyhow!("sandbox lock table is unavailable"))?
            .entry(id.to_owned())
            .or_default()
            .clone();
        Ok(lock.lock_owned().await)
    }

    async fn lifecycle(&self, id: &str, operation: Operation) -> Result<SandboxResourceDto> {
        let _operation = self.lock(id).await?;
        let record = self.record(id)?;
        if record.dto.state == SandboxResourceState::Deleted {
            ensure!(
                matches!(operation, Operation::Delete),
                "sandbox has been deleted"
            );
            return Ok(record.dto);
        }
        let connection = self.environments.connection(&record.dto.connection_id)?;
        ensure!(
            connection.public.serves(ConnectionPurpose::Sandboxes),
            "this Dokploy connection is not configured for sandboxes"
        );
        // Validate input before any provider call.
        match &operation {
            Operation::Rebuild(Some(image)) => validate_worker_image(image)?,
            Operation::Reassign(input) => validate_deployment(&input.deployment)?,
            Operation::Token(token) => {
                let mut next = record
                    .deployment
                    .clone()
                    .context("sandbox deployment settings are unavailable")?;
                next.relay_agent_token = token.clone();
                validate_deployment(&next)?;
            }
            _ => {}
        }
        let api = client(&connection)?;
        let result = match operation {
            Operation::Start => self.start_inner(id, &api, &connection).await,
            Operation::Stop => self.stop_inner(id, &api, &connection, false).await,
            Operation::Rebuild(image) => {
                self.stop_inner(id, &api, &connection, true).await?;
                if let Some(image) = image {
                    self.update(id, |r| {
                        r.dto.image = image;
                        Ok(())
                    })?;
                }
                self.start_inner(id, &api, &connection).await
            }
            Operation::Reassign(input) => self.reassign_inner(id, &api, &connection, input).await,
            Operation::Token(token) => {
                // Only a sandbox that runs is redeployed: one in `error`
                // may have been stopped on purpose, so it waits for a start.
                let redeploy = matches!(
                    record.dto.state,
                    SandboxResourceState::Running | SandboxResourceState::Starting
                );
                self.update(id, |record| {
                    if let Some(deployment) = &mut record.deployment {
                        deployment.relay_agent_token = token;
                    }
                    record.dto.updated_at = now();
                    Ok(())
                })?;
                if redeploy {
                    self.start_inner(id, &api, &connection).await
                } else {
                    Ok(())
                }
            }
            Operation::Delete => self.delete_inner(id, &api, &connection).await,
        };
        let result = match result {
            Ok(()) => self.release_standalone_escrow(id, &api).await,
            error => error,
        };
        if let Err(error) = result {
            // Redact the secrets from before and after the operation.
            let message = redact(
                &redact_error(&error, &connection, &record),
                &connection,
                &self.record(id)?,
            );
            self.update(id, |record| {
                record.dto.state = SandboxResourceState::Error;
                record.dto.last_error = Some(message.clone());
                record.dto.updated_at = now();
                // Conservatively keep capacity reserved while the provider
                // side may still be running.
                record.resource_active |= record.dto.compose_id.is_some() || record.create_pending;
                Ok(())
            })?;
            bail!("{message}");
        }
        self.get(id)
    }

    /// A standalone sandbox binds its account on first boot, from the variables
    /// its container was created with. Once a deploy has succeeded the secret
    /// is dropped from the record and from the Dokploy spec; restarts and
    /// rebuilds keep the bound state volume and never need it again.
    async fn release_standalone_escrow(&self, id: &str, api: &DokployClient) -> Result<()> {
        let record = self.record(id)?;
        if record.dto.kind != SandboxKind::Standalone
            || record.enroll_secret.is_none()
            || record.dto.state != SandboxResourceState::Running
        {
            return Ok(());
        }
        self.update(id, |record| {
            record.enroll_secret = None;
            record.dto.enrollment_pending = false;
            Ok(())
        })?;
        // The sandbox runs; a failed spec update only leaves the secret in
        // Dokploy until the next start or rebuild, so it is not an error.
        if let Some(compose_id) = &record.dto.compose_id {
            let spec = render(&self.record(id)?)?;
            if api.update(compose_id, &spec, &NETWORK).await.is_err() {
                // Dokploy errors may echo the old spec; none of it is logged.
                tracing::warn!(
                    sandbox = id,
                    "the enrolment secret remains in the Dokploy spec until the next start or rebuild"
                );
            }
        }
        Ok(())
    }

    async fn start_inner(
        &self,
        id: &str,
        api: &DokployClient,
        connection: &ConnectionRecord,
    ) -> Result<()> {
        let record = self.record(id)?;
        // Check and reserve in one atomic write, so two sandboxes starting at
        // once cannot both fit the same remaining budget.
        self.environments.write(|store| {
            ensure_budget(
                store,
                Some(id),
                Some(&record.dto.limits),
                &store.sandbox_budget,
            )?;
            let record = sandbox_mut(store, id)?;
            record.dto.state = SandboxResourceState::Starting;
            record.dto.last_error = None;
            record.dto.updated_at = now();
            record.resource_active = true;
            Ok(())
        })?;
        let yaml = render(&record)?;
        let description = match record.dto.kind {
            SandboxKind::Org => ORG_DESCRIPTION,
            SandboxKind::Standalone => STANDALONE_DESCRIPTION,
        };
        let (compose_id, _) = match self.owned_compose(id, api, connection).await? {
            Some(owned) => owned,
            None => {
                self.update(id, |record| {
                    record.create_pending = true;
                    Ok(())
                })?;
                let created = api
                    .create(
                        &connection.public.dokploy_environment_id,
                        &record.app_name,
                        &yaml,
                        &CreateOptions {
                            description,
                            server_id: record.dto.server_id.as_deref(),
                        },
                    )
                    .await?;
                // Persist before querying detail. A lost response is recovered
                // by exact name through environment.one.
                self.update(id, |record| {
                    record.dto.compose_id = Some(created);
                    Ok(())
                })?;
                self.owned_compose(id, api, connection)
                    .await?
                    .context("Dokploy did not keep the created sandbox resource")?
            }
        };
        api.update(&compose_id, &yaml, &NETWORK).await?;
        self.update(id, |record| {
            record.deploy_pending = true;
            Ok(())
        })?;
        api.deploy(&compose_id).await?;
        wait_done(api, &compose_id, "deployment").await?;
        self.update(id, |record| {
            record.dto.state = SandboxResourceState::Running;
            record.deploy_pending = false;
            record.dto.updated_at = now();
            Ok(())
        })
    }

    /// Stop (`down == false`) or remove the containers (`down == true`).
    /// Volumes are never touched here.
    async fn stop_inner(
        &self,
        id: &str,
        api: &DokployClient,
        connection: &ConnectionRecord,
        down: bool,
    ) -> Result<()> {
        self.update(id, |record| {
            record.dto.state = SandboxResourceState::Stopping;
            record.dto.updated_at = now();
            Ok(())
        })?;
        if let Some((compose_id, app_name)) = self.owned_compose(id, api, connection).await? {
            api.clean_queues(&compose_id).await?;
            wait_idle(api, &compose_id).await?;
            // Re-apply the safe spec before the fixed command; the runner
            // supplies the Compose working directory.
            api.update(&compose_id, &render(&self.record(id)?)?, &NETWORK)
                .await?;
            api.stop_or_down(&compose_id, &app_name, down).await?;
            wait_done(api, &compose_id, if down { "down" } else { "stop" }).await?;
        }
        self.update(id, |record| {
            record.dto.state = SandboxResourceState::Stopped;
            record.deploy_pending = false;
            record.resource_active = false;
            record.dto.updated_at = now();
            Ok(())
        })
    }

    async fn reassign_inner(
        &self,
        id: &str,
        api: &DokployClient,
        connection: &ConnectionRecord,
        input: ReassignSandboxResourceRequest,
    ) -> Result<()> {
        self.stop_inner(id, api, connection, true).await?;
        let record = self.record(id)?;
        if let Some((compose_id, _)) = self.owned_compose(id, api, connection).await? {
            let mut volumes = vec![record.dto.volumes.state.as_str()];
            if !input.keep_work {
                volumes.push(record.dto.volumes.work.as_str());
            }
            api.remove_volumes(&compose_id, &volumes).await?;
            wait_done(api, &compose_id, "volume removal").await?;
        }
        // Only after the old state is gone does the new assignee's material
        // enter the record, so a failure cannot deploy it onto the old state.
        self.update(id, |record| {
            record.dto.account_key = input.deployment.account_key.clone();
            record.deployment = Some(input.deployment);
            record.enroll_secret = Some(new_secret());
            record.dto.enrollment_pending = true;
            Ok(())
        })?;
        self.start_inner(id, api, connection).await
    }

    async fn delete_inner(
        &self,
        id: &str,
        api: &DokployClient,
        connection: &ConnectionRecord,
    ) -> Result<()> {
        self.stop_inner(id, api, connection, true).await?;
        let record = self.record(id)?;
        if let Some((compose_id, _)) = self.owned_compose(id, api, connection).await? {
            api.remove_volumes(
                &compose_id,
                &[&record.dto.volumes.state, &record.dto.volumes.work],
            )
            .await?;
            wait_done(api, &compose_id, "volume removal").await?;
            api.delete(&compose_id, true).await?;
        }
        self.update(id, |record| {
            record.dto.state = SandboxResourceState::Deleted;
            record.dto.compose_id = None;
            record.dto.enrollment_pending = false;
            record.dto.last_error = None;
            record.dto.updated_at = now();
            record.dokploy_app_name = None;
            record.create_pending = false;
            record.deploy_pending = false;
            record.resource_active = false;
            record.deployment = None;
            record.standalone = None;
            record.enroll_secret = None;
            Ok(())
        })
    }

    /// The verified owned resource: the pinned identity, or the one found by
    /// exact deterministic name (adoption by another provisioner). Pins the
    /// identity and Dokploy's suffixed appName.
    async fn owned_compose(
        &self,
        id: &str,
        api: &DokployClient,
        connection: &ConnectionRecord,
    ) -> Result<Option<(String, String)>> {
        let record = self.record(id)?;
        let environment = &connection.public.dokploy_environment_id;
        let compose_id = match &record.dto.compose_id {
            Some(compose_id) => Some(compose_id.clone()),
            None => find_owned_compose(
                &api.environment(environment).await?,
                &record.app_name,
                environment,
            )?,
        };
        let detail = match &compose_id {
            Some(compose_id) => api.optional_compose(compose_id).await?,
            None => None,
        };
        let Some(detail) = detail else {
            ensure!(
                !record.create_pending,
                "Dokploy creation outcome is uncertain and no owned resource is visible; refusing to create a duplicate"
            );
            self.update(id, |record| {
                record.dto.compose_id = None;
                record.dokploy_app_name = None;
                Ok(())
            })?;
            return Ok(None);
        };
        let compose_id = compose_id.expect("detail implies an identity");
        let app_name = verify_owned_compose_on_server(
            &detail,
            &record.app_name,
            environment,
            record.dto.server_id.as_deref(),
            record.dokploy_app_name.as_deref(),
        )?;
        self.update(id, |record| {
            record.dto.compose_id = Some(compose_id.clone());
            record.dokploy_app_name = Some(app_name.clone());
            record.create_pending = false;
            Ok(())
        })?;
        Ok(Some((compose_id, app_name)))
    }
}

fn sandbox_mut<'a>(store: &'a mut Store, id: &str) -> Result<&'a mut SandboxResource> {
    store
        .sandboxes
        .get_mut(id)
        .ok_or_else(|| anyhow::anyhow!("sandbox not found"))
}

fn client(connection: &ConnectionRecord) -> Result<DokployClient> {
    DokployClient::new(
        &connection.public.base_url,
        &connection.api_key,
        "pockymoe-sandbox/1.0",
    )
}

fn render(record: &SandboxResource) -> Result<String> {
    let mut environment = record.sign_in_env.clone();
    match record.dto.kind {
        SandboxKind::Org => {
            let deployment = record
                .deployment
                .as_ref()
                .context("sandbox deployment settings are unavailable")?;
            environment.insert(
                "POCKYMOE_RELAY_SERVER_URL".into(),
                deployment.relay_server_url.clone(),
            );
            environment.insert(
                "POCKYMOE_RELAY_AGENT_TOKEN".into(),
                deployment.relay_agent_token.clone(),
            );
            environment.insert(
                "POCKYMOE_ACCOUNT_KEY".into(),
                deployment.account_key.clone(),
            );
            environment.insert(
                "POCKYMOE_SANDBOX_RECORD".into(),
                deployment.sandbox_record.clone(),
            );
            if let Some(origin) = &deployment.web_origin {
                environment.insert("POCKYMOE_WEB_ORIGIN".into(), origin.clone());
            }
            if let Some(secret) = &record.enroll_secret {
                environment.insert("POCKYMOE_ENROLL_SECRET".into(), secret.clone());
            }
        }
        SandboxKind::Standalone => {
            let standalone = record
                .standalone
                .as_ref()
                .context("standalone sandbox settings are unavailable")?;
            environment.insert("POCKYMOE_SANDBOX_MODE".into(), "standalone".into());
            if let Some(url) = &standalone.relay_server_url {
                environment.insert("POCKYMOE_RELAY_SERVER_URL".into(), url.clone());
            }
            if let Some(token) = &standalone.relay_agent_token {
                environment.insert("POCKYMOE_RELAY_AGENT_TOKEN".into(), token.clone());
            }
            if let Some(origin) = &standalone.web_origin {
                environment.insert("POCKYMOE_WEB_ORIGIN".into(), origin.clone());
            }
            if let Some(account_key) = &standalone.account_key {
                environment.insert("POCKYMOE_ACCOUNT_KEY".into(), account_key.clone());
            }
            if let Some(secret) = &record.enroll_secret {
                environment.insert("POCKYMOE_ENROLL_SECRET".into(), secret.clone());
            }
        }
    }
    compose::render(&compose::SandboxSpec {
        id: &record.dto.id,
        image: &record.dto.image,
        limits: &record.dto.limits,
        profile: record.dto.profile,
        allow_tun: record.dto.allow_tun,
        bind_mounts: &record.bind_mounts,
        environment,
    })
}

async fn wait_idle(api: &DokployClient, compose_id: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + DEPLOY_TIMEOUT;
    while !api.jobs_idle(compose_id).await? {
        ensure!(
            tokio::time::Instant::now() < deadline,
            "Dokploy deployment remains active; the sandbox is left as it is"
        );
        tokio::time::sleep(POLL).await;
    }
    Ok(())
}

/// Wait for the queue to drain and Dokploy to report the job's outcome.
async fn wait_done(api: &DokployClient, compose_id: &str, what: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + DEPLOY_TIMEOUT;
    loop {
        if api.jobs_idle(compose_id).await? {
            match api.compose(compose_id).await?["composeStatus"].as_str() {
                Some("done") => return Ok(()),
                Some("error") => {
                    bail!("Dokploy sandbox {what} failed; see the Dokploy deployment log")
                }
                _ => {}
            }
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "Dokploy sandbox {what} did not finish in time"
        );
        tokio::time::sleep(POLL).await;
    }
}

fn redact_error(
    error: &anyhow::Error,
    connection: &ConnectionRecord,
    record: &SandboxResource,
) -> String {
    redact(
        &public_error(error, &connection.api_key),
        connection,
        record,
    )
}

fn redact(message: &str, connection: &ConnectionRecord, record: &SandboxResource) -> String {
    let mut message = message.to_owned();
    let secrets = std::iter::once(connection.api_key.as_str())
        .chain(
            record
                .deployment
                .iter()
                .map(|d| d.relay_agent_token.as_str()),
        )
        .chain(
            record
                .standalone
                .iter()
                .filter_map(|s| s.relay_agent_token.as_deref()),
        )
        .chain(record.enroll_secret.as_deref());
    for secret in secrets {
        if !secret.is_empty() {
            message = message.replace(secret, "[redacted]");
        }
    }
    message
}

fn new_secret() -> String {
    let mut bytes = [0_u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    B64.encode(bytes)
}

fn new_standalone_id() -> String {
    let mut bytes = [0_u8; 8];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("sbx-{}", hex::encode(bytes))
}

/// Resource names are `pmsbx-<id>[-state|-work|-net]`; Dokploy's appName,
/// including its suffix, must stay within 63 characters.
pub(crate) fn valid_id(id: &str) -> bool {
    (1..=36).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

fn resolve_limits(
    size: Option<SandboxSize>,
    explicit: Option<&EnvironmentLimitsDto>,
    connection: &ConnectionRecord,
) -> Result<(Option<SandboxSize>, EnvironmentLimitsDto)> {
    ensure!(
        size.is_none() || explicit.is_none(),
        "choose a size or explicit limits, not both"
    );
    let (size, limits) = match explicit {
        Some(limits) => (None, limits.clone()),
        None => {
            let size = size.unwrap_or(SandboxSize::Small);
            (Some(size), size.limits())
        }
    };
    validate_limits(&limits)?;
    ensure!(
        limits.cpu <= connection.public.cpu_limit + 0.000001
            && limits.memory_bytes <= connection.public.memory_limit_bytes,
        "sandbox limits exceed the connection's CPU or memory cap"
    );
    Ok((size, limits))
}

fn resolve_standalone_limits(
    size: Option<SandboxSize>,
    partial: Option<&PartialEnvironmentLimitsDto>,
    connection: &ConnectionRecord,
) -> Result<(Option<SandboxSize>, EnvironmentLimitsDto)> {
    if let Some(partial) = partial {
        ensure!(
            partial.disk_bytes.is_none(),
            "Docker named volumes do not support enforceable hard disk quotas"
        );
    }
    let preset = size.unwrap_or(SandboxSize::Small);
    let base = preset.limits();
    let has_custom = partial.is_some_and(|p| {
        p.cpu.is_some() || p.memory_bytes.is_some() || p.pids.is_some() || p.nofile.is_some()
    });
    let mut limits = if let Some(p) = partial {
        EnvironmentLimitsDto {
            cpu: p
                .cpu
                .unwrap_or_else(|| base.cpu.min(connection.public.cpu_limit)),
            memory_bytes: p
                .memory_bytes
                .unwrap_or_else(|| base.memory_bytes.min(connection.public.memory_limit_bytes)),
            pids: p.pids.unwrap_or(base.pids),
            nofile: p.nofile.unwrap_or(base.nofile),
        }
    } else {
        // Preset sizes are capped to the connection's CPU/memory ceiling.
        EnvironmentLimitsDto {
            cpu: base.cpu.min(connection.public.cpu_limit),
            memory_bytes: base.memory_bytes.min(connection.public.memory_limit_bytes),
            pids: base.pids,
            nofile: base.nofile,
        }
    };
    // Avoid exceeding connection limits when custom values were explicitly entered.
    if has_custom {
        validate_limits(&limits)?;
        ensure!(
            limits.cpu <= connection.public.cpu_limit + 0.000001
                && limits.memory_bytes <= connection.public.memory_limit_bytes,
            "sandbox limits exceed the connection's CPU or memory cap"
        );
        return Ok((None, limits));
    }
    limits.cpu = limits.cpu.max(0.1);
    limits.memory_bytes = limits.memory_bytes.max(64 * 1024 * 1024);
    validate_limits(&limits)?;
    Ok((Some(preset), limits))
}

/// The same origin rules as `pockymoe container-run`: TLS, or plain HTTP to
/// loopback only, and no path, query or credentials.
fn validate_origin(value: &str, what: &str) -> Result<()> {
    let url = url::Url::parse(value).map_err(|_| anyhow::anyhow!("invalid {what}"))?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1"));
    ensure!(
        value.len() <= 2048
            && (matches!(url.scheme(), "https" | "wss")
                || (matches!(url.scheme(), "http" | "ws") && loopback))
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && matches!(url.path(), "" | "/"),
        "invalid {what}"
    );
    Ok(())
}

fn validate_token(value: &str, max: usize, what: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= max && value.bytes().all(|b| b.is_ascii_graphic()),
        "invalid {what}"
    );
    Ok(())
}

fn validate_deployment(input: &SandboxDeploymentInput) -> Result<()> {
    validate_origin(&input.relay_server_url, "relay server URL")?;
    if let Some(web) = &input.web_origin {
        ensure!(!web.starts_with("ws"), "invalid Web origin");
        validate_origin(web, "Web origin")?;
    }
    validate_token(&input.relay_agent_token, 4096, "relay device token")?;
    validate_token(&input.account_key, 1024, "account key")?;
    validate_token(&input.sandbox_record, 256 * 1024, "sandbox record")?;
    ensure!(
        input
            .sandbox_record
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "the sandbox record must be base64url"
    );
    Ok(())
}

fn validate_standalone_deployment(
    input: &CreateStandaloneSandboxRequest,
) -> Result<(StandaloneDeployment, Option<String>)> {
    if input.friend.is_some() {
        ensure!(
            input.relay_server_url.is_none()
                && input.relay_agent_token.is_none()
                && input.web_origin.is_none()
                && input.account_key.is_none()
                && input.enroll_secret.is_none(),
            "a sandbox offered to another account gets its Relay registration when they accept"
        );
        ensure!(
            !input.start,
            "a sandbox offered to another account starts when they accept"
        );
    }
    standalone_relay_fields(
        input.relay_server_url.as_deref(),
        input.relay_agent_token.as_deref(),
        input.web_origin.as_deref(),
        input.account_key.as_deref(),
        input.enroll_secret.as_deref(),
    )
}

fn standalone_relay_fields(
    relay_server_url: Option<&str>,
    relay_agent_token: Option<&str>,
    web_origin: Option<&str>,
    account_key: Option<&str>,
    enroll_secret: Option<&str>,
) -> Result<(StandaloneDeployment, Option<String>)> {
    let relay_url = relay_server_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let relay_token = relay_agent_token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let web_origin = web_origin
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let account_key = account_key
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let enroll_secret = enroll_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    if let Some(url) = &relay_url {
        validate_origin(url, "relay server URL")?;
    }
    if let Some(token) = &relay_token {
        ensure!(
            relay_url.is_some(),
            "relayServerUrl is required when relayAgentToken is provided"
        );
        validate_token(token, 4096, "relay device token")?;
    }
    if let Some(web) = &web_origin {
        ensure!(!web.starts_with("ws"), "invalid Web origin");
        validate_origin(web, "Web origin")?;
    }
    ensure!(
        account_key.is_some() == enroll_secret.is_some(),
        "provide both accountKey and enrollSecret together (or omit both)"
    );
    if let Some(key) = &account_key {
        ensure!(
            relay_token.is_some(),
            "relayAgentToken is required when binding a standalone sandbox to an account key"
        );
        validate_token(key, 1024, "account key")?;
    }
    if let Some(secret) = &enroll_secret {
        validate_token(secret, 1024, "enrollment secret")?;
    }
    Ok((
        StandaloneDeployment {
            relay_server_url: relay_url,
            relay_agent_token: relay_token,
            web_origin,
            account_key,
        },
        enroll_secret,
    ))
}

fn totals(store: &Store, exclude: Option<&str>) -> (f64, u64, u32) {
    store
        .sandboxes
        .values()
        .filter(|s| s.resource_active && Some(s.dto.id.as_str()) != exclude)
        .fold((0.0, 0, 0), |(cpu, memory, count), s| {
            (
                cpu + s.dto.limits.cpu,
                memory.saturating_add(s.dto.limits.memory_bytes),
                count + 1,
            )
        })
}

fn ensure_budget(
    store: &Store,
    exclude: Option<&str>,
    additional: Option<&EnvironmentLimitsDto>,
    budget: &SandboxBudgetDto,
) -> Result<()> {
    let (mut cpu, mut memory, mut count) = totals(store, exclude);
    if let Some(limits) = additional {
        cpu += limits.cpu;
        memory = memory.saturating_add(limits.memory_bytes);
        count += 1;
    }
    ensure!(
        count <= budget.max_running
            && cpu <= budget.max_cpu + 0.000001
            && memory <= budget.max_memory_bytes,
        "sandbox resource budget would be exceeded"
    );
    Ok(())
}

/// While a connection owns active sandboxes, its Dokploy endpoint, environment
/// and server cannot change, and it keeps the sandbox purpose.
pub(crate) fn ensure_connection_change_allowed(
    store: &Store,
    old: &EnvironmentConnectionDto,
    new: &EnvironmentConnectionDto,
) -> Result<()> {
    let in_use = store
        .sandboxes
        .values()
        .any(|s| s.dto.connection_id == old.id && s.dto.state != SandboxResourceState::Deleted);
    if in_use {
        ensure!(
            old.base_url == new.base_url
                && old.dokploy_environment_id == new.dokploy_environment_id
                && old.dokploy_server_id == new.dokploy_server_id,
            "the Dokploy endpoint, environment and server are immutable while the connection owns sandboxes"
        );
        ensure!(
            new.serves(ConnectionPurpose::Sandboxes),
            "the sandboxes purpose cannot be removed while the connection owns sandboxes"
        );
    }
    Ok(())
}

/// A Supervisor restart interrupts only an in-flight Dokploy deploy/stop call.
/// Running persistent sandboxes are NEVER interrupted, stopped, or rebuilt by
/// a host Supervisor restart!
pub(crate) fn recover_after_restart(sandboxes: &mut BTreeMap<String, SandboxResource>) {
    for record in sandboxes.values_mut() {
        if matches!(
            record.dto.state,
            SandboxResourceState::Starting | SandboxResourceState::Stopping
        ) {
            record.dto.state = SandboxResourceState::Error;
            record.dto.last_error = Some(
                "Supervisor restarted during a sandbox operation; start, stop or delete again to reconcile"
                    .into(),
            );
            record.dto.updated_at = now();
            record.resource_active = true;
        }
    }
}

impl EnvironmentManager {
    /// The sandbox provider sharing this sidecar.
    pub fn sandboxes(self: &Arc<Self>) -> SandboxManager {
        SandboxManager::new(self.clone())
    }
}

#[cfg(test)]
mod tests;
