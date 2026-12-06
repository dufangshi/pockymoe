//! Provider-level persistent sandbox resources held by a Dokploy host device.
//! Secrets occur only in input; responses never contain them. Org records,
//! delegation and access rules live in `crate::org`; this module holds the
//! Dokploy provider wire types shared by standalone and org sandboxes.
use serde::{Deserialize, Serialize};

use crate::{
    EnvironmentLimitsDto, EnvironmentSignInMountDto, ExtraMountSpec, PartialEnvironmentLimitsDto,
    SignInPickSpec,
};

/// Container privilege profile for persistent Dokploy sandboxes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxPrivilegeProfile {
    /// Default developer sandbox: non-root UID 1000, writable rootfs,
    /// unrestricted container-internal `sudo` (capabilities limited to what
    /// `sudo` and package installs need; never `privileged: true`).
    #[default]
    Standard,
    /// Hardened read-only sandbox: read-only rootfs, all capabilities dropped,
    /// and `no-new-privileges:true` (disables `/usr/bin/sudo` at the kernel
    /// boundary using the exact same image).
    Locked,
}

impl SandboxPrivilegeProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Locked => "locked",
        }
    }
}

impl std::str::FromStr for SandboxPrivilegeProfile {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "standard" => Ok(Self::Standard),
            "locked" => Ok(Self::Locked),
            _ => Err("unsupported sandbox privilege profile (expected standard or locked)"),
        }
    }
}

/// Whether a Dokploy sandbox is managed for an organization or directly by a
/// device owner without an organization.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxKind {
    #[default]
    Org,
    Standalone,
}

/// Size presets. The connection's `cpuLimit` and `memoryLimitBytes` cap them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxSize {
    Small,
    Medium,
    Large,
}

impl SandboxSize {
    pub const PIDS: u32 = 4096;
    pub const NOFILE: u32 = 65536;

    pub fn limits(self) -> EnvironmentLimitsDto {
        const GIB: u64 = 1024 * 1024 * 1024;
        let (cpu, memory_bytes) = match self {
            Self::Small => (2.0, 4 * GIB),
            Self::Medium => (4.0, 8 * GIB),
            Self::Large => (8.0, 16 * GIB),
        };
        EnvironmentLimitsDto {
            cpu,
            memory_bytes,
            pids: Self::PIDS,
            nofile: Self::NOFILE,
        }
    }
}

impl std::str::FromStr for SandboxSize {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "small" => Ok(Self::Small),
            "medium" => Ok(Self::Medium),
            "large" => Ok(Self::Large),
            _ => Err("unsupported sandbox size (expected small, medium, or large)"),
        }
    }
}

/// What an org sandbox's Supervisor needs at boot. The provisioner keeps it in
/// its private sidecar so it can redeploy; responses never include it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxDeploymentInput {
    pub relay_server_url: String,
    /// Write-only device token minted by the relay.
    pub relay_agent_token: String,
    #[serde(default)]
    pub web_origin: Option<String>,
    /// The assignee's account public key; the device binds to it at first boot.
    pub account_key: String,
    /// Base64url JSON of the admin-signed sandbox record.
    pub sandbox_record: String,
}

impl std::fmt::Debug for SandboxDeploymentInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SandboxDeploymentInput")
            .field("relay_server_url", &self.relay_server_url)
            .field("relay_agent_token", &"[redacted]")
            .field("account_key", &self.account_key)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSandboxResourceRequest {
    /// The org sandbox identity; resource names derive from it.
    pub sandbox_id: String,
    pub connection_id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Defaults to `small` when `limits` is absent.
    #[serde(default)]
    pub size: Option<SandboxSize>,
    /// Explicit limits instead of a preset.
    #[serde(default)]
    pub limits: Option<EnvironmentLimitsDto>,
    /// Defaults to the sandbox image of this runtime's version.
    #[serde(default)]
    pub image: Option<String>,
    /// Privilege profile (`standard` default with sudo, or `locked`).
    #[serde(default)]
    pub profile: SandboxPrivilegeProfile,
    /// Optional `/dev/net/tun` + `NET_ADMIN` (only valid with `standard`).
    #[serde(default)]
    pub allow_tun: bool,
    /// Optional provisioner-approved host directories inside `allowedRoots`.
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    /// Optional provisioner-approved host AI sign-in mounts.
    #[serde(default)]
    pub sign_in_picks: Vec<SignInPickSpec>,
    pub deployment: SandboxDeploymentInput,
}

/// Owner request to create a standalone persistent Dokploy sandbox (no Org required).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateStandaloneSandboxRequest {
    /// Optional Dokploy connection ID; defaults to the single/matching connection.
    #[serde(default)]
    pub connection_id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Preset size (`small` default when neither `size` nor `limits` is set).
    #[serde(default)]
    pub size: Option<SandboxSize>,
    /// Optional custom CPU/memory/pids/nofile overrides.
    #[serde(default)]
    pub limits: Option<PartialEnvironmentLimitsDto>,
    /// Defaults to the sandbox image of this runtime's version.
    #[serde(default)]
    pub image: Option<String>,
    /// Privilege profile (`standard` default with sudo, or `locked`).
    #[serde(default)]
    pub profile: SandboxPrivilegeProfile,
    /// Optional `/dev/net/tun` + `NET_ADMIN` (only valid with `standard`).
    #[serde(default)]
    pub allow_tun: bool,
    /// Optional host directories inside the connection's `allowedRoots`.
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    /// Optional host AI sign-in mounts discovered on this device.
    #[serde(default)]
    pub sign_in_picks: Vec<SignInPickSpec>,
    /// Optional Relay server URL for auto-connecting as a standalone device.
    #[serde(default)]
    pub relay_server_url: Option<String>,
    /// Optional write-only Relay device token (`rcd_...`).
    #[serde(default, skip_serializing)]
    pub relay_agent_token: Option<String>,
    /// Optional trusted Web origin for account key enrollment.
    #[serde(default)]
    pub web_origin: Option<String>,
    /// Optional account public key for strict binding on first boot.
    #[serde(default)]
    pub account_key: Option<String>,
    /// Optional write-only enrollment secret paired with `account_key`.
    #[serde(default, skip_serializing)]
    pub enroll_secret: Option<String>,
    /// Start immediately after creation.
    #[serde(default)]
    pub start: bool,
    /// Another account the sandbox will join once that person accepts in
    /// their Site Inbox. Excludes the Relay fields and `start`: the sandbox
    /// stays stopped until the friend's browser delivers its registration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friend: Option<SandboxFriendInput>,
}

/// The account a standalone sandbox is offered to, as the owner's browser
/// read it from the relay (`GET /relay/accounts/lookup`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxFriendInput {
    pub user_id: String,
    pub username: String,
    pub account_key_id: String,
    pub account_public_key: String,
}

/// Whether the friend an offer names has answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxFriendState {
    /// Stopped and unregistered until the friend accepts.
    Waiting,
    /// The friend's browser delivered its device token and enrolment.
    Accepted,
    /// The owner withdrew the offer; the sandbox is local only.
    Cancelled,
}

/// The friend a standalone sandbox was offered to (never secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxFriendDto {
    pub user_id: String,
    pub username: String,
    pub account_key_id: String,
    pub state: SandboxFriendState,
    /// The friend's Relay device, once accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub updated_at: i64,
}

/// Relay registration delivered to a standalone sandbox that has not been
/// deployed yet: the friend's device token and account-key enrolment.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StandaloneRelayInput {
    pub relay_server_url: String,
    #[serde(skip_serializing)]
    pub relay_agent_token: String,
    #[serde(default)]
    pub web_origin: Option<String>,
    pub account_key: String,
    #[serde(skip_serializing)]
    pub enroll_secret: String,
}

impl std::fmt::Debug for StandaloneRelayInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StandaloneRelayInput")
            .field("relay_server_url", &self.relay_server_url)
            .field("web_origin", &self.web_origin)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for CreateStandaloneSandboxRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateStandaloneSandboxRequest")
            .field("connection_id", &self.connection_id)
            .field("name", &self.name)
            .field("size", &self.size)
            .field("profile", &self.profile)
            .field("allow_tun", &self.allow_tun)
            .field(
                "relay_agent_token",
                &self.relay_agent_token.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "enroll_secret",
                &self.enroll_secret.as_ref().map(|_| "[redacted]"),
            )
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebuildSandboxResourceRequest {
    /// A newer image tag; omission keeps the current image.
    #[serde(default)]
    pub image: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReassignSandboxResourceRequest {
    /// The new assignee's token, key and record. The state volume is always new.
    pub deployment: SandboxDeploymentInput,
    /// Keep the repositories volume. Off by default ("Start fresh").
    #[serde(default)]
    pub keep_work: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxResourceState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Error,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxVolumesDto {
    /// Docker named volume mounted as `HOME` (`/pockymoe/state`).
    pub state: String,
    /// Docker named volume with the repositories (`/pockymoe/workspace`).
    pub work: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxResourceDto {
    pub id: String,
    pub name: String,
    pub connection_id: String,
    pub provider: String,
    #[serde(default)]
    pub kind: SandboxKind,
    pub state: SandboxResourceState,
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<SandboxSize>,
    pub limits: EnvironmentLimitsDto,
    #[serde(default)]
    pub profile: SandboxPrivilegeProfile,
    #[serde(default)]
    pub allow_tun: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    pub volumes: SandboxVolumesDto,
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    #[serde(default)]
    pub sign_in_mounts: Vec<EnvironmentSignInMountDto>,
    /// The account key the current state volume binds to (empty for unbound standalone).
    #[serde(default)]
    pub account_key: String,
    /// Whether Relay device credentials are configured for this sandbox.
    #[serde(default)]
    pub relay_configured: bool,
    /// True while the provisioner holds an enrolment secret in escrow.
    pub enrollment_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Docker named volumes have no hard quota.
    pub disk_quota_supported: bool,
    pub created_at: String,
    pub updated_at: String,
    /// The account this standalone sandbox was offered to; filled by the
    /// Supervisor from its database, never stored in the sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub friend: Option<SandboxFriendDto>,
}

/// Resource budget across Dokploy sandboxes hosted by this device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxBudgetDto {
    pub max_running: u32,
    pub max_cpu: f64,
    pub max_memory_bytes: u64,
}

impl Default for SandboxBudgetDto {
    fn default() -> Self {
        Self {
            max_running: 4,
            max_cpu: 16.0,
            max_memory_bytes: 32 * 1024 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxResourcesDto {
    pub sandboxes: Vec<SandboxResourceDto>,
    pub budget: SandboxBudgetDto,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_request_redacts_secrets_and_defaults_to_standard_profile() {
        let req: CreateStandaloneSandboxRequest = serde_json::from_value(serde_json::json!({
            "name": "dev-box",
            "relayServerUrl": "https://relay.example.test",
            "relayAgentToken": "rcd_secret_token",
            "enrollSecret": "enroll_secret_value"
        }))
        .unwrap();
        assert_eq!(req.profile, SandboxPrivilegeProfile::Standard);
        assert!(!req.allow_tun);
        let serialized = serde_json::to_string(&req).unwrap();
        assert!(!serialized.contains("rcd_secret_token"));
        assert!(!serialized.contains("enroll_secret_value"));
        let debug = format!("{req:?}");
        assert!(!debug.contains("rcd_secret_token"));
        assert!(!debug.contains("enroll_secret_value"));
    }
}
