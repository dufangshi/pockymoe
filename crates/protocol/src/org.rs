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

/// Admins in one roster revision.
pub const MAX_ADMINS: usize = 64;
/// Revisions in one org's roster chain.
pub const MAX_ROSTER_REVISIONS: u64 = 1024;
/// Serialized size of a roster revision (64 admins fit with room to spare).
pub const MAX_ROSTER_BYTES: usize = 64 * 1024;
/// Serialized size of every other org record.
pub const MAX_RECORD_BYTES: usize = 8 * 1024;
/// User IDs, labels, device and workspace IDs.
pub const MAX_TOKEN_BYTES: usize = 256;
/// Largest time and revision a JavaScript verifier represents exactly.
pub const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;
/// Project entries in one sandbox record (a full record stays under 8 KiB).
pub const MAX_SANDBOX_PROJECTS: usize = 16;
/// Sandbox revisions one `verify_sandbox_history` call walks.
pub const MAX_SANDBOX_HISTORY: usize = 64;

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
    /// A different sandbox record with the held revision: records are not
    /// chained, so the first one held stays.
    SandboxConflict,
    /// A revision the assignee signed is not the next one, or changes more
    /// than `assignee`.
    HandOff,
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
            Self::SandboxConflict => "sandbox_record_conflict",
            Self::HandOff => "sandbox_handoff_invalid",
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
}

impl RevocationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Membership => "membership",
            Self::Attachment => "attachment",
            Self::Project => "project",
            Self::Channel => "channel",
            Self::Sandbox => "sandbox",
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
    /// project: `projectId`; channel: `channelId`; sandbox: `sandboxId`.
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
/// (as `EnvironmentLimitsDto`) and the image reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxSpec {
    pub preset: SandboxPreset,
    pub cpu: f64,
    pub memory_bytes: u64,
    pub pids: u32,
    pub nofile: u32,
    pub image: String,
}

/// One revision of an org-owned sandbox device: who it is assigned to, the
/// projects the org attaches it to and what the provisioner deploys. Signed by
/// an admin, or by the previous revision's assignee for a hand-off that
/// changes only `assignee`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SandboxRecord {
    pub version: u32,
    pub org_id: String,
    /// B64 of 16 random bytes; stable across reassignment and rebuilds.
    pub sandbox_id: String,
    pub device_id: String,
    /// `null` with `spec: null` for a sandbox nobody provisions (`manual`).
    pub provisioner_device_id: Option<String>,
    pub revision: u64,
    pub roster_pin: RosterPin,
    pub assignee: OrgAccount,
    pub projects: Vec<SandboxProject>,
    pub spec: Option<SandboxSpec>,
    pub issued_at: i64,
    pub signer_account_key_id: String,
    pub signature: String,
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

/// `{projectCount}` then four lines per project in record order, then the spec
/// as six lines or `-`.
pub fn sandbox_signing_input(r: &SandboxRecord) -> String {
    let mut out = format!(
        "{SANDBOX_DOMAIN}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        r.org_id,
        r.sandbox_id,
        r.device_id,
        opt(r.provisioner_device_id.as_deref()),
        r.revision,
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
        Some(s) => out.push_str(&format!(
            "\n{}\n{}\n{}\n{}\n{}\n{}",
            s.preset.as_str(),
            s.cpu,
            s.memory_bytes,
            s.pids,
            s.nofile,
            s.image,
        )),
    }
    out.push_str(&format!("\n{}\n{}", r.issued_at, r.signer_account_key_id));
    out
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
/// are the same record exactly when their hashes match.
pub fn sandbox_record_hash(r: &SandboxRecord) -> String {
    sha256_b64(&sandbox_signing_input(r))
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
        RevocationKind::Attachment | RevocationKind::Sandbox => valid_b64(&r.subject_id, 16),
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
// Provisioner delegations and sandbox records

/// Verify a delegation. P's owner must be an admin of the pinned revision and
/// of the head: a provisioner acts for the org only while its owner is an
/// admin. Answers the owner's roster entry, under whose key the caller checks
/// P's device certificate.
pub fn verify_provisioner<'a>(
    chain: &'a VerifiedChain,
    d: &ProvisionerDelegation,
    admission: Admission,
) -> OrgResult<&'a OrgAccount> {
    version(d.version)?;
    field(valid_uuid(&d.org_id), "orgId")?;
    field(valid_token(&d.device_id), "deviceId")?;
    field(valid_b64(&d.owner_account_key_id, 32), "ownerAccountKeyId")?;
    field(valid_revision(d.roster_pin.revision), "rosterPin")?;
    field(valid_b64(&d.roster_pin.roster_hash, 32), "rosterPin")?;
    field(valid_token(&d.connection_label), "connectionLabel")?;
    field(valid_time(d.created_at), "createdAt")?;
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

/// The org's one provisioner: the newest delegation that verifies, so
/// designating another device replaces the previous one. Equal `createdAt`
/// falls back to the lower signing-input hash, so every verifier picks the same.
pub fn current_provisioner<'a>(
    chain: &VerifiedChain,
    delegations: &'a [ProvisionerDelegation],
) -> Option<&'a ProvisionerDelegation> {
    delegations
        .iter()
        .filter(|d| verify_provisioner(chain, d, Admission::Stored).is_ok())
        .min_by(|a, b| {
            b.created_at.cmp(&a.created_at).then_with(|| {
                sha256_b64(&provisioner_signing_input(a))
                    .cmp(&sha256_b64(&provisioner_signing_input(b)))
            })
        })
}

fn check_ceiling(c: &Ceiling) -> OrgResult<()> {
    field(
        !c.can_create_threads || c.thread_access == ThreadAccess::Control,
        "ceiling",
    )
}

fn check_spec(s: &SandboxSpec) -> OrgResult<()> {
    // The environments limit validators' ranges (`crates/runtime/src/environment.rs`).
    field(s.cpu.is_finite() && (0.1..=1024.0).contains(&s.cpu), "cpu")?;
    field(
        (64 << 20..=1 << 40).contains(&s.memory_bytes),
        "memoryBytes",
    )?;
    field((16..=65536).contains(&s.pids), "pids")?;
    field((64..=1_048_576).contains(&s.nofile), "nofile")?;
    field(valid_token(&s.image), "image")
}

fn check_sandbox_shape(r: &SandboxRecord) -> OrgResult<()> {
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
    field(valid_time(r.issued_at), "issuedAt")?;
    field(
        valid_b64(&r.signer_account_key_id, 32),
        "signerAccountKeyId",
    )
}

/// Verify one admin-signed revision on its own: shape, the org gate, the
/// roster pin, and a signer who is an admin of the pinned revision and of the
/// head (sandbox records grant, so a removed admin's records stop verifying
/// until another admin signs a new revision). Revision 1 must verify this
/// way. A hand-off revision verifies only after its predecessor
/// (`verify_sandbox_update`).
pub fn verify_sandbox_record(
    chain: &VerifiedChain,
    r: &SandboxRecord,
    admission: Admission,
) -> OrgResult<()> {
    check_sandbox_shape(r)?;
    grant_gate(chain, &r.org_id, admission)?;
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

/// Result of offering a sandbox revision against the held one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SandboxUpdate {
    /// The revision is higher and verifies: hold it instead.
    Advanced,
    /// The same record (same revision and hash) is already held.
    Unchanged,
}

/// Whether `next` differs from `held` only in `assignee` (and in the fields
/// every revision changes).
fn only_assignee_differs(held: &SandboxRecord, next: &SandboxRecord) -> bool {
    next.assignee != held.assignee
        && next.provisioner_device_id == held.provisioner_device_id
        && next.roster_pin == held.roster_pin
        && next.projects == held.projects
        && next.spec == held.spec
}

/// Offer `next` against the held, already accepted revision of the same
/// sandbox. Verifiers keep the highest revision:
///
/// - a lower revision is stale, and a different record with the held revision
///   is refused (`sandbox_record_conflict`), not forked;
/// - a higher revision signed by an admin of its pin and of the head verifies
///   as `verify_sandbox_record` does and may skip revisions;
/// - otherwise it must be the next revision, signed by the held revision's
///   assignee, and change only `assignee` (a hand-off).
///
/// Every revision keeps the org, sandbox and device, and `issuedAt` does not
/// go back.
pub fn verify_sandbox_update(
    chain: &VerifiedChain,
    held: &SandboxRecord,
    next: &SandboxRecord,
    admission: Admission,
) -> OrgResult<SandboxUpdate> {
    check_sandbox_shape(next)?;
    if next.org_id != held.org_id
        || next.sandbox_id != held.sandbox_id
        || next.device_id != held.device_id
    {
        return Err(OrgError::SandboxMismatch);
    }
    if next.revision < held.revision {
        return Err(OrgError::SandboxStale);
    }
    if next.revision == held.revision {
        return if sandbox_record_hash(next) == sandbox_record_hash(held) {
            Ok(SandboxUpdate::Unchanged)
        } else {
            Err(OrgError::SandboxConflict)
        };
    }
    field(next.issued_at >= held.issued_at, "issuedAt")?;
    grant_gate(chain, &next.org_id, admission)?;
    chain.check_pin(&next.roster_pin)?;
    let signer = &next.signer_account_key_id;
    let admin_signer = chain
        .roster_at(next.roster_pin.revision)
        .is_some_and(|r| admin(r, signer).is_some())
        && chain.is_admin(signer);
    if admin_signer {
        verify_admin_signed(
            chain,
            next.roster_pin.revision,
            signer,
            &sandbox_signing_input(next),
            &next.signature,
            true,
        )?;
        return Ok(SandboxUpdate::Advanced);
    }
    if *signer != held.assignee.account_key_id {
        return Err(OrgError::SignerNotAdmin);
    }
    if next.revision != held.revision + 1 || !only_assignee_differs(held, next) {
        return Err(OrgError::HandOff);
    }
    verify_signature(
        &held.assignee.account_public_key,
        &sandbox_signing_input(next),
        &next.signature,
    )?;
    Ok(SandboxUpdate::Advanced)
}

/// Verify consecutive held revisions of one sandbox, oldest first, and answer
/// the newest. The first must be admin-signed (`verify_sandbox_record`); each
/// later one must advance on the one before it (`verify_sandbox_update`). So a
/// holder of the latest record keeps it together with the revisions back to
/// the newest admin-signed one.
pub fn verify_sandbox_history<'a>(
    chain: &VerifiedChain,
    records: &'a [SandboxRecord],
    admission: Admission,
) -> OrgResult<&'a SandboxRecord> {
    let first = records.first().ok_or(OrgError::InvalidField("revision"))?;
    field(records.len() <= MAX_SANDBOX_HISTORY, "revision")?;
    verify_sandbox_record(chain, first, admission)?;
    let mut head = first;
    for next in &records[1..] {
        match verify_sandbox_update(chain, head, next, admission)? {
            SandboxUpdate::Advanced => head = next,
            SandboxUpdate::Unchanged => return Err(OrgError::InvalidField("revision")),
        }
    }
    Ok(head)
}

/// A `sandbox` revocation of `record`'s sandbox, signed by an admin (as every
/// revocation: an admin of the named revision, who may since have left) or by
/// the assignee of `record`, the held revision. An earlier assignee cannot
/// revoke after a hand-off.
pub fn verify_sandbox_revocation(
    chain: &VerifiedChain,
    record: &SandboxRecord,
    r: &OrgRevocation,
) -> OrgResult<()> {
    if r.kind != RevocationKind::Sandbox || r.subject_id != record.sandbox_id {
        return Err(OrgError::InvalidField("subjectId"));
    }
    if r.org_id != record.org_id {
        return Err(OrgError::OrgMismatch);
    }
    if r.signer_account_key_id != record.assignee.account_key_id {
        return verify_revocation(chain, r);
    }
    version(r.version)?;
    field(valid_time(r.revoked_at), "revokedAt")?;
    field(valid_revision(r.roster_revision), "rosterRevision")?;
    if r.org_id != chain.org_id() {
        return Err(OrgError::OrgMismatch);
    }
    if chain.roster_at(r.roster_revision).is_none() {
        return Err(OrgError::RevisionNotInChain);
    }
    verify_signature(
        &record.assignee.account_public_key,
        &revocation_signing_input(r),
        &r.signature,
    )
}

/// Whether a revocation in `all` that verifies ends `record`'s sandbox.
pub fn sandbox_revoked(
    chain: &VerifiedChain,
    record: &SandboxRecord,
    all: &[OrgRevocation],
) -> bool {
    all.iter()
        .any(|r| verify_sandbox_revocation(chain, record, r).is_ok())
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
    /// An admin ended the sandbox. Its assignee's revocations need the record:
    /// see `sandbox_revoked`.
    pub fn sandbox_closed(&self, sandbox_id: &str) -> bool {
        self.has(RevocationKind::Sandbox, sandbox_id)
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
    }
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
