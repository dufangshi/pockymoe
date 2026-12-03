//! Org and project trust records: the signed admin roster chain, device
//! attachments, membership certificates, owner approvals, org revocations,
//! project channels, provisioner delegations and sandbox records. Pure verification shared by the relay and devices; storage
//! and transport live elsewhere. Format and rules: `docs/orgs-and-projects.md`
//! and, for provisioners and sandboxes, `docs/sandboxes.md`.
//!
//! Conventions match the account-key records (`docs/account-key-trust.md`, wire
//! reference): `B64` is base64url without padding, times are milliseconds since
//! the epoch, signatures are ECDSA P-256 with SHA-256 as raw 64-byte `r||s`, public
//! keys are B64 SPKI DER and `accountKeyId = B64(SHA256(SPKI DER))`. A signing
//! input is a domain line followed by the fields joined with `\n`; every field is
//! refused if it holds a control character, so the join is unambiguous.
use std::fmt;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use p256::{
    ecdsa::{signature::Verifier, Signature, VerifyingKey},
    pkcs8::DecodePublicKey,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::access::EffectiveAccess;

pub const ROSTER_DOMAIN: &str = "pockymoe-org-roster-v1";
pub const ATTACHMENT_DOMAIN: &str = "pockymoe-project-attach-v1";
pub const MEMBERSHIP_DOMAIN: &str = "pockymoe-project-member-v1";
pub const APPROVAL_DOMAIN: &str = "pockymoe-project-approve-v1";
pub const REVOCATION_DOMAIN: &str = "pockymoe-org-revoke-v1";
pub const CHANNEL_DOMAIN: &str = "pockymoe-org-channel-v1";
pub const PROVISIONER_DOMAIN: &str = "pockymoe-org-provisioner-v1";
pub const SANDBOX_DOMAIN: &str = "pockymoe-org-sandbox-v1";
pub const ORG_DEVICE_DOMAIN: &str = "pockymoe-org-device-v1";
pub const ORG_DEVICE_POLICY_DOMAIN: &str = "pockymoe-org-device-policy-v1";

/// Admins in one roster revision.
pub const MAX_ADMINS: usize = 64;
/// Revisions in one org's roster chain.
pub const MAX_ROSTER_REVISIONS: u64 = 1024;
/// Serialized size of a roster revision (64 admins fit with room to spare).
pub const MAX_ROSTER_BYTES: usize = 64 * 1024;
/// Serialized size of every other org record.
pub const MAX_RECORD_BYTES: usize = 8 * 1024;
/// Serialized size of an org device policy record (lists projects, members and overrides).
pub const MAX_POLICY_BYTES: usize = 32 * 1024;
/// User IDs, labels, device and workspace IDs.
pub const MAX_TOKEN_BYTES: usize = 256;
/// Largest time and revision a JavaScript verifier represents exactly.
pub const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;
/// Project entries in one sandbox record (a full record stays under 8 KiB).
pub const MAX_SANDBOX_PROJECTS: usize = 16;
/// Project IDs in one org device policy record.
pub const MAX_POLICY_PROJECTS: usize = 64;
/// Member user IDs in one org device policy record.
pub const MAX_POLICY_MEMBERS: usize = 256;
/// Per-member overrides in one org device policy record.
pub const MAX_POLICY_OVERRIDES: usize = 128;
/// Revisions of one sandbox from the newest admin-signed one: the hand-offs
/// after it are capped by this.
pub const MAX_SANDBOX_HISTORY: usize = 64;
/// How far a signer's clock may run ahead of a verifier's, as on the relay and
/// devices.
pub const MAX_CLOCK_SKEW_MS: i64 = 5 * 60 * 1000;

// ---------------------------------------------------------------------------
// Errors

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrgError {
    /// The serialized record exceeds its size limit.
    TooLarge,
    /// The JSON does not parse into the record (unknown or missing fields too).
    Malformed(String),
    UnsupportedVersion,
    /// A field is outside its allowed shape or value set.
    InvalidField(&'static str),
    /// The signature does not verify under the expected key.
    BadSignature,
    /// The signer is not an admin of the roster revision that must authorize it.
    SignerNotAdmin,
    /// A roster revision is missing between the held head and the record.
    RosterGap,
    /// A roster revision does not chain to the previous one (`prevHash`).
    RosterBroken,
    /// Two different validly signed revisions with the same number.
    RosterFork {
        revision: u64,
    },
    /// The chain does not contain the pinned revision with the pinned hash.
    PinMismatch,
    /// The chain ends before the pinned revision (a rollback).
    RosterBelowPin,
    /// The org's final revision is `closed: true`.
    OrgClosed,
    /// A fork was seen: no roster extensions or new admin grants are accepted.
    OrgFrozen,
    /// The record names another org than the roster chain.
    OrgMismatch,
    /// A record names a roster revision this chain does not hold.
    RevisionNotInChain,
    TooManyRevisions,
    WrongDevice,
    WrongOwner,
    Expired,
    /// The device already serves projects of another org.
    OtherOrg,
    /// The attachment requires an owner approval that is missing or invalid.
    ApprovalRequired,
    /// The approval does not name this attachment and certificate.
    ApprovalMismatch,
    /// An org revocation ends the record.
    Revoked,
    /// A project messaging membership does not certify the attachment's owner
    /// for the attachment's project.
    MemberMismatch,
    /// Neither the same project nor a live channel lets one project reach the other.
    NoRoute,
    /// A sandbox revision names another org, sandbox or device than the held one.
    SandboxMismatch,
    /// A sandbox revision is lower than the held one.
    SandboxStale,
    /// A different sandbox record with a held revision that may not replace
    /// it. `hand_off_fork`: it is a validly signed second hand-off at that
    /// revision, so the holder freezes hand-offs until an admin signs a newer
    /// revision.
    SandboxConflict {
        hand_off_fork: bool,
    },
    /// Hand-offs are frozen after a hand-off fork.
    HandOffsFrozen,
    /// A revision the assignee signed is not the next one, or changes more
    /// than `assignee`.
    HandOff,
    /// More hand-offs since the newest admin-signed revision than
    /// `MAX_SANDBOX_HISTORY` allows.
    SandboxHistoryFull,
    /// A hand-off names an assignee who is not a current member.
    NotMember,
    /// A time is later than the verifier's clock plus `MAX_CLOCK_SKEW_MS`.
    FutureTime,
}

impl OrgError {
    /// Stable snake_case code for API errors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::TooLarge => "org_record_too_large",
            Self::Malformed(_) => "org_record_malformed",
            Self::UnsupportedVersion => "org_record_version",
            Self::InvalidField(_) => "org_record_invalid",
            Self::BadSignature => "org_bad_signature",
            Self::SignerNotAdmin => "org_signer_not_admin",
            Self::RosterGap => "roster_gap",
            Self::RosterBroken => "roster_broken",
            Self::RosterFork { .. } => "org_fork",
            Self::PinMismatch => "roster_pin_mismatch",
            Self::RosterBelowPin => "roster_below_pin",
            Self::OrgClosed => "org_closed",
            Self::OrgFrozen => "org_frozen",
            Self::OrgMismatch => "org_mismatch",
            Self::RevisionNotInChain => "roster_revision_unknown",
            Self::TooManyRevisions => "roster_too_long",
            Self::WrongDevice => "attachment_wrong_device",
            Self::WrongOwner => "attachment_wrong_owner",
            Self::Expired => "attachment_expired",
            Self::OtherOrg => "device_in_other_org",
            Self::ApprovalRequired => "owner_approval_required",
            Self::ApprovalMismatch => "owner_approval_mismatch",
            Self::Revoked => "org_revoked",
            Self::MemberMismatch => "project_peer_member_mismatch",
            Self::NoRoute => "project_peer_no_channel",
            Self::SandboxMismatch => "sandbox_record_mismatch",
            Self::SandboxStale => "sandbox_record_stale",
            Self::SandboxConflict { .. } => "sandbox_record_conflict",
            Self::HandOffsFrozen => "sandbox_handoffs_frozen",
            Self::HandOff => "sandbox_handoff_invalid",
            Self::SandboxHistoryFull => "sandbox_history_full",
            Self::NotMember => "sandbox_assignee_not_member",
            Self::FutureTime => "org_record_future",
        }
    }
}

impl fmt::Display for OrgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(detail) => write!(f, "{}: {detail}", self.code()),
            Self::InvalidField(field) => write!(f, "{}: {field}", self.code()),
            Self::RosterFork { revision } => write!(f, "{} at revision {revision}", self.code()),
            _ => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for OrgError {}

pub type OrgResult<T> = Result<T, OrgError>;

// ---------------------------------------------------------------------------
// Value sets

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadAccess {
    Read,
    Control,
}

impl ThreadAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Control => "control",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceAccess {
    None,
    Read,
    Write,
}

impl WorkspaceAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectRole {
    Viewer,
    Contributor,
}

impl ProjectRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Contributor => "contributor",
        }
    }
    /// What the role alone allows (design table §2.2).
    pub fn access(self) -> Ceiling {
        match self {
            Self::Viewer => Ceiling {
                thread_access: ThreadAccess::Read,
                workspace_access: WorkspaceAccess::Read,
                can_create_threads: false,
            },
            Self::Contributor => Ceiling {
                thread_access: ThreadAccess::Control,
                workspace_access: WorkspaceAccess::Write,
                can_create_threads: true,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentScope {
    Device,
    Workspace,
}

impl AttachmentScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Workspace => "workspace",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RevocationKind {
    Membership,
    Attachment,
    Project,
    Channel,
    Sandbox,
    Provisioner,
    #[serde(rename = "orgDevice")]
    OrgDevice,
}

impl RevocationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Membership => "membership",
            Self::Attachment => "attachment",
            Self::Project => "project",
            Self::Channel => "channel",
            Self::Sandbox => "sandbox",
            Self::Provisioner => "provisioner",
            Self::OrgDevice => "orgDevice",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrgDeviceVisibility {
    #[serde(rename = "allMembers")]
    AllMembers,
    #[serde(rename = "projects")]
    Projects,
    #[serde(rename = "members")]
    Members,
}

impl OrgDeviceVisibility {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllMembers => "allMembers",
            Self::Projects => "projects",
            Self::Members => "members",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelDirection {
    #[serde(rename = "both")]
    Both,
    #[serde(rename = "aToB")]
    AToB,
}

impl ChannelDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::AToB => "aToB",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxPreset {
    Small,
    Medium,
    Large,
}

impl SandboxPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }
}

// ---------------------------------------------------------------------------
// Records

/// An account named by a record: an admin in a roster or a project member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgAccount {
    pub user_id: String,
    pub label: String,
    pub account_key_id: String,
    pub account_public_key: String,
}

/// A pinned account key (the device owner's), as `PinnedAccount` on devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountKey {
    pub account_key_id: String,
    pub account_public_key: String,
}

/// One revision of an org's admin roster. Revision 1 is the genesis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Roster {
    pub version: u32,
    pub org_id: String,
    pub revision: u64,
    pub prev_hash: Option<String>,
    /// Sorted by `accountKeyId`, no duplicates.
    pub admins: Vec<OrgAccount>,
    pub closed: bool,
    pub created_at: i64,
    pub signer_account_key_id: String,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RosterPin {
    pub revision: u64,
    pub roster_hash: String,
}

/// The owner's limit for what project members get on an attachment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ceiling {
    pub thread_access: ThreadAccess,
    pub workspace_access: WorkspaceAccess,
    pub can_create_threads: bool,
}

/// "This device (or this workspace) is in project P of org O, up to this
/// ceiling", signed by the device owner's account key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Attachment {
    pub version: u32,
    /// B64 of 16 random bytes.
    pub attachment_id: String,
    pub device_id: String,
    pub owner_account_key_id: String,
    pub org_id: String,
    pub project_id: String,
    pub roster_pin: RosterPin,
    pub scope: AttachmentScope,
    pub workspace_id: Option<String>,
    pub ceiling: Ceiling,
    /// "New members need my approval": each membership needs an `OwnerApproval`.
    pub require_approval: bool,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub signature: String,
}

/// "This account is a viewer or contributor of project P", signed by an admin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MembershipCertificate {
    pub version: u32,
    pub org_id: String,
    pub project_id: String,
    pub member: OrgAccount,
    pub role: ProjectRole,
    pub issued_at: i64,
    /// The roster revision the signing admin's browser held.
    pub roster_revision: u64,
    pub signer_account_key_id: String,
    pub signature: String,
}

/// The device owner's countersignature of one membership certificate for an
/// attachment with `requireApproval`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OwnerApproval {
    pub version: u32,
    pub attachment_id: String,
    pub org_id: String,
    pub project_id: String,
    pub member_account_key_id: String,
    /// `membership_hash` of the approved certificate.
    pub certificate_hash: String,
    pub approved_at: i64,
    pub owner_account_key_id: String,
    pub signature: String,
}

/// An admin-signed statement that only narrows access.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgRevocation {
    pub version: u32,
    pub org_id: String,
    pub kind: RevocationKind,
    /// membership: `{projectId}/{accountKeyId}`; attachment: `attachmentId`;
    /// project: `projectId`; channel: `channelId`; sandbox:
    /// `{sandboxId}/{revision}`; provisioner: `provisioner_hash`.
    pub subject_id: String,
    /// A membership revocation ends the certificates issued before this time.
    pub revoked_at: i64,
    pub roster_revision: u64,
    pub signer_account_key_id: String,
    pub signature: String,
}

/// An admin-opened link between two projects of the same org (#195).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectChannel {
    pub version: u32,
    pub channel_id: String,
    pub org_id: String,
    pub project_a: String,
    pub project_b: String,
    pub direction: ChannelDirection,
    pub created_at: i64,
    pub roster_revision: u64,
    pub signer_account_key_id: String,
    pub signature: String,
}

/// "Device P provisions sandboxes for org O", signed by P's owner, an admin.
/// Admins of O and assignees of O's sandbox records may then send P lifecycle
/// requests; P authorizes each one itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProvisionerDelegation {
    pub version: u32,
    pub org_id: String,
    pub device_id: String,
    pub owner_account_key_id: String,
    pub roster_pin: RosterPin,
    /// The owner's name for the Dokploy connection, shown to admins.
    pub connection_label: String,
    pub created_at: i64,
    pub signature: String,
}

/// One project a sandbox is attached to by the org: an org-managed,
/// whole-device attachment. `attachmentId` lets the existing `attachment`
/// revocations and owner approvals name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxProject {
    pub attachment_id: String,
    pub project_id: String,
    pub ceiling: Ceiling,
    pub require_approval: bool,
}

/// The container a provisioner deploys: a size preset, its mandatory limits
/// (as `EnvironmentLimitsDto`, with CPU in thousandths so the signed value is
/// an integer), the image reference, and optional privilege profile / TUN flag
/// (omitted in legacy v1 records; when present, both `profile` and `allowTun`
/// are signed into the record).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxSpec {
    pub preset: SandboxPreset,
    pub cpu_millis: u32,
    pub memory_bytes: u64,
    pub pids: u32,
    pub nofile: u32,
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<crate::SandboxPrivilegeProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_tun: Option<bool>,
}

impl SandboxSpec {
    /// Effective container privilege profile (`standard` by default).
    pub fn effective_profile(&self) -> crate::SandboxPrivilegeProfile {
        self.profile
            .unwrap_or(crate::SandboxPrivilegeProfile::Standard)
    }

    /// Effective `/dev/net/tun` flag (`false` by default).
    pub fn effective_allow_tun(&self) -> bool {
        self.allow_tun.unwrap_or(false)
    }
}

/// One revision of an org-owned sandbox device: who it is assigned to, the
/// projects the org attaches it to and what the provisioner deploys. Signed by
/// an admin, or by the previous revision's assignee for a hand-off that
/// changes only `assignee`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxRecord {
    pub version: u32,
    pub org_id: String,
    /// B64 of 16 random bytes; stable across reassignment and rebuilds.
    pub sandbox_id: String,
    pub device_id: String,
    /// `null` with `spec: null` for a sandbox nobody provisions (`manual`).
    #[serde(deserialize_with = "present")]
    pub provisioner_device_id: Option<String>,
    pub revision: u64,
    /// `sandbox_record_hash` of the previous revision; `null` for revision 1.
    #[serde(deserialize_with = "present")]
    pub prev_hash: Option<String>,
    pub roster_pin: RosterPin,
    pub assignee: OrgAccount,
    pub projects: Vec<SandboxProject>,
    #[serde(deserialize_with = "present")]
    pub spec: Option<SandboxSpec>,
    /// Whether a reassignment to this revision's assignee keeps the
    /// repositories volume; `false` starts it fresh. A hand-off may change it.
    pub keep_workspace: bool,
    pub issued_at: i64,
    pub signer_account_key_id: String,
    pub signature: String,
}

/// Access ceiling or policy grant for an org-level device. Unlike project
/// attachments, org devices can explicitly authorize terminal/shell access when
/// both the device owner's ceiling AND the org admin's policy set `allowTerminal: true`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgDeviceAccess {
    pub thread_access: ThreadAccess,
    pub workspace_access: WorkspaceAccess,
    pub can_create_threads: bool,
    pub allow_terminal: bool,
}

/// "This device (or this workspace) serves org O directly, up to this ceiling",
/// signed by the device owner's account key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgDeviceRecord {
    pub version: u32,
    /// B64 of 16 random bytes (same shape as `attachmentId`).
    pub org_device_id: String,
    pub device_id: String,
    pub owner_account_key_id: String,
    pub org_id: String,
    pub roster_pin: RosterPin,
    pub scope: AttachmentScope,
    #[serde(deserialize_with = "present")]
    pub workspace_id: Option<String>,
    pub ceiling: OrgDeviceAccess,
    pub created_at: i64,
    #[serde(deserialize_with = "present")]
    pub expires_at: Option<i64>,
    pub signature: String,
}

/// Per-member access override (or explicit deny) inside an `OrgDevicePolicyRecord`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgDeviceMemberOverride {
    pub user_id: String,
    pub deny: bool,
    #[serde(default)]
    pub thread_access: Option<ThreadAccess>,
    #[serde(default)]
    pub workspace_access: Option<WorkspaceAccess>,
    #[serde(default)]
    pub can_create_threads: Option<bool>,
    #[serde(default)]
    pub allow_terminal: Option<bool>,
}

/// Admin-signed visibility and permission policy for an org-level device.
/// Effective permissions are always clamped to the owner's `OrgDeviceRecord.ceiling`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrgDevicePolicyRecord {
    pub version: u32,
    pub org_id: String,
    pub org_device_id: String,
    pub visibility: OrgDeviceVisibility,
    /// Canonical ascending unique project UUIDs (used when `visibility == Projects`).
    pub project_ids: Vec<String>,
    /// Canonical ascending unique user IDs (used when `visibility == Members`).
    pub member_user_ids: Vec<String>,
    pub default_access: OrgDeviceAccess,
    /// Canonical ascending unique by `userId`.
    pub overrides: Vec<OrgDeviceMemberOverride>,
    pub issued_at: i64,
    pub roster_revision: u64,
    pub signer_account_key_id: String,
    pub signature: String,
}

/// An optional field that must still be present (as `null`), so Rust and the
/// browser refuse the same JSON.
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

/// Size limit per record type, for `parse`.
pub trait OrgRecord: DeserializeOwned {
    const MAX_BYTES: usize;
}
impl OrgRecord for Roster {
    const MAX_BYTES: usize = MAX_ROSTER_BYTES;
}
impl OrgRecord for Attachment {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for MembershipCertificate {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for OwnerApproval {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for OrgRevocation {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for ProjectChannel {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for ProvisionerDelegation {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for SandboxRecord {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for OrgDeviceRecord {
    const MAX_BYTES: usize = MAX_RECORD_BYTES;
}
impl OrgRecord for OrgDevicePolicyRecord {
    const MAX_BYTES: usize = MAX_POLICY_BYTES;
}

/// Parse a record from JSON, refusing oversized input before decoding.
/// Structure and signatures are checked by the `verify_*` functions.
pub fn parse<T: OrgRecord>(json: &str) -> OrgResult<T> {
    if json.len() > T::MAX_BYTES {
        return Err(OrgError::TooLarge);
    }
    serde_json::from_str(json).map_err(|e| OrgError::Malformed(e.to_string()))
}

// ---------------------------------------------------------------------------
// Signing inputs

fn opt<T: fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_string(), |v| v.to_string())
}

/// `{count}` then four lines per admin in `accountKeyId` order.
pub fn roster_signing_input(r: &Roster) -> String {
    let mut out = format!(
        "{ROSTER_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        r.org_id,
        r.revision,
        opt(r.prev_hash.as_deref()),
        r.closed,
        r.created_at,
        r.signer_account_key_id,
        r.admins.len()
    );
    for a in &r.admins {
        out.push_str(&format!(
            "\n{}\n{}\n{}\n{}",
            a.account_key_id, a.account_public_key, a.user_id, a.label
        ));
    }
    out
}

pub fn attachment_signing_input(a: &Attachment) -> String {
    format!(
        "{ATTACHMENT_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        a.attachment_id,
        a.device_id,
        a.owner_account_key_id,
        a.org_id,
        a.project_id,
        a.roster_pin.revision,
        a.roster_pin.roster_hash,
        a.scope.as_str(),
        opt(a.workspace_id.as_deref()),
        a.ceiling.thread_access.as_str(),
        a.ceiling.workspace_access.as_str(),
        a.ceiling.can_create_threads,
        a.require_approval,
        a.created_at,
        opt(a.expires_at),
    )
}

pub fn membership_signing_input(c: &MembershipCertificate) -> String {
    format!(
        "{MEMBERSHIP_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        c.org_id,
        c.project_id,
        c.member.user_id,
        c.member.label,
        c.member.account_key_id,
        c.member.account_public_key,
        c.role.as_str(),
        c.issued_at,
        c.roster_revision,
        c.signer_account_key_id,
    )
}

pub fn approval_signing_input(a: &OwnerApproval) -> String {
    format!(
        "{APPROVAL_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        a.owner_account_key_id,
        a.attachment_id,
        a.org_id,
        a.project_id,
        a.member_account_key_id,
        a.certificate_hash,
        a.approved_at,
    )
}

pub fn revocation_signing_input(r: &OrgRevocation) -> String {
    format!(
        "{REVOCATION_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}",
        r.org_id,
        r.kind.as_str(),
        r.subject_id,
        r.revoked_at,
        r.roster_revision,
        r.signer_account_key_id,
    )
}

pub fn channel_signing_input(c: &ProjectChannel) -> String {
    format!(
        "{CHANNEL_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        c.channel_id,
        c.org_id,
        c.project_a,
        c.project_b,
        c.direction.as_str(),
        c.created_at,
        c.roster_revision,
        c.signer_account_key_id,
    )
}

pub fn provisioner_signing_input(d: &ProvisionerDelegation) -> String {
    format!(
        "{PROVISIONER_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        d.org_id,
        d.device_id,
        d.owner_account_key_id,
        d.roster_pin.revision,
        d.roster_pin.roster_hash,
        d.connection_label,
        d.created_at,
    )
}

/// `{projectCount}` then six lines per project in record order, then the spec
/// as six lines or `-`.
pub fn sandbox_signing_input(r: &SandboxRecord) -> String {
    let mut out = format!(
        "{SANDBOX_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        r.org_id,
        r.sandbox_id,
        r.device_id,
        opt(r.provisioner_device_id.as_deref()),
        r.revision,
        opt(r.prev_hash.as_deref()),
        r.roster_pin.revision,
        r.roster_pin.roster_hash,
        r.assignee.user_id,
        r.assignee.label,
        r.assignee.account_key_id,
        r.assignee.account_public_key,
        r.projects.len(),
    );
    for p in &r.projects {
        out.push_str(&format!(
            "\n{}\n{}\n{}\n{}\n{}\n{}",
            p.attachment_id,
            p.project_id,
            p.ceiling.thread_access.as_str(),
            p.ceiling.workspace_access.as_str(),
            p.ceiling.can_create_threads,
            p.require_approval,
        ));
    }
    match &r.spec {
        None => out.push_str("\n-"),
        Some(s) => {
            out.push_str(&format!(
                "\n{}\n{}\n{}\n{}\n{}\n{}",
                s.preset.as_str(),
                s.cpu_millis,
                s.memory_bytes,
                s.pids,
                s.nofile,
                s.image,
            ));
            if let (Some(profile), Some(allow_tun)) = (s.profile, s.allow_tun) {
                out.push_str(&format!("\n{}\n{}", profile.as_str(), allow_tun));
            }
        }
    }
    out.push_str(&format!(
        "\n{}\n{}\n{}",
        r.keep_workspace, r.issued_at, r.signer_account_key_id
    ));
    out
}

pub fn org_device_signing_input(d: &OrgDeviceRecord) -> String {
    format!(
        "{ORG_DEVICE_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        d.org_device_id,
        d.device_id,
        d.owner_account_key_id,
        d.org_id,
        d.roster_pin.revision,
        d.roster_pin.roster_hash,
        d.scope.as_str(),
        opt(d.workspace_id.as_deref()),
        d.ceiling.thread_access.as_str(),
        d.ceiling.workspace_access.as_str(),
        d.ceiling.can_create_threads,
        d.ceiling.allow_terminal,
        d.created_at,
        opt(d.expires_at),
    )
}

pub fn org_device_policy_signing_input(p: &OrgDevicePolicyRecord) -> String {
    let mut out = format!(
        "{ORG_DEVICE_POLICY_DOMAIN}\n{}\n{}\n{}\n{}",
        p.org_id,
        p.org_device_id,
        p.visibility.as_str(),
        p.project_ids.len(),
    );
    for pid in &p.project_ids {
        out.push('\n');
        out.push_str(pid);
    }
    out.push_str(&format!("\n{}", p.member_user_ids.len()));
    for uid in &p.member_user_ids {
        out.push('\n');
        out.push_str(uid);
    }
    out.push_str(&format!(
        "\n{}\n{}\n{}\n{}\n{}",
        p.default_access.thread_access.as_str(),
        p.default_access.workspace_access.as_str(),
        p.default_access.can_create_threads,
        p.default_access.allow_terminal,
        p.overrides.len(),
    ));
    for o in &p.overrides {
        out.push_str(&format!(
            "\n{}\n{}\n{}\n{}\n{}\n{}",
            o.user_id,
            o.deny,
            opt(o.thread_access.map(ThreadAccess::as_str)),
            opt(o.workspace_access.map(WorkspaceAccess::as_str)),
            opt(o.can_create_threads),
            opt(o.allow_terminal),
        ));
    }
    out.push_str(&format!(
        "\n{}\n{}\n{}",
        p.issued_at, p.roster_revision, p.signer_account_key_id
    ));
    out
}

pub fn org_device_policy_hash(p: &OrgDevicePolicyRecord) -> String {
    sha256_b64(&org_device_policy_signing_input(p))
}

pub fn sha256_b64(input: &str) -> String {
    B64.encode(Sha256::digest(input.as_bytes()))
}

/// `B64(SHA256(roster signing input))`; the signature is not hashed, so the same
/// content is the same revision whoever re-signs it.
pub fn roster_hash(r: &Roster) -> String {
    sha256_b64(&roster_signing_input(r))
}

/// `B64(SHA256(membership signing input))`, which an `OwnerApproval` names.
pub fn membership_hash(c: &MembershipCertificate) -> String {
    sha256_b64(&membership_signing_input(c))
}

/// `B64(SHA256(sandbox signing input))`: two records with the same revision
/// are the same record exactly when their hashes match. The next revision
/// names it in `prevHash`.
pub fn sandbox_record_hash(r: &SandboxRecord) -> String {
    sha256_b64(&sandbox_signing_input(r))
}

/// `B64(SHA256(provisioner signing input))`, the subject of a `provisioner`
/// revocation.
pub fn provisioner_hash(d: &ProvisionerDelegation) -> String {
    sha256_b64(&provisioner_signing_input(d))
}

/// The subject of a `sandbox` revocation: the sandbox and the revision the
/// signer held.
pub fn sandbox_subject(sandbox_id: &str, revision: u64) -> String {
    format!("{sandbox_id}/{revision}")
}

pub fn membership_subject(project_id: &str, account_key_id: &str) -> String {
    format!("{project_id}/{account_key_id}")
}

// ---------------------------------------------------------------------------
// Field checks

fn field(ok: bool, name: &'static str) -> OrgResult<()> {
    if ok {
        Ok(())
    } else {
        Err(OrgError::InvalidField(name))
    }
}

fn version(v: u32) -> OrgResult<()> {
    if v == 1 {
        Ok(())
    } else {
        Err(OrgError::UnsupportedVersion)
    }
}

/// Canonical lowercase UUID v4, like relay org and project IDs.
pub fn valid_uuid(id: &str) -> bool {
    uuid::Uuid::parse_str(id)
        .is_ok_and(|uuid| uuid.get_version_num() == 4 && uuid.to_string() == id)
}

/// Non-empty, bounded, no control characters, not the `-` absent marker.
fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_TOKEN_BYTES
        && value != "-"
        && !value.chars().any(char::is_control)
}

/// Canonical B64 of exactly `len` bytes.
fn valid_b64(value: &str, len: usize) -> bool {
    B64.decode(value)
        .is_ok_and(|bytes| bytes.len() == len && B64.encode(&bytes) == value)
}

fn valid_time(t: i64) -> bool {
    (0..=MAX_SAFE_INTEGER).contains(&t)
}

fn valid_revision(r: u64) -> bool {
    (1..=MAX_ROSTER_REVISIONS).contains(&r)
}

/// `accountKeyId` of a canonical B64 SPKI DER P-256 public key.
pub fn account_key_id(public_key: &str) -> OrgResult<String> {
    let der = B64
        .decode(public_key)
        .map_err(|_| OrgError::InvalidField("accountPublicKey"))?;
    if B64.encode(&der) != public_key || VerifyingKey::from_public_key_der(&der).is_err() {
        return Err(OrgError::InvalidField("accountPublicKey"));
    }
    Ok(B64.encode(Sha256::digest(&der)))
}

fn check_account(a: &OrgAccount) -> OrgResult<()> {
    field(valid_token(&a.user_id), "userId")?;
    field(valid_token(&a.label), "label")?;
    field(
        account_key_id(&a.account_public_key)? == a.account_key_id,
        "accountKeyId",
    )
}

fn check_key(k: &AccountKey) -> OrgResult<()> {
    field(
        account_key_id(&k.account_public_key)? == k.account_key_id,
        "accountKeyId",
    )
}

fn verify_signature(public_key: &str, input: &str, signature: &str) -> OrgResult<()> {
    field(valid_b64(signature, 64), "signature")?;
    let der = B64
        .decode(public_key)
        .map_err(|_| OrgError::InvalidField("accountPublicKey"))?;
    let key = VerifyingKey::from_public_key_der(&der)
        .map_err(|_| OrgError::InvalidField("accountPublicKey"))?;
    let signature = Signature::from_slice(&B64.decode(signature).unwrap_or_default())
        .map_err(|_| OrgError::BadSignature)?;
    key.verify(input.as_bytes(), &signature)
        .map_err(|_| OrgError::BadSignature)
}

// ---------------------------------------------------------------------------
// Roster chain

fn check_roster_shape(r: &Roster) -> OrgResult<()> {
    version(r.version)?;
    field(valid_uuid(&r.org_id), "orgId")?;
    field(valid_revision(r.revision), "revision")?;
    match (&r.prev_hash, r.revision) {
        (None, 1) => {}
        (Some(hash), n) if n > 1 => field(valid_b64(hash, 32), "prevHash")?,
        _ => return Err(OrgError::InvalidField("prevHash")),
    }
    field(valid_time(r.created_at), "createdAt")?;
    field(
        valid_b64(&r.signer_account_key_id, 32),
        "signerAccountKeyId",
    )?;
    field(r.admins.len() <= MAX_ADMINS, "admins")?;
    // Only the final, closing revision may leave the org without admins.
    field(r.closed || !r.admins.is_empty(), "admins")?;
    for a in &r.admins {
        check_account(a)?;
    }
    field(
        r.admins
            .windows(2)
            .all(|w| w[0].account_key_id < w[1].account_key_id),
        "admins",
    )?;
    let mut users: Vec<_> = r.admins.iter().map(|a| a.user_id.as_str()).collect();
    users.sort_unstable();
    field(users.windows(2).all(|w| w[0] != w[1]), "admins")
}

fn admin<'a>(r: &'a Roster, account_key_id: &str) -> Option<&'a OrgAccount> {
    r.admins.iter().find(|a| a.account_key_id == account_key_id)
}

/// Genesis: revision 1, signed by a key it lists (the first admin). The Relay
/// operator who created the org signs nothing; devices never trust the Relay.
fn verify_genesis(r: &Roster) -> OrgResult<()> {
    check_roster_shape(r)?;
    field(r.revision == 1, "revision")?;
    if r.closed {
        return Err(OrgError::InvalidField("closed"));
    }
    let signer = admin(r, &r.signer_account_key_id).ok_or(OrgError::SignerNotAdmin)?;
    verify_signature(
        &signer.account_public_key,
        &roster_signing_input(r),
        &r.signature,
    )
}

/// Revision n+1: signed by an admin of revision n, chained by `prevHash`.
fn verify_extension(prev: &Roster, prev_hash: &str, r: &Roster) -> OrgResult<()> {
    check_roster_shape(r)?;
    if r.org_id != prev.org_id {
        return Err(OrgError::OrgMismatch);
    }
    if prev.closed {
        return Err(OrgError::OrgClosed);
    }
    if r.revision != prev.revision + 1 {
        return Err(OrgError::RosterGap);
    }
    if r.prev_hash.as_deref() != Some(prev_hash) {
        return Err(OrgError::RosterBroken);
    }
    field(r.created_at >= prev.created_at, "createdAt")?;
    let signer = admin(prev, &r.signer_account_key_id).ok_or(OrgError::SignerNotAdmin)?;
    verify_signature(
        &signer.account_public_key,
        &roster_signing_input(r),
        &r.signature,
    )
}

/// Result of offering one roster revision to a held chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainUpdate {
    /// The revision is the next one and is now the head.
    Extended,
    /// The chain already holds this revision with the same hash.
    Unchanged,
}

/// A roster chain verified from its genesis. Holds every revision so admin
/// status can be checked at the revision a record names.
#[derive(Clone, Debug)]
pub struct VerifiedChain {
    revisions: Vec<Roster>,
    hashes: Vec<String>,
    forked: Option<u64>,
}

impl VerifiedChain {
    /// Verify revisions 1..=n in order. With `pin`, the chain must contain the
    /// pinned revision with the pinned hash, so a verifier only accepts chains
    /// that extend what it pinned.
    pub fn verify(records: &[Roster], pin: Option<&RosterPin>) -> OrgResult<Self> {
        let first = records.first().ok_or(OrgError::RosterGap)?;
        if records.len() as u64 > MAX_ROSTER_REVISIONS {
            return Err(OrgError::TooManyRevisions);
        }
        verify_genesis(first)?;
        let mut chain = Self {
            revisions: vec![first.clone()],
            hashes: vec![roster_hash(first)],
            forked: None,
        };
        for r in &records[1..] {
            if r.revision <= chain.head().revision {
                // Two entries for one revision: a fork if both verify.
                chain.accept(r)?;
                continue;
            }
            chain.extend(r)?;
        }
        if let Some(pin) = pin {
            chain.check_pin(pin)?;
        }
        Ok(chain)
    }

    fn extend(&mut self, r: &Roster) -> OrgResult<()> {
        if r.revision > MAX_ROSTER_REVISIONS {
            return Err(OrgError::TooManyRevisions);
        }
        verify_extension(self.head(), self.head_hash(), r)?;
        self.hashes.push(roster_hash(r));
        self.revisions.push(r.clone());
        Ok(())
    }

    /// Offer one revision: extends the head, is a known duplicate, or proves a
    /// fork. A fork is two different revisions with the same number, each
    /// validly signed by an admin of the revision before it; it freezes the
    /// chain (`is_frozen`). An unsigned or forged alternative is only refused,
    /// so nobody without an admin key can freeze an org.
    pub fn accept(&mut self, r: &Roster) -> OrgResult<ChainUpdate> {
        check_roster_shape(r)?;
        if r.org_id != self.org_id() {
            return Err(OrgError::OrgMismatch);
        }
        let head = self.head().revision;
        if r.revision <= head {
            let index = (r.revision - 1) as usize;
            let hash = roster_hash(r);
            if hash == self.hashes[index] {
                return Ok(ChainUpdate::Unchanged);
            }
            if r.revision == 1 {
                verify_genesis(r)?;
            } else {
                verify_extension(&self.revisions[index - 1], &self.hashes[index - 1], r)?;
            }
            self.forked = Some(self.forked.map_or(r.revision, |f| f.min(r.revision)));
            return Err(OrgError::RosterFork {
                revision: r.revision,
            });
        }
        if self.forked.is_some() {
            return Err(OrgError::OrgFrozen);
        }
        self.extend(r)?;
        Ok(ChainUpdate::Extended)
    }

    /// The chain contains `pin.revision` with `pin.rosterHash`.
    pub fn check_pin(&self, pin: &RosterPin) -> OrgResult<()> {
        if pin.revision > self.head().revision {
            return Err(OrgError::RosterBelowPin);
        }
        match self.hash_at(pin.revision) {
            Some(hash) if hash == pin.roster_hash => Ok(()),
            _ => Err(OrgError::PinMismatch),
        }
    }

    /// Restore the frozen state a verifier stored with the chain.
    pub fn mark_forked(&mut self, revision: u64) {
        self.forked = Some(self.forked.map_or(revision, |f| f.min(revision)));
    }

    pub fn org_id(&self) -> &str {
        &self.revisions[0].org_id
    }
    pub fn head(&self) -> &Roster {
        self.revisions.last().expect("chain has a genesis")
    }
    pub fn head_hash(&self) -> &str {
        self.hashes.last().expect("chain has a genesis")
    }
    pub fn head_pin(&self) -> RosterPin {
        RosterPin {
            revision: self.head().revision,
            roster_hash: self.head_hash().to_string(),
        }
    }
    pub fn revisions(&self) -> &[Roster] {
        &self.revisions
    }
    pub fn roster_at(&self, revision: u64) -> Option<&Roster> {
        revision
            .checked_sub(1)
            .and_then(|i| self.revisions.get(i as usize))
    }
    pub fn hash_at(&self, revision: u64) -> Option<&str> {
        revision
            .checked_sub(1)
            .and_then(|i| self.hashes.get(i as usize))
            .map(String::as_str)
    }
    /// The lowest revision at which a fork was seen.
    pub fn forked_at(&self) -> Option<u64> {
        self.forked
    }
    pub fn is_frozen(&self) -> bool {
        self.forked.is_some()
    }
    pub fn is_closed(&self) -> bool {
        self.head().closed
    }
    /// An admin of the head revision.
    pub fn is_admin(&self, account_key_id: &str) -> bool {
        admin(self.head(), account_key_id).is_some()
    }
}

/// Whether the record arrives now or was accepted before. A frozen (forked)
/// chain refuses new grants but keeps honouring those it already accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    New,
    Stored,
}

/// The signer must be an admin of `roster_revision`, which the chain must hold.
/// With `current`, the signer must also still be an admin of the head, so an
/// admin removed from the roster cannot keep granting by naming an old revision.
fn verify_admin_signed(
    chain: &VerifiedChain,
    roster_revision: u64,
    signer: &str,
    input: &str,
    signature: &str,
    current: bool,
) -> OrgResult<()> {
    field(valid_b64(signer, 32), "signerAccountKeyId")?;
    let roster = chain
        .roster_at(roster_revision)
        .ok_or(OrgError::RevisionNotInChain)?;
    let account = admin(roster, signer).ok_or(OrgError::SignerNotAdmin)?;
    if current && !chain.is_admin(signer) {
        return Err(OrgError::SignerNotAdmin);
    }
    verify_signature(&account.account_public_key, input, signature)
}

fn grant_gate(chain: &VerifiedChain, org_id: &str, admission: Admission) -> OrgResult<()> {
    if org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    if chain.is_closed() {
        return Err(OrgError::OrgClosed);
    }
    if admission == Admission::New && chain.is_frozen() {
        return Err(OrgError::OrgFrozen);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Membership, approval, revocation, channel

pub fn verify_membership(
    chain: &VerifiedChain,
    c: &MembershipCertificate,
    admission: Admission,
) -> OrgResult<()> {
    version(c.version)?;
    field(valid_uuid(&c.org_id), "orgId")?;
    field(valid_uuid(&c.project_id), "projectId")?;
    check_account(&c.member)?;
    field(valid_time(c.issued_at), "issuedAt")?;
    field(valid_revision(c.roster_revision), "rosterRevision")?;
    grant_gate(chain, &c.org_id, admission)?;
    verify_admin_signed(
        chain,
        c.roster_revision,
        &c.signer_account_key_id,
        &membership_signing_input(c),
        &c.signature,
        true,
    )
}

/// Revocations only narrow, so a revocation stays valid after its signer leaves
/// the roster, and a frozen or closed org still accepts it.
/// `sandbox` and `provisioner` revocations are refused here: they need the
/// sandbox's records or an admin of the head (`verify_sandbox_revocation`,
/// `verify_provisioner_revocation`).
pub fn verify_revocation(chain: &VerifiedChain, r: &OrgRevocation) -> OrgResult<()> {
    version(r.version)?;
    field(valid_uuid(&r.org_id), "orgId")?;
    field(valid_time(r.revoked_at), "revokedAt")?;
    field(valid_revision(r.roster_revision), "rosterRevision")?;
    let subject_ok = match r.kind {
        RevocationKind::Membership => r
            .subject_id
            .split_once('/')
            .is_some_and(|(project, key)| valid_uuid(project) && valid_b64(key, 32)),
        RevocationKind::Attachment | RevocationKind::OrgDevice => valid_b64(&r.subject_id, 16),
        // They need the sandbox's records or a head-admin check:
        // `verify_sandbox_revocation`, `verify_provisioner_revocation`.
        RevocationKind::Sandbox | RevocationKind::Provisioner => {
            return Err(OrgError::InvalidField("kind"))
        }
        RevocationKind::Project | RevocationKind::Channel => valid_uuid(&r.subject_id),
    };
    field(subject_ok, "subjectId")?;
    if r.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    verify_admin_signed(
        chain,
        r.roster_revision,
        &r.signer_account_key_id,
        &revocation_signing_input(r),
        &r.signature,
        false,
    )
}

pub fn verify_channel(
    chain: &VerifiedChain,
    c: &ProjectChannel,
    admission: Admission,
) -> OrgResult<()> {
    version(c.version)?;
    field(valid_uuid(&c.channel_id), "channelId")?;
    field(valid_uuid(&c.org_id), "orgId")?;
    field(valid_uuid(&c.project_a), "projectA")?;
    field(valid_uuid(&c.project_b), "projectB")?;
    field(c.project_a != c.project_b, "projectB")?;
    // A two-way channel has one canonical form.
    field(
        c.direction != ChannelDirection::Both || c.project_a < c.project_b,
        "projectA",
    )?;
    field(valid_time(c.created_at), "createdAt")?;
    field(valid_revision(c.roster_revision), "rosterRevision")?;
    grant_gate(chain, &c.org_id, admission)?;
    verify_admin_signed(
        chain,
        c.roster_revision,
        &c.signer_account_key_id,
        &channel_signing_input(c),
        &c.signature,
        true,
    )
}

/// Whether a verified, unrevoked channel lets `from` reach `to`.
pub fn channel_allows(c: &ProjectChannel, from: &str, to: &str) -> bool {
    match c.direction {
        ChannelDirection::Both => {
            (from == c.project_a && to == c.project_b) || (from == c.project_b && to == c.project_a)
        }
        ChannelDirection::AToB => from == c.project_a && to == c.project_b,
    }
}

/// What a verifier needs to check an attachment.
#[derive(Clone, Copy, Debug)]
pub struct AttachmentContext<'a> {
    /// The device's pinned owner key.
    pub owner: &'a AccountKey,
    /// This device's relay device ID.
    pub device_id: &'a str,
    /// The org of the device's other live attachments, if any: one device
    /// serves projects of at most one org.
    pub device_org: Option<&'a str>,
    pub now: i64,
}

fn check_attachment_shape(a: &Attachment) -> OrgResult<()> {
    version(a.version)?;
    field(valid_b64(&a.attachment_id, 16), "attachmentId")?;
    field(valid_token(&a.device_id), "deviceId")?;
    field(valid_b64(&a.owner_account_key_id, 32), "ownerAccountKeyId")?;
    field(valid_uuid(&a.org_id), "orgId")?;
    field(valid_uuid(&a.project_id), "projectId")?;
    field(valid_revision(a.roster_pin.revision), "rosterPin")?;
    field(valid_b64(&a.roster_pin.roster_hash, 32), "rosterPin")?;
    match (a.scope, &a.workspace_id) {
        (AttachmentScope::Device, None) => {}
        (AttachmentScope::Workspace, Some(id)) if valid_token(id) => {}
        _ => return Err(OrgError::InvalidField("workspaceId")),
    }
    field(
        !a.ceiling.can_create_threads || a.ceiling.thread_access == ThreadAccess::Control,
        "ceiling",
    )?;
    field(valid_time(a.created_at), "createdAt")?;
    if let Some(expires) = a.expires_at {
        field(valid_time(expires) && expires > a.created_at, "expiresAt")?;
    }
    Ok(())
}

/// Owner signature, device, expiry, the one-org rule and the roster pin.
pub fn verify_attachment(
    chain: &VerifiedChain,
    a: &Attachment,
    ctx: &AttachmentContext,
) -> OrgResult<()> {
    check_attachment_shape(a)?;
    check_key(ctx.owner)?;
    if a.owner_account_key_id != ctx.owner.account_key_id {
        return Err(OrgError::WrongOwner);
    }
    if a.device_id != ctx.device_id {
        return Err(OrgError::WrongDevice);
    }
    if ctx.device_org.is_some_and(|org| org != a.org_id) {
        return Err(OrgError::OtherOrg);
    }
    if a.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    chain.check_pin(&a.roster_pin)?;
    verify_signature(
        &ctx.owner.account_public_key,
        &attachment_signing_input(a),
        &a.signature,
    )
    .map_err(|e| match e {
        OrgError::BadSignature => OrgError::WrongOwner,
        e => e,
    })?;
    if a.expires_at.is_some_and(|expires| ctx.now >= expires) {
        return Err(OrgError::Expired);
    }
    Ok(())
}

/// The owner approved exactly this certificate for this attachment.
pub fn verify_approval(
    owner: &AccountKey,
    attachment: &Attachment,
    certificate: &MembershipCertificate,
    a: &OwnerApproval,
) -> OrgResult<()> {
    version(a.version)?;
    field(valid_b64(&a.certificate_hash, 32), "certificateHash")?;
    field(valid_time(a.approved_at), "approvedAt")?;
    check_key(owner)?;
    if a.owner_account_key_id != owner.account_key_id
        || attachment.owner_account_key_id != owner.account_key_id
    {
        return Err(OrgError::WrongOwner);
    }
    if a.attachment_id != attachment.attachment_id
        || a.org_id != attachment.org_id
        || a.project_id != attachment.project_id
        || certificate.org_id != attachment.org_id
        || certificate.project_id != attachment.project_id
        || a.member_account_key_id != certificate.member.account_key_id
        || a.certificate_hash != membership_hash(certificate)
    {
        return Err(OrgError::ApprovalMismatch);
    }
    verify_signature(
        &owner.account_public_key,
        &approval_signing_input(a),
        &a.signature,
    )
}

// ---------------------------------------------------------------------------
// Org-level devices and policies

fn check_org_device_access(a: &OrgDeviceAccess, field_name: &'static str) -> OrgResult<()> {
    field(
        (!a.can_create_threads || a.thread_access == ThreadAccess::Control)
            && (!a.allow_terminal || a.thread_access == ThreadAccess::Control),
        field_name,
    )
}

fn check_org_device_shape(d: &OrgDeviceRecord) -> OrgResult<()> {
    version(d.version)?;
    field(valid_b64(&d.org_device_id, 16), "orgDeviceId")?;
    field(valid_token(&d.device_id), "deviceId")?;
    field(valid_b64(&d.owner_account_key_id, 32), "ownerAccountKeyId")?;
    field(valid_uuid(&d.org_id), "orgId")?;
    field(valid_revision(d.roster_pin.revision), "rosterPin")?;
    field(valid_b64(&d.roster_pin.roster_hash, 32), "rosterPin")?;
    match (d.scope, &d.workspace_id) {
        (AttachmentScope::Device, None) => {}
        (AttachmentScope::Workspace, Some(id)) if valid_token(id) => {}
        _ => return Err(OrgError::InvalidField("workspaceId")),
    }
    check_org_device_access(&d.ceiling, "ceiling")?;
    field(valid_time(d.created_at), "createdAt")?;
    if let Some(expires) = d.expires_at {
        field(valid_time(expires) && expires > d.created_at, "expiresAt")?;
    }
    Ok(())
}

/// Owner signature, device, expiry, the one-org rule and the roster pin for an
/// org-level device record.
pub fn verify_org_device(
    chain: &VerifiedChain,
    d: &OrgDeviceRecord,
    ctx: &AttachmentContext,
) -> OrgResult<()> {
    check_org_device_shape(d)?;
    check_key(ctx.owner)?;
    if d.owner_account_key_id != ctx.owner.account_key_id {
        return Err(OrgError::WrongOwner);
    }
    if d.device_id != ctx.device_id {
        return Err(OrgError::WrongDevice);
    }
    if ctx.device_org.is_some_and(|org| org != d.org_id) {
        return Err(OrgError::OtherOrg);
    }
    if d.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    chain.check_pin(&d.roster_pin)?;
    verify_signature(
        &ctx.owner.account_public_key,
        &org_device_signing_input(d),
        &d.signature,
    )
    .map_err(|e| match e {
        OrgError::BadSignature => OrgError::WrongOwner,
        e => e,
    })?;
    if d.expires_at.is_some_and(|expires| ctx.now >= expires) {
        return Err(OrgError::Expired);
    }
    Ok(())
}

/// Admin-signed visibility and permission policy for an org-level device.
pub fn verify_org_device_policy(
    chain: &VerifiedChain,
    p: &OrgDevicePolicyRecord,
    admission: Admission,
) -> OrgResult<()> {
    verify_org_device_policy_signed(chain, p, admission, true)
}

/// The newest policy for `d` among `policies`, by `issuedAt`.
///
/// `Ok(None)`: no policy was ever signed for the device, so the unconfigured
/// default applies. `Err`: the newest correctly signed policy no longer counts
/// (its signer left the admins), and the device fails closed instead of
/// falling back to an older or the default, wider, policy.
pub fn current_org_device_policy<'a>(
    chain: &VerifiedChain,
    d: &OrgDeviceRecord,
    policies: &'a [OrgDevicePolicyRecord],
) -> OrgResult<Option<&'a OrgDevicePolicyRecord>> {
    let newest = policies
        .iter()
        .filter(|p| {
            p.org_id == d.org_id
                && p.org_device_id == d.org_device_id
                && verify_org_device_policy_signed(chain, p, Admission::Stored, false).is_ok()
        })
        .max_by_key(|p| p.issued_at);
    match newest {
        None => Ok(None),
        Some(p) => verify_org_device_policy(chain, p, Admission::Stored).map(|()| Some(p)),
    }
}

fn verify_org_device_policy_signed(
    chain: &VerifiedChain,
    p: &OrgDevicePolicyRecord,
    admission: Admission,
    current: bool,
) -> OrgResult<()> {
    version(p.version)?;
    field(valid_uuid(&p.org_id), "orgId")?;
    field(valid_b64(&p.org_device_id, 16), "orgDeviceId")?;
    field(p.project_ids.len() <= MAX_POLICY_PROJECTS, "projectIds")?;
    field(
        p.visibility == OrgDeviceVisibility::Projects || p.project_ids.is_empty(),
        "projectIds",
    )?;
    for pid in &p.project_ids {
        field(valid_uuid(pid), "projectIds")?;
    }
    field(p.project_ids.windows(2).all(|w| w[0] < w[1]), "projectIds")?;
    field(
        p.member_user_ids.len() <= MAX_POLICY_MEMBERS,
        "memberUserIds",
    )?;
    field(
        p.visibility == OrgDeviceVisibility::Members || p.member_user_ids.is_empty(),
        "memberUserIds",
    )?;
    for uid in &p.member_user_ids {
        field(valid_token(uid), "memberUserIds")?;
    }
    field(
        p.member_user_ids.windows(2).all(|w| w[0] < w[1]),
        "memberUserIds",
    )?;
    check_org_device_access(&p.default_access, "defaultAccess")?;
    field(p.overrides.len() <= MAX_POLICY_OVERRIDES, "overrides")?;
    for o in &p.overrides {
        field(valid_token(&o.user_id), "overrides")?;
        if o.deny {
            field(
                o.thread_access.is_none()
                    && o.workspace_access.is_none()
                    && o.can_create_threads.is_none()
                    && o.allow_terminal.is_none(),
                "overrides",
            )?;
        }
    }
    field(
        p.overrides.windows(2).all(|w| w[0].user_id < w[1].user_id),
        "overrides",
    )?;
    field(valid_time(p.issued_at), "issuedAt")?;
    field(valid_revision(p.roster_revision), "rosterRevision")?;
    grant_gate(chain, &p.org_id, admission)?;
    verify_admin_signed(
        chain,
        p.roster_revision,
        &p.signer_account_key_id,
        &org_device_policy_signing_input(p),
        &p.signature,
        current,
    )
}

// ---------------------------------------------------------------------------
// Provisioner delegations and sandbox records

/// A valid time that, for a record accepted now, is not later than the
/// verifier's clock plus the skew. Stored records are not checked against the
/// clock again.
fn not_future(t: i64, now: i64, admission: Admission, name: &'static str) -> OrgResult<()> {
    field(valid_time(t), name)?;
    if admission == Admission::New && t > now.saturating_add(MAX_CLOCK_SKEW_MS) {
        return Err(OrgError::FutureTime);
    }
    Ok(())
}

/// Verify a delegation. P's owner must be an admin of the pinned revision and
/// of the head: a provisioner acts for the org only while its owner is an
/// admin. `createdAt` may not be later than `now` plus the clock skew. Answers
/// the owner's roster entry, under whose key the caller checks P's device
/// certificate.
pub fn verify_provisioner<'a>(
    chain: &'a VerifiedChain,
    d: &ProvisionerDelegation,
    admission: Admission,
    now: i64,
) -> OrgResult<&'a OrgAccount> {
    version(d.version)?;
    field(valid_uuid(&d.org_id), "orgId")?;
    field(valid_token(&d.device_id), "deviceId")?;
    field(valid_b64(&d.owner_account_key_id, 32), "ownerAccountKeyId")?;
    field(valid_revision(d.roster_pin.revision), "rosterPin")?;
    field(valid_b64(&d.roster_pin.roster_hash, 32), "rosterPin")?;
    field(valid_token(&d.connection_label), "connectionLabel")?;
    not_future(d.created_at, now, admission, "createdAt")?;
    grant_gate(chain, &d.org_id, admission)?;
    chain.check_pin(&d.roster_pin)?;
    verify_admin_signed(
        chain,
        d.roster_pin.revision,
        &d.owner_account_key_id,
        &provisioner_signing_input(d),
        &d.signature,
        true,
    )?;
    Ok(chain
        .roster_at(d.roster_pin.revision)
        .and_then(|r| admin(r, &d.owner_account_key_id))
        .expect("verified admin"))
}

/// Shape, date and admin signature of a `sandbox` or `provisioner` revocation.
/// A new one needs an admin of the head; a stored one stays valid after its
/// signer leaves.
fn verify_admin_revocation(
    chain: &VerifiedChain,
    r: &OrgRevocation,
    admission: Admission,
    now: i64,
) -> OrgResult<()> {
    version(r.version)?;
    field(valid_uuid(&r.org_id), "orgId")?;
    not_future(r.revoked_at, now, admission, "revokedAt")?;
    field(valid_revision(r.roster_revision), "rosterRevision")?;
    if r.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    verify_admin_signed(
        chain,
        r.roster_revision,
        &r.signer_account_key_id,
        &revocation_signing_input(r),
        &r.signature,
        admission == Admission::New,
    )
}

/// A `provisioner` revocation: `subjectId` is the `provisioner_hash` of the
/// delegation it ends, and an admin signed it. Admit new ones with
/// `Admission::New`, which needs an admin of the head, and keep them as
/// tombstones keyed by `(orgId, subjectId)` for `current_provisioner`.
pub fn verify_provisioner_revocation(
    chain: &VerifiedChain,
    r: &OrgRevocation,
    admission: Admission,
    now: i64,
) -> OrgResult<()> {
    field(r.kind == RevocationKind::Provisioner, "kind")?;
    field(valid_b64(&r.subject_id, 32), "subjectId")?;
    verify_admin_revocation(chain, r, admission, now)
}

/// Whether `tombstones`, the `provisioner` revocations this verifier admitted
/// (`verify_provisioner_revocation` with `Admission::New`, never unverified
/// input), end the delegation with `hash` in `org_id`.
pub fn provisioner_revoked(tombstones: &[OrgRevocation], org_id: &str, hash: &str) -> bool {
    tombstones.iter().any(|r| {
        r.kind == RevocationKind::Provisioner && r.org_id == org_id && r.subject_id == hash
    })
}

/// The org's one provisioner: the newest delegation that verifies with
/// `admission` (`New` for delegations from elsewhere, such as the relay, so
/// the `createdAt` clock bound applies; `Stored` for ones this verifier
/// admitted before), that no admitted `provisioner` revocation
/// (`tombstones`) ends and whose device `certified` accepts (the caller checks
/// the device certificate under the owner's key). So designating another
/// device replaces the previous one. Equal `createdAt` falls back to the lower
/// `provisioner_hash`, so every verifier picks the same.
pub fn current_provisioner<'a>(
    chain: &VerifiedChain,
    delegations: &'a [ProvisionerDelegation],
    tombstones: &[OrgRevocation],
    admission: Admission,
    now: i64,
    certified: impl Fn(&ProvisionerDelegation, &OrgAccount) -> bool,
) -> Option<&'a ProvisionerDelegation> {
    delegations
        .iter()
        .filter_map(|d| {
            let owner = verify_provisioner(chain, d, admission, now).ok()?;
            let hash = provisioner_hash(d);
            (!provisioner_revoked(tombstones, &d.org_id, &hash) && certified(d, owner))
                .then_some((d, hash))
        })
        .min_by(|(a, ah), (b, bh)| b.created_at.cmp(&a.created_at).then_with(|| ah.cmp(bh)))
        .map(|(d, _)| d)
}

fn check_ceiling(c: &Ceiling) -> OrgResult<()> {
    field(
        !c.can_create_threads || c.thread_access == ThreadAccess::Control,
        "ceiling",
    )
}

fn check_spec(s: &SandboxSpec) -> OrgResult<()> {
    // The environments limit validators' ranges (`crates/runtime/src/environment.rs`).
    field((100..=1_024_000).contains(&s.cpu_millis), "cpuMillis")?;
    field(
        (64 << 20..=1 << 40).contains(&s.memory_bytes),
        "memoryBytes",
    )?;
    field((16..=65536).contains(&s.pids), "pids")?;
    field((64..=1_048_576).contains(&s.nofile), "nofile")?;
    field(valid_token(&s.image), "image")?;
    // Either both privilege fields are omitted (legacy v1 record) or both are
    // explicitly signed; `allowTun` is only valid with the `standard` profile.
    match (s.profile, s.allow_tun) {
        (None, None) => Ok(()),
        (Some(profile), Some(allow_tun)) => field(
            !allow_tun || profile == crate::SandboxPrivilegeProfile::Standard,
            "allowTun",
        ),
        (Some(_), None) => Err(OrgError::InvalidField("allowTun")),
        (None, Some(_)) => Err(OrgError::InvalidField("profile")),
    }
}

fn check_sandbox_shape(r: &SandboxRecord, admission: Admission, now: i64) -> OrgResult<()> {
    version(r.version)?;
    field(valid_uuid(&r.org_id), "orgId")?;
    field(valid_b64(&r.sandbox_id, 16), "sandboxId")?;
    field(valid_token(&r.device_id), "deviceId")?;
    match (&r.provisioner_device_id, &r.spec) {
        (Some(p), Some(spec)) if valid_token(p) => check_spec(spec)?,
        (None, None) => {}
        _ => return Err(OrgError::InvalidField("provisionerDeviceId")),
    }
    field(
        (1..=MAX_SAFE_INTEGER as u64).contains(&r.revision),
        "revision",
    )?;
    match (&r.prev_hash, r.revision) {
        (None, 1) => {}
        (Some(hash), n) if n > 1 => field(valid_b64(hash, 32), "prevHash")?,
        _ => return Err(OrgError::InvalidField("prevHash")),
    }
    field(valid_revision(r.roster_pin.revision), "rosterPin")?;
    field(valid_b64(&r.roster_pin.roster_hash, 32), "rosterPin")?;
    check_account(&r.assignee)?;
    field(r.projects.len() <= MAX_SANDBOX_PROJECTS, "projects")?;
    for (i, p) in r.projects.iter().enumerate() {
        field(valid_b64(&p.attachment_id, 16), "attachmentId")?;
        field(valid_uuid(&p.project_id), "projectId")?;
        check_ceiling(&p.ceiling)?;
        field(
            r.projects[..i]
                .iter()
                .all(|q| q.project_id != p.project_id && q.attachment_id != p.attachment_id),
            "projects",
        )?;
    }
    not_future(r.issued_at, now, admission, "issuedAt")?;
    field(
        valid_b64(&r.signer_account_key_id, 32),
        "signerAccountKeyId",
    )
}

/// The signer is an admin of the record's pinned revision and of the head.
fn admin_signer(chain: &VerifiedChain, r: &SandboxRecord) -> bool {
    let signer = &r.signer_account_key_id;
    chain
        .roster_at(r.roster_pin.revision)
        .is_some_and(|roster| admin(roster, signer).is_some())
        && chain.is_admin(signer)
}

/// Verify one admin-signed revision on its own: shape, the org gate, the
/// roster pin, and a signer who is an admin of the pinned revision and of the
/// head (sandbox records grant, so a removed admin's records stop verifying
/// until another admin signs a new revision). A hand-off verifies only after
/// its predecessor (`verify_sandbox_history`).
pub fn verify_sandbox_record(
    chain: &VerifiedChain,
    r: &SandboxRecord,
    admission: Admission,
    now: i64,
) -> OrgResult<()> {
    record_inner(chain, r, admission, now, true)
}

/// `gate: false` skips the org gate, for an assignee's revocation, which only
/// narrows and so also counts in a frozen org.
fn record_inner(
    chain: &VerifiedChain,
    r: &SandboxRecord,
    admission: Admission,
    now: i64,
    gate: bool,
) -> OrgResult<()> {
    check_sandbox_shape(r, admission, now)?;
    if gate {
        grant_gate(chain, &r.org_id, admission)?;
    } else if r.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    chain.check_pin(&r.roster_pin)?;
    verify_admin_signed(
        chain,
        r.roster_pin.revision,
        &r.signer_account_key_id,
        &sandbox_signing_input(r),
        &r.signature,
        true,
    )
}

/// Whether `next` gives the sandbox to another account key and changes
/// nothing else (beyond the fields every revision changes and
/// `keepWorkspace`, the previous assignee's choice for the hand-off).
fn only_assignee_differs(prev: &SandboxRecord, next: &SandboxRecord) -> bool {
    next.assignee.account_key_id != prev.assignee.account_key_id
        && next.provisioner_device_id == prev.provisioner_device_id
        && next.roster_pin == prev.roster_pin
        && next.projects == prev.projects
        && next.spec == prev.spec
}

fn same_sandbox(a: &SandboxRecord, b: &SandboxRecord) -> OrgResult<()> {
    if a.org_id != b.org_id || a.sandbox_id != b.sandbox_id || a.device_id != b.device_id {
        return Err(OrgError::SandboxMismatch);
    }
    Ok(())
}

/// `next` directly follows `prev`: the next revision, naming `prev` in
/// `prevHash`, not earlier, and either admin-signed or a hand-off by `prev`'s
/// assignee to another account key that changes only `assignee`.
fn verify_next(
    chain: &VerifiedChain,
    prev: &SandboxRecord,
    next: &SandboxRecord,
    admission: Admission,
    now: i64,
    gate: bool,
) -> OrgResult<()> {
    check_sandbox_shape(next, admission, now)?;
    same_sandbox(prev, next)?;
    if next.revision != prev.revision + 1
        || next.prev_hash.as_deref() != Some(sandbox_record_hash(prev).as_str())
    {
        return Err(OrgError::HandOff);
    }
    field(next.issued_at >= prev.issued_at, "issuedAt")?;
    if admin_signer(chain, next) {
        return record_inner(chain, next, admission, now, gate);
    }
    if next.signer_account_key_id != prev.assignee.account_key_id {
        return Err(OrgError::SignerNotAdmin);
    }
    if !only_assignee_differs(prev, next) {
        return Err(OrgError::HandOff);
    }
    if gate {
        grant_gate(chain, &next.org_id, admission)?;
    }
    chain.check_pin(&next.roster_pin)?;
    verify_signature(
        &prev.assignee.account_public_key,
        &sandbox_signing_input(next),
        &next.signature,
    )
}

/// Whether `tombstones`, the `sandbox` revocations this verifier accepted
/// (through `verify_sandbox_revocation`, never unverified input), end the
/// sandbox. Tombstones are keyed by `(orgId, sandboxId)`. An accepted
/// revocation ends the sandbox for good: it is not checked again, because an
/// assignee's revocation needs a head the verifier may no longer hold.
pub fn sandbox_revoked(tombstones: &[OrgRevocation], org_id: &str, sandbox_id: &str) -> bool {
    tombstones.iter().any(|r| {
        r.kind == RevocationKind::Sandbox
            && r.org_id == org_id
            && r.subject_id
                .split_once('/')
                .is_some_and(|(id, _)| id == sandbox_id)
    })
}

/// Verify a sandbox's revisions, oldest first, and answer the newest. The
/// first must be admin-signed (`verify_sandbox_record`); each later one must
/// directly follow the one before it. A holder of the latest record keeps the
/// revisions back to the newest admin-signed one, at most
/// `MAX_SANDBOX_HISTORY`. A sandbox in `tombstones` is refused.
pub fn verify_sandbox_history<'a>(
    chain: &VerifiedChain,
    records: &'a [SandboxRecord],
    tombstones: &[OrgRevocation],
    admission: Admission,
    now: i64,
) -> OrgResult<&'a SandboxRecord> {
    history_inner(chain, records, tombstones, admission, now, true)
}

fn history_inner<'a>(
    chain: &VerifiedChain,
    records: &'a [SandboxRecord],
    tombstones: &[OrgRevocation],
    admission: Admission,
    now: i64,
    gate: bool,
) -> OrgResult<&'a SandboxRecord> {
    let first = records.first().ok_or(OrgError::InvalidField("revision"))?;
    if records.len() > MAX_SANDBOX_HISTORY {
        return Err(OrgError::SandboxHistoryFull);
    }
    if sandbox_revoked(tombstones, &first.org_id, &first.sandbox_id) {
        return Err(OrgError::Revoked);
    }
    record_inner(chain, first, admission, now, gate)?;
    for pair in records.windows(2) {
        verify_next(chain, &pair[0], &pair[1], admission, now, gate)?;
    }
    Ok(records.last().expect("not empty"))
}

/// Result of offering a revision against a held history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxUpdate {
    /// The record is already held.
    Unchanged,
    /// Hold this history instead: an admin-signed revision starts a new one
    /// and lifts a hand-off freeze; a hand-off extends the held one.
    Advanced {
        history: Vec<SandboxRecord>,
        hand_offs_frozen: bool,
    },
}

/// Offer `next` against `history`, the held revisions (oldest first, from an
/// admin-signed one), which are verified again against the current chain, so
/// a history whose admin was removed takes no hand-off. `hand_offs_frozen` is
/// the holder's flag from an earlier hand-off fork.
///
/// - A revision below the history is stale (`sandbox_record_stale`).
/// - At a held revision the same record is `Unchanged`. Only an admin-signed
///   record replaces a held one (and drops what followed it): any hand-off,
///   or an admin record whose `sandbox_record_hash` is not lower than a held
///   admin record's, is refused (`sandbox_record_conflict`). A validly signed
///   second hand-off at a revision held as a hand-off is a fork
///   (`hand_off_fork: true`): the holder keeps its record and freezes
///   hand-offs.
/// - A higher admin-signed revision verifies on its own, may skip revisions,
///   starts a new history and lifts the freeze.
/// - Otherwise it must be a hand-off directly following the head, hand-offs
///   must not be frozen (`sandbox_handoffs_frozen`), and the history may not
///   grow past `MAX_SANDBOX_HISTORY`.
///
/// Every revision keeps the org, sandbox and device; a sandbox in
/// `tombstones` is refused.
pub fn verify_sandbox_update(
    chain: &VerifiedChain,
    history: &[SandboxRecord],
    next: &SandboxRecord,
    tombstones: &[OrgRevocation],
    hand_offs_frozen: bool,
    admission: Admission,
    now: i64,
) -> OrgResult<SandboxUpdate> {
    let head = verify_sandbox_history(chain, history, tombstones, admission, now)?;
    check_sandbox_shape(next, admission, now)?;
    same_sandbox(head, next)?;
    let first = &history[0];
    if next.revision < first.revision {
        return Err(OrgError::SandboxStale);
    }
    let admin = admin_signer(chain, next);
    if next.revision <= head.revision {
        let k = (next.revision - first.revision) as usize;
        let held = &history[k];
        if sandbox_record_hash(next) == sandbox_record_hash(held) {
            return Ok(SandboxUpdate::Unchanged);
        }
        let held_admin = admin_signer(chain, held);
        if !admin {
            // A hand-off never replaces a held record. A second valid one
            // after the same revision is the previous assignee equivocating.
            if !held_admin && k >= 1 {
                verify_next(chain, &history[k - 1], next, admission, now, true)?;
                return Err(OrgError::SandboxConflict {
                    hand_off_fork: true,
                });
            }
            return Err(OrgError::SandboxConflict {
                hand_off_fork: false,
            });
        }
        if held_admin && sandbox_record_hash(next) >= sandbox_record_hash(held) {
            return Err(OrgError::SandboxConflict {
                hand_off_fork: false,
            });
        }
    }
    if admin {
        verify_sandbox_record(chain, next, admission, now)?;
        return Ok(SandboxUpdate::Advanced {
            history: vec![next.clone()],
            hand_offs_frozen: false,
        });
    }
    if next.revision != head.revision + 1 {
        return Err(OrgError::HandOff);
    }
    if hand_offs_frozen {
        return Err(OrgError::HandOffsFrozen);
    }
    verify_next(chain, head, next, admission, now, true)?;
    if history.len() + 1 > MAX_SANDBOX_HISTORY {
        return Err(OrgError::SandboxHistoryFull);
    }
    let mut kept = history.to_vec();
    kept.push(next.clone());
    Ok(SandboxUpdate::Advanced {
        history: kept,
        hand_offs_frozen: false,
    })
}

/// A `sandbox` revocation of `sandbox_id`, subject `{sandboxId}/{revision}`:
///
/// - signed by an admin: of `rosterRevision`, and of the head when it is new,
///   so a removed admin cannot close a sandbox; or
/// - signed by the assignee of the verifier's held head, naming that head's
///   revision (`history`, verified against the chain; the org gate does not
///   apply, so it also counts while the org is frozen). Someone who lost the
///   sandbox, by a hand-off or an admin's reassignment, cannot revoke it.
///
/// Once accepted it is a tombstone keyed by `(orgId, sandboxId)`
/// (`sandbox_revoked`), even if a newer revision arrives later. A relay that
/// reorders an assignee's revocation and a concurrent reassignment can make
/// verifiers disagree; admins see the tombstone and can create a new sandbox.
/// The provisioner applies the same check before it acts on one.
pub fn verify_sandbox_revocation(
    chain: &VerifiedChain,
    sandbox_id: &str,
    history: &[SandboxRecord],
    r: &OrgRevocation,
    admission: Admission,
    now: i64,
) -> OrgResult<()> {
    version(r.version)?;
    field(r.kind == RevocationKind::Sandbox, "kind")?;
    let subject = r
        .subject_id
        .split_once('/')
        .and_then(|(id, n)| Some((id, n.parse::<u64>().ok()?)))
        .filter(|(id, n)| {
            valid_b64(id, 16)
                && (1..=MAX_SAFE_INTEGER as u64).contains(n)
                && sandbox_subject(id, *n) == r.subject_id
        });
    let Some((id, revision)) = subject else {
        return Err(OrgError::InvalidField("subjectId"));
    };
    if id != sandbox_id {
        return Err(OrgError::InvalidField("subjectId"));
    }
    let by_assignee = history.last().filter(|head| {
        head.revision == revision && head.assignee.account_key_id == r.signer_account_key_id
    });
    let Some(held) = by_assignee else {
        return verify_admin_revocation(chain, r, admission, now);
    };
    field(valid_uuid(&r.org_id), "orgId")?;
    not_future(r.revoked_at, now, admission, "revokedAt")?;
    field(valid_revision(r.roster_revision), "rosterRevision")?;
    if r.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    if chain.roster_at(r.roster_revision).is_none() {
        return Err(OrgError::RevisionNotInChain);
    }
    history_inner(chain, history, &[], admission, now, false)?;
    if history[0].sandbox_id != sandbox_id {
        return Err(OrgError::SandboxMismatch);
    }
    verify_signature(
        &held.assignee.account_public_key,
        &revocation_signing_input(r),
        &r.signature,
    )
}

/// What the provisioner and the relay check before they take a hand-off: the
/// new assignee is a current member of the org (`members`, the accounts with
/// confirmed keys the verifier holds). The protocol cannot see membership.
pub fn check_hand_off_target(next: &SandboxRecord, members: &[OrgAccount]) -> OrgResult<()> {
    let a = &next.assignee;
    if members.iter().any(|m| {
        m.user_id == a.user_id
            && m.account_key_id == a.account_key_id
            && m.account_public_key == a.account_public_key
    }) {
        Ok(())
    } else {
        Err(OrgError::NotMember)
    }
}

// ---------------------------------------------------------------------------
// Revocation state and effective access

/// Verified revocations of one org, indexed for lookups.
#[derive(Clone, Debug, Default)]
pub struct Revocations {
    entries: Vec<OrgRevocation>,
}

impl Revocations {
    /// Keep the revocations that verify against `chain`; drop the rest.
    pub fn verified(chain: &VerifiedChain, all: &[OrgRevocation]) -> Self {
        Self {
            entries: all
                .iter()
                .filter(|r| verify_revocation(chain, r).is_ok())
                .cloned()
                .collect(),
        }
    }
    fn has(&self, kind: RevocationKind, subject: &str) -> bool {
        self.entries
            .iter()
            .any(|r| r.kind == kind && r.subject_id == subject)
    }
    pub fn project_closed(&self, project_id: &str) -> bool {
        self.has(RevocationKind::Project, project_id)
    }
    pub fn attachment_revoked(&self, a: &Attachment) -> bool {
        self.project_closed(&a.project_id) || self.has(RevocationKind::Attachment, &a.attachment_id)
    }
    /// A membership revocation ends every certificate for that member and
    /// project issued before `revokedAt`, so an older certificate cannot undo a
    /// downgrade or removal.
    pub fn membership_revoked(&self, c: &MembershipCertificate) -> bool {
        let subject = membership_subject(&c.project_id, &c.member.account_key_id);
        self.project_closed(&c.project_id)
            || self.entries.iter().any(|r| {
                r.kind == RevocationKind::Membership
                    && r.subject_id == subject
                    && c.issued_at < r.revoked_at
            })
    }
    pub fn channel_revoked(&self, c: &ProjectChannel) -> bool {
        self.project_closed(&c.project_a)
            || self.project_closed(&c.project_b)
            || self.has(RevocationKind::Channel, &c.channel_id)
    }
    pub fn org_device_revoked(&self, d: &OrgDeviceRecord) -> bool {
        self.has(RevocationKind::OrgDevice, &d.org_device_id)
    }
}

/// Field-wise minimum of the member's role and the owner's ceiling.
pub fn clamp(role: ProjectRole, ceiling: &Ceiling) -> Ceiling {
    let r = role.access();
    let thread_access = r.thread_access.min(ceiling.thread_access);
    Ceiling {
        thread_access,
        workspace_access: r.workspace_access.min(ceiling.workspace_access),
        can_create_threads: r.can_create_threads
            && ceiling.can_create_threads
            && thread_access == ThreadAccess::Control,
    }
}

/// The grant-shaped row a member gets from one attachment: a device row with
/// `workspaceScope: all` or one workspace row, so `effective_access_from_rows_in`,
/// `merge_access` and `access_allows` apply unchanged.
pub fn attachment_access(a: &Attachment, role: ProjectRole) -> EffectiveAccess {
    let access = clamp(role, &a.ceiling);
    EffectiveAccess {
        kind: "shared",
        grant_id: None,
        share_id: None,
        scope: a.scope.as_str().to_string(),
        thread_id: None,
        thread_access: access.thread_access.as_str().to_string(),
        workspace_access: access.workspace_access.as_str().to_string(),
        workspace_id: match a.scope {
            AttachmentScope::Device => None,
            AttachmentScope::Workspace => a.workspace_id.clone(),
        },
        workspace_scope: Some("all".to_string()),
        workspace_ids: Vec::new(),
        can_create_threads: access.can_create_threads,
        project_id: Some(a.project_id.clone()),
        allow_terminal: false,
        own_profile: false,
    }
}

/// Clamp a policy's requested access to the device owner's ceiling.
/// Terminal access requires BOTH `requested.allow_terminal` AND `ceiling.allow_terminal`
/// AND `thread_access == Control`.
pub fn clamp_org_device_access(
    requested: &OrgDeviceAccess,
    ceiling: &OrgDeviceAccess,
) -> OrgDeviceAccess {
    let thread_access = requested.thread_access.min(ceiling.thread_access);
    let workspace_access = requested.workspace_access.min(ceiling.workspace_access);
    let can_create_threads = requested.can_create_threads
        && ceiling.can_create_threads
        && thread_access == ThreadAccess::Control;
    let allow_terminal = requested.allow_terminal
        && ceiling.allow_terminal
        && thread_access == ThreadAccess::Control;
    OrgDeviceAccess {
        thread_access,
        workspace_access,
        can_create_threads,
        allow_terminal,
    }
}

/// Fallback access when an `OrgDeviceRecord` has no signed `OrgDevicePolicyRecord`
/// yet: read-only for all org members within the owner's ceiling, never terminal.
pub fn default_unconfigured_org_device_access(ceiling: &OrgDeviceAccess) -> OrgDeviceAccess {
    clamp_org_device_access(
        &OrgDeviceAccess {
            thread_access: ThreadAccess::Read,
            workspace_access: WorkspaceAccess::Read,
            can_create_threads: false,
            allow_terminal: false,
        },
        ceiling,
    )
}

/// Compute a member's effective `OrgDeviceAccess` on `device` given an optional
/// verified `policy`, whether the caller is an org member, and the open projects
/// the caller belongs to. Returns `None` if denied or outside visibility.
pub fn org_device_member_effective_access(
    device: &OrgDeviceRecord,
    policy: Option<&OrgDevicePolicyRecord>,
    user_id: &str,
    is_org_member: bool,
    member_project_ids: &[String],
) -> Option<OrgDeviceAccess> {
    if !is_org_member {
        return None;
    }
    let Some(policy) = policy else {
        return Some(default_unconfigured_org_device_access(&device.ceiling));
    };
    if policy.org_id != device.org_id || policy.org_device_id != device.org_device_id {
        return None;
    }
    let member_override = policy.overrides.iter().find(|o| o.user_id == user_id);
    if member_override.is_some_and(|o| o.deny) {
        return None;
    }
    let visible = match policy.visibility {
        OrgDeviceVisibility::AllMembers => true,
        OrgDeviceVisibility::Projects => policy
            .project_ids
            .iter()
            .any(|pid| member_project_ids.iter().any(|mp| mp == pid)),
        OrgDeviceVisibility::Members => policy.member_user_ids.iter().any(|uid| uid == user_id),
    };
    if !visible {
        return None;
    }
    let mut requested = policy.default_access;
    if let Some(o) = member_override {
        if let Some(ta) = o.thread_access {
            requested.thread_access = ta;
        }
        if let Some(wa) = o.workspace_access {
            requested.workspace_access = wa;
        }
        if let Some(ct) = o.can_create_threads {
            requested.can_create_threads = ct;
        }
        if let Some(at) = o.allow_terminal {
            requested.allow_terminal = at;
        }
    }
    Some(clamp_org_device_access(&requested, &device.ceiling))
}

/// Convert a resolved `OrgDeviceAccess` on an `OrgDeviceRecord` into a
/// grant-shaped `EffectiveAccess` row for `effective_access_from_rows_in`.
pub fn org_device_row_access(
    device: &OrgDeviceRecord,
    effective: &OrgDeviceAccess,
) -> EffectiveAccess {
    EffectiveAccess {
        kind: "shared",
        grant_id: None,
        share_id: None,
        scope: device.scope.as_str().to_string(),
        thread_id: None,
        thread_access: effective.thread_access.as_str().to_string(),
        workspace_access: effective.workspace_access.as_str().to_string(),
        workspace_id: match device.scope {
            AttachmentScope::Device => None,
            AttachmentScope::Workspace => device.workspace_id.clone(),
        },
        workspace_scope: Some("all".to_string()),
        workspace_ids: Vec::new(),
        can_create_threads: effective.can_create_threads,
        project_id: None,
        allow_terminal: effective.allow_terminal
            && effective.thread_access == ThreadAccess::Control,
        // An org device never gives a member their own profile (only a grant does).
        own_profile: false,
    }
}

/// One org-level device access row with its attribution.
#[derive(Clone, Debug)]
pub struct OrgDeviceAccessRow {
    pub org_id: String,
    pub org_device_id: String,
    pub effective: OrgDeviceAccess,
    pub access: EffectiveAccess,
}

/// Pure device-side computation of org-level device access rows for `member`.
/// Every `OrgDeviceRecord` and `OrgDevicePolicyRecord` is verified again against
/// `owner` and `chain`; revoked, expired or invalid records give nothing.
///
/// `is_org_member` tells whether `(member.user_id, member.account_key_id)` is a
/// confirmed member of `chain.org_id()` (for example in the roster, a live
/// membership certificate, or the relay-delivered confirmed member roster).
/// `memberships` provides the verified project memberships for `visibility == Projects`.
#[allow(clippy::too_many_arguments)]
pub fn org_device_access(
    chain: &VerifiedChain,
    org_devices: &[OrgDeviceRecord],
    policies: &[OrgDevicePolicyRecord],
    memberships: &[MembershipCertificate],
    revocations_list: &[OrgRevocation],
    owner: &AccountKey,
    device_id: &str,
    member: Member,
    is_org_member: bool,
    now: i64,
) -> OrgResult<Vec<OrgDeviceAccessRow>> {
    let ctx = AttachmentContext {
        owner,
        device_id,
        device_org: None,
        now,
    };
    let owner_signed = |d: &OrgDeviceRecord| {
        check_org_device_shape(d).is_ok()
            && d.owner_account_key_id == owner.account_key_id
            && d.device_id == device_id
            && verify_signature(
                &owner.account_public_key,
                &org_device_signing_input(d),
                &d.signature,
            )
            .is_ok()
    };
    if org_devices
        .iter()
        .any(|d| d.org_id != chain.org_id() && owner_signed(d))
    {
        return Err(OrgError::OtherOrg);
    }
    if chain.is_closed() || !is_org_member {
        return Ok(Vec::new());
    }
    let revocations = Revocations::verified(chain, revocations_list);
    // Collect open projects where `member` holds a live verified membership certificate.
    let mut project_ids: Vec<String> = Vec::new();
    let mut by_project: std::collections::HashMap<&str, &MembershipCertificate> =
        std::collections::HashMap::new();
    for c in memberships {
        if c.org_id == chain.org_id()
            && c.member.user_id == member.user_id
            && c.member.account_key_id == member.account_key_id
            && verify_membership(chain, c, Admission::Stored).is_ok()
            && !revocations.membership_revoked(c)
        {
            match by_project.get(c.project_id.as_str()) {
                Some(prev) if prev.issued_at >= c.issued_at => {}
                _ => {
                    by_project.insert(c.project_id.as_str(), c);
                }
            }
        }
    }
    for pid in by_project.keys() {
        if !revocations.project_closed(pid) {
            project_ids.push((*pid).to_string());
        }
    }
    let mut rows = Vec::new();
    for d in org_devices {
        if verify_org_device(chain, d, &ctx).is_err() || revocations.org_device_revoked(d) {
            continue;
        }
        let Ok(policy) = current_org_device_policy(chain, d, policies) else {
            continue;
        };
        let Some(effective) =
            org_device_member_effective_access(d, policy, member.user_id, true, &project_ids)
        else {
            continue;
        };
        rows.push(OrgDeviceAccessRow {
            org_id: d.org_id.clone(),
            org_device_id: d.org_device_id.clone(),
            access: org_device_row_access(d, &effective),
            effective,
        });
    }
    Ok(rows)
}

/// One project access row with its attribution.
#[derive(Clone, Debug)]
pub struct ProjectAccess {
    pub org_id: String,
    pub project_id: String,
    pub attachment_id: String,
    pub role: ProjectRole,
    pub access: EffectiveAccess,
}

/// Everything one device holds for one org.
#[derive(Clone, Copy, Debug)]
pub struct OrgState<'a> {
    pub chain: &'a VerifiedChain,
    pub attachments: &'a [Attachment],
    pub memberships: &'a [MembershipCertificate],
    pub approvals: &'a [OwnerApproval],
    pub revocations: &'a [OrgRevocation],
}

/// The member a request comes from: the principal's user and account key.
#[derive(Clone, Copy, Debug)]
pub struct Member<'a> {
    pub user_id: &'a str,
    pub account_key_id: &'a str,
}

/// The access rows `member` gets on this device from the org's projects. Every
/// record is verified again; invalid, revoked or expired ones give nothing.
/// Being an admin gives nothing by itself. Rows are not merged with shares or
/// grants here; callers pass `access` with their grant rows to
/// `effective_access_from_rows_in` (union, highest wins).
///
/// Refuses (`OtherOrg`) when the owner signed attachments of more than one org
/// for this device, since workspaces on one device are not a boundary.
pub fn project_access(
    state: &OrgState,
    owner: &AccountKey,
    device_id: &str,
    member: Member,
    now: i64,
) -> OrgResult<Vec<ProjectAccess>> {
    let chain = state.chain;
    let ctx = AttachmentContext {
        owner,
        device_id,
        device_org: None,
        now,
    };
    let owner_signed = |a: &Attachment| {
        check_attachment_shape(a).is_ok()
            && a.owner_account_key_id == owner.account_key_id
            && a.device_id == device_id
            && verify_signature(
                &owner.account_public_key,
                &attachment_signing_input(a),
                &a.signature,
            )
            .is_ok()
    };
    if state
        .attachments
        .iter()
        .any(|a| a.org_id != chain.org_id() && owner_signed(a))
    {
        return Err(OrgError::OtherOrg);
    }
    if chain.is_closed() {
        return Ok(Vec::new());
    }
    let revocations = Revocations::verified(chain, state.revocations);
    let mut rows = Vec::new();
    for a in state.attachments {
        if verify_attachment(chain, a, &ctx).is_err() || revocations.attachment_revoked(a) {
            continue;
        }
        let newest = state
            .memberships
            .iter()
            .filter(|c| {
                c.project_id == a.project_id
                    && c.member.user_id == member.user_id
                    && c.member.account_key_id == member.account_key_id
                    && verify_membership(chain, c, Admission::Stored).is_ok()
                    && !revocations.membership_revoked(c)
            })
            .max_by_key(|c| c.issued_at);
        let Some(certificate) = newest else {
            continue;
        };
        if a.require_approval
            && !state
                .approvals
                .iter()
                .any(|p| verify_approval(owner, a, certificate, p).is_ok())
        {
            continue;
        }
        rows.push(ProjectAccess {
            org_id: a.org_id.clone(),
            project_id: a.project_id.clone(),
            attachment_id: a.attachment_id.clone(),
            role: certificate.role,
            access: attachment_access(a, certificate.role),
        });
    }
    Ok(rows)
}

/// Like `project_access`, but says why a member's request has no project
/// access through `attachment`, for admission paths and diagnostics.
pub fn member_admission(
    state: &OrgState,
    owner: &AccountKey,
    attachment: &Attachment,
    certificate: &MembershipCertificate,
    device_id: &str,
    now: i64,
    admission: Admission,
) -> OrgResult<EffectiveAccess> {
    let chain = state.chain;
    verify_attachment(
        chain,
        attachment,
        &AttachmentContext {
            owner,
            device_id,
            device_org: None,
            now,
        },
    )?;
    verify_membership(chain, certificate, admission)?;
    if certificate.project_id != attachment.project_id {
        return Err(OrgError::InvalidField("projectId"));
    }
    let revocations = Revocations::verified(chain, state.revocations);
    if revocations.attachment_revoked(attachment) || revocations.membership_revoked(certificate) {
        return Err(OrgError::Revoked);
    }
    if attachment.require_approval
        && !state
            .approvals
            .iter()
            .any(|p| verify_approval(owner, attachment, certificate, p).is_ok())
    {
        return Err(OrgError::ApprovalRequired);
    }
    Ok(attachment_access(attachment, certificate.role))
}

// ---------------------------------------------------------------------------
// Project messaging (#195)

/// What a device sending project messages shows the receiving device: its
/// attachment to the sending project and its owner's membership certificate
/// there. Both are records the sender already holds.
#[derive(Clone, Copy, Debug)]
pub struct ProjectSender<'a> {
    pub attachment: &'a Attachment,
    pub membership: &'a MembershipCertificate,
}

/// The records half of a project messaging check (docs/orgs-and-projects.md,
/// "What the receiving device checks"): the account key K the membership
/// certifies signed `device_id`'s attachment to project P, the certificate is a
/// valid grant in P now, and no revocation ends either. Returns K, under which
/// the caller verifies the sending device's certificate. A frozen or closed org
/// refuses, since what one branch's admins signed must not open anything.
pub fn verify_project_sender(
    chain: &VerifiedChain,
    revocations: &Revocations,
    sender: &ProjectSender,
    device_id: &str,
    now: i64,
) -> OrgResult<AccountKey> {
    let (a, c) = (sender.attachment, sender.membership);
    if c.org_id != a.org_id
        || c.project_id != a.project_id
        || c.member.account_key_id != a.owner_account_key_id
    {
        return Err(OrgError::MemberMismatch);
    }
    verify_membership(chain, c, Admission::New)?;
    let key = AccountKey {
        account_key_id: c.member.account_key_id.clone(),
        account_public_key: c.member.account_public_key.clone(),
    };
    verify_attachment(
        chain,
        a,
        &AttachmentContext {
            owner: &key,
            device_id,
            device_org: None,
            now,
        },
    )?;
    if revocations.attachment_revoked(a) || revocations.membership_revoked(c) {
        return Err(OrgError::Revoked);
    }
    Ok(key)
}

/// Whether project `from` may put messages in project `to`: the same project,
/// or a verified channel no revocation ended that lets `from` reach `to`.
/// Answers the channel's ID (`None` within one project).
pub fn project_route(
    chain: &VerifiedChain,
    revocations: &Revocations,
    channels: &[ProjectChannel],
    from: &str,
    to: &str,
) -> OrgResult<Option<String>> {
    if chain.is_closed() {
        return Err(OrgError::OrgClosed);
    }
    if chain.is_frozen() {
        return Err(OrgError::OrgFrozen);
    }
    if revocations.project_closed(from) || revocations.project_closed(to) {
        return Err(OrgError::Revoked);
    }
    if from == to {
        return Ok(None);
    }
    channels
        .iter()
        .find(|c| {
            channel_allows(c, from, to)
                && verify_channel(chain, c, Admission::Stored).is_ok()
                && !revocations.channel_revoked(c)
        })
        .map(|c| Some(c.channel_id.clone()))
        .ok_or(OrgError::NoRoute)
}

#[cfg(test)]
#[path = "org_tests.rs"]
mod tests;
