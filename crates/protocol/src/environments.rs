//! Public execution-environment wire contract. Credentials occur only in input.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A proposal carries paths and policy only. No token, environment secret or
/// credential contents belong in this contract.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentAuthMode {
    #[default]
    ApiBroker,
    NativeFile,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentAuthentication {
    #[serde(default)]
    pub codex: EnvironmentAuthMode,
    #[serde(default)]
    pub claude: EnvironmentAuthMode,
    #[serde(default)]
    pub antigravity: EnvironmentAuthMode,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CredentialMountPurpose {
    #[default]
    Generic,
    Codex,
    Claude,
    Antigravity,
    Github,
    /// One owner-only SSH private key (`/credentials/ssh/id`) and the owner's
    /// `known_hosts` (`/credentials/ssh/known_hosts`), both read-only. The
    /// worker derives `GIT_SSH_COMMAND`; no environment pointer is accepted.
    Ssh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CredentialMountProposal {
    pub source: String,
    pub target: String,
    pub read_only: bool,
    #[serde(default)]
    pub purpose: CredentialMountPurpose,
    /// Non-secret configuration pointers, each equal to the target or a child.
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtraMountSpec {
    pub source: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SignInPickSpec {
    pub harness: String,
    /// `None` selects the harness's safe default (read-only where possible,
    /// writable only when the harness must write session files there).
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Only for `harness: "ssh"`: the private key under `~/.ssh` to mount.
    /// `None` selects the first usable `id_ed25519`, `id_ecdsa` or `id_rsa`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentSignInMountDto {
    pub harness: String,
    pub source: String,
    pub target: String,
    pub read_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PartialEnvironmentLimitsDto {
    #[serde(default)]
    pub cpu: Option<f64>,
    #[serde(default)]
    pub memory_bytes: Option<u64>,
    #[serde(default)]
    pub disk_bytes: Option<u64>,
    #[serde(default)]
    pub pids: Option<u32>,
    #[serde(default)]
    pub nofile: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposeEnvironmentRequest {
    #[serde(default)]
    pub connection_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub limits: Option<EnvironmentLimitsDto>,
    #[serde(default)]
    pub partial_limits: Option<PartialEnvironmentLimitsDto>,
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    #[serde(default)]
    pub sign_in_picks: Vec<SignInPickSpec>,
    #[serde(default)]
    pub egress_hosts: Vec<String>,
    #[serde(default)]
    pub authentication: EnvironmentAuthentication,
    #[serde(default)]
    pub credential_mounts: Vec<CredentialMountProposal>,
    /// An agent's handoff is context, never additional owner authorization.
    #[serde(default)]
    pub handoff: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentRequestSpec {
    pub connection: EnvironmentConnectionDto,
    pub thread_id: String,
    pub workspace_id: String,
    pub workspace_path: String,
    pub working_path: String,
    pub harness: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub name: String,
    pub limits: EnvironmentLimitsDto,
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    pub egress_hosts: Vec<String>,
    pub authentication: EnvironmentAuthentication,
    pub credential_mounts: Vec<CredentialMountProposal>,
    pub handoff: String,
    pub migration: String,
    pub credential_mount_kinds: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentRequestDto {
    pub id: String,
    pub thread_id: String,
    pub spec: EnvironmentRequestSpec,
    pub digest: String,
    pub state: String,
    pub environment_id: Option<String>,
    pub last_error: Option<String>,
    pub approved_at: Option<String>,
    pub continuation_queued: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentRequestDecision {
    pub digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentState {
    Creating,
    Stopped,
    Starting,
    Running,
    Stopping,
    Error,
    Destroyed,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentLimitsDto {
    pub cpu: f64,
    pub memory_bytes: u64,
    pub pids: u32,
    pub nofile: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentMountDto {
    /// Docker-daemon source, which may differ from the Supervisor path.
    pub source: String,
    /// The original Supervisor path, preserved inside the environment.
    pub target: String,
    pub read_only: bool,
}

fn default_created_by() -> String {
    "owner".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentDto {
    pub id: String,
    pub name: String,
    pub connection_id: String,
    pub provider: String,
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default = "default_created_by")]
    pub created_by: String,
    pub generation: u64,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_id: Option<String>,
    pub workspace_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    pub mounts: Vec<EnvironmentMountDto>,
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    #[serde(default)]
    pub sign_in_mounts: Vec<EnvironmentSignInMountDto>,
    pub limits: EnvironmentLimitsDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_limits: Option<EnvironmentLimitsDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub disk_quota_supported: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// What a Dokploy connection may be used for. Saved connections from before
/// purposes existed are environment connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionPurpose {
    Environments,
    Sandboxes,
}

pub fn default_connection_purposes() -> Vec<ConnectionPurpose> {
    vec![ConnectionPurpose::Environments]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentConnectionDto {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub configured: bool,
    pub dokploy_environment_id: String,
    pub image: String,
    pub storage_node: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker_host: Option<String>,
    pub allowed_roots: Vec<String>,
    #[serde(default)]
    pub allowed_egress_hosts: Vec<String>,
    pub cpu_limit: f64,
    pub memory_limit_bytes: u64,
    pub pids_limit: u32,
    pub nofile_limit: u32,
    #[serde(default = "default_connection_purposes")]
    pub purposes: Vec<ConnectionPurpose>,
    /// Dokploy remote server for sandboxes; absent means the Dokploy host.
    /// Environments always run on the Dokploy host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dokploy_server_id: Option<String>,
    /// Image repositories (without tag or digest) a sandbox provisioner may
    /// deploy besides `ghcr.io/dufangshi/pockymoe-sandbox`. Set by the device
    /// owner only (docs/sandboxes.md).
    #[serde(default)]
    pub sandbox_image_repositories: Vec<String>,
}

impl EnvironmentConnectionDto {
    pub fn serves(&self, purpose: ConnectionPurpose) -> bool {
        self.purposes.contains(&purpose)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateEnvironmentConnectionRequest {
    pub name: String,
    pub base_url: String,
    /// Write-only. Omission preserves an existing key; an empty key is rejected.
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
    pub dokploy_environment_id: String,
    pub image: String,
    pub storage_node: String,
    #[serde(default)]
    pub docker_host: Option<String>,
    pub allowed_roots: Vec<String>,
    #[serde(default)]
    pub allowed_egress_hosts: Vec<String>,
    pub cpu_limit: f64,
    pub memory_limit_bytes: u64,
    pub pids_limit: u32,
    pub nofile_limit: u32,
    /// Omission keeps the saved purposes (environments for a new connection).
    #[serde(default)]
    pub purposes: Option<Vec<ConnectionPurpose>>,
    /// Omission keeps the saved server; an empty string selects the Dokploy host.
    #[serde(default)]
    pub dokploy_server_id: Option<String>,
    /// Omission keeps the saved list.
    #[serde(default)]
    pub sandbox_image_repositories: Option<Vec<String>>,
}

impl std::fmt::Debug for UpdateEnvironmentConnectionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateEnvironmentConnectionRequest")
            .field("name", &self.name)
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentBudgetDto {
    pub max_running: u32,
    pub max_cpu: f64,
    pub max_memory_bytes: u64,
    pub reserved_cpu: f64,
    pub reserved_memory_bytes: u64,
}

impl Default for EnvironmentBudgetDto {
    fn default() -> Self {
        Self {
            max_running: 2,
            max_cpu: 4.0,
            max_memory_bytes: 4 * 1024 * 1024 * 1024,
            reserved_cpu: 1.0,
            reserved_memory_bytes: 512 * 1024 * 1024,
        }
    }
}

pub type UpdateEnvironmentBudgetRequest = EnvironmentBudgetDto;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentsDto {
    pub connections: Vec<EnvironmentConnectionDto>,
    pub environments: Vec<EnvironmentDto>,
    pub budget: EnvironmentBudgetDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestEnvironmentConnectionResponse {
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateEnvironmentRequest {
    #[serde(default)]
    pub connection_id: String,
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub limits: Option<PartialEnvironmentLimitsDto>,
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    #[serde(default)]
    pub sign_in_picks: Vec<SignInPickSpec>,
    #[serde(default)]
    pub egress_hosts: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DokployJobDto {
    pub state: String,
    pub action: String,
    pub command: String,
    pub logs: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DokployStatusDto {
    pub state: String,
    pub docker_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docker_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_driver: Option<String>,
    pub disk_quota_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_cpus: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_memory_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub supported_version_range: String,
    pub recommended_version: String,
    pub update_available: bool,
    pub detected_via: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_connection_id: Option<String>,
    pub default_image: String,
    pub default_image_pulled: bool,
    pub default_allowed_roots: Vec<String>,
    pub default_limits: EnvironmentLimitsDto,
    pub can_install: bool,
    pub install_command: String,
    pub can_update: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_command: Option<String>,
    pub pull_image_command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<DokployJobDto>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectDokployRequest {
    /// Write-only API key; never serialized or logged.
    #[serde(skip_serializing)]
    pub api_key: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub allowed_roots: Option<Vec<String>>,
    #[serde(default)]
    pub image: Option<String>,
}

impl std::fmt::Debug for ConnectDokployRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectDokployRequest")
            .field("base_url", &self.base_url)
            .field("name", &self.name)
            .field("api_key", &"[redacted]")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllowEnvironmentRootRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ValidateEnvironmentPathRequest {
    #[serde(default)]
    pub connection_id: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidateEnvironmentPathResponse {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_path: Option<String>,
    pub can_allow_root: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessSignInOptionDto {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub supported: bool,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    pub read_only_sufficient: bool,
    pub read_only_mode: bool,
    pub read_only_option_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_source_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_target_path: Option<String>,
    pub environment_variables: Vec<String>,
    pub egress_hosts: Vec<String>,
    pub in_default_image: bool,
    pub note_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// SSH options only: the private key this option mounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_path: Option<String>,
    /// SSH options only: `SHA256:…` fingerprint read from the `.pub` beside the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BindThreadEnvironmentRequest {
    pub environment_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEnvironmentDto {
    pub environment: Option<EnvironmentDto>,
    pub supported_harnesses: Vec<String>,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EnvironmentAction {
    Start,
    Stop,
    Rebuild,
    Destroy,
}

impl std::str::FromStr for EnvironmentAction {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "start" => Ok(Self::Start),
            "stop" => Ok(Self::Stop),
            "rebuild" => Ok(Self::Rebuild),
            "destroy" => Ok(Self::Destroy),
            _ => Err("unsupported environment action"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_key_is_write_only_and_debug_redacted() {
        let input: UpdateEnvironmentConnectionRequest = serde_json::from_value(serde_json::json!({
            "name":"test", "baseUrl":"http://127.0.0.1:3000", "apiKey":"fixture-secret",
            "dokployEnvironmentId":"test", "image":"fixture@sha256:abc", "storageNode":"local",
            "allowedRoots":["/project"], "cpuLimit":1, "memoryLimitBytes":536870912,
            "pidsLimit":256, "nofileLimit":1024
        }))
        .unwrap();
        assert!(!serde_json::to_string(&input)
            .unwrap()
            .contains("fixture-secret"));
        assert!(!format!("{input:?}").contains("fixture-secret"));
        assert_eq!(
            serde_json::to_value(EnvironmentState::Interrupted).unwrap(),
            "interrupted"
        );
    }
}
