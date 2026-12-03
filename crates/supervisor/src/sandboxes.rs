//! Org sandboxes on a device (docs/sandboxes.md, "On a device").
//!
//! **Provisioner.** An admin's own device holds a `ProvisionerDelegation` its
//! owner signed and a Dokploy connection with the `sandboxes` purpose. Admins
//! of the org and the assignees of its sandbox records reach
//! `/api/transport/sandboxes*` as encrypted, signed browser requests through a
//! sandbox principal (`live_principal`); no other route. Every record,
//! revocation and role is verified here against this device's own roster
//! chain; the relay only routes. Operations go through `SandboxManager`.
//!
//! **Sandbox mode.** The Supervisor inside a sandbox installs the record its
//! container keeper saved at first boot (local authority) into
//! `sandbox_identity`, takes verified later revisions, gives project members
//! the record's org-managed attachments, refuses same-owner peers and reports
//! a coarse `sandboxStatus` in its heartbeat.
use crate::owner_trust::{self, BrowserPrincipal, PinnedAccount};
use crate::projects::{self, IngestReport};
use anyhow::{Context, Result};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use pockymoe_protocol::{
    org::{
        self, AccountKey, Admission, Attachment, AttachmentScope, MembershipCertificate,
        OrgAccount, OrgError, OrgRevocation, ProjectAccess, ProvisionerDelegation, RevocationKind,
        Revocations, SandboxRecord, SandboxUpdate, VerifiedChain,
    },
    CreateSandboxResourceRequest, EnvironmentLimitsDto, ExtraMountSpec,
    ReassignSandboxResourceRequest, RebuildSandboxResourceRequest, SandboxDeploymentInput,
    SandboxPrivilegeProfile, SandboxResourceDto, SandboxResourceState, SignInPickSpec,
};
use pockymoe_runtime::Supervisor;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

fn now() -> i64 {
    owner_trust::now()
}

fn org_reject<T>(e: OrgError) -> Result<T> {
    projects::org_reject(e)
}

/// The Dokploy resource ID of an org sandbox: the hex of its 16 ID bytes
/// (`SandboxManager` names allow only lowercase letters, digits and `-`).
pub(crate) fn resource_id(sandbox_id: &str) -> Result<String> {
    match B64.decode(sandbox_id) {
        Ok(bytes) if bytes.len() == 16 && B64.encode(&bytes) == sandbox_id => {
            Ok(hex::encode(bytes))
        }
        _ => owner_trust::reject(400, "org_record_invalid"),
    }
}

/// `POCKYMOE_SANDBOX_RECORD`: base64url of the record's JSON.
fn encode_record(r: &SandboxRecord) -> Result<String> {
    Ok(B64.encode(serde_json::to_vec(r)?))
}

fn limits_of(
    r: &SandboxRecord,
) -> Result<(EnvironmentLimitsDto, String, SandboxPrivilegeProfile, bool)> {
    let spec = r
        .spec
        .as_ref()
        .context("a sandbox without a spec has no provisioner")?;
    Ok((
        EnvironmentLimitsDto {
            cpu: f64::from(spec.cpu_millis) / 1000.0,
            memory_bytes: spec.memory_bytes,
            pids: spec.pids,
            nofile: spec.nofile,
        },
        spec.image.clone(),
        spec.effective_profile(),
        spec.effective_allow_tun(),
    ))
}

/// The images a provisioner deploys: any tag or digest of the published
/// sandbox image, or of a repository the owner allowed on the Dokploy
/// connection (`sandboxImageRepositories`). Admins choose the image in the
/// record; this keeps an admin from running another image over the assignee's
/// volumes.
fn image_ok(allowed: &[String], image: &str) -> bool {
    let repository = pockymoe_runtime::sandbox::image_repository(image);
    repository == pockymoe_runtime::sandbox::SANDBOX_IMAGE_REPOSITORY
        || allowed.iter().any(|a| a == repository)
}

/// The owner's allowed repositories for this provisioner's connection.
pub(crate) fn allowed_images(state: &Supervisor) -> Vec<String> {
    state
        .db
        .with(delegation_row)
        .ok()
        .flatten()
        .and_then(|(_, connection)| state.environments.get_connection(&connection).ok())
        .map(|c| c.sandbox_image_repositories)
        .unwrap_or_default()
}

fn record_image_ok(allowed: &[String], r: &SandboxRecord) -> bool {
    r.spec.as_ref().is_none_or(|s| image_ok(allowed, &s.image))
}

/// The limits, image, privilege profile, and TUN flag to deploy for `head`,
/// refusing an image the owner did not allow.
fn deployable(
    state: &Supervisor,
    head: &SandboxRecord,
) -> Result<(EnvironmentLimitsDto, String, SandboxPrivilegeProfile, bool)> {
    let (limits, image, profile, allow_tun) = limits_of(head)?;
    anyhow::ensure!(
        image_ok(&allowed_images(state), &image),
        "the sandbox image is not allowed on this provisioner"
    );
    Ok((limits, image, profile, allow_tun))
}

#[derive(Default, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrgHostMounts {
    #[serde(default)]
    extra_mounts: Vec<ExtraMountSpec>,
    #[serde(default)]
    sign_in_picks: Vec<SignInPickSpec>,
}

fn host_mounts_key(sandbox_id: &str) -> String {
    format!("sandbox_host_mounts:{sandbox_id}")
}

fn load_host_mounts(state: &Supervisor, sandbox_id: &str) -> OrgHostMounts {
    state
        .db
        .with(|c| {
            let raw: Option<String> = c
                .query_row(
                    "SELECT value FROM kv WHERE key=?1",
                    [host_mounts_key(sandbox_id)],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(raw
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default())
        })
        .unwrap_or_default()
}

fn parse_history(json: &str) -> Vec<SandboxRecord> {
    serde_json::from_str(json).unwrap_or_default()
}

fn sandbox_tombstones(c: &Connection, org_id: &str) -> Result<Vec<OrgRevocation>> {
    Ok(projects::revocations_of(c, org_id)?
        .into_iter()
        .filter(|r| {
            matches!(
                r.kind,
                RevocationKind::Sandbox | RevocationKind::Provisioner
            )
        })
        .collect())
}

fn store_tombstone(c: &Connection, r: &OrgRevocation) -> Result<bool> {
    Ok(c.execute(
        "INSERT INTO org_revocations(org_id,kind,subject_id,revoked_at,revocation_json) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(org_id,kind,subject_id) DO NOTHING",
        params![r.org_id, r.kind.as_str(), r.subject_id, r.revoked_at, serde_json::to_string(r)?],
    )? > 0)
}

// ---------------------------------------------------------------------------
// Storage

#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub sandbox_id: String,
    pub org_id: String,
    pub resource_id: String,
    pub history: Vec<SandboxRecord>,
    pub frozen: bool,
    pub closed_at: Option<i64>,
    pub pending: Option<String>,
    pub volumes_deleted: bool,
    relay_url: String,
    web_origin: Option<String>,
    /// Waiting for the relay's device token: `create` or `reassign`.
    pub awaiting: Option<String>,
    /// Whose repositories the work volume kept at the last reassignment.
    pub inherited_from: Option<Value>,
}

const HELD: &str = "SELECT sandbox_id,org_id,resource_id,history_json,hand_offs_frozen,closed_at,pending_action,volumes_deleted,relay_url,web_origin,awaiting_token,workspace_inherited_from FROM provisioned_sandboxes";

fn held_row(r: &rusqlite::Row) -> rusqlite::Result<Held> {
    Ok(Held {
        sandbox_id: r.get(0)?,
        org_id: r.get(1)?,
        resource_id: r.get(2)?,
        history: parse_history(&r.get::<_, String>(3)?),
        frozen: r.get(4)?,
        closed_at: r.get(5)?,
        pending: r.get(6)?,
        volumes_deleted: r.get(7)?,
        relay_url: r.get(8)?,
        web_origin: r.get(9)?,
        awaiting: r.get(10)?,
        inherited_from: r
            .get::<_, Option<String>>(11)?
            .and_then(|v| serde_json::from_str(&v).ok()),
    })
}

fn held(c: &Connection, id: &str) -> Result<Option<Held>> {
    Ok(
        c.query_row(&format!("{HELD} WHERE sandbox_id=?1"), [id], held_row)
            .optional()?,
    )
}

fn held_all(c: &Connection) -> Result<Vec<Held>> {
    Ok(
        c.prepare(&format!("{HELD} ORDER BY created_at,sandbox_id"))?
            .query_map([], held_row)?
            .collect::<rusqlite::Result<_>>()?,
    )
}

fn store_held_history(
    c: &Connection,
    id: &str,
    history: &[SandboxRecord],
    frozen: bool,
    now: i64,
) -> Result<()> {
    c.execute(
        "UPDATE provisioned_sandboxes SET history_json=?2,hand_offs_frozen=?3,updated_at=?4 WHERE sandbox_id=?1",
        params![id, serde_json::to_string(history)?, frozen, now],
    )?;
    Ok(())
}

/// The sandbox this device is (sandbox mode).
#[derive(Clone, Debug)]
pub(crate) struct Identity {
    pub sandbox_id: String,
    pub org_id: String,
    pub history: Vec<SandboxRecord>,
    pub frozen: bool,
}

pub(crate) fn identity(c: &Connection) -> Result<Option<Identity>> {
    Ok(c.query_row(
        "SELECT sandbox_id,org_id,history_json,hand_offs_frozen FROM sandbox_identity WHERE singleton=1",
        [],
        |r| {
            Ok(Identity {
                sandbox_id: r.get(0)?,
                org_id: r.get(1)?,
                history: parse_history(&r.get::<_, String>(2)?),
                frozen: r.get(3)?,
            })
        },
    )
    .optional()?)
}

fn store_identity_history(
    c: &Connection,
    history: &[SandboxRecord],
    frozen: bool,
    now: i64,
) -> Result<()> {
    let head = history.last().context("empty sandbox history")?;
    c.execute(
        "UPDATE sandbox_identity SET history_json=?1,head_json=?2,revision=?3,hand_offs_frozen=?4,updated_at=?5 WHERE singleton=1",
        params![serde_json::to_string(history)?, serde_json::to_string(head)?, head.revision, frozen, now],
    )?;
    Ok(())
}

/// Whether this device is an org sandbox. Same-owner peering is refused both
/// ways on one (docs/sandboxes.md, "Peers and the device list").
pub(crate) fn sandbox_mode(state: &Supervisor) -> bool {
    state
        .db
        .with(|c| {
            Ok(
                c.query_row("SELECT EXISTS(SELECT 1 FROM sandbox_identity)", [], |r| {
                    r.get::<_, bool>(0)
                })?,
            )
        })
        .unwrap_or(false)
}

fn delegation_row(c: &Connection) -> Result<Option<(ProvisionerDelegation, String)>> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT delegation_json,connection_id FROM sandbox_provisioner WHERE singleton=1 AND superseded=0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(json, connection)| {
        serde_json::from_str(&json)
            .ok()
            .map(|d: ProvisionerDelegation| (d, connection))
    }))
}

/// Orgs held for sandboxes, beside the orgs of attachments: the provisioner's
/// and the sandbox's own. Their org state is taken without an attachment.
pub(crate) fn held_orgs(c: &Connection) -> Result<Vec<String>> {
    let mut orgs: Vec<String> = c
        .prepare(
            "SELECT org_id FROM sandbox_provisioner UNION SELECT org_id FROM sandbox_identity",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    orgs.sort_unstable();
    orgs.dedup();
    Ok(orgs)
}

/// The org a sandbox device belongs to: one org per device.
pub(crate) fn identity_org(c: &Connection) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT org_id FROM sandbox_identity WHERE singleton=1",
        [],
        |r| r.get(0),
    )
    .optional()?)
}

/// Whether the sandbox's head record attaches `project_id` (or, with
/// `attachment`, names that attachment ID) in `org_id`: an org-managed
/// attachment this device holds.
pub(crate) fn managed(
    c: &Connection,
    org_id: &str,
    project_id: Option<&str>,
    attachment: Option<&str>,
) -> Result<bool> {
    let Some(id) = identity(c)? else {
        return Ok(false);
    };
    let Some(head) = id.history.last() else {
        return Ok(false);
    };
    Ok(id.org_id == org_id
        && head.projects.iter().any(|p| {
            project_id.is_none_or(|v| v == p.project_id)
                && attachment.is_none_or(|v| v == p.attachment_id)
        }))
}

// ---------------------------------------------------------------------------
// The provisioner and its principals

pub(crate) struct Provisioner {
    pub delegation: ProvisionerDelegation,
    pub connection_id: String,
    pub chain: VerifiedChain,
    pub tombstones: Vec<OrgRevocation>,
}

impl Provisioner {
    fn org_id(&self) -> &str {
        &self.delegation.org_id
    }
    /// The verified head of a held sandbox of this org, if its history still
    /// verifies (no tombstone, its admin still counts).
    fn head<'a>(&self, h: &'a Held, now: i64) -> Option<&'a SandboxRecord> {
        if h.org_id != self.org_id() {
            return None;
        }
        org::verify_sandbox_history(
            &self.chain,
            &h.history,
            &self.tombstones,
            Admission::Stored,
            now,
        )
        .ok()
    }
    fn is_admin(&self, p: &BrowserPrincipal) -> bool {
        self.chain.head().admins.iter().any(|a| {
            a.account_key_id == p.account_key_id
                && p.grantee_user_id.as_ref().is_none_or(|u| *u == a.user_id)
        })
    }
}

fn is_assignee(head: &SandboxRecord, p: &BrowserPrincipal) -> bool {
    head.assignee.account_key_id == p.account_key_id
        && p.grantee_user_id
            .as_ref()
            .is_none_or(|u| *u == head.assignee.user_id)
}

/// The delegation this device holds and its org's chain, when it still counts:
/// signed by the pinned owner for this device, its owner an admin of the
/// head, and no admitted `provisioner` revocation ends it.
pub(crate) fn provisioner(c: &Connection, now: i64) -> Result<Option<Provisioner>> {
    let Some((delegation, connection_id)) = delegation_row(c)? else {
        return Ok(None);
    };
    let owner: Option<String> = c.query_row(
        "SELECT account_key_id FROM device_owner_trust WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let device: Option<String> = c.query_row(
        "SELECT relay_device_id FROM device_owner_trust WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if owner.as_deref() != Some(&delegation.owner_account_key_id)
        || device.as_deref() != Some(&delegation.device_id)
    {
        return Ok(None);
    }
    let Some(stored) = projects::load_org(c, &delegation.org_id)? else {
        return Ok(None);
    };
    let chain = stored.chain;
    if org::verify_provisioner(&chain, &delegation, Admission::Stored, now).is_err() {
        return Ok(None);
    }
    let tombstones = sandbox_tombstones(c, &delegation.org_id)?;
    if org::provisioner_revoked(
        &tombstones,
        &delegation.org_id,
        &org::provisioner_hash(&delegation),
    ) {
        return Ok(None);
    }
    Ok(Some(Provisioner {
        delegation,
        connection_id,
        chain,
        tombstones,
    }))
}

fn pinned(a: &OrgAccount) -> PinnedAccount {
    PinnedAccount {
        account_key_id: a.account_key_id.clone(),
        account_public_key: a.account_public_key.clone(),
    }
}

/// A sandbox principal: an admin of the head of the provisioner's org, or the
/// assignee of the verified head of a sandbox this provisioner holds that is
/// not closed. The third part of `grants::live_account`; such a principal
/// reaches only the sandbox route class (`route`).
pub(crate) fn live_principal(
    c: &Connection,
    account_key_id: &str,
    now: i64,
) -> Result<Option<(PinnedAccount, String)>> {
    let Some(p) = provisioner(c, now)? else {
        return Ok(None);
    };
    if let Some(a) = p
        .chain
        .head()
        .admins
        .iter()
        .find(|a| a.account_key_id == account_key_id)
    {
        return Ok(Some((pinned(a), a.user_id.clone())));
    }
    for h in held_all(c)? {
        if h.closed_at.is_some() {
            continue;
        }
        if let Some(head) = p.head(&h, now) {
            if head.assignee.account_key_id == account_key_id {
                return Ok(Some((
                    pinned(&head.assignee),
                    head.assignee.user_id.clone(),
                )));
            }
        }
    }
    Ok(None)
}

/// The route class of the sandbox principal: `/api/transport/sandboxes` and
/// below. Nothing else (no thread, file or terminal route) is reachable that
/// way.
pub(crate) fn route(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    path == "/api/transport/sandboxes" || path.starts_with("/api/transport/sandboxes/")
}

/// Encrypted, signed endpoints of this module (`owner_trust::owner_endpoint`).
pub(crate) fn transport_endpoint(path: &str) -> bool {
    route(path) || path == "/api/transport/sandbox-provisioner"
}

/// `grants::authorize_path` for the sandbox route class: the owner, or a live
/// sandbox principal. Each handler then checks the role the operation needs.
pub(crate) fn authorize(state: &Supervisor, p: &BrowserPrincipal) -> Result<()> {
    if p.is_owner() {
        return Ok(());
    }
    let live = state
        .db
        .with(|c| live_principal(c, &p.account_key_id, now()))?;
    if live.is_some_and(|(_, user)| Some(user) == p.grantee_user_id) {
        return Ok(());
    }
    owner_trust::reject(403, "sandbox_forbidden")
}

/// Accounts this provisioner can vouch for as org members with the key they
/// confirmed, for hand-off targets (`org::check_hand_off_target`): signed
/// evidence only, admins of the head and members named by membership
/// certificates that verify and are not revoked (stored, or brought with the
/// request). The relay's `members` list, delivered over the tunnel, only
/// narrows it: once one arrived, an account must also be on it.
fn known_members(
    c: &Connection,
    p: &Provisioner,
    brought: &[Value],
    _now: i64,
) -> Result<Vec<OrgAccount>> {
    let mut members: Vec<OrgAccount> = p.chain.head().admins.clone();
    let revocations = Revocations::verified(&p.chain, &projects::revocations_of(c, p.org_id())?);
    let mut certificates = projects::memberships_of(c, p.org_id())?;
    certificates.extend(
        brought
            .iter()
            .take(projects::MAX_PUSH_ITEMS)
            .filter_map(|v| projects::record::<MembershipCertificate>(v).ok()),
    );
    for m in certificates {
        if org::verify_membership(&p.chain, &m, Admission::Stored).is_ok()
            && !revocations.membership_revoked(&m)
        {
            members.push(m.member);
        }
    }
    let listed: Option<String> = c
        .query_row(
            "SELECT members_json FROM sandbox_org_members WHERE org_id=?1",
            [p.org_id()],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(listed) = listed {
        let listed: Vec<OrgAccount> = serde_json::from_str(&listed).unwrap_or_default();
        members.retain(|m| {
            listed.iter().any(|l| {
                l.user_id == m.user_id
                    && l.account_key_id == m.account_key_id
                    && l.account_public_key == m.account_public_key
            })
        });
    }
    Ok(members)
}

// ---------------------------------------------------------------------------
// Offering records

/// Offer `next` to a held history. Like `org::verify_sandbox_update`, plus
/// the documented case of a held history that no longer verifies because its
/// admin was removed: a newer admin-signed revision starts a new history.
fn offer(
    chain: &VerifiedChain,
    history: &[SandboxRecord],
    next: &SandboxRecord,
    tombstones: &[OrgRevocation],
    frozen: bool,
    now: i64,
) -> org::OrgResult<SandboxUpdate> {
    let result = org::verify_sandbox_update(
        chain,
        history,
        next,
        tombstones,
        frozen,
        Admission::New,
        now,
    );
    let Some(head) = history.last() else {
        return result;
    };
    let history_stale =
        org::verify_sandbox_history(chain, history, tombstones, Admission::New, now)
            .is_err_and(|e| !matches!(e, OrgError::Revoked));
    if history_stale
        && next.revision > head.revision
        && next.org_id == head.org_id
        && next.sandbox_id == head.sandbox_id
        && next.device_id == head.device_id
        && !org::sandbox_revoked(tombstones, &next.org_id, &next.sandbox_id)
        && org::verify_sandbox_record(chain, next, Admission::New, now).is_ok()
    {
        return Ok(SandboxUpdate::Advanced {
            history: vec![next.clone()],
            hand_offs_frozen: false,
        });
    }
    result
}

/// Whether the head of `chain` counts `r`'s signer as an admin, so `r` is an
/// admin revision rather than a hand-off.
fn admin_signed(chain: &VerifiedChain, r: &SandboxRecord) -> bool {
    chain.is_admin(&r.signer_account_key_id)
        && chain
            .roster_at(r.roster_pin.revision)
            .is_some_and(|roster| {
                roster
                    .admins
                    .iter()
                    .any(|a| a.account_key_id == r.signer_account_key_id)
            })
}

enum Offered {
    Unchanged,
    Advanced,
    /// A validly signed second hand-off: the freeze flag is now set.
    Fork,
    /// An admin revision whose image the owner did not allow; the held
    /// record (and its image) stays.
    ImageNotAllowed,
}

/// Offer a record to the provisioner's held sandbox and store the result
/// (history and freeze flag). A hand-off that would advance must also give
/// the sandbox to an account `members` holds; a validly signed rival
/// hand-off freezes whoever it names.
fn offer_held(
    tx: &Connection,
    p: &Provisioner,
    h: &Held,
    next: &SandboxRecord,
    members: &[OrgAccount],
    images: &[String],
    now: i64,
) -> Result<std::result::Result<Offered, OrgError>> {
    let hand_off = !admin_signed(&p.chain, next);
    if !hand_off && next.provisioner_device_id.as_deref() != Some(&p.delegation.device_id) {
        return Ok(Err(OrgError::InvalidField("provisionerDeviceId")));
    }
    if !record_image_ok(images, next) {
        return Ok(Ok(Offered::ImageNotAllowed));
    }
    let mut result = offer(&p.chain, &h.history, next, &p.tombstones, h.frozen, now);
    if hand_off && matches!(result, Ok(SandboxUpdate::Advanced { .. })) {
        if let Err(e) = org::check_hand_off_target(next, members) {
            result = Err(e);
        }
    }
    store_offer(result, hand_off, h.frozen, |history, frozen| {
        store_held_history(tx, &h.sandbox_id, history, frozen, now)
    })
}

/// The freeze flag is cleared only when an admin revision advances the
/// history; a fork sets it (`set_frozen`).
fn store_offer(
    result: org::OrgResult<SandboxUpdate>,
    hand_off: bool,
    frozen: bool,
    mut store: impl FnMut(&[SandboxRecord], bool) -> Result<()>,
) -> Result<std::result::Result<Offered, OrgError>> {
    match result {
        Ok(SandboxUpdate::Unchanged) => Ok(Ok(Offered::Unchanged)),
        Ok(SandboxUpdate::Advanced {
            history,
            hand_offs_frozen,
        }) => {
            store(&history, if hand_off { frozen } else { hand_offs_frozen })?;
            Ok(Ok(Offered::Advanced))
        }
        Err(OrgError::SandboxConflict {
            hand_off_fork: true,
        }) => Ok(Ok(Offered::Fork)),
        Err(e) => Ok(Err(e)),
    }
}

// ---------------------------------------------------------------------------
// Org state (`projects::ingest`)

/// `members` of the provisioner's org state: `[{userId, accountKeyId,
/// accountPublicKey}]`, the org's live members whose current key an admin
/// confirmed, which replace the held list. Entries whose key ID is not the
/// hash of their key are dropped.
/// `provisioner` of P's org state (the relay's frame only): `null`, or a
/// delegation other than this device's, means the org has another (or no)
/// provisioner. P stands down: no sandbox principal and no request for that
/// org (`409 provisioner_inactive`), its held tokens dropped; the containers
/// keep running for the next provisioner. Naming this delegation again
/// resumes it.
pub(crate) fn ingest_designation(
    c: &Connection,
    states: &[&projects::OrgStateInput],
    report: &mut IngestReport,
) -> Result<()> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT org_id,delegation_json FROM sandbox_provisioner WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((org_id, json)) = row else {
        return Ok(());
    };
    let Ok(ours) = serde_json::from_str::<ProvisionerDelegation>(&json) else {
        return Ok(());
    };
    for state in states {
        let (Some(org), Some(designation)) = (&state.org_id, &state.provisioner) else {
            continue;
        };
        if *org != org_id {
            continue;
        }
        let named =
            serde_json::from_value::<ProvisionerDelegation>(designation["delegation"].clone())
                .is_ok_and(|d| org::provisioner_hash(&d) == org::provisioner_hash(&ours));
        let changed = c.execute(
            "UPDATE sandbox_provisioner SET superseded=?1 WHERE singleton=1 AND superseded<>?1",
            [!named],
        )?;
        if changed > 0 {
            report.changed = true;
            if !named {
                tracing::warn!(org_id = %org, "another device provisions this org's sandboxes now; standing down");
                let db = c.path().unwrap_or_default().to_owned();
                tokens().retain(|(path, _), _| *path != db);
            }
        }
    }
    Ok(())
}

pub(crate) fn ingest_members(
    c: &Connection,
    states: &[&projects::OrgStateInput],
    now: i64,
) -> Result<()> {
    let Some((d, _)) = delegation_row(c)? else {
        return Ok(());
    };
    for state in states {
        let (Some(org_id), Some(members)) = (&state.org_id, &state.members) else {
            continue;
        };
        if *org_id != d.org_id {
            continue;
        }
        let accounts: Vec<OrgAccount> = members
            .iter()
            .take(projects::MAX_PUSH_ITEMS)
            .filter_map(|m| {
                let account = OrgAccount {
                    user_id: m["userId"].as_str()?.to_owned(),
                    label: String::new(),
                    account_key_id: m["accountKeyId"].as_str()?.to_owned(),
                    account_public_key: m["accountPublicKey"].as_str()?.to_owned(),
                };
                (org::account_key_id(&account.account_public_key).ok()? == account.account_key_id
                    && !account.user_id.is_empty())
                .then_some(account)
            })
            .collect();
        c.execute(
            "INSERT INTO sandbox_org_members(org_id,members_json,received_at) VALUES(?1,?2,?3) ON CONFLICT(org_id) DO UPDATE SET members_json=excluded.members_json,received_at=excluded.received_at",
            params![org_id, serde_json::to_string(&accounts)?, now],
        )?;
    }
    Ok(())
}

/// One entry of the relay's `sandboxRecords`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SandboxState {
    sandbox_id: String,
    #[serde(default)]
    history: Vec<Value>,
    #[serde(default)]
    hand_off_forks: Vec<Value>,
}

/// The sandbox history a revocation is checked against: the provisioner's
/// held sandbox or this device's own.
fn history_for(
    c: &Connection,
    org_id: &str,
    sandbox_id: &str,
) -> Result<Option<Vec<SandboxRecord>>> {
    if let Some(h) = held(c, sandbox_id)? {
        if h.org_id == org_id {
            return Ok(Some(h.history));
        }
    }
    Ok(identity(c)?
        .filter(|i| i.org_id == org_id && i.sandbox_id == sandbox_id)
        .map(|i| i.history))
}

/// Verify a `sandbox` revocation (`Admission::New`) against the held history
/// and keep it as a tombstone. On the provisioner the sandbox is then closed:
/// an admin's revocation asks for its volumes to be deleted, the assignee's
/// for a stop that keeps them. Answers whether the signer is an admin.
pub(crate) fn admit_sandbox_revocation(
    c: &Connection,
    chain: &VerifiedChain,
    r: &OrgRevocation,
    now: i64,
) -> Result<std::result::Result<bool, OrgError>> {
    let Some((sandbox_id, _)) = r.subject_id.split_once('/') else {
        return Ok(Err(OrgError::InvalidField("subjectId")));
    };
    let Some(history) = history_for(c, &r.org_id, sandbox_id)? else {
        return Ok(Err(OrgError::InvalidField("subjectId")));
    };
    if let Err(e) =
        org::verify_sandbox_revocation(chain, sandbox_id, &history, r, Admission::New, now)
    {
        return Ok(Err(e));
    }
    let by_admin = chain.is_admin(&r.signer_account_key_id);
    store_tombstone(c, r)?;
    c.execute(
        "UPDATE provisioned_sandboxes SET closed_at=COALESCE(closed_at,?2), pending_action=CASE WHEN volumes_deleted THEN NULL WHEN ?3 THEN 'delete' ELSE COALESCE(pending_action,'close') END, updated_at=?2 WHERE sandbox_id=?1 AND org_id=?4",
        params![sandbox_id, now, by_admin, r.org_id],
    )?;
    Ok(Ok(by_admin))
}

/// `sandboxRevocations` and `provisionerRevocations` of an org-state push.
/// Only those that end something this device holds are taken.
pub(crate) fn ingest_revocations(
    c: &Connection,
    orgs: &std::collections::BTreeMap<String, projects::StoredOrg>,
    sandbox: &[OrgRevocation],
    provisioner: &[OrgRevocation],
    report: &mut IngestReport,
    now: i64,
) -> Result<()> {
    let ours = delegation_row(c)?.map(|(d, _)| (d.org_id.clone(), org::provisioner_hash(&d)));
    // A closed org ends every sandbox record: P stops and closes its
    // sandboxes (volumes kept).
    if let Some((org_id, _)) = &ours {
        if orgs.get(org_id).is_some_and(|o| o.chain.is_closed()) {
            let closed = c.execute(
                "UPDATE provisioned_sandboxes SET closed_at=?2, pending_action=CASE WHEN volumes_deleted THEN NULL ELSE COALESCE(pending_action,'close') END, updated_at=?2 WHERE org_id=?1 AND closed_at IS NULL",
                params![org_id, now],
            )?;
            if closed > 0 {
                report.changed = true;
                report.sandbox_actions = true;
            }
        }
    }
    for r in provisioner {
        let Some(stored) = orgs.get(&r.org_id) else {
            report.refuse("revocation", Some(&r.org_id), "org_unknown");
            continue;
        };
        if ours.as_ref() != Some(&(r.org_id.clone(), r.subject_id.clone())) {
            report.refuse("revocation", Some(&r.org_id), "revocation_mismatch");
            continue;
        }
        if let Err(e) = org::verify_provisioner_revocation(&stored.chain, r, Admission::New, now) {
            report.refuse("revocation", Some(&r.org_id), e.code());
            continue;
        }
        if store_tombstone(c, r)? {
            report.accept();
        } else {
            report.unchanged += 1;
        }
    }
    for r in sandbox {
        let Some(stored) = orgs.get(&r.org_id) else {
            report.refuse("revocation", Some(&r.org_id), "org_unknown");
            continue;
        };
        let held: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM org_revocations WHERE org_id=?1 AND kind='sandbox' AND subject_id=?2)",
            params![r.org_id, r.subject_id],
            |row| row.get(0),
        )?;
        if held {
            report.unchanged += 1;
            continue;
        }
        match admit_sandbox_revocation(c, &stored.chain, r, now)? {
            Ok(_) => {
                report.accept();
                report.sandbox_actions = true;
            }
            Err(e) => report.refuse("revocation", Some(&r.org_id), e.code()),
        }
    }
    Ok(())
}

/// `sandboxRecords` of an org-state push: each history (then its rival
/// hand-offs) is offered revision by revision to the provisioner's held
/// sandbox or to this device's identity.
pub(crate) fn ingest_records(
    c: &Connection,
    orgs: &std::collections::BTreeMap<String, projects::StoredOrg>,
    values: &[Value],
    images: &[String],
    report: &mut IngestReport,
    now: i64,
) -> Result<()> {
    for value in values.iter().take(projects::MAX_PUSH_ITEMS) {
        let Ok(entry) = serde_json::from_value::<SandboxState>(value.clone()) else {
            report.refuse("sandbox", None, "org_record_malformed");
            continue;
        };
        let records: Vec<SandboxRecord> = entry
            .history
            .iter()
            .chain(entry.hand_off_forks.iter())
            .take(org::MAX_SANDBOX_HISTORY * 2)
            .filter_map(|v| projects::record::<SandboxRecord>(v).ok())
            .collect();
        for next in &records {
            if next.sandbox_id != entry.sandbox_id {
                report.refuse("sandbox", Some(&next.org_id), "sandbox_record_mismatch");
                continue;
            }
            let Some(stored) = orgs.get(&next.org_id) else {
                report.refuse("sandbox", Some(&next.org_id), "org_unknown");
                continue;
            };
            let outcome =
                if let Some(h) = held(c, &next.sandbox_id)?.filter(|h| h.org_id == next.org_id) {
                    let Some(p) = provisioner(c, now)?.filter(|p| p.org_id() == next.org_id) else {
                        report.refuse("sandbox", Some(&next.org_id), "provisioner_inactive");
                        continue;
                    };
                    let members = known_members(c, &p, &[], now)?;
                    let outcome = offer_held(c, &p, &h, next, &members, images, now)?;
                    if matches!(outcome, Ok(Offered::Advanced)) {
                        // A new assignee: stop the container now and wait
                        // for the rotated token (`reconcile`).
                        if mark_reassignment(c, &h, now)? {
                            report.sandbox_actions = true;
                        }
                    }
                    outcome
                } else if let Some(id) = identity(c)?
                    .filter(|i| i.sandbox_id == next.sandbox_id && i.org_id == next.org_id)
                {
                    let tombstones = sandbox_tombstones(c, &id.org_id)?;
                    let hand_off = !admin_signed(&stored.chain, next);
                    store_offer(
                        offer(
                            &stored.chain,
                            &id.history,
                            next,
                            &tombstones,
                            id.frozen,
                            now,
                        ),
                        hand_off,
                        id.frozen,
                        |history, frozen| store_identity_history(c, history, frozen, now),
                    )?
                } else {
                    report.refuse("sandbox", Some(&next.org_id), "sandbox_unknown");
                    continue;
                };
            match outcome {
                Ok(Offered::Unchanged) => report.unchanged += 1,
                Ok(Offered::Advanced) => report.accept(),
                Ok(Offered::Fork) => {
                    set_frozen(c, &next.sandbox_id)?;
                    report.changed = true;
                    report.refuse("sandbox", Some(&next.org_id), "sandbox_record_conflict");
                }
                Ok(Offered::ImageNotAllowed) => {
                    report.refuse("sandbox", Some(&next.org_id), "sandbox_image_not_allowed")
                }
                Err(e) => report.refuse("sandbox", Some(&next.org_id), e.code()),
            }
        }
    }
    Ok(())
}

/// After `h`'s history advanced: when its head now names another assignee
/// than the revision before, the container waits for the rotated token
/// (`awaiting_token = 'reassign'`) and is stopped by `reconcile`. Whether the
/// work volume stays is the head record's signed `keepWorkspace`. Answers
/// whether a reassignment is now pending.
fn mark_reassignment(c: &Connection, h: &Held, now: i64) -> Result<bool> {
    let Some(after) = held(c, &h.sandbox_id)? else {
        return Ok(false);
    };
    let (Some(before), Some(head)) = (h.history.last(), after.history.last()) else {
        return Ok(false);
    };
    if before.assignee.account_key_id == head.assignee.account_key_id && after.awaiting.is_none() {
        return Ok(false);
    }
    set_reassignment(c, &h.sandbox_id, now)?;
    Ok(true)
}

fn set_reassignment(c: &Connection, sandbox_id: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE provisioned_sandboxes SET awaiting_token=CASE WHEN awaiting_token='create' THEN 'create' ELSE 'reassign' END, updated_at=?2 WHERE sandbox_id=?1",
        params![sandbox_id, now],
    )?;
    Ok(())
}

/// A hand-off fork: the previous assignee signed two. Hand-offs stay frozen
/// until an admin signs a newer revision.
fn set_frozen(c: &Connection, sandbox_id: &str) -> Result<()> {
    c.execute(
        "UPDATE provisioned_sandboxes SET hand_offs_frozen=1 WHERE sandbox_id=?1",
        [sandbox_id],
    )?;
    c.execute(
        "UPDATE sandbox_identity SET hand_offs_frozen=1 WHERE sandbox_id=?1",
        [sandbox_id],
    )?;
    tracing::warn!(sandbox_id, "sandbox hand-off fork: hand-offs frozen");
    Ok(())
}

/// The first roster chain of a sandbox's org: the device holds no chain yet,
/// so the rosters of the push must verify from revision 1 and contain the pin
/// of the record the keeper installed (local authority).
pub(crate) fn bootstrap_chain(
    c: &Connection,
    rosters: &[org::Roster],
    report: &mut IngestReport,
    now: i64,
) -> Result<()> {
    let Some(id) = identity(c)? else {
        return Ok(());
    };
    if projects::load_org(c, &id.org_id)?.is_some() {
        return Ok(());
    }
    let Some(first) = id.history.first() else {
        return Ok(());
    };
    let mine: Vec<org::Roster> = rosters
        .iter()
        .filter(|r| r.org_id == id.org_id)
        .cloned()
        .collect();
    if mine.is_empty() {
        return Ok(());
    }
    match VerifiedChain::verify(&mine, Some(&first.roster_pin)) {
        Ok(chain) => {
            for r in chain.revisions() {
                projects::store_roster(c, r)?;
            }
            projects::store_owner_pin(c, &id.org_id, &first.roster_pin, now, true)?;
            report.accept();
        }
        Err(e) => report.refuse("roster", Some(&id.org_id), e.code()),
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Sandbox mode: install and org-managed attachments

/// Where the container keeper keeps the record it was given at first boot
/// (`distribution::container::pending_sandbox_record`), beside the database.
fn pending_path(state: &Supervisor) -> std::path::PathBuf {
    state
        .config
        .database_url
        .with_file_name("sandbox-record.pending.json")
}

/// Install the pending sandbox record. It arrived through the container
/// environment, which only local authority sets, so it names the sandbox, its
/// org and its device without a chain. It counts for nothing until the org's
/// roster chain arrives and it verifies there. Its assignee must be the
/// account this database is bound to.
pub(crate) fn install_pending(state: &Supervisor) -> Result<bool> {
    if !container_mode() {
        return Ok(false);
    }
    install_pending_file(state)
}

/// Whether this Supervisor runs under `pockymoe container-run`, the only place
/// a pending sandbox record comes from.
pub(crate) fn container_mode() -> bool {
    std::env::var("POCKYMOE_MANAGED_SERVICE").as_deref()
        == Ok(crate::distribution::service::CONTAINER)
}

pub(crate) fn install_pending_file(state: &Supervisor) -> Result<bool> {
    let path = pending_path(state);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(false);
    };
    let value: Value = serde_json::from_str(&text).context("unreadable pending sandbox record")?;
    let installed = state
        .db
        .with(|c| install_record(c, &value["record"], now()))?;
    std::fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    Ok(installed)
}

pub(crate) fn install_record(c: &Connection, value: &Value, now: i64) -> Result<bool> {
    let r: SandboxRecord = projects::record(value).or_else(org_reject)?;
    resource_id(&r.sandbox_id)?;
    let owner: Option<(Option<String>, Option<String>)> = c
        .query_row(
            "SELECT account_key_id,account_public_key FROM device_owner_trust WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let bound = owner.is_some_and(|(id, key)| {
        id.as_deref() == Some(&r.assignee.account_key_id)
            && key.as_deref() == Some(&r.assignee.account_public_key)
    });
    if !bound {
        tracing::warn!("the pending sandbox record names another assignee than the bound account; not installed");
        return owner_trust::reject(409, "sandbox_assignee_mismatch");
    }
    let device: Option<String> = c.query_row(
        "SELECT relay_device_id FROM device_owner_trust WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if device.is_some_and(|d| !d.is_empty() && d != r.device_id) {
        tracing::warn!("the pending sandbox record names another device; not installed");
        return owner_trust::reject(409, "sandbox_device_mismatch");
    }
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    if let Some(existing) = identity(&tx)? {
        if existing.sandbox_id != r.sandbox_id || existing.org_id != r.org_id {
            tracing::warn!("this device already is another sandbox; the pending record is ignored");
            return owner_trust::reject(409, "sandbox_identity_exists");
        }
        return Ok(false);
    }
    let attached_elsewhere: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_attachments WHERE org_id<>?1)",
        [&r.org_id],
        |row| row.get(0),
    )?;
    if attached_elsewhere {
        tracing::warn!("attachments of another org are dropped: a sandbox serves its own org");
    }
    let history = vec![r.clone()];
    tx.execute(
        "INSERT INTO sandbox_identity(singleton,sandbox_id,org_id,device_id,revision,history_json,head_json,hand_offs_frozen,installed_at,updated_at) VALUES(1,?1,?2,?3,?4,?5,?6,0,?7,?7)",
        params![r.sandbox_id, r.org_id, r.device_id, r.revision, serde_json::to_string(&history)?, serde_json::to_string(&r)?, now],
    )?;
    tx.commit()?;
    tracing::info!(sandbox_id = %r.sandbox_id, org_id = %r.org_id, "sandbox identity installed");
    Ok(true)
}

/// The org-managed attachments a sandbox device honours: the projects of its
/// head record while that history verifies against the stored chain
/// (`Admission::Stored`), no tombstone ends it, the record names this device
/// and its assignee is the bound account. Each is whole-device, owned by the
/// assignee for approvals and revocations.
pub(crate) fn managed_attachments(
    c: &Connection,
    chain: &VerifiedChain,
    owner: &AccountKey,
    device: &str,
    now: i64,
) -> Result<Vec<Attachment>> {
    let Some(id) = identity(c)? else {
        return Ok(Vec::new());
    };
    if id.org_id != chain.org_id() {
        return Ok(Vec::new());
    }
    let tombstones = sandbox_tombstones(c, &id.org_id)?;
    let Ok(head) =
        org::verify_sandbox_history(chain, &id.history, &tombstones, Admission::Stored, now)
    else {
        return Ok(Vec::new());
    };
    if head.device_id != device || head.assignee.account_key_id != owner.account_key_id {
        return Ok(Vec::new());
    }
    Ok(head
        .projects
        .iter()
        .map(|p| Attachment {
            version: 1,
            attachment_id: p.attachment_id.clone(),
            device_id: head.device_id.clone(),
            owner_account_key_id: owner.account_key_id.clone(),
            org_id: head.org_id.clone(),
            project_id: p.project_id.clone(),
            roster_pin: head.roster_pin.clone(),
            scope: AttachmentScope::Device,
            workspace_id: None,
            ceiling: p.ceiling,
            // Sessions here run on the assignee's own harness subscriptions:
            // anything above read needs the assignee's approval.
            require_approval: p.require_approval || above_read(&p.ceiling),
            created_at: head.issued_at,
            expires_at: None,
            // Not owner-signed: the sandbox record is the authority.
            signature: String::new(),
        })
        .collect())
}

/// A ceiling that lets members do more than read: control threads, write
/// files or start conversations.
pub(crate) fn above_read(c: &org::Ceiling) -> bool {
    c.thread_access == org::ThreadAccess::Control
        || c.workspace_access == org::WorkspaceAccess::Write
        || c.can_create_threads
}

/// `org::project_access` for org-managed attachments, whose authority is the
/// verified sandbox record rather than an owner signature: the member's newest
/// valid certificate for the project, the owner's (assignee's) approval when
/// the record asks for one, and no `attachment` or `project` revocation.
pub(crate) fn managed_access(
    state: &org::OrgState,
    owner: &AccountKey,
    member: org::Member,
) -> Vec<ProjectAccess> {
    let (chain, managed) = (state.chain, state.attachments);
    if chain.is_closed() || managed.is_empty() {
        return Vec::new();
    }
    let revocations = Revocations::verified(chain, state.revocations);
    let mut rows = Vec::new();
    for a in managed {
        if a.org_id != chain.org_id() || revocations.attachment_revoked(a) {
            continue;
        }
        let newest = state
            .memberships
            .iter()
            .filter(|c| {
                c.project_id == a.project_id
                    && c.member.user_id == member.user_id
                    && c.member.account_key_id == member.account_key_id
                    && org::verify_membership(chain, c, Admission::Stored).is_ok()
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
                .any(|p| org::verify_approval(owner, a, certificate, p).is_ok())
        {
            continue;
        }
        rows.push(ProjectAccess {
            org_id: a.org_id.clone(),
            project_id: a.project_id.clone(),
            attachment_id: a.attachment_id.clone(),
            role: certificate.role,
            access: org::attachment_access(a, certificate.role),
        });
    }
    rows
}

/// Owner-only `GET /api/sandbox` on a sandbox device.
fn sandbox_view(state: &Supervisor) -> Result<Value> {
    state.db.with(|c| {
        let Some(id) = identity(c)? else {
            return owner_trust::reject(404, "sandbox_missing");
        };
        let enrolled: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM device_certificates)",
            [],
            |r| r.get(0),
        )?;
        let chain = projects::load_org(c, &id.org_id)?.map(|s| s.chain);
        let owner = projects::owner_key(c)?;
        let device = owner_trust::device_id(c).ok();
        let verified = match (&chain, &owner, &device) {
            (Some(chain), Some(owner), Some(device)) => {
                managed_attachments(c, chain, owner, device, now())?
            }
            _ => Vec::new(),
        };
        let tombstones = sandbox_tombstones(c, &id.org_id)?;
        Ok(json!({
            "sandboxId": id.sandbox_id,
            "orgId": id.org_id,
            "record": id.history.last(),
            "history": id.history,
            "handOffsFrozen": id.frozen,
            "revoked": org::sandbox_revoked(&tombstones, &id.org_id, &id.sandbox_id),
            "chainHeld": chain.is_some(),
            "enrolled": enrolled,
            "orgManagedAttachments": verified.iter().map(|a| json!({"attachmentId":a.attachment_id,"projectId":a.project_id,"ceiling":a.ceiling,"requireApproval":a.require_approval})).collect::<Vec<_>>(),
        }))
    })
}

pub(crate) async fn sandbox_endpoint(State(state): State<Arc<Supervisor>>) -> Response {
    owner_trust::response(sandbox_view(&state))
}

/// Owner-only `DELETE /api/sandbox`: on a device that is not a sandbox
/// container, forget a sandbox identity (installed by mistake, or left from
/// a state that is no longer one). Refused inside the container.
pub(crate) fn remove_identity(state: &Supervisor, container: bool) -> Result<Value> {
    if container {
        return owner_trust::reject(409, "sandbox_container");
    }
    state.db.with(|c| {
        c.execute("DELETE FROM sandbox_identity", [])?;
        crate::grants::revoke_orphans(c, now())?;
        Ok(json!({}))
    })
}

pub(crate) async fn sandbox_delete_endpoint(State(state): State<Arc<Supervisor>>) -> Response {
    let result = remove_identity(&state, container_mode());
    if result.is_ok() {
        crate::ports::close_unauthorized(&state);
        crate::secure_transport::invalidate_unauthorized_channels(&state);
    }
    owner_trust::response(result)
}

// ---------------------------------------------------------------------------
// Heartbeat (sandbox mode)

/// The coarse `sandboxStatus` an admin sees (design §7.3): enrolment, each
/// harness's sign-in state, and the cheap git summary. No names, paths or
/// accounts. Cached for a minute, so the 3-second heartbeat runs no tools.
pub(crate) async fn heartbeat_status(state: &Supervisor) -> Option<Value> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(String, Instant, Value)>> = Mutex::new(None);
    if !sandbox_mode(state) {
        return None;
    }
    let key = state.config.database_url.to_string_lossy().into_owned();
    if let Some((cached_key, at, value)) = CACHE.lock().unwrap().as_ref() {
        if *cached_key == key && at.elapsed() < Duration::from_secs(60) {
            return Some(value.clone());
        }
    }
    let enrolled = state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM device_certificates)",
                [],
                |r| r.get::<_, bool>(0),
            )?)
        })
        .unwrap_or(false);
    let jobs = state.management_jobs.lock().unwrap().clone();
    let harnesses: Vec<Value> =
        pockymoe_runtime::acp::builtin_agents(state.config.acp_command.as_deref())
            .into_iter()
            .filter(|d| d.sign_in_command.is_some())
            .take(32)
            .map(|d| {
                let job = jobs.get(&d.id);
                let sign_in = match job {
                    Some(j) if j["action"] == "signIn" && j["signedIn"] == true => "signedIn",
                    Some(j) if j["action"] == "signIn" && j["signedIn"] == false => "needed",
                    _ if state.harness_sign_in_error(&d.id).is_some() => "needed",
                    _ => "unknown",
                };
                json!({"id": d.id, "signIn": sign_in})
            })
            .collect();
    let git = state
        .git_state_summary()
        .await
        .ok()
        .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    let value = json!({"enrolled": enrolled, "harnesses": harnesses, "git": git});
    *CACHE.lock().unwrap() = Some((key, Instant::now(), value.clone()));
    Some(value)
}

/// The capabilities this device reports: every device can be designated a
/// provisioner; a sandbox says so.
pub(crate) fn capabilities(state: &Supervisor) -> Value {
    if sandbox_mode(state) {
        json!(["projects", "sandbox"])
    } else {
        json!(["projects", "sandbox-provisioner"])
    }
}

/// Ask the relay for the org state of the orgs held for sandboxes: the relay
/// pushes it on connect too; this covers a device that installed its
/// identity or delegation since.
pub(crate) fn request_org_state(state: &Supervisor) {
    let orgs = state.db.with(held_orgs).unwrap_or_default();
    for org in orgs {
        crate::peer_link::send_to_relay(
            state,
            json!({"type": "relay.org-state.request", "orgId": org}),
        );
    }
}

// ---------------------------------------------------------------------------
// Provisioner endpoints

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DesignateInput {
    pub delegation: Value,
    #[serde(default)]
    pub rosters: Vec<Value>,
    pub connection_id: String,
}

fn provisioner_view(c: &Connection, now: i64) -> Result<Value> {
    let Some((d, connection_id)) = delegation_row(c)? else {
        return Ok(Value::Null);
    };
    let active = provisioner(c, now)?.is_some();
    Ok(json!({
        "orgId": d.org_id,
        "deviceId": d.device_id,
        "connectionId": connection_id,
        "connectionLabel": d.connection_label,
        "provisionerHash": org::provisioner_hash(&d),
        "active": active,
        "delegation": d,
    }))
}

/// `PUT /api/transport/sandbox-provisioner`, owner only: accept the owner's
/// delegation for this device and one of its Dokploy connections.
pub(crate) fn designate(
    state: &Supervisor,
    p: &BrowserPrincipal,
    input: &DesignateInput,
) -> Result<Value> {
    if !p.is_owner() {
        return owner_trust::reject(403, "owner_required");
    }
    let d: ProvisionerDelegation = projects::record(&input.delegation).or_else(org_reject)?;
    let connection = state
        .environments
        .get_connection(&input.connection_id)
        .or_else(|_| owner_trust::reject(404, "connection_not_found"))?;
    if !connection.serves(pockymoe_protocol::ConnectionPurpose::Sandboxes) {
        return owner_trust::reject(409, "connection_not_for_sandboxes");
    }
    if input.rosters.len() as u64 > org::MAX_ROSTER_REVISIONS {
        return owner_trust::reject(400, "roster_too_long");
    }
    let rosters = projects::parse_rosters(&input.rosters).or_else(org_reject)?;
    let now = now();
    state.db.with(|c| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        let Some(owner) = projects::owner_key(&tx)? else {
            return owner_trust::reject(409, "device_not_bound");
        };
        let device = owner_trust::device_id(&tx)?;
        if d.owner_account_key_id != owner.account_key_id {
            return org_reject(OrgError::WrongOwner);
        }
        if d.device_id != device {
            return org_reject(OrgError::WrongDevice);
        }
        if identity(&tx)?.is_some() {
            return owner_trust::reject(409, "sandbox_device");
        }
        if let Some((existing, _)) = delegation_row(&tx)? {
            let in_use: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM provisioned_sandboxes WHERE org_id=?1 AND volumes_deleted=0)",
                [&existing.org_id],
                |r| r.get(0),
            )?;
            if existing.org_id != d.org_id && in_use {
                return owner_trust::reject(409, "provisioner_in_use");
            }
        }
        let chain = projects::chain_for(&tx, &d.org_id, &rosters, &d.roster_pin, now)?;
        if let Err(e) = org::verify_provisioner(&chain, &d, Admission::New, now) {
            return org_reject(e);
        }
        let tombstones = sandbox_tombstones(&tx, &d.org_id)?;
        if org::provisioner_revoked(&tombstones, &d.org_id, &org::provisioner_hash(&d)) {
            return org_reject(OrgError::Revoked);
        }
        tx.execute(
            "INSERT INTO sandbox_provisioner(singleton,org_id,delegation_json,connection_id,created_at) VALUES(1,?1,?2,?3,?4) ON CONFLICT(singleton) DO UPDATE SET org_id=excluded.org_id,delegation_json=excluded.delegation_json,connection_id=excluded.connection_id,created_at=excluded.created_at,superseded=0",
            params![d.org_id, serde_json::to_string(&d)?, input.connection_id, now],
        )?;
        let view = provisioner_view(&tx, now)?;
        tx.commit()?;
        Ok(json!({"provisioner": view}))
    })
}

/// `DELETE /api/transport/sandbox-provisioner`, owner only. The sandboxes
/// and their resources stay; designating this device again resumes them.
pub(crate) fn undesignate(state: &Supervisor, p: &BrowserPrincipal) -> Result<Value> {
    if !p.is_owner() {
        return owner_trust::reject(403, "owner_required");
    }
    state.db.with(|c| {
        c.execute("DELETE FROM sandbox_provisioner", [])?;
        crate::grants::revoke_orphans(c, now())?;
        Ok(json!({}))
    })
}

fn view(h: &Held, head: Option<&SandboxRecord>, resource: Option<SandboxResourceDto>) -> Value {
    json!({
        "sandboxId": h.sandbox_id,
        "orgId": h.org_id,
        "resourceId": h.resource_id,
        "record": head.or(h.history.last()),
        "verified": head.is_some(),
        "history": h.history,
        "handOffsFrozen": h.frozen,
        "closed": h.closed_at.is_some(),
        "closedAt": h.closed_at,
        "pendingAction": h.pending,
        "volumesDeleted": h.volumes_deleted,
        "workspaceInheritedFrom": h.inherited_from,
        "resource": resource,
    })
}

/// `GET /api/transport/sandboxes`: the owner sees every held sandbox, an
/// admin those of the org, an assignee their own.
pub(crate) fn list(state: &Supervisor, p: &BrowserPrincipal) -> Result<Value> {
    let manager = state.environments.sandboxes();
    state.db.with(|c| {
        let now = now();
        let prov = provisioner(c, now)?;
        let admin = prov.as_ref().is_some_and(|v| v.is_admin(p));
        if !p.is_owner() && prov.is_none() {
            return owner_trust::reject(403, "sandbox_forbidden");
        }
        let mut out = Vec::new();
        for h in held_all(c)? {
            let head = prov.as_ref().and_then(|v| v.head(&h, now));
            let visible = p.is_owner()
                || (admin && prov.as_ref().is_some_and(|v| v.org_id() == h.org_id))
                || (h.closed_at.is_none() && head.is_some_and(|r| is_assignee(r, p)));
            if visible {
                out.push(view(&h, head, manager.get(&h.resource_id).ok()));
            }
        }
        Ok(json!({"provisioner": provisioner_view(c, now)?, "sandboxes": out}))
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateInput {
    pub record: Value,
    /// The held history ending with `record`, for a sandbox that already
    /// exists (a new provisioner adopting it); its first revision must be
    /// admin-signed.
    #[serde(default)]
    pub history: Vec<Value>,
    #[serde(default)]
    pub rosters: Vec<Value>,
    pub relay_url: String,
    #[serde(default)]
    pub web_origin: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Optional host directory mounts (provisioner owner only).
    #[serde(default)]
    pub extra_mounts: Vec<ExtraMountSpec>,
    /// Optional host AI sign-in mounts (provisioner owner only).
    #[serde(default)]
    pub sign_in_picks: Vec<SignInPickSpec>,
}

/// What an endpoint leaves running after it answers.
#[derive(Debug)]
pub(crate) enum Job {
    Start(String),
    Stop(String),
    Rebuild(String),
    /// Use the device token the relay delivered, if one is there.
    Token(String),
    Reconcile,
}

fn live_provisioner(c: &Connection, rosters: &[Value], now: i64) -> Result<Provisioner> {
    if let Some((d, _)) = delegation_row(c)? {
        if !rosters.is_empty() {
            projects::offer_rosters(c, &d.org_id, rosters, now)?;
        }
    }
    match provisioner(c, now)? {
        Some(p) => Ok(p),
        None => owner_trust::reject(409, "provisioner_inactive"),
    }
}

/// `POST /api/transport/sandboxes`, admins: record a new sandbox from its
/// admin-signed record and the device token the relay minted, then start it.
pub(crate) async fn create(
    state: &Supervisor,
    p: &BrowserPrincipal,
    input: &CreateInput,
) -> Result<(Value, Option<Job>)> {
    let r: SandboxRecord = projects::record(&input.record).or_else(org_reject)?;
    let resource = resource_id(&r.sandbox_id)?;
    let mut history: Vec<SandboxRecord> = input
        .history
        .iter()
        .take(org::MAX_SANDBOX_HISTORY + 1)
        .map(|v| projects::record(v).or_else(org_reject))
        .collect::<Result<_>>()?;
    if history.is_empty() {
        history.push(r.clone());
    }
    if history.last().map(org::sandbox_record_hash) != Some(org::sandbox_record_hash(&r)) {
        return org_reject(OrgError::SandboxMismatch);
    }
    let now = now();
    let images = allowed_images(state);
    let (connection_id, existing) = state.db.with(|c| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        let prov = live_provisioner(&tx, &input.rosters, now)?;
        if !prov.is_admin(p) {
            return owner_trust::reject(403, "sandbox_forbidden");
        }
        if (!input.extra_mounts.is_empty() || !input.sign_in_picks.is_empty()) && !p.is_owner() {
            return owner_trust::reject(403, "owner_required");
        }
        if r.org_id != prov.org_id() {
            return org_reject(OrgError::OrgMismatch);
        }
        if r.provisioner_device_id.as_deref() != Some(&prov.delegation.device_id) || r.spec.is_none() {
            return owner_trust::reject(409, "provisioner_mismatch");
        }
        if org::sandbox_revoked(&prov.tombstones, &r.org_id, &r.sandbox_id) {
            return org_reject(OrgError::Revoked);
        }
        if let Err(e) =
            org::verify_sandbox_history(&prov.chain, &history, &prov.tombstones, Admission::New, now)
        {
            return org_reject(e);
        }
        if !record_image_ok(&images, &r) {
            return owner_trust::reject(409, "sandbox_image_not_allowed");
        }
        if let Some(h) = held(&tx, &r.sandbox_id)? {
            if h.history.last().map(org::sandbox_record_hash) != Some(org::sandbox_record_hash(&r)) {
                return owner_trust::reject(409, "sandbox_exists");
            }
            return Ok((prov.connection_id, true));
        }
        tx.execute(
            "INSERT INTO provisioned_sandboxes(sandbox_id,org_id,resource_id,history_json,relay_url,web_origin,name,awaiting_token,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,'create',?8,?8)",
            params![r.sandbox_id, r.org_id, resource, serde_json::to_string(&history)?, input.relay_url, input.web_origin, input.name, now],
        )?;
        if !input.extra_mounts.is_empty() || !input.sign_in_picks.is_empty() {
            let mounts = OrgHostMounts {
                extra_mounts: input.extra_mounts.clone(),
                sign_in_picks: input.sign_in_picks.clone(),
            };
            tx.execute(
                "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
                params![host_mounts_key(&r.sandbox_id), serde_json::to_string(&mounts)?],
            )?;
        }
        tx.commit()?;
        Ok((prov.connection_id, false))
    })?;
    let _ = connection_id;
    let dto = state.environments.sandboxes().get(&resource).ok();
    if existing {
        return Ok((
            json!({"sandbox": dto, "awaitingToken": dto.is_none()}),
            Some(Job::Token(r.sandbox_id)),
        ));
    }
    // Deployed once the relay delivers the device's token (`accept_token`).
    Ok((
        json!({"sandbox": null, "awaitingToken": true}),
        Some(Job::Token(r.sandbox_id)),
    ))
}

/// The provisioner's sandbox, its verified head, and whether `p` is an admin
/// of the org or the head's assignee.
fn authorize_sandbox(
    c: &Connection,
    p: &BrowserPrincipal,
    id: &str,
    now: i64,
) -> Result<(Provisioner, Held, Option<SandboxRecord>, bool, bool)> {
    let prov = live_provisioner(c, &[], now)?;
    let Some(h) = held(c, id)?.filter(|h| h.org_id == prov.org_id()) else {
        return owner_trust::reject(404, "sandbox_not_found");
    };
    let head = prov.head(&h, now).cloned();
    let admin = prov.is_admin(p);
    let assignee = h.closed_at.is_none() && head.as_ref().is_some_and(|r| is_assignee(r, p));
    if !admin && !assignee {
        return owner_trust::reject(403, "sandbox_forbidden");
    }
    Ok((prov, h, head, admin, assignee))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RebuildInput {
    #[serde(default)]
    pub image: Option<String>,
}

/// `POST /api/transport/sandboxes/{id}/start|stop|rebuild`: an admin or the
/// assignee. Start and rebuild deploy the head record's limits and image; a
/// rebuild names no other image (a newer one needs a new admin record).
pub(crate) fn lifecycle(
    state: &Supervisor,
    p: &BrowserPrincipal,
    id: &str,
    action: &str,
    input: &RebuildInput,
) -> Result<(Value, Option<Job>)> {
    let now = now();
    let (h, head, admin) = state.db.with(|c| {
        let (_, h, head, admin, _) = authorize_sandbox(c, p, id, now)?;
        Ok((h, head, admin))
    })?;
    // An admin may always stop: without a verified head (its signer removed)
    // and on a closed sandbox.
    if action == "stop" && admin {
        let dto = state.environments.sandboxes().get(&h.resource_id).ok();
        return Ok((json!({"sandbox": dto}), Some(Job::Stop(h.sandbox_id))));
    }
    if h.closed_at.is_some() {
        return org_reject(OrgError::Revoked);
    }
    let Some(head) = head else {
        return owner_trust::reject(409, "sandbox_record_unverified");
    };
    if action != "stop"
        && (h.awaiting.is_some() || state.environments.sandboxes().get(&h.resource_id).is_err())
    {
        return owner_trust::reject(409, "sandbox_awaiting_token");
    }
    if let Some(image) = &input.image {
        if head.spec.as_ref().map(|s| &s.image) != Some(image) {
            return owner_trust::reject(400, "sandbox_image_not_in_record");
        }
    }
    let dto = state.environments.sandboxes().get(&h.resource_id).ok();
    let job = match action {
        "start" => Job::Start(h.sandbox_id),
        "stop" => Job::Stop(h.sandbox_id),
        _ => Job::Rebuild(h.sandbox_id),
    };
    Ok((json!({"sandbox": dto}), Some(job)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecordInput {
    pub record: Value,
    #[serde(default)]
    pub rosters: Vec<Value>,
    /// Membership certificates naming a hand-off's new assignee.
    #[serde(default)]
    pub memberships: Vec<Value>,
}

fn update_name(advanced: bool) -> &'static str {
    if advanced {
        "advanced"
    } else {
        "unchanged"
    }
}

/// `PUT /api/transport/sandboxes/{id}/record`: an admin's revision, or the
/// head's assignee's hand-off. When the head gives the sandbox to another key
/// than the one its state volume is bound to, the container is reassigned
/// with the new token the relay minted: a fresh state volume, the work volume
/// only with `keepWorkspace`.
pub(crate) async fn put_record(
    state: &Supervisor,
    p: &BrowserPrincipal,
    id: &str,
    input: &RecordInput,
) -> Result<(Value, Option<Job>)> {
    let next: SandboxRecord = projects::record(&input.record).or_else(org_reject)?;
    if next.sandbox_id != id {
        return org_reject(OrgError::SandboxMismatch);
    }
    let now = now();
    let images = allowed_images(state);
    let outcome = state.db.with(|c| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        live_provisioner(&tx, &input.rosters, now)?;
        let (prov, h, _, admin, assignee) = authorize_sandbox(&tx, p, id, now)?;
        if h.closed_at.is_some() {
            return org_reject(OrgError::Revoked);
        }
        let admin_record = admin_signed(&prov.chain, &next);
        if (admin_record && !admin) || (!admin_record && !assignee) {
            return owner_trust::reject(403, "sandbox_forbidden");
        }
        let members = known_members(&tx, &prov, &input.memberships, now)?;
        let outcome = offer_held(&tx, &prov, &h, &next, &members, &images, now)?;
        if let Ok(Offered::Fork) = outcome {
            set_frozen(&tx, id)?;
        }
        tx.commit()?;
        match outcome {
            Ok(Offered::Fork) => org_reject(OrgError::SandboxConflict {
                hand_off_fork: true,
            }),
            Ok(Offered::ImageNotAllowed) => owner_trust::reject(409, "sandbox_image_not_allowed"),
            Ok(o) => Ok((matches!(o, Offered::Advanced), h)),
            Err(e) => org_reject(e),
        }
    })?;
    let (advanced, h) = outcome;
    let h = state.db.with(|c| held(c, id))?.unwrap_or(h);
    let head = h.history.last().cloned().context("empty sandbox history")?;
    let manager = state.environments.sandboxes();
    let dto = match manager.get(&h.resource_id) {
        Ok(dto) => dto,
        // Not deployed yet: the token's arrival deploys the head.
        Err(_) => {
            return Ok((
                json!({"sandbox": null, "update": update_name(advanced), "reassigning": false}),
                Some(Job::Token(h.sandbox_id)),
            ))
        }
    };
    let update = update_name(advanced);
    if dto.account_key != head.assignee.account_public_key {
        // The old assignee's container stops now; a fresh state for the new
        // one once the relay delivers the rotated token (`reconcile`).
        state.db.with(|c| set_reassignment(c, &h.sandbox_id, now))?;
        return Ok((
            json!({"sandbox": dto, "update": update, "reassigning": true}),
            Some(Job::Reconcile),
        ));
    }
    let (limits, image, profile, allow_tun) = deployable(state, &head).map_err(provider_error)?;
    let dto = manager
        .respec(
            &h.resource_id,
            &limits,
            &image,
            profile,
            allow_tun,
            &encode_record(&head)?,
        )
        .await
        .map_err(provider_error)?;
    Ok((
        json!({"sandbox": dto, "update": update, "reassigning": false}),
        None,
    ))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeleteInput {
    #[serde(default)]
    pub revocation: Option<Value>,
    /// An admin confirms deleting the volumes of a closed sandbox.
    #[serde(default)]
    pub delete_volumes: bool,
}

/// `DELETE /api/transport/sandboxes/{id}`: a `sandbox` revocation by an admin
/// or the assignee, checked against the held history. The assignee's closes
/// the sandbox (stop, volumes kept); an admin's, or an admin's later
/// `deleteVolumes`, deletes the volumes too.
pub(crate) fn delete(
    state: &Supervisor,
    p: &BrowserPrincipal,
    id: &str,
    input: &DeleteInput,
) -> Result<(Value, Option<Job>)> {
    let now = now();
    let revocation: Option<OrgRevocation> = input
        .revocation
        .as_ref()
        .map(|v| projects::record(v).or_else(org_reject))
        .transpose()?;
    state.db.with(|c| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        let prov = live_provisioner(&tx, &[], now)?;
        let Some(h) = held(&tx, id)?.filter(|h| h.org_id == prov.org_id()) else {
            return owner_trust::reject(404, "sandbox_not_found");
        };
        let admin = prov.is_admin(p);
        let assignee = h.history.last().is_some_and(|r| is_assignee(r, p)) && prov.head(&h, now).is_some();
        if !admin && !assignee {
            return owner_trust::reject(403, "sandbox_forbidden");
        }
        if let Some(r) = &revocation {
            if r.org_id != h.org_id || r.subject_id.split_once('/').map(|(s, _)| s) != Some(id) {
                return org_reject(OrgError::InvalidField("subjectId"));
            }
            let stored: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM org_revocations WHERE org_id=?1 AND kind='sandbox' AND subject_id=?2)",
                params![r.org_id, r.subject_id],
                |row| row.get(0),
            )?;
            if !stored {
                if let Err(e) = admit_sandbox_revocation(&tx, &prov.chain, r, now)? {
                    return org_reject(e);
                }
            }
        }
        let closed: bool = tx.query_row(
            "SELECT closed_at IS NOT NULL FROM provisioned_sandboxes WHERE sandbox_id=?1",
            [id],
            |r| r.get(0),
        )?;
        if !closed {
            return owner_trust::reject(400, "sandbox_revocation_required");
        }
        if input.delete_volumes {
            if !admin {
                return owner_trust::reject(403, "sandbox_forbidden");
            }
            tx.execute(
                "UPDATE provisioned_sandboxes SET pending_action=CASE WHEN volumes_deleted THEN NULL ELSE 'delete' END,updated_at=?2 WHERE sandbox_id=?1",
                params![id, now],
            )?;
        }
        tx.commit()?;
        let h = held(c, id)?.context("sandbox missing")?;
        Ok((view(&h, None, state.environments.sandboxes().get(&h.resource_id).ok()), Some(Job::Reconcile)))
    })
}

/// `GET /api/transport/sandboxes/{id}/enrollment`: the escrowed enrolment
/// secret, only to a browser certified by the head record's assignee key.
pub(crate) fn enrollment(state: &Supervisor, p: &BrowserPrincipal, id: &str) -> Result<Value> {
    let (h, head) = assignee_only(state, p, id)?;
    match state
        .environments
        .sandboxes()
        .enrollment_secret(&h.resource_id)
    {
        Ok(Some(secret)) => Ok(json!({"deviceId": head.device_id, "enrollSecret": secret})),
        Ok(None) => owner_trust::reject(404, "enrollment_missing"),
        Err(error) => Err(provider_error(error)),
    }
}

/// `POST /api/transport/sandboxes/{id}/enrolled`: the assignee's browser
/// enrolled the device. The secret is dropped and removed from the Dokploy
/// spec (`POCKYMOE_ENROLL_SECRET`).
pub(crate) async fn enrolled(state: &Supervisor, p: &BrowserPrincipal, id: &str) -> Result<Value> {
    let (h, _) = assignee_only(state, p, id)?;
    let dto = state
        .environments
        .sandboxes()
        .mark_enrolled(&h.resource_id)
        .await
        .map_err(provider_error)?;
    Ok(json!({"sandbox": dto}))
}

fn assignee_only(
    state: &Supervisor,
    p: &BrowserPrincipal,
    id: &str,
) -> Result<(Held, SandboxRecord)> {
    state.db.with(|c| {
        let now = now();
        let prov = live_provisioner(c, &[], now)?;
        let Some(h) = held(c, id)?.filter(|h| h.org_id == prov.org_id()) else {
            return owner_trust::reject(404, "sandbox_not_found");
        };
        match prov.head(&h, now).cloned() {
            Some(head) if h.closed_at.is_none() && is_assignee(&head, p) => {
                // While a create or reassignment waits for its token, the
                // escrow belongs to a state volume that does not exist yet.
                if h.awaiting.is_some() {
                    return owner_trust::reject(409, "sandbox_awaiting_token");
                }
                Ok((h, head))
            }
            _ => owner_trust::reject(403, "sandbox_forbidden"),
        }
    })
}

// ---------------------------------------------------------------------------
// Running operations

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct ProviderError(String);

/// A provider failure answers 502 `sandbox_provider_error` with its message,
/// which `SandboxManager` has already redacted.
fn provider_error(error: anyhow::Error) -> anyhow::Error {
    if error.downcast_ref::<ProviderError>().is_some() {
        return error;
    }
    ProviderError(format!("{error:#}")).into()
}

fn respond(result: Result<Value>) -> Response {
    match result {
        Err(error) if error.downcast_ref::<ProviderError>().is_some() => (
            StatusCode::BAD_GATEWAY,
            Json(json!({"code": "sandbox_provider_error", "message": error.to_string()})),
        )
            .into_response(),
        other => owner_trust::response(other),
    }
}

fn state_name(s: SandboxResourceState) -> &'static str {
    match s {
        SandboxResourceState::Stopped => "stopped",
        SandboxResourceState::Starting => "starting",
        SandboxResourceState::Running => "running",
        SandboxResourceState::Stopping => "stopping",
        SandboxResourceState::Error => "error",
        SandboxResourceState::Deleted => "deleted",
    }
}

/// `relay.sandbox-state` (docs/sandboxes.md, "Frames").
fn send_state(state: &Supervisor, sandbox_id: &str, dto: &SandboxResourceDto, operation: &str) {
    let error: Option<String> = dto
        .last_error
        .as_ref()
        .map(|e| e.chars().filter(|c| !c.is_control()).take(500).collect());
    crate::peer_link::send_to_relay(
        state,
        json!({"type": "relay.sandbox-state", "sandboxId": sandbox_id, "state": state_name(dto.state), "error": error, "operation": operation}),
    );
}

fn send_failed(state: &Supervisor, sandbox_id: &str, error: &anyhow::Error, operation: &str) {
    let message: String = format!("{error:#}")
        .chars()
        .filter(|c| !c.is_control())
        .take(500)
        .collect();
    crate::peer_link::send_to_relay(
        state,
        json!({"type": "relay.sandbox-state", "sandboxId": sandbox_id, "state": "error", "error": message, "operation": operation}),
    );
}

fn head_of(state: &Supervisor, id: &str) -> Result<(Held, SandboxRecord)> {
    let h = state
        .db
        .with(|c| held(c, id))?
        .context("sandbox not found")?;
    let head = h.history.last().cloned().context("empty sandbox history")?;
    Ok((h, head))
}

// ---------------------------------------------------------------------------
// Device tokens (`relay.sandbox-token`)

/// One `relay.sandbox-token` delivery. Never logged or answered.
#[derive(Clone)]
struct Delivery {
    delivery_id: String,
    org_id: String,
    device_id: String,
    token: String,
    record_hash: Option<String>,
}

type Tokens = std::sync::Mutex<std::collections::HashMap<(String, String), Delivery>>;
static TOKENS: std::sync::OnceLock<Tokens> = std::sync::OnceLock::new();
/// Deliveries kept per database for sandboxes P does not hold yet (a token
/// can arrive before the browser's create).
const MAX_PENDING_DELIVERIES: usize = 256;

fn tokens() -> std::sync::MutexGuard<'static, std::collections::HashMap<(String, String), Delivery>>
{
    TOKENS.get_or_init(Default::default).lock().unwrap()
}

fn token_key(state: &Supervisor, sandbox_id: &str) -> (String, String) {
    (
        state.config.database_url.to_string_lossy().into_owned(),
        sandbox_id.to_owned(),
    )
}

/// The one way a device token reaches this provisioner: the relay's
/// `relay.sandbox-token` over P's tunnel, never a browser request. The newest
/// delivery per sandbox replaces older ones. It is kept in memory, also for a
/// sandbox whose create has not arrived yet, until a create or reassignment
/// hands it to `SandboxManager` (which keeps it in the private sidecar), and
/// acknowledged only then; the relay sends unacknowledged deliveries again on
/// every reconnect. Answers whether the delivery was kept.
pub(crate) fn accept_token(state: &Arc<Supervisor>, message: &Value) -> bool {
    let text = |key: &str| {
        message[key]
            .as_str()
            .filter(|v| !v.is_empty() && v.len() <= 4096)
            .map(str::to_owned)
    };
    let (Some(delivery_id), Some(org_id), Some(sandbox_id), Some(device_id), Some(token)) = (
        text("deliveryId"),
        text("orgId"),
        text("sandboxId"),
        text("deviceId"),
        text("token"),
    ) else {
        return false;
    };
    if resource_id(&sandbox_id).is_err() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return false;
    }
    let record_hash = text("recordHash");
    let ours = state
        .db
        .with(|c| Ok(delegation_row(c)?.is_some_and(|(d, _)| d.org_id == org_id)))
        .unwrap_or(false);
    if !ours {
        return false;
    }
    let key = token_key(state, &sandbox_id);
    {
        let mut all = tokens();
        let pending = all.keys().filter(|(db, _)| *db == key.0).count();
        if !all.contains_key(&key) && pending >= MAX_PENDING_DELIVERIES {
            return false;
        }
        all.insert(
            key,
            Delivery {
                delivery_id,
                org_id,
                device_id,
                token,
                record_hash,
            },
        );
    }
    spawn(state, Some(Job::Token(sandbox_id)));
    true
}

/// Acknowledge a delivery once its token is kept (or not needed), unless a
/// newer one superseded it meanwhile.
fn ack_token(state: &Supervisor, sandbox_id: &str, delivery_id: &str) {
    {
        let mut all = tokens();
        let key = token_key(state, sandbox_id);
        if all.get(&key).is_some_and(|d| d.delivery_id == delivery_id) {
            all.remove(&key);
        }
    }
    crate::peer_link::send_to_relay(
        state,
        json!({"type": "relay.sandbox-token.ack", "deliveryId": delivery_id}),
    );
}

/// Deploy what waits for a token: a new sandbox (the browser's create, before
/// or after the delivery), or a reassignment to the head's assignee (the
/// browser's record request, before or after it). A delivery with a
/// `recordHash` serves only that head; until P holds it, the delivery waits.
/// A delivery the sandbox no longer needs (its container already runs for the
/// head's assignee) is acknowledged and dropped.
async fn use_token(state: &Supervisor, sandbox_id: &str) {
    let _operation = operation_lock(state, sandbox_id).await;
    let Some(delivery) = tokens().get(&token_key(state, sandbox_id)).cloned() else {
        return;
    };
    let row = state.db.with(|c| {
        Ok(c.query_row(
            "SELECT awaiting_token,name,closed_at IS NOT NULL FROM provisioned_sandboxes WHERE sandbox_id=?1",
            [sandbox_id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, bool>(2)?)),
        )
        .optional()?)
    });
    // Not held yet: the create will use it.
    let Ok(Some((awaiting, name, closed))) = row else {
        return;
    };
    let Ok((h, head)) = head_of(state, sandbox_id) else {
        return;
    };
    if delivery.org_id != h.org_id || delivery.device_id != head.device_id {
        tracing::warn!(
            sandbox_id,
            "a device token delivery names another org or device; ignored"
        );
        tokens().remove(&token_key(state, sandbox_id));
        return;
    }
    // Minted for a revision P holds with the head's device and assignee key
    // (after a provisioner change the relay may have minted it for a revision
    // that still named the previous provisioner); otherwise for a head P does
    // not hold yet, so it waits.
    if delivery.record_hash.as_ref().is_some_and(|hash| {
        !h.history.iter().any(|r| {
            org::sandbox_record_hash(r) == *hash
                && r.device_id == head.device_id
                && r.assignee.account_key_id == head.assignee.account_key_id
        })
    }) {
        return;
    }
    let manager = state.environments.sandboxes();
    if closed {
        ack_token(state, sandbox_id, &delivery.delivery_id);
        return;
    }
    if awaiting.is_none() {
        let current = manager
            .get(&h.resource_id)
            .is_ok_and(|d| d.account_key == head.assignee.account_public_key);
        if !current {
            // The browser's record request (with its keepWorkspace choice)
            // has not arrived yet; it runs this again.
            return;
        }
        // The relay rotated the token (a new provisioner, a re-delivery):
        // redeploy the running container with it, volumes and state kept,
        // only with an image the owner allows.
        if let Err(error) = deployable(state, &head) {
            send_failed(state, sandbox_id, &error, "start");
            return;
        }
        match manager.rotate_token(&h.resource_id, &delivery.token).await {
            Ok(dto) => {
                ack_token(state, sandbox_id, &delivery.delivery_id);
                send_state(state, sandbox_id, &dto, "start");
            }
            Err(error) => send_failed(state, sandbox_id, &error, "start"),
        }
        return;
    }
    let token = delivery.token.clone();
    let delivery_id = delivery.delivery_id.clone();
    let connection = state
        .db
        .with(|c| Ok(delegation_row(c)?.map(|(_, connection)| connection)));
    let manager = state.environments.sandboxes();
    let deployment = |record: &SandboxRecord| -> Result<SandboxDeploymentInput> {
        Ok(SandboxDeploymentInput {
            relay_server_url: h.relay_url.clone(),
            relay_agent_token: token.clone(),
            web_origin: h.web_origin.clone(),
            account_key: record.assignee.account_public_key.clone(),
            sandbox_record: encode_record(record)?,
        })
    };
    let (operation, result) = if awaiting.as_deref() == Some("create") {
        let result = async {
            let connection_id = connection?.context("this device is no longer the provisioner")?;
            let (limits, image, profile, allow_tun) = deployable(state, &head)?;
            let mounts = load_host_mounts(state, sandbox_id);
            let created = manager
                .create(&CreateSandboxResourceRequest {
                    sandbox_id: h.resource_id.clone(),
                    connection_id,
                    name,
                    size: None,
                    limits: Some(limits),
                    image: Some(image),
                    profile,
                    allow_tun,
                    extra_mounts: mounts.extra_mounts,
                    sign_in_picks: mounts.sign_in_picks,
                    deployment: deployment(&head)?,
                })
                .await?;
            send_state(state, sandbox_id, &created, "create");
            // The token is in the sidecar now.
            clear_awaiting(state, sandbox_id)?;
            ack_token(state, sandbox_id, &delivery_id);
            manager.start(&h.resource_id).await
        }
        .await;
        ("start", result)
    } else {
        let bound_key = manager
            .get(&h.resource_id)
            .map(|d| d.account_key)
            .unwrap_or_default();
        let keep_work = keep_work_for(&h.history, &bound_key);
        let inherited = keep_work.then(|| inherited_from(&h.history, &bound_key));
        let result = async {
            let (limits, image, profile, allow_tun) = deployable(state, &head)?;
            let deployment = deployment(&head)?;
            manager
                .respec(
                    &h.resource_id,
                    &limits,
                    &image,
                    profile,
                    allow_tun,
                    &deployment.sandbox_record,
                )
                .await?;
            let reassigned = manager
                .reassign(
                    &h.resource_id,
                    &ReassignSandboxResourceRequest {
                        deployment,
                        keep_work,
                    },
                )
                .await?;
            state.db.with(|c| {
                c.execute(
                    "UPDATE provisioned_sandboxes SET workspace_inherited_from=?2 WHERE sandbox_id=?1",
                    params![sandbox_id, inherited.as_ref().map(Value::to_string)],
                )?;
                Ok(())
            })?;
            // Only now is the token in the sidecar; a failure keeps it here
            // and the request pending for another attempt.
            clear_awaiting(state, sandbox_id)?;
            ack_token(state, sandbox_id, &delivery_id);
            Ok(reassigned)
        }
        .await;
        ("reassign", result)
    };
    match result {
        Ok(dto) => send_state(state, sandbox_id, &dto, operation),
        Err(error) => {
            tracing::warn!(%sandbox_id, operation, error = %format!("{error:#}"), "sandbox operation failed");
            send_failed(state, sandbox_id, &error, operation);
        }
    }
}

/// P's operation lock of one sandbox: every start, rebuild, create,
/// reassignment, close and delete of it runs under it, and re-reads whether
/// the sandbox is closed or waiting inside it.
async fn operation_lock(state: &Supervisor, sandbox_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
    type Locks =
        std::sync::Mutex<std::collections::HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>>;
    static LOCKS: std::sync::OnceLock<Locks> = std::sync::OnceLock::new();
    let lock = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .entry(token_key(state, sandbox_id))
        .or_default()
        .clone();
    lock.lock_owned().await
}

/// Inside the operation lock, before a start or rebuild: the sandbox is not
/// closed, has no close or delete pending and waits for no token.
fn ensure_deployable(state: &Supervisor, sandbox_id: &str) -> Result<(Held, SandboxRecord)> {
    let (h, head) = head_of(state, sandbox_id)?;
    anyhow::ensure!(
        h.closed_at.is_none() && h.pending.is_none(),
        "the sandbox is closed"
    );
    anyhow::ensure!(
        h.awaiting.is_none(),
        "the sandbox waits for its device token"
    );
    Ok((h, head))
}

/// Whether a reassignment keeps the work volume, whose repositories belong to
/// `bound_key`, the account key the state volume is bound to now: only if
/// every held revision after the last one assigned to that key says
/// `keepWorkspace: true` (all held revisions, if none is), so one assignee's
/// hand-off cannot pass on an earlier assignee's repositories that an admin
/// chose to start fresh. Otherwise the volume starts fresh.
pub(crate) fn keep_work_for(history: &[SandboxRecord], bound_key: &str) -> bool {
    let after = history
        .iter()
        .rposition(|r| r.assignee.account_public_key == bound_key)
        .map_or(history, |i| &history[i + 1..]);
    !after.is_empty() && after.iter().all(|r| r.keep_workspace)
}

/// `{userId, accountKeyId}` of the account whose repositories a kept work
/// volume holds: the last held revision assigned to `bound_key`, or only the
/// key's ID when no held revision names it.
fn inherited_from(history: &[SandboxRecord], bound_key: &str) -> Value {
    match history
        .iter()
        .rev()
        .find(|r| r.assignee.account_public_key == bound_key)
    {
        Some(r) => json!({"userId": r.assignee.user_id, "accountKeyId": r.assignee.account_key_id}),
        None => json!({"userId": null, "accountKeyId": org::account_key_id(bound_key).ok()}),
    }
}

fn clear_awaiting(state: &Supervisor, sandbox_id: &str) -> Result<()> {
    state.db.with(|c| {
        c.execute(
            "UPDATE provisioned_sandboxes SET awaiting_token=NULL WHERE sandbox_id=?1",
            [sandbox_id],
        )?;
        Ok(())
    })
}

/// Run what an endpoint left: one Dokploy operation, reported to the relay.
pub(crate) async fn run(state: Arc<Supervisor>, job: Job) {
    let manager = state.environments.sandboxes();
    let (sandbox_id, operation, result) = match job {
        Job::Reconcile => return reconcile(&state).await,
        Job::Token(id) => return use_token(&state, &id).await,
        Job::Start(id) => {
            let result = async {
                let _operation = operation_lock(&state, &id).await;
                let (h, head) = ensure_deployable(&state, &id)?;
                let (limits, image, profile, allow_tun) = deployable(&state, &head)?;
                manager
                    .respec(
                        &h.resource_id,
                        &limits,
                        &image,
                        profile,
                        allow_tun,
                        &encode_record(&head)?,
                    )
                    .await?;
                manager.start(&h.resource_id).await
            }
            .await;
            (id, "start", result)
        }
        Job::Stop(id) => {
            let result = async {
                let _operation = operation_lock(&state, &id).await;
                let (h, _) = head_of(&state, &id)?;
                manager.stop(&h.resource_id).await
            }
            .await;
            (id, "stop", result)
        }
        Job::Rebuild(id) => {
            let result = async {
                let _operation = operation_lock(&state, &id).await;
                let (h, head) = ensure_deployable(&state, &id)?;
                let (limits, image, profile, allow_tun) = deployable(&state, &head)?;
                manager
                    .respec(
                        &h.resource_id,
                        &limits,
                        &image,
                        profile,
                        allow_tun,
                        &encode_record(&head)?,
                    )
                    .await?;
                manager
                    .rebuild(&h.resource_id, &RebuildSandboxResourceRequest::default())
                    .await
            }
            .await;
            (id, "rebuild", result)
        }
    };
    match result {
        Ok(dto) => send_state(&state, &sandbox_id, &dto, operation),
        Err(error) => {
            tracing::warn!(%sandbox_id, operation, error = %format!("{error:#}"), "sandbox operation failed");
            send_failed(&state, &sandbox_id, &error, operation);
        }
    }
}

pub(crate) fn spawn(state: &Arc<Supervisor>, job: Option<Job>) {
    if let Some(job) = job {
        tokio::spawn(run(state.clone(), job));
    }
}

/// Carry out what tombstones asked of held sandboxes: `close` stops the
/// container and keeps the volumes, `delete` deletes them. A failure leaves
/// the request in place for the next attempt (the next org state, the next
/// relay connection).
pub(crate) async fn reconcile(state: &Supervisor) {
    static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = RUNNING.lock().await;
    let pending: Vec<(String, String, String)> = state
        .db
        .with(|c| {
            Ok(c.prepare("SELECT sandbox_id,resource_id,pending_action FROM provisioned_sandboxes WHERE pending_action IS NOT NULL ORDER BY updated_at")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap_or_default();
    let manager = state.environments.sandboxes();
    for (sandbox_id, resource, action) in pending {
        let _operation = operation_lock(state, &sandbox_id).await;
        let result = if action == "delete" {
            manager.delete(&resource).await
        } else {
            match manager.get(&resource) {
                Ok(dto)
                    if matches!(
                        dto.state,
                        SandboxResourceState::Stopped | SandboxResourceState::Deleted
                    ) =>
                {
                    Ok(dto)
                }
                _ => manager.stop(&resource).await,
            }
        };
        match result {
            Ok(dto) => {
                let deleted = dto.state == SandboxResourceState::Deleted;
                let _ = state.db.with(|c| {
                    c.execute(
                        "UPDATE provisioned_sandboxes SET pending_action=CASE WHEN pending_action=?2 THEN NULL ELSE pending_action END, volumes_deleted=volumes_deleted OR ?3, updated_at=?4 WHERE sandbox_id=?1",
                        params![sandbox_id, action, deleted, now()],
                    )?;
                    if deleted {
                        c.execute("DELETE FROM kv WHERE key=?1", [host_mounts_key(&sandbox_id)])?;
                    }
                    Ok(())
                });
                if action == "close" && !deleted {
                    // An assignee's close: stopped, volumes kept.
                    crate::peer_link::send_to_relay(
                        state,
                        json!({"type": "relay.sandbox-state", "sandboxId": sandbox_id, "state": "closed", "error": null, "operation": "delete"}),
                    );
                } else {
                    send_state(state, &sandbox_id, &dto, "delete");
                }
            }
            Err(error) => {
                tracing::warn!(%sandbox_id, error = %format!("{error:#}"), "sandbox close or delete failed; retried later");
                send_failed(state, &sandbox_id, &error, "delete");
            }
        }
    }
    // Sandboxes waiting for a device token: the previous assignee's
    // container stops at once; the token, if it is here, is used.
    let waiting: Vec<(String, String, String)> = state
        .db
        .with(|c| {
            Ok(c.prepare("SELECT sandbox_id,resource_id,awaiting_token FROM provisioned_sandboxes WHERE awaiting_token IS NOT NULL AND closed_at IS NULL ORDER BY updated_at")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?)
        })
        .unwrap_or_default();
    for (sandbox_id, resource, awaiting) in waiting {
        if awaiting == "reassign" {
            let _operation = operation_lock(state, &sandbox_id).await;
            // Again inside the lock: the token may have completed the
            // reassignment meanwhile; never stop the new assignee's container.
            let still = head_of(state, &sandbox_id).is_ok_and(|(h, head)| {
                h.awaiting.as_deref() == Some("reassign")
                    && manager
                        .get(&resource)
                        .is_ok_and(|d| d.account_key != head.assignee.account_public_key)
            });
            let running = still
                && manager.get(&resource).is_ok_and(|d| {
                    !matches!(
                        d.state,
                        SandboxResourceState::Stopped | SandboxResourceState::Deleted
                    )
                });
            if running {
                match manager.stop(&resource).await {
                    Ok(dto) => send_state(state, &sandbox_id, &dto, "reassign"),
                    Err(error) => send_failed(state, &sandbox_id, &error, "reassign"),
                }
            }
        }
        use_token(state, &sandbox_id).await;
    }
}

// ---------------------------------------------------------------------------
// HTTP handlers

type Input<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

fn body<T>(input: Input<T>) -> Result<T> {
    input
        .map(|Json(v)| v)
        .or_else(|_| owner_trust::reject(400, "org_record_malformed"))
}

fn optional_body<T: Default + serde::de::DeserializeOwned>(bytes: &axum::body::Bytes) -> Result<T> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(T::default());
    }
    serde_json::from_slice(bytes).or_else(|_| owner_trust::reject(400, "org_record_malformed"))
}

fn answer(state: &Arc<Supervisor>, result: Result<(Value, Option<Job>)>) -> Response {
    respond(result.map(|(value, job)| {
        spawn(state, job);
        value
    }))
}

pub(crate) async fn provisioner_put_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    input: Input<DesignateInput>,
) -> Response {
    let result = body(input).and_then(|input| designate(&state, &p, &input));
    if result.is_ok() {
        request_org_state(&state);
    }
    respond(result)
}

pub(crate) async fn provisioner_delete_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
) -> Response {
    let result = undesignate(&state, &p);
    if result.is_ok() {
        crate::secure_transport::invalidate_unauthorized_channels(&state);
    }
    respond(result)
}

pub(crate) async fn list_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
) -> Response {
    respond(list(&state, &p))
}

pub(crate) async fn create_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    input: Input<CreateInput>,
) -> Response {
    let result = match body(input) {
        Ok(input) => create(&state, &p, &input).await,
        Err(e) => Err(e),
    };
    answer(&state, result)
}

pub(crate) async fn action_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path((id, action)): Path<(String, String)>,
    bytes: axum::body::Bytes,
) -> Response {
    let result = match action.as_str() {
        "start" | "stop" | "rebuild" => optional_body::<RebuildInput>(&bytes)
            .and_then(|input| lifecycle(&state, &p, &id, &action, &input)),
        "enrolled" => {
            return respond(enrolled(&state, &p, &id).await);
        }
        _ => owner_trust::reject(404, "not_found"),
    };
    answer(&state, result)
}

pub(crate) async fn enrollment_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
) -> Response {
    respond(enrollment(&state, &p, &id))
}

pub(crate) async fn record_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
    input: Input<RecordInput>,
) -> Response {
    let result = match body(input) {
        Ok(input) => put_record(&state, &p, &id, &input).await,
        Err(e) => Err(e),
    };
    answer(&state, result)
}

pub(crate) async fn delete_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
    bytes: axum::body::Bytes,
) -> Response {
    let result =
        optional_body::<DeleteInput>(&bytes).and_then(|input| delete(&state, &p, &id, &input));
    if result.is_ok() {
        crate::secure_transport::invalidate_unauthorized_channels(&state);
    }
    answer(&state, result)
}

pub(crate) fn routes() -> axum::Router<Arc<Supervisor>> {
    use axum::routing::{get, post, put};
    axum::Router::new()
        .route(
            "/api/transport/sandbox-provisioner",
            put(provisioner_put_endpoint).delete(provisioner_delete_endpoint),
        )
        .route(
            "/api/transport/sandboxes",
            get(list_endpoint).post(create_endpoint),
        )
        .route(
            "/api/transport/sandboxes/{id}",
            axum::routing::delete(delete_endpoint),
        )
        .route("/api/transport/sandboxes/{id}/record", put(record_endpoint))
        .route(
            "/api/transport/sandboxes/{id}/enrollment",
            get(enrollment_endpoint),
        )
        .route(
            "/api/transport/sandboxes/{id}/{action}",
            post(action_endpoint),
        )
        .route(
            "/api/sandbox",
            get(sandbox_endpoint).delete(sandbox_delete_endpoint),
        )
}

#[cfg(test)]
#[path = "sandboxes_tests.rs"]
mod tests;
