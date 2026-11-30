//! Provider-level sandbox resources held by a provisioner device (#194).
//! Secrets occur only in input; responses never contain them. Org records,
//! delegation and access rules live elsewhere; this is the Dokploy side only.
use serde::{Deserialize, Serialize};

use crate::EnvironmentLimitsDto;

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

/// What the sandbox's Supervisor needs at boot. The provisioner keeps it in its
/// private sidecar so it can redeploy; responses never include it.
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
    pub deployment: SandboxDeploymentInput,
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
    pub state: SandboxResourceState,
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<SandboxSize>,
    pub limits: EnvironmentLimitsDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compose_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    pub volumes: SandboxVolumesDto,
    /// The assignee key the current state volume binds to.
    pub account_key: String,
    /// True while the provisioner holds an enrolment secret in escrow.
    pub enrollment_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Docker named volumes have no hard quota.
    pub disk_quota_supported: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// The provisioner's own budget, separate from environments' host reserves.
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
