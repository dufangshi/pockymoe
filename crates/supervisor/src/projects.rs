//! Project access a bound device verifies itself: owner-signed attachments, the
//! org's signed admin roster chain, membership certificates, owner approvals,
//! org revocations and channels. Whoever delivers org state (the relay, an
//! admin's or member's browser) can only withhold it, never forge it: every
//! record is verified with `pockymoe_protocol::org` before it is stored and again
//! when access is computed. Format and rules: `docs/orgs-and-projects.md`.
use crate::owner_trust::{self, BrowserPrincipal, PinnedAccount};
use anyhow::Result;
use axum::{
    extract::{Path, State},
    response::Response,
    Extension, Json,
};
use pockymoe_protocol::{
    access::EffectiveAccess,
    org::{
        self, AccountKey, Admission, Attachment, AttachmentContext, ChainUpdate, Member,
        MembershipCertificate, OrgDeviceAccessRow, OrgDevicePolicyRecord, OrgDeviceRecord,
        OrgDeviceVisibility, OrgError, OrgRecord, OrgRevocation, OrgState, OwnerApproval,
        ProjectAccess, ProjectChannel, RevocationKind, Revocations, Roster, RosterPin,
        VerifiedChain,
    },
};
use pockymoe_runtime::Supervisor;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, OnceLock},
};

/// Attachments on one device.
pub(crate) const MAX_ATTACHMENTS: u64 = 64;
/// Org-level device records on one device.
pub(crate) const MAX_ORG_DEVICES: u64 = 64;
/// Stored membership certificates per org.
pub(crate) const MAX_MEMBERSHIPS: u64 = 1024;
/// Owner approvals per attachment.
pub(crate) const MAX_APPROVALS: u64 = 1024;
/// Channels per org.
pub(crate) const MAX_CHANNELS: u64 = 256;
/// Items of one kind in one org-state push.
pub(crate) const MAX_PUSH_ITEMS: usize = 4096;
/// Refusals reported back for one push (the rest are only logged).
const MAX_REPORTED_REFUSALS: usize = 64;
/// Stored org revocations of subjects this device does not hold, per org.
pub(crate) const MAX_REVOCATIONS: u64 = 4096;
/// Signatures one push may fail before the rest of it is refused unverified.
pub(crate) const MAX_BAD_SIGNATURES: u32 = 32;
/// How far ahead of this device's clock a revocation may be dated: a later
/// membership revocation would also end certificates not issued yet.
pub(crate) const MAX_CLOCK_SKEW_MS: i64 = 5 * 60 * 1000;

// ---------------------------------------------------------------------------
// Wire shapes

/// Body of `PUT /api/transport/org-state` and of the `relay.org-state` frame:
/// the relay's `GET /relay/orgs/{orgId}/state` object (other fields, such as
/// `orgId` and `state`, are ignored), optionally with `approvals` and
/// `channels`, or `{orgs: [such objects]}` for several orgs. Each record names
/// its org; records of orgs without an attachment here are refused.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OrgStateInput {
    #[serde(default)]
    pub orgs: Vec<OrgStateInput>,
    #[serde(default)]
    pub rosters: Vec<Value>,
    /// Fork evidence: alternative revisions, offered like any revision.
    #[serde(default)]
    pub forks: Vec<Value>,
    #[serde(default)]
    pub memberships: Vec<Value>,
    #[serde(default)]
    pub approvals: Vec<Value>,
    #[serde(default)]
    pub revocations: Vec<Value>,
    #[serde(default)]
    pub channels: Vec<Value>,
    #[serde(default)]
    pub org_devices: Vec<Value>,
    #[serde(default)]
    pub org_device_policies: Vec<Value>,
    /// Sandbox records (docs/sandboxes.md, "Frames"):
    /// `[{sandboxId, history, handOffsFrozen, handOffForks}]`.
    #[serde(default)]
    pub sandbox_records: Vec<Value>,
    #[serde(default)]
    pub sandbox_revocations: Vec<Value>,
    #[serde(default)]
    pub provisioner_revocations: Vec<Value>,
    /// The org a state object is for, and its live members with confirmed
    /// keys (`sandboxes::ingest_members`).
    #[serde(default)]
    pub org_id: Option<String>,
    #[serde(default)]
    pub members: Option<Vec<Value>>,
    /// `{delegation}` or `null` (present): the org's designated provisioner.
    #[serde(default, deserialize_with = "present_value")]
    pub provisioner: Option<Value>,
}

/// A field that may be `null`: absent is `None`, `null` is `Some(Null)`.
fn present_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Ok(Some(Value::deserialize(d)?))
}

/// Body of `PUT /api/transport/project-attachments/{attachmentId}`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttachInput {
    pub attachment: Value,
    /// The org's roster chain from revision 1, at least up to `rosterPin`.
    #[serde(default)]
    pub rosters: Vec<Value>,
    /// The owner chooses the branch of a forked (frozen) org: the stored chain is
    /// replaced by `rosters`, which must contain the attachment's pin, and the
    /// org is no longer frozen. The pin must be at or above the fork.
    #[serde(default)]
    pub resolve_fork: bool,
    /// The org's revocations (as in its state), applied with the attachment, so
    /// a project closed or a member removed before this device knew the org is
    /// never honoured, not even until the next org-state push.
    #[serde(default)]
    pub revocations: Vec<Value>,
}

/// Body of `PUT /api/transport/org-devices/{orgDeviceId}`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OrgDeviceInstallInput {
    pub org_device: Value,
    /// Optional initial admin policy record installed alongside the org device.
    #[serde(default)]
    pub policy: Option<Value>,
    /// The org's roster chain from revision 1, at least up to `rosterPin`.
    #[serde(default)]
    pub rosters: Vec<Value>,
    #[serde(default)]
    pub resolve_fork: bool,
    #[serde(default)]
    pub revocations: Vec<Value>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Refusal {
    kind: &'static str,
    org_id: Option<String>,
    code: &'static str,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IngestReport {
    /// The device is not bound: the relay decides, nothing is stored.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
    pub accepted: u64,
    pub unchanged: u64,
    pub refused: Vec<Refusal>,
    pub refused_count: u64,
    /// Orgs this push froze (a fork was proven).
    pub frozen: Vec<String>,
    #[serde(skip)]
    pub changed: bool,
    /// A sandbox tombstone asks the provisioner to stop or delete a container
    /// (`sandboxes::reconcile`).
    #[serde(skip)]
    pub sandbox_actions: bool,
}

impl IngestReport {
    pub(crate) fn refuse(&mut self, kind: &'static str, org_id: Option<&str>, code: &'static str) {
        tracing::info!(kind, org_id, code, "org state item refused");
        self.refused_count += 1;
        if self.refused.len() < MAX_REPORTED_REFUSALS {
            self.refused.push(Refusal {
                kind,
                org_id: org_id.map(str::to_owned),
                code,
            });
        }
    }
    pub(crate) fn accept(&mut self) {
        self.accepted += 1;
        self.changed = true;
    }
}

pub(crate) fn record<T: OrgRecord>(value: &Value) -> org::OrgResult<T> {
    org::parse(&serde_json::to_string(value).map_err(|e| OrgError::Malformed(e.to_string()))?)
}

fn status_of(e: &OrgError) -> u16 {
    match e {
        OrgError::RosterFork { .. }
        | OrgError::OtherOrg
        | OrgError::OrgFrozen
        | OrgError::OrgClosed
        | OrgError::PinMismatch
        | OrgError::RosterBelowPin
        | OrgError::Revoked => 409,
        _ => 400,
    }
}

pub(crate) fn org_reject<T>(e: OrgError) -> Result<T> {
    owner_trust::reject(status_of(&e), e.code())
}

// ---------------------------------------------------------------------------
// Storage

pub(crate) fn owner_key(c: &Connection) -> Result<Option<AccountKey>> {
    Ok(c.query_row(
        "SELECT account_key_id,account_public_key FROM device_owner_trust WHERE singleton=1 AND account_key_id IS NOT NULL",
        [],
        |r| Ok(AccountKey { account_key_id: r.get(0)?, account_public_key: r.get(1)? }),
    ).optional()?)
}

/// An org's stored chain, verified again from revision 1, with its fork state
/// and the highest roster pin the owner signed.
pub(crate) struct StoredOrg {
    pub chain: VerifiedChain,
    fork: Option<Value>,
    owner_pin: Option<RosterPin>,
}

pub(crate) fn load_org(c: &Connection, org_id: &str) -> Result<Option<StoredOrg>> {
    let rows = c
        .prepare("SELECT roster_json FROM org_rosters WHERE org_id=?1 ORDER BY revision")?
        .query_map([org_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(None);
    }
    let Ok(records) = rows
        .iter()
        .map(|s| serde_json::from_str::<Roster>(s))
        .collect::<serde_json::Result<Vec<_>>>()
    else {
        tracing::warn!(
            org_id,
            "stored roster chain is unreadable; the org gives no access"
        );
        return Ok(None);
    };
    let Some(mut chain) = verified_chain(c, org_id, &rows, &records) else {
        tracing::warn!(
            org_id,
            "stored roster chain does not verify; the org gives no access"
        );
        return Ok(None);
    };
    let state = c
        .query_row(
            "SELECT forked_at,fork_json,owner_pin_revision,owner_pin_hash FROM org_trust_state WHERE org_id=?1",
            [org_id],
            |r| {
                Ok((
                    r.get::<_, Option<u64>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<u64>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    let (forked, fork, pin_revision, pin_hash) = state.unwrap_or_default();
    if let Some(revision) = forked {
        chain.mark_forked(revision);
    }
    Ok(Some(StoredOrg {
        chain,
        fork: fork.and_then(|s| serde_json::from_str(&s).ok()),
        owner_pin: pin_revision
            .zip(pin_hash)
            .map(|(revision, roster_hash)| RosterPin {
                revision,
                roster_hash,
            }),
    }))
}

type ChainCache = Mutex<HashMap<(String, String), (String, VerifiedChain)>>;
static CHAINS: OnceLock<ChainCache> = OnceLock::new();

/// Verify a stored chain once per content: keyed by the database, the org and a
/// hash of the stored JSON, so only a changed chain is verified again.
fn verified_chain(
    c: &Connection,
    org_id: &str,
    rows: &[String],
    records: &[Roster],
) -> Option<VerifiedChain> {
    let digest = org::sha256_b64(&rows.join("\n"));
    let key = (c.path().unwrap_or_default().to_string(), org_id.to_string());
    let cache = CHAINS.get_or_init(Mutex::default);
    if let Some((stored, chain)) = cache.lock().unwrap().get(&key) {
        if *stored == digest {
            return Some(chain.clone());
        }
    }
    let chain = VerifiedChain::verify(records, None).ok()?;
    cache.lock().unwrap().insert(key, (digest, chain.clone()));
    Some(chain)
}

impl StoredOrg {
    fn fork_roster(&self) -> Option<Roster> {
        self.fork
            .as_ref()
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }
}

/// On a frozen org only records whose signer is an admin of the last revision
/// both branches share and of both revisions at the fork count: nothing that
/// only one branch's admins signed grants until the owner chooses a branch.
fn fork_safe(chain: &VerifiedChain, fork: Option<&Roster>, signer: &str) -> bool {
    let Some(at) = chain.forked_at() else {
        return true;
    };
    let admin =
        |r: Option<&Roster>| r.is_some_and(|r| r.admins.iter().any(|a| a.account_key_id == signer));
    admin(chain.roster_at(at - 1)) && admin(chain.roster_at(at)) && admin(fork)
}

pub(crate) fn store_roster(c: &Connection, r: &Roster) -> Result<()> {
    c.execute(
        "INSERT INTO org_rosters(org_id,revision,roster_hash,roster_json) VALUES(?1,?2,?3,?4) ON CONFLICT(org_id,revision) DO UPDATE SET roster_hash=excluded.roster_hash,roster_json=excluded.roster_json",
        params![r.org_id, r.revision, org::roster_hash(r), serde_json::to_string(r)?],
    )?;
    Ok(())
}

fn ensure_state_row(c: &Connection, org_id: &str, now: i64) -> Result<()> {
    c.execute(
        "INSERT INTO org_trust_state(org_id,updated_at) VALUES(?1,?2) ON CONFLICT(org_id) DO NOTHING",
        params![org_id, now],
    )?;
    Ok(())
}

/// Remember the lowest fork and the other revision that proves it. A fork the
/// device already holds (at this revision or lower) writes nothing.
fn store_fork(c: &Connection, r: &Roster, revision: u64, now: i64) -> Result<bool> {
    let held: Option<u64> = c
        .query_row(
            "SELECT forked_at FROM org_trust_state WHERE org_id=?1",
            [&r.org_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if held.is_some_and(|at| at <= revision) {
        return Ok(false);
    }
    ensure_state_row(c, &r.org_id, now)?;
    c.execute(
        "UPDATE org_trust_state SET fork_json=CASE WHEN forked_at IS NULL OR ?2<forked_at THEN ?3 ELSE fork_json END, forked_at=CASE WHEN forked_at IS NULL OR ?2<forked_at THEN ?2 ELSE forked_at END, updated_at=?4 WHERE org_id=?1",
        params![r.org_id, revision, serde_json::to_string(r)?, now],
    )?;
    tracing::warn!(org_id = %r.org_id, revision, "org roster fork: org frozen on this device");
    Ok(true)
}

pub(crate) fn store_owner_pin(
    c: &Connection,
    org_id: &str,
    pin: &RosterPin,
    now: i64,
    replace: bool,
) -> Result<()> {
    ensure_state_row(c, org_id, now)?;
    c.execute(
        "UPDATE org_trust_state SET owner_pin_revision=?2,owner_pin_hash=?3,updated_at=?4 WHERE org_id=?1 AND (?5 OR owner_pin_revision IS NULL OR owner_pin_revision<?2)",
        params![org_id, pin.revision, pin.roster_hash, now, replace],
    )?;
    Ok(())
}

/// Everything stored for an org except its tombstones, which outlive it like
/// account revocations do.
fn purge_org(c: &Connection, org_id: &str) -> Result<()> {
    // The provisioner's org and a sandbox's own org keep their chain.
    if crate::sandboxes::held_orgs(c)?.iter().any(|o| o == org_id) {
        c.execute(
            "DELETE FROM project_approvals WHERE attachment_id IN (SELECT attachment_id FROM project_attachments WHERE org_id=?1)",
            [org_id],
        )?;
        c.execute("DELETE FROM project_attachments WHERE org_id=?1", [org_id])?;
        c.execute("DELETE FROM org_device_policies WHERE org_id=?1", [org_id])?;
        c.execute("DELETE FROM org_devices WHERE org_id=?1", [org_id])?;
        c.execute(
            "DELETE FROM org_confirmed_members WHERE org_id=?1",
            [org_id],
        )?;
        return Ok(());
    }
    c.execute(
        "DELETE FROM project_approvals WHERE attachment_id IN (SELECT attachment_id FROM project_attachments WHERE org_id=?1)",
        [org_id],
    )?;
    for table in [
        "project_attachments",
        "org_device_policies",
        "org_devices",
        "org_confirmed_members",
        "org_rosters",
        "org_trust_state",
        "project_memberships",
        "project_channels",
    ] {
        c.execute(&format!("DELETE FROM {table} WHERE org_id=?1"), [org_id])?;
    }
    Ok(())
}

/// Delete every org record except tombstones (`pockymoe bind --reset`).
pub(crate) fn reset_in(c: &Connection) -> Result<()> {
    c.execute_batch("DELETE FROM project_approvals; DELETE FROM project_attachments; DELETE FROM org_device_policies; DELETE FROM org_devices; DELETE FROM org_confirmed_members; DELETE FROM org_rosters; DELETE FROM org_trust_state; DELETE FROM project_memberships; DELETE FROM project_channels; DELETE FROM sandbox_provisioner; DELETE FROM sandbox_identity; DELETE FROM sandbox_org_members;")?;
    Ok(())
}

fn org_devices(c: &Connection) -> Result<Vec<(OrgDeviceRecord, i64, String)>> {
    let rows = c
        .prepare("SELECT record_json,created_at,created_by FROM org_devices ORDER BY created_at,org_device_id")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(s, at, by)| serde_json::from_str(&s).ok().map(|d| (d, at, by)))
        .collect())
}

fn org_device_policies_of(c: &Connection, org_id: &str) -> Result<Vec<OrgDevicePolicyRecord>> {
    json_rows(
        c,
        "SELECT policy_json FROM org_device_policies WHERE org_id=?1 ORDER BY issued_at DESC, org_device_id",
        org_id,
    )
}

#[derive(Clone, Debug)]
struct ConfirmedMember {
    user_id: String,
    account_key_id: String,
    account_public_key: String,
}

fn confirmed_members_of(c: &Connection, org_id: &str) -> Result<Vec<ConfirmedMember>> {
    let rows = c
        .prepare(
            "SELECT user_id,account_key_id,account_public_key FROM org_confirmed_members WHERE org_id=?1 ORDER BY user_id",
        )?
        .query_map([org_id], |r| {
            Ok(ConfirmedMember {
                user_id: r.get(0)?,
                account_key_id: r.get(1)?,
                account_public_key: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn attachments(c: &Connection) -> Result<Vec<(Attachment, i64, String)>> {
    let rows = c
        .prepare("SELECT record_json,created_at,created_by FROM project_attachments ORDER BY created_at,attachment_id")?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(s, at, by)| serde_json::from_str(&s).ok().map(|a| (a, at, by)))
        .collect())
}

fn json_rows<T: serde::de::DeserializeOwned>(
    c: &Connection,
    sql: &str,
    org_id: &str,
) -> Result<Vec<T>> {
    let rows = c
        .prepare(sql)?
        .query_map([org_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .iter()
        .filter_map(|s| serde_json::from_str(s).ok())
        .collect())
}

pub(crate) fn memberships_of(c: &Connection, org_id: &str) -> Result<Vec<MembershipCertificate>> {
    json_rows(
        c,
        "SELECT certificate_json FROM project_memberships WHERE org_id=?1 ORDER BY issued_at DESC",
        org_id,
    )
}
pub(crate) fn revocations_of(c: &Connection, org_id: &str) -> Result<Vec<OrgRevocation>> {
    json_rows(
        c,
        "SELECT revocation_json FROM org_revocations WHERE org_id=?1",
        org_id,
    )
}
fn approvals_of(c: &Connection, org_id: &str) -> Result<Vec<OwnerApproval>> {
    // Approvals of org-managed attachments name the sandbox record's IDs.
    json_rows(
        c,
        "SELECT p.approval_json FROM project_approvals p WHERE p.attachment_id IN (SELECT attachment_id FROM project_attachments WHERE org_id=?1) OR json_extract(p.approval_json,'$.orgId')=?1 AND EXISTS(SELECT 1 FROM sandbox_identity s WHERE s.org_id=?1)",
        org_id,
    )
}

fn count(c: &Connection, sql: &str, param: &str) -> Result<u64> {
    Ok(c.query_row(sql, [param], |r| r.get(0))?)
}

// ---------------------------------------------------------------------------
// Roster chain updates

/// Offer one revision to a stored chain. A different revision at or below the
/// owner's pin is refused without freezing: the owner has already signed which
/// branch holds there (an attachment pin, or the pin that ended a fork).
fn offer_roster(
    c: &Connection,
    stored: &mut StoredOrg,
    r: &Roster,
    report: &mut IngestReport,
    honour_owner_pin: bool,
    budget: &mut Budget,
    now: i64,
) -> Result<()> {
    let org_id = stored.chain.org_id().to_string();
    if budget.exhausted() {
        report.refuse("roster", Some(&org_id), "org_state_budget");
        return Ok(());
    }
    if honour_owner_pin {
        if let Some(pin) = &stored.owner_pin {
            if r.revision <= pin.revision
                && stored
                    .chain
                    .hash_at(r.revision)
                    .is_some_and(|hash| hash != org::roster_hash(r))
            {
                report.refuse("roster", Some(&org_id), "roster_not_owner_branch");
                return Ok(());
            }
        }
    }
    match stored.chain.accept(r) {
        Ok(ChainUpdate::Extended) => {
            store_roster(c, r)?;
            report.accept();
        }
        Ok(ChainUpdate::Unchanged) => report.unchanged += 1,
        Err(OrgError::RosterFork { revision }) => {
            if store_fork(c, r, revision, now)? {
                stored.fork = serde_json::to_value(r).ok();
                report.changed = true;
                if !report.frozen.contains(&org_id) {
                    report.frozen.push(org_id.clone());
                }
            }
            report.refuse("roster", Some(&org_id), "org_fork");
        }
        Err(e) => {
            budget.note(&e);
            report.refuse("roster", Some(&org_id), e.code())
        }
    }
    Ok(())
}

/// Offer rosters to an org's stored chain (newer revisions extend it; the
/// rest is ignored). For callers that bring the chain with a request.
pub(crate) fn offer_rosters(
    c: &Connection,
    org_id: &str,
    values: &[Value],
    now: i64,
) -> Result<()> {
    let Some(mut stored) = load_org(c, org_id)? else {
        return Ok(());
    };
    let Ok(rosters) = parse_rosters(values) else {
        return Ok(());
    };
    let mut report = IngestReport::default();
    let mut budget = Budget::default();
    for r in rosters.iter().filter(|r| r.org_id == org_id) {
        offer_roster(c, &mut stored, r, &mut report, true, &mut budget, now)?;
    }
    Ok(())
}

/// The chain of an org as a record signed by the owner pins it: the stored
/// chain, extended by `rosters`, or `rosters` from revision 1 when none is
/// stored. The pin must be in it, and is kept as the owner's pin.
pub(crate) fn chain_for(
    c: &Connection,
    org_id: &str,
    rosters: &[Roster],
    pin: &RosterPin,
    now: i64,
) -> Result<VerifiedChain> {
    let chain = match load_org(c, org_id)? {
        None => {
            let chain = VerifiedChain::verify(rosters, Some(pin)).or_else(org_reject)?;
            if chain.org_id() != org_id {
                return org_reject(OrgError::OrgMismatch);
            }
            for r in chain.revisions() {
                store_roster(c, r)?;
            }
            store_owner_pin(c, org_id, pin, now, true)?;
            return Ok(chain);
        }
        Some(mut stored) => {
            let mut report = IngestReport::default();
            let mut budget = Budget::default();
            for r in rosters.iter().filter(|r| r.org_id == org_id) {
                offer_roster(c, &mut stored, r, &mut report, true, &mut budget, now)?;
            }
            stored.chain
        }
    };
    if let Err(e) = chain.check_pin(pin) {
        if let Some(revision) = chain.forked_at() {
            return org_reject(OrgError::RosterFork { revision });
        }
        return org_reject(e);
    }
    store_owner_pin(c, org_id, pin, now, false)?;
    Ok(chain)
}

pub(crate) fn parse_rosters(values: &[Value]) -> org::OrgResult<Vec<Roster>> {
    let mut rosters = values
        .iter()
        .map(record::<Roster>)
        .collect::<org::OrgResult<Vec<_>>>()?;
    rosters.sort_by_key(|r| r.revision);
    Ok(rosters)
}

// ---------------------------------------------------------------------------
// Org state ingestion

/// Verify and store org state. Idempotent; items may arrive in any order and in
/// separate pushes (a membership whose roster revision is not held yet is
/// refused and accepted when it comes again). A push over a limit is refused
/// as a whole.
impl OrgStateInput {
    /// One level of `orgs` merged into the top-level lists.
    fn flattened(&self) -> OrgStateInput {
        let mut all = OrgStateInput {
            orgs: Vec::new(),
            ..self.clone()
        };
        for org in &self.orgs {
            all.rosters.extend(org.rosters.iter().cloned());
            all.forks.extend(org.forks.iter().cloned());
            all.memberships.extend(org.memberships.iter().cloned());
            all.approvals.extend(org.approvals.iter().cloned());
            all.revocations.extend(org.revocations.iter().cloned());
            all.channels.extend(org.channels.iter().cloned());
            all.org_devices.extend(org.org_devices.iter().cloned());
            all.org_device_policies
                .extend(org.org_device_policies.iter().cloned());
            all.sandbox_records
                .extend(org.sandbox_records.iter().cloned());
            all.sandbox_revocations
                .extend(org.sandbox_revocations.iter().cloned());
            all.provisioner_revocations
                .extend(org.provisioner_revocations.iter().cloned());
        }
        all
    }
}

/// Failed signature checks in one push. A legitimate push has none; after
/// `MAX_BAD_SIGNATURES` the rest is refused without verifying it.
#[derive(Default)]
pub(crate) struct Budget {
    bad: u32,
}

impl Budget {
    fn exhausted(&self) -> bool {
        self.bad >= MAX_BAD_SIGNATURES
    }
    fn note(&mut self, e: &OrgError) {
        if matches!(e, OrgError::BadSignature | OrgError::WrongOwner) {
            self.bad += 1;
        }
    }
}

/// Parse the records of one kind, dropping exact duplicates (counted as
/// unchanged) before any signature is checked.
fn records<T: OrgRecord>(
    values: &[Value],
    kind: &'static str,
    report: &mut IngestReport,
) -> Vec<T> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for value in values {
        let text = value.to_string();
        if !seen.insert(text.clone()) {
            report.unchanged += 1;
            continue;
        }
        match org::parse::<T>(&text) {
            Ok(r) => out.push(r),
            Err(e) => report.refuse(kind, None, e.code()),
        }
    }
    out
}

fn known_orgs(c: &Connection) -> Result<BTreeMap<String, StoredOrg>> {
    let mut known: Vec<String> = c
        .prepare("SELECT DISTINCT org_id FROM project_attachments")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    known.extend(
        c.prepare("SELECT DISTINCT org_id FROM org_devices")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?,
    );
    known.extend(crate::sandboxes::held_orgs(c)?);
    known.sort_unstable();
    known.dedup();
    let mut orgs = BTreeMap::new();
    for id in known {
        if let Some(stored) = load_org(c, &id)? {
            orgs.insert(id, stored);
        }
    }
    Ok(orgs)
}

/// Records verified per `(kind, subject)` in one push; only the newest valid
/// one counts, so a held subject cannot be used to spend unbounded checks.
const MAX_ATTEMPTS_PER_SUBJECT: usize = 4;

/// Admins whose new revocations the device accepts: those of the head, and of
/// the other revision while the org is frozen. A revocation's own `revokedAt`
/// is never evidence of office, since its signer chooses it.
fn current_admins(stored: &StoredOrg) -> Vec<String> {
    admins_of(&stored.chain, stored.fork_roster().as_ref())
}

fn admins_of(chain: &VerifiedChain, fork: Option<&Roster>) -> Vec<String> {
    let mut admins: Vec<String> = chain
        .head()
        .admins
        .iter()
        .map(|a| a.account_key_id.clone())
        .collect();
    if let Some(fork) = fork {
        admins.extend(fork.admins.iter().map(|a| a.account_key_id.clone()));
    }
    admins.sort_unstable();
    admins.dedup();
    admins
}

/// Shape, date, signer and signature of a revocation that is new here.
fn admit_revocation(
    chain: &VerifiedChain,
    admins: &[String],
    r: &OrgRevocation,
    now: i64,
) -> std::result::Result<(), OrgError> {
    if r.revoked_at > now + MAX_CLOCK_SKEW_MS {
        return Err(OrgError::InvalidField("revokedAt"));
    }
    if !admins.contains(&r.signer_account_key_id) {
        return Err(OrgError::SignerNotAdmin);
    }
    org::verify_revocation(chain, r)
}

fn revocation_code(e: &OrgError) -> &'static str {
    match e {
        OrgError::InvalidField("revokedAt") => "org_revocation_future",
        e => e.code(),
    }
}

/// Tombstones of `org_revocations r` that end nothing this device holds now:
/// no attached project or attachment, no stored certificate or channel.
const UNHELD: &str = "NOT ((r.kind='project' AND EXISTS(SELECT 1 FROM project_attachments a WHERE a.org_id=r.org_id AND a.project_id=r.subject_id)) \
    OR (r.kind='attachment' AND EXISTS(SELECT 1 FROM project_attachments a WHERE a.org_id=r.org_id AND a.attachment_id=r.subject_id)) \
    OR (r.kind='orgDevice' AND EXISTS(SELECT 1 FROM org_devices od WHERE od.org_id=r.org_id AND od.org_device_id=r.subject_id)) \
    OR (r.kind='membership' AND EXISTS(SELECT 1 FROM project_memberships m WHERE m.org_id=r.org_id AND m.project_id||'/'||m.account_key_id=r.subject_id)) \
    OR (r.kind='channel' AND EXISTS(SELECT 1 FROM project_channels ch WHERE ch.org_id=r.org_id AND ch.channel_id=r.subject_id)) \
    OR r.kind IN ('sandbox','provisioner') \
    OR (r.kind IN ('attachment','project') AND EXISTS(SELECT 1 FROM sandbox_identity s, json_each(s.head_json,'$.projects') p WHERE s.org_id=r.org_id AND ((r.kind='attachment' AND json_extract(p.value,'$.attachmentId')=r.subject_id) OR (r.kind='project' AND json_extract(p.value,'$.projectId')=r.subject_id)))))";
const SIGNER: &str = "IFNULL(json_extract(r.revocation_json,'$.signerAccountKeyId'),'')";

/// Delete the oldest unheld tombstone matching `who`; whether one went.
fn evict_unheld(c: &Connection, org_id: &str, who: &str, arg: &str) -> Result<bool> {
    Ok(c.execute(
        &format!("DELETE FROM org_revocations WHERE rowid=(SELECT r.rowid FROM org_revocations r WHERE r.org_id=?1 AND {who} AND {UNHELD} ORDER BY r.rowid LIMIT 1)"),
        params![org_id, arg],
    )? > 0)
}

/// Make room for an unheld tombstone of `signer`, a current admin. Each current
/// admin has an equal share of the cap, counting only their unheld tombstones;
/// past their share their own oldest unheld one gives way. When the org's table
/// is full, unheld tombstones of signers who are no longer admins go first,
/// then the signer's own. Held tombstones are never evicted.
fn room_for_unheld(c: &Connection, org_id: &str, signer: &str, admins: &[String]) -> Result<bool> {
    let share = MAX_REVOCATIONS / admins.len().max(1) as u64;
    let own_unheld: u64 = c.query_row(
        &format!(
            "SELECT count(*) FROM org_revocations r WHERE r.org_id=?1 AND {SIGNER}=?2 AND {UNHELD}"
        ),
        params![org_id, signer],
        |r| r.get(0),
    )?;
    let own = format!("{SIGNER}=?2");
    if own_unheld >= share {
        return evict_unheld(c, org_id, &own, signer);
    }
    if count(
        c,
        "SELECT count(*) FROM org_revocations WHERE org_id=?1",
        org_id,
    )? < MAX_REVOCATIONS
    {
        return Ok(true);
    }
    let former = format!("{SIGNER} NOT IN (SELECT value FROM json_each(?2))");
    if evict_unheld(c, org_id, &former, &serde_json::to_string(admins)?)? {
        return Ok(true);
    }
    evict_unheld(c, org_id, &own, signer)
}

fn exists(c: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<bool> {
    Ok(c.query_row(sql, params, |r| r.get(0))?)
}

/// Whether a revocation ends something this device holds or is receiving in
/// the same push.
/// with subjects that never mattered here.
fn revocation_held(
    c: &Connection,
    r: &OrgRevocation,
    incoming_members: &std::collections::HashSet<(String, String)>,
    incoming_channels: &std::collections::HashSet<String>,
) -> Result<bool> {
    let attached_project = |project: &str| {
        exists(
            c,
            "SELECT EXISTS(SELECT 1 FROM project_attachments WHERE org_id=?1 AND project_id=?2)",
            params![r.org_id, project],
        )
    };
    Ok(match r.kind {
        RevocationKind::Project => {
            attached_project(&r.subject_id)?
                || crate::sandboxes::managed(c, &r.org_id, Some(&r.subject_id), None)?
        }
        RevocationKind::Attachment => {
            exists(
                c,
                "SELECT EXISTS(SELECT 1 FROM project_attachments WHERE org_id=?1 AND attachment_id=?2)",
                params![r.org_id, r.subject_id],
            )? || crate::sandboxes::managed(c, &r.org_id, None, Some(&r.subject_id))?
        }
        RevocationKind::OrgDevice => exists(
            c,
            "SELECT EXISTS(SELECT 1 FROM org_devices WHERE org_id=?1 AND org_device_id=?2)",
            params![r.org_id, r.subject_id],
        )?,
        RevocationKind::Membership => {
            r.subject_id.split_once('/').is_some_and(|(project, key)| {
                incoming_members.contains(&(project.to_string(), key.to_string()))
            }) || exists(
                c,
                "SELECT EXISTS(SELECT 1 FROM project_memberships WHERE org_id=?1 AND project_id||'/'||account_key_id=?2)",
                params![r.org_id, r.subject_id],
            )?
        }
        RevocationKind::Channel => {
            incoming_channels.contains(&r.subject_id)
                || exists(
                    c,
                    "SELECT EXISTS(SELECT 1 FROM project_channels WHERE org_id=?1 AND channel_id=?2)",
                    params![r.org_id, r.subject_id],
                )?
        }
        // They come in their own keys (`sandboxes::ingest_revocations`);
        // `admit_revocation` refuses both kinds here.
        RevocationKind::Sandbox | RevocationKind::Provisioner => false,
    })
}

/// Verify and store org state. Idempotent; records may arrive in any order and
/// in separate pushes (a certificate whose roster revision is not held yet is
/// refused and accepted when it comes again). Rosters and revocations are
/// committed first and on their own, so nothing later in a push (a full table,
/// a bad record) can keep a revocation from taking effect. A record over a
/// stored limit is refused alone.
pub(crate) fn ingest(c: &Connection, input: &OrgStateInput, now: i64) -> Result<IngestReport> {
    ingest_with(c, input, now, &[])
}

/// `ingest` with the image repositories a provisioner's owner allowed besides
/// the published sandbox image (`sandboxes::allowed_images`).
pub(crate) fn ingest_with(
    c: &Connection,
    input: &OrgStateInput,
    now: i64,
    images: &[String],
) -> Result<IngestReport> {
    if input.orgs.len() > MAX_PUSH_ITEMS {
        return owner_trust::reject(429, "org_state_limit");
    }
    let input_orgs: Vec<&OrgStateInput> = std::iter::once(input).chain(input.orgs.iter()).collect();
    let input_orgs = &input_orgs[..];
    let input = &input.flattened();
    let sizes = [
        input.rosters.len(),
        input.forks.len(),
        input.memberships.len(),
        input.approvals.len(),
        input.revocations.len(),
        input.channels.len(),
        input.org_devices.len(),
        input.org_device_policies.len(),
    ];
    if sizes.iter().any(|n| *n > MAX_PUSH_ITEMS) {
        return owner_trust::reject(429, "org_state_limit");
    }
    let mut report = IngestReport::default();
    let mut budget = Budget::default();
    let mut rosters: Vec<Roster> = records(&input.rosters, "roster", &mut report);
    rosters.extend(records::<Roster>(&input.forks, "roster", &mut report));
    rosters.sort_by_key(|r| r.revision);
    let revocations: Vec<OrgRevocation> = records(&input.revocations, "revocation", &mut report);
    let memberships: Vec<MembershipCertificate> =
        records(&input.memberships, "membership", &mut report);
    let approvals: Vec<OwnerApproval> = records(&input.approvals, "approval", &mut report);
    let channels: Vec<ProjectChannel> = records(&input.channels, "channel", &mut report);
    let org_device_recs: Vec<OrgDeviceRecord> =
        records(&input.org_devices, "org_device", &mut report);
    let org_device_policies: Vec<OrgDevicePolicyRecord> =
        records(&input.org_device_policies, "org_device_policy", &mut report);
    if input.sandbox_records.len() > MAX_PUSH_ITEMS
        || input.sandbox_revocations.len() > MAX_PUSH_ITEMS
        || input.provisioner_revocations.len() > MAX_PUSH_ITEMS
    {
        return owner_trust::reject(429, "org_state_limit");
    }
    let sandbox_revocations: Vec<OrgRevocation> =
        records(&input.sandbox_revocations, "revocation", &mut report);
    let provisioner_revocations: Vec<OrgRevocation> =
        records(&input.provisioner_revocations, "revocation", &mut report);
    let incoming_members: std::collections::HashSet<(String, String)> = memberships
        .iter()
        .map(|m| (m.project_id.clone(), m.member.account_key_id.clone()))
        .collect();
    let incoming_channels: std::collections::HashSet<String> =
        channels.iter().map(|c| c.channel_id.clone()).collect();

    // Phase 1: rosters (so the rest sees the new head) and revocations.
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    if owner_key(&tx)?.is_none() {
        report.ignored = true;
        return Ok(report);
    }
    crate::sandboxes::ingest_members(&tx, input_orgs, now)?;
    crate::sandboxes::ingest_designation(&tx, input_orgs, &mut report)?;
    crate::sandboxes::bootstrap_chain(&tx, &rosters, &mut report, now)?;
    let mut orgs = known_orgs(&tx)?;
    // Store confirmed org members delivered over the authenticated relay tunnel.
    for state in input_orgs {
        let (Some(org_id), Some(members)) = (&state.org_id, &state.members) else {
            continue;
        };
        if !orgs.contains_key(org_id) {
            continue;
        }
        let prev: Vec<(String, String)> = tx
            .prepare(
                "SELECT user_id,account_key_id FROM org_confirmed_members WHERE org_id=?1 ORDER BY user_id,account_key_id",
            )?
            .query_map([org_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut next: Vec<(String, String, String, String)> = members
            .iter()
            .take(MAX_PUSH_ITEMS)
            .filter_map(|m| {
                let user_id = m["userId"].as_str()?.to_owned();
                let label = m["label"].as_str().unwrap_or(&user_id).to_owned();
                let account_key_id = m["accountKeyId"].as_str()?.to_owned();
                let account_public_key = m["accountPublicKey"].as_str()?.to_owned();
                (org::account_key_id(&account_public_key).ok()? == account_key_id
                    && !user_id.is_empty())
                .then_some((user_id, label, account_key_id, account_public_key))
            })
            .collect();
        next.sort_by(|a, b| (&a.0, &a.2).cmp(&(&b.0, &b.2)));
        next.dedup_by(|a, b| a.2 == b.2);
        let next_keys: Vec<(String, String)> = next
            .iter()
            .map(|(u, _, k, _)| (u.clone(), k.clone()))
            .collect();
        if prev != next_keys {
            tx.execute(
                "DELETE FROM org_confirmed_members WHERE org_id=?1",
                [org_id],
            )?;
            for (user_id, label, account_key_id, account_public_key) in next {
                tx.execute(
                    "INSERT INTO org_confirmed_members(org_id,account_key_id,user_id,label,account_public_key,received_at) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![org_id, account_key_id, user_id, label, account_public_key, now],
                )?;
            }
            report.changed = true;
        }
    }
    for r in &rosters {
        match orgs.get_mut(&r.org_id) {
            Some(stored) => offer_roster(&tx, stored, r, &mut report, true, &mut budget, now)?,
            None => report.refuse("roster", Some(&r.org_id), "org_unknown"),
        }
    }
    // Newest first per subject: the first valid one is the one that counts.
    let mut revocations = revocations;
    revocations.sort_by(|a, b| {
        (
            &a.org_id,
            a.kind.as_str(),
            &a.subject_id,
            std::cmp::Reverse(a.revoked_at),
        )
            .cmp(&(
                &b.org_id,
                b.kind.as_str(),
                &b.subject_id,
                std::cmp::Reverse(b.revoked_at),
            ))
    });
    let mut attempts: HashMap<(String, &'static str, String), usize> = HashMap::new();
    let mut settled: std::collections::HashSet<(String, &'static str, String)> =
        std::collections::HashSet::new();
    for r in &revocations {
        let Some(stored) = orgs.get(&r.org_id) else {
            report.refuse("revocation", Some(&r.org_id), "org_unknown");
            continue;
        };
        let subject = (r.org_id.clone(), r.kind.as_str(), r.subject_id.clone());
        if settled.contains(&subject) {
            report.unchanged += 1;
            continue;
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT revoked_at FROM org_revocations WHERE org_id=?1 AND kind=?2 AND subject_id=?3",
                params![r.org_id, r.kind.as_str(), r.subject_id],
                |row| row.get(0),
            )
            .optional()?;
        // A later membership revocation ends more certificates; keep it.
        if existing.is_some_and(|at| at >= r.revoked_at) {
            report.unchanged += 1;
            continue;
        }
        let tried = attempts.entry(subject.clone()).or_default();
        if *tried >= MAX_ATTEMPTS_PER_SUBJECT {
            report.unchanged += 1;
            continue;
        }
        let held = revocation_held(&tx, r, &incoming_members, &incoming_channels)?;
        // Only a current admin adds a revocation, for any subject of an
        // attached org, so a member removed or a project closed before this
        // device saw them stays ended. Stored ones outlive their signer.
        let admins = current_admins(stored);
        if !admins.contains(&r.signer_account_key_id) {
            report.refuse("revocation", Some(&r.org_id), "org_signer_not_admin");
            continue;
        }
        // A revocation that ends something held is always verified (a few per
        // subject); the others share the push's failure budget.
        if !held && budget.exhausted() {
            report.refuse("revocation", Some(&r.org_id), "org_state_budget");
            continue;
        }
        *tried += 1;
        if let Err(e) = admit_revocation(&stored.chain, &admins, r, now) {
            if !held {
                budget.note(&e);
            }
            report.refuse("revocation", Some(&r.org_id), revocation_code(&e));
            continue;
        }
        // Tombstones of subjects the device holds are never refused for space.
        if !held
            && existing.is_none()
            && !room_for_unheld(&tx, &r.org_id, &r.signer_account_key_id, &admins)?
        {
            report.refuse("revocation", Some(&r.org_id), "org_state_limit");
            continue;
        }
        settled.insert(subject);
        tx.execute(
            "INSERT INTO org_revocations(org_id,kind,subject_id,revoked_at,revocation_json) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(org_id,kind,subject_id) DO UPDATE SET revoked_at=excluded.revoked_at,revocation_json=excluded.revocation_json",
            params![r.org_id, r.kind.as_str(), r.subject_id, r.revoked_at, serde_json::to_string(r)?],
        )?;
        if r.kind == RevocationKind::Membership {
            if let Some((project, key)) = r.subject_id.split_once('/') {
                tx.execute(
                    "DELETE FROM project_memberships WHERE org_id=?1 AND project_id=?2 AND account_key_id=?3 AND issued_at<?4",
                    params![r.org_id, project, key, r.revoked_at],
                )?;
            }
        }
        report.accept();
    }
    crate::sandboxes::ingest_revocations(
        &tx,
        &orgs,
        &sandbox_revocations,
        &provisioner_revocations,
        &mut report,
        now,
    )?;
    if report.changed {
        crate::grants::revoke_orphans(&tx, now)?;
    }
    tx.commit()?;

    // Phase 2: grants (certificates, approvals, channels).
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let Some(owner) = owner_key(&tx)? else {
        return Ok(report);
    };
    let orgs = known_orgs(&tx)?;
    let device = owner_trust::device_id(&tx).ok();
    let mut changed = false;
    let mut revoked: HashMap<String, Revocations> = HashMap::new();
    // Sync owner-signed org-device ceiling updates pushed over org-state for
    // org devices already installed on this device.
    for od in &org_device_recs {
        let Some(stored) = orgs.get(&od.org_id) else {
            report.refuse("org_device", Some(&od.org_id), "org_unknown");
            continue;
        };
        let Some(device_id) = device.as_deref() else {
            continue;
        };
        let existing: Option<String> = tx
            .query_row(
                "SELECT record_json FROM org_devices WHERE org_device_id=?1 AND org_id=?2",
                params![od.org_device_id, od.org_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(existing_json) = existing else {
            report.refuse("org_device", Some(&od.org_id), "org_device_unknown");
            continue;
        };
        let new_json = serde_json::to_string(od)?;
        if existing_json == new_json {
            report.unchanged += 1;
            continue;
        }
        if od.created_at > now + MAX_CLOCK_SKEW_MS {
            report.refuse("org_device", Some(&od.org_id), "org_record_future");
            continue;
        }
        if let Ok(prev) = serde_json::from_str::<OrgDeviceRecord>(&existing_json) {
            if od.created_at < prev.created_at {
                report.unchanged += 1;
                continue;
            }
        }
        if budget.exhausted() {
            report.refuse("org_device", Some(&od.org_id), "org_state_budget");
            continue;
        }
        let ctx = AttachmentContext {
            owner: &owner,
            device_id,
            device_org: Some(&od.org_id),
            now,
        };
        if let Err(e) = org::verify_org_device(&stored.chain, od, &ctx) {
            budget.note(&e);
            report.refuse("org_device", Some(&od.org_id), e.code());
            continue;
        }
        if !revoked.contains_key(&od.org_id) {
            let all = revocations_of(&tx, &od.org_id)?;
            revoked.insert(
                od.org_id.clone(),
                Revocations::verified(&stored.chain, &all),
            );
        }
        if revoked[&od.org_id].org_device_revoked(od) {
            report.refuse("org_device", Some(&od.org_id), "org_revoked");
            continue;
        }
        tx.execute(
            "UPDATE org_devices SET record_json=?2 WHERE org_device_id=?1",
            params![od.org_device_id, new_json],
        )?;
        report.accept();
        changed = true;
    }

    // Ingest admin-signed org-device policies BEFORE memberships so policies
    // with `visibility: "projects"` immediately qualify those projects' certificates.
    for p in &org_device_policies {
        let Some(stored) = orgs.get(&p.org_id) else {
            report.refuse("org_device_policy", Some(&p.org_id), "org_unknown");
            continue;
        };
        if !exists(
            &tx,
            "SELECT EXISTS(SELECT 1 FROM org_devices WHERE org_device_id=?1 AND org_id=?2)",
            params![p.org_device_id, p.org_id],
        )? {
            report.refuse("org_device_policy", Some(&p.org_id), "org_device_unknown");
            continue;
        }
        if p.issued_at > now + MAX_CLOCK_SKEW_MS {
            report.refuse("org_device_policy", Some(&p.org_id), "org_record_future");
            continue;
        }
        let existing: Option<(i64, String)> = tx
            .query_row(
                "SELECT issued_at,policy_json FROM org_device_policies WHERE org_device_id=?1",
                [&p.org_device_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let json = serde_json::to_string(p)?;
        if existing
            .as_ref()
            .is_some_and(|(at, old)| *old == json || *at >= p.issued_at)
        {
            report.unchanged += 1;
            continue;
        }
        if budget.exhausted() {
            report.refuse("org_device_policy", Some(&p.org_id), "org_state_budget");
            continue;
        }
        if let Err(e) = org::verify_org_device_policy(&stored.chain, p, Admission::New) {
            budget.note(&e);
            report.refuse("org_device_policy", Some(&p.org_id), e.code());
            continue;
        }
        tx.execute(
            "INSERT INTO org_device_policies(org_device_id,org_id,policy_json,issued_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(org_device_id) DO UPDATE SET org_id=excluded.org_id,policy_json=excluded.policy_json,issued_at=excluded.issued_at",
            params![p.org_device_id, p.org_id, json, p.issued_at],
        )?;
        report.accept();
        changed = true;
    }

    let attached = |org_id: &str, project: &str| -> Result<bool> {
        if exists(
            &tx,
            "SELECT EXISTS(SELECT 1 FROM project_attachments WHERE org_id=?1 AND project_id=?2)",
            params![org_id, project],
        )? || crate::sandboxes::managed(&tx, org_id, Some(project), None)?
        {
            return Ok(true);
        }
        Ok(org_device_policies_of(&tx, org_id)?.into_iter().any(|p| {
            p.visibility == OrgDeviceVisibility::Projects
                && p.project_ids.iter().any(|id| id == project)
        }))
    };
    for m in &memberships {
        let Some(stored) = orgs.get(&m.org_id) else {
            report.refuse("membership", Some(&m.org_id), "org_unknown");
            continue;
        };
        if !attached(&m.org_id, &m.project_id)? {
            report.refuse("membership", Some(&m.org_id), "project_not_attached");
            continue;
        }
        // A certificate from the future could outlive any revocation dated now.
        if m.issued_at > now + MAX_CLOCK_SKEW_MS {
            report.refuse("membership", Some(&m.org_id), "org_record_future");
            continue;
        }
        let hash = org::membership_hash(m);
        let newest: Option<(String, i64)> = tx
            .query_row(
                "SELECT certificate_hash,issued_at FROM project_memberships WHERE org_id=?1 AND project_id=?2 AND account_key_id=?3 ORDER BY issued_at DESC LIMIT 1",
                params![m.org_id, m.project_id, m.member.account_key_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        // Held, or superseded by a newer certificate for the same member.
        if newest
            .as_ref()
            .is_some_and(|(held, at)| *held == hash || *at >= m.issued_at)
        {
            report.unchanged += 1;
            continue;
        }
        if budget.exhausted() {
            report.refuse("membership", Some(&m.org_id), "org_state_budget");
            continue;
        }
        // A frozen org accepts no new certificates (`Admission::New`).
        if let Err(e) = org::verify_membership(&stored.chain, m, Admission::New) {
            budget.note(&e);
            report.refuse("membership", Some(&m.org_id), e.code());
            continue;
        }
        if !revoked.contains_key(&m.org_id) {
            let all = revocations_of(&tx, &m.org_id)?;
            revoked.insert(m.org_id.clone(), Revocations::verified(&stored.chain, &all));
        }
        if revoked[&m.org_id].membership_revoked(m) {
            report.refuse("membership", Some(&m.org_id), "org_revoked");
            continue;
        }
        if newest.is_none()
            && count(
                &tx,
                "SELECT count(*) FROM project_memberships WHERE org_id=?1",
                &m.org_id,
            )? >= MAX_MEMBERSHIPS
        {
            report.refuse("membership", Some(&m.org_id), "org_state_limit");
            continue;
        }
        // The newer certificate replaces the older ones of that member.
        tx.execute(
            "DELETE FROM project_approvals WHERE certificate_hash IN (SELECT certificate_hash FROM project_memberships WHERE org_id=?1 AND project_id=?2 AND account_key_id=?3)",
            params![m.org_id, m.project_id, m.member.account_key_id],
        )?;
        tx.execute(
            "DELETE FROM project_memberships WHERE org_id=?1 AND project_id=?2 AND account_key_id=?3",
            params![m.org_id, m.project_id, m.member.account_key_id],
        )?;
        tx.execute(
            "INSERT INTO project_memberships(org_id,project_id,account_key_id,certificate_hash,certificate_json,issued_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![m.org_id, m.project_id, m.member.account_key_id, hash, serde_json::to_string(m)?, m.issued_at],
        )?;
        report.accept();
        changed = true;
    }

    for p in &approvals {
        if p.version != 1 || p.owner_account_key_id != owner.account_key_id {
            report.refuse("approval", Some(&p.org_id), "attachment_wrong_owner");
            continue;
        }
        let held: Option<(String, String)> = tx
            .query_row(
                "SELECT org_id,project_id FROM project_attachments WHERE attachment_id=?1",
                [&p.attachment_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let managed =
            crate::sandboxes::managed(&tx, &p.org_id, Some(&p.project_id), Some(&p.attachment_id))?;
        if !managed && held != Some((p.org_id.clone(), p.project_id.clone())) {
            report.refuse("approval", Some(&p.org_id), "attachment_unknown");
            continue;
        }
        if exists(
            &tx,
            "SELECT EXISTS(SELECT 1 FROM project_approvals WHERE attachment_id=?1 AND certificate_hash=?2)",
            params![p.attachment_id, p.certificate_hash],
        )? {
            report.unchanged += 1;
            continue;
        }
        if budget.exhausted() {
            report.refuse("approval", Some(&p.org_id), "org_state_budget");
            continue;
        }
        // The certificate it names may arrive later; `project_access` checks the
        // hash against it. Only the owner's signature is checked here.
        if owner_trust::verify_signature(
            &owner.account_public_key,
            &org::approval_signing_input(p),
            &p.signature,
        )
        .is_err()
        {
            budget.note(&OrgError::BadSignature);
            report.refuse("approval", Some(&p.org_id), "org_bad_signature");
            continue;
        }
        if count(
            &tx,
            "SELECT count(*) FROM project_approvals WHERE attachment_id=?1",
            &p.attachment_id,
        )? >= MAX_APPROVALS
        {
            report.refuse("approval", Some(&p.org_id), "org_state_limit");
            continue;
        }
        tx.execute(
            "INSERT INTO project_approvals(attachment_id,certificate_hash,approval_json) VALUES(?1,?2,?3)",
            params![p.attachment_id, p.certificate_hash, serde_json::to_string(p)?],
        )?;
        report.accept();
        changed = true;
    }

    for ch in &channels {
        let Some(stored) = orgs.get(&ch.org_id) else {
            report.refuse("channel", Some(&ch.org_id), "org_unknown");
            continue;
        };
        if !attached(&ch.org_id, &ch.project_a)? && !attached(&ch.org_id, &ch.project_b)? {
            report.refuse("channel", Some(&ch.org_id), "project_not_attached");
            continue;
        }
        if ch.created_at > now + MAX_CLOCK_SKEW_MS {
            report.refuse("channel", Some(&ch.org_id), "org_record_future");
            continue;
        }
        let json = serde_json::to_string(ch)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT record_json FROM project_channels WHERE channel_id=?1",
                [&ch.channel_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            if existing == json {
                report.unchanged += 1;
            } else {
                report.refuse("channel", Some(&ch.org_id), "channel_conflict");
            }
            continue;
        }
        if budget.exhausted() {
            report.refuse("channel", Some(&ch.org_id), "org_state_budget");
            continue;
        }
        if let Err(e) = org::verify_channel(&stored.chain, ch, Admission::New) {
            budget.note(&e);
            report.refuse("channel", Some(&ch.org_id), e.code());
            continue;
        }
        if count(
            &tx,
            "SELECT count(*) FROM project_channels WHERE org_id=?1",
            &ch.org_id,
        )? >= MAX_CHANNELS
        {
            report.refuse("channel", Some(&ch.org_id), "org_state_limit");
            continue;
        }
        tx.execute(
            "INSERT INTO project_channels(channel_id,org_id,record_json) VALUES(?1,?2,?3)",
            params![ch.channel_id, ch.org_id, json],
        )?;
        report.accept();
        changed = true;
    }

    let before = report.accepted;
    crate::sandboxes::ingest_records(&tx, &orgs, &input.sandbox_records, images, &mut report, now)?;
    changed |= report.accepted > before || report.changed;
    if changed {
        // A replaced certificate may narrow (a lower role, a missing approval).
        crate::grants::revoke_orphans(&tx, now)?;
    }
    tx.commit()?;
    if report.accepted > 0 {
        tracing::info!(accepted = report.accepted, "org state items accepted");
    }
    Ok(report)
}

/// Ingest, then end what lost its authority at once: registrations of members
/// without access are already gone; secure channels of invalid principals are
/// closed, and the tunnel's sweep closes relay clients (`tunnel.rs`).
pub(crate) fn apply(state: &Supervisor, input: &OrgStateInput) -> Result<IngestReport> {
    let images = crate::sandboxes::allowed_images(state);
    let report = state
        .db
        .with(|c| ingest_with(c, input, owner_trust::now(), &images))?;
    if report.changed {
        crate::ports::close_unauthorized(state);
        crate::secure_transport::invalidate_unauthorized_channels(state);
    }
    Ok(report)
}

// ---------------------------------------------------------------------------
// Attachments (owner)

fn attachment_status(
    chain: Option<&VerifiedChain>,
    revocations: Option<&Revocations>,
    a: &Attachment,
    owner: &AccountKey,
    device: &str,
    now: i64,
) -> &'static str {
    let Some(chain) = chain else {
        return "invalid";
    };
    let ctx = AttachmentContext {
        owner,
        device_id: device,
        device_org: None,
        now,
    };
    match org::verify_attachment(chain, a, &ctx) {
        Err(OrgError::Expired) => "expired",
        Err(_) => "invalid",
        Ok(()) if chain.is_closed() => "closed",
        Ok(()) if revocations.is_some_and(|r| r.attachment_revoked(a)) => "revoked",
        Ok(()) => "live",
    }
}

fn org_device_status(
    chain: Option<&VerifiedChain>,
    revocations: Option<&Revocations>,
    od: &OrgDeviceRecord,
    owner: &AccountKey,
    device: &str,
    now: i64,
) -> &'static str {
    let Some(chain) = chain else {
        return "invalid";
    };
    let ctx = AttachmentContext {
        owner,
        device_id: device,
        device_org: None,
        now,
    };
    match org::verify_org_device(chain, od, &ctx) {
        Err(OrgError::Expired) => "expired",
        Err(_) => "invalid",
        Ok(()) if chain.is_closed() => "closed",
        Ok(()) if revocations.is_some_and(|r| r.org_device_revoked(od)) => "revoked",
        Ok(()) => "live",
    }
}

/// One org per device across both project attachments and org-level devices:
/// a live record of another org refuses this one; dead ones (revoked, expired,
/// closed) and their org's records give way.
fn enforce_single_org(
    tx: &Transaction<'_>,
    target_org_id: &str,
    owner: &AccountKey,
    device: &str,
    now: i64,
) -> Result<()> {
    let stored_attachments = attachments(tx)?;
    let stored_devices = org_devices(tx)?;
    let mut others: Vec<String> = Vec::new();
    for (other, _, _) in &stored_attachments {
        if other.org_id != target_org_id && !others.contains(&other.org_id) {
            others.push(other.org_id.clone());
        }
    }
    for (other, _, _) in &stored_devices {
        if other.org_id != target_org_id && !others.contains(&other.org_id) {
            others.push(other.org_id.clone());
        }
    }
    for other in &others {
        let stored = load_org(tx, other)?;
        let revocations = stored.as_ref().map(|s| {
            Revocations::verified(&s.chain, &revocations_of(tx, other).unwrap_or_default())
        });
        let live_attachment = stored_attachments.iter().any(|(o, _, _)| {
            &o.org_id == other
                && attachment_status(
                    stored.as_ref().map(|s| &s.chain),
                    revocations.as_ref(),
                    o,
                    owner,
                    device,
                    now,
                ) == "live"
        });
        let live_org_device = stored_devices.iter().any(|(o, _, _)| {
            &o.org_id == other
                && org_device_status(
                    stored.as_ref().map(|s| &s.chain),
                    revocations.as_ref(),
                    o,
                    owner,
                    device,
                    now,
                ) == "live"
        });
        if live_attachment || live_org_device {
            return org_reject(OrgError::OtherOrg);
        }
    }
    for other in &others {
        purge_org(tx, other)?;
    }
    Ok(())
}

fn admit_owner_chain(
    tx: &Transaction<'_>,
    org_id: &str,
    rosters: &[Roster],
    pin: &RosterPin,
    resolve_fork: bool,
    now: i64,
) -> Result<VerifiedChain> {
    match load_org(tx, org_id)? {
        None => {
            let chain = VerifiedChain::verify(rosters, Some(pin)).or_else(org_reject)?;
            for r in chain.revisions() {
                store_roster(tx, r)?;
            }
            store_owner_pin(tx, org_id, pin, now, true)?;
            Ok(chain)
        }
        Some(mut stored) => {
            let mut report = IngestReport::default();
            let mut budget = Budget::default();
            for r in rosters.iter().filter(|r| r.org_id == org_id) {
                offer_roster(
                    tx,
                    &mut stored,
                    r,
                    &mut report,
                    !resolve_fork,
                    &mut budget,
                    now,
                )?;
            }
            match stored.chain.forked_at() {
                Some(fork) if resolve_fork => {
                    if pin.revision < fork {
                        return org_reject(OrgError::RosterFork { revision: fork });
                    }
                    let chain = VerifiedChain::verify(rosters, Some(pin)).or_else(org_reject)?;
                    tx.execute("DELETE FROM org_rosters WHERE org_id=?1", [org_id])?;
                    for r in chain.revisions() {
                        store_roster(tx, r)?;
                    }
                    tx.execute(
                        "UPDATE org_trust_state SET forked_at=NULL,fork_json=NULL,updated_at=?2 WHERE org_id=?1",
                        params![org_id, now],
                    )?;
                    store_owner_pin(tx, org_id, pin, now, true)?;
                    tracing::warn!(org_id = %org_id, revision = pin.revision, "owner resolved org roster fork");
                    Ok(chain)
                }
                fork => {
                    if let Err(e) = stored.chain.check_pin(pin) {
                        if let Some(revision) = fork {
                            return org_reject(OrgError::RosterFork { revision });
                        }
                        return org_reject(e);
                    }
                    store_owner_pin(tx, org_id, pin, now, false)?;
                    Ok(stored.chain)
                }
            }
        }
    }
}

/// `new` gives no one more than `old` did: same place, a ceiling no higher.
fn narrows(old: &Attachment, new: &Attachment) -> bool {
    old.org_id == new.org_id
        && old.project_id == new.project_id
        && old.scope == new.scope
        && old.workspace_id == new.workspace_id
        && new.ceiling.thread_access <= old.ceiling.thread_access
        && new.ceiling.workspace_access <= old.ceiling.workspace_access
        && (old.ceiling.can_create_threads || !new.ceiling.can_create_threads)
}

fn install(
    c: &Connection,
    id: &str,
    input: &AttachInput,
    principal: &BrowserPrincipal,
    now: i64,
) -> Result<Value> {
    if !principal.is_owner() {
        return owner_trust::reject(403, "owner_required");
    }
    let a: Attachment = record(&input.attachment).or_else(org_reject)?;
    if a.attachment_id != id {
        return owner_trust::reject(400, "org_record_invalid");
    }
    if input.rosters.len() as u64 > org::MAX_ROSTER_REVISIONS {
        return owner_trust::reject(400, "roster_too_long");
    }
    let rosters = parse_rosters(&input.rosters).or_else(org_reject)?;
    // The revocations sent with the attachment are checked in full before
    // anything is stored, so a refusal leaves the device unchanged.
    if input.revocations.len() > MAX_PUSH_ITEMS {
        return owner_trust::reject(429, "org_state_limit");
    }
    let sent = input
        .revocations
        .iter()
        .map(record::<OrgRevocation>)
        .collect::<org::OrgResult<Vec<_>>>()
        .or_else(org_reject)?;
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let Some(owner) = owner_key(&tx)? else {
        return owner_trust::reject(409, "device_not_bound");
    };
    let device = owner_trust::device_id(&tx)?;
    // A sandbox belongs to its org (docs/sandboxes.md); its org-managed
    // attachments are replaced only by an admin's new record.
    if let Some(org) = crate::sandboxes::identity_org(&tx)? {
        if org != a.org_id {
            return org_reject(OrgError::OtherOrg);
        }
        if crate::sandboxes::managed(&tx, &a.org_id, None, Some(id))? {
            return owner_trust::reject(409, "sandbox_attachment");
        }
    }
    let existing: Option<i64> = tx
        .query_row(
            "SELECT created_at FROM project_attachments WHERE attachment_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_none()
        && tx.query_row("SELECT count(*) FROM project_attachments", [], |r| {
            r.get::<_, u64>(0)
        })? >= MAX_ATTACHMENTS
    {
        return owner_trust::reject(409, "attachment_limit");
    }

    enforce_single_org(&tx, &a.org_id, &owner, &device, now)?;

    let chain = admit_owner_chain(
        &tx,
        &a.org_id,
        &rosters,
        &a.roster_pin,
        input.resolve_fork,
        now,
    )?;
    if chain.is_closed() {
        return org_reject(OrgError::OrgClosed);
    }
    let ctx = AttachmentContext {
        owner: &owner,
        device_id: &device,
        device_org: Some(&a.org_id),
        now,
    };
    if let Err(e) = org::verify_attachment(&chain, &a, &ctx) {
        return org_reject(e);
    }
    let fork: Option<Roster> = tx
        .query_row(
            "SELECT fork_json FROM org_trust_state WHERE org_id=?1 AND forked_at IS NOT NULL",
            [&a.org_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok());
    let admins = admins_of(&chain, fork.as_ref());
    let mut kept = Vec::new();
    for r in sent {
        if r.org_id != a.org_id {
            return org_reject(OrgError::OrgMismatch);
        }
        // A former admin's revocation in the org's history is not taken (only
        // current admins add revocations), but it is no reason to refuse.
        if !admins.contains(&r.signer_account_key_id) {
            continue;
        }
        if let Err(e) = admit_revocation(&chain, &admins, &r, now) {
            return owner_trust::reject(status_of(&e), revocation_code(&e));
        }
        kept.push(r);
    }
    let sent = kept;
    let mut known = revocations_of(&tx, &a.org_id)?;
    known.extend(sent);
    if Revocations::verified(&chain, &known).attachment_revoked(&a) {
        return org_reject(OrgError::Revoked);
    }
    // Approvals name the attachment ID, not its ceiling: an owner who widens an
    // attachment under the same ID approves its members again.
    let previous: Option<String> = tx
        .query_row(
            "SELECT record_json FROM project_attachments WHERE attachment_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(old) = previous.and_then(|s| serde_json::from_str::<Attachment>(&s).ok()) {
        if !narrows(&old, &a) {
            tx.execute("DELETE FROM project_approvals WHERE attachment_id=?1", [id])?;
        }
    }
    tx.execute(
        "INSERT INTO project_attachments(attachment_id,org_id,project_id,record_json,created_at,created_by) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(attachment_id) DO UPDATE SET org_id=excluded.org_id,project_id=excluded.project_id,record_json=excluded.record_json",
        params![id, a.org_id, a.project_id, serde_json::to_string(&a)?, existing.unwrap_or(now), principal.actor()],
    )?;
    // A replaced attachment may narrow (scope, ceiling, approval).
    crate::grants::revoke_orphans(&tx, now)?;
    tx.commit()?;
    Ok(
        json!({"attachment":a,"createdAt":existing.unwrap_or(now),"createdBy":principal.actor(),"status":"live"}),
    )
}

fn remove(c: &Connection, id: &str, now: i64) -> Result<Value> {
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let org_id: Option<String> = tx
        .query_row(
            "SELECT org_id FROM project_attachments WHERE attachment_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    tx.execute("DELETE FROM project_approvals WHERE attachment_id=?1", [id])?;
    tx.execute(
        "DELETE FROM project_attachments WHERE attachment_id=?1",
        [id],
    )?;
    if let Some(org_id) = org_id {
        if count(
            &tx,
            "SELECT count(*) FROM project_attachments WHERE org_id=?1",
            &org_id,
        )? == 0
            && count(
                &tx,
                "SELECT count(*) FROM org_devices WHERE org_id=?1",
                &org_id,
            )? == 0
        {
            purge_org(&tx, &org_id)?;
        }
    }
    crate::grants::revoke_orphans(&tx, now)?;
    tx.commit()?;
    Ok(json!({}))
}

fn install_org_device(
    c: &Connection,
    id: &str,
    input: &OrgDeviceInstallInput,
    principal: &BrowserPrincipal,
    now: i64,
) -> Result<Value> {
    if !principal.is_owner() {
        return owner_trust::reject(403, "owner_required");
    }
    let od: OrgDeviceRecord = record(&input.org_device).or_else(org_reject)?;
    if od.org_device_id != id {
        return owner_trust::reject(400, "org_record_invalid");
    }
    if input.rosters.len() as u64 > org::MAX_ROSTER_REVISIONS {
        return owner_trust::reject(400, "roster_too_long");
    }
    let rosters = parse_rosters(&input.rosters).or_else(org_reject)?;
    if input.revocations.len() > MAX_PUSH_ITEMS {
        return owner_trust::reject(429, "org_state_limit");
    }
    let sent = input
        .revocations
        .iter()
        .map(record::<OrgRevocation>)
        .collect::<org::OrgResult<Vec<_>>>()
        .or_else(org_reject)?;
    let policy_opt: Option<OrgDevicePolicyRecord> = match &input.policy {
        Some(v) if !v.is_null() => Some(record(v).or_else(org_reject)?),
        _ => None,
    };
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let Some(owner) = owner_key(&tx)? else {
        return owner_trust::reject(409, "device_not_bound");
    };
    let device = owner_trust::device_id(&tx)?;
    if crate::sandboxes::identity_org(&tx)?.is_some() {
        return owner_trust::reject(409, "sandbox_device");
    }
    let existing: Option<i64> = tx
        .query_row(
            "SELECT created_at FROM org_devices WHERE org_device_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_none()
        && tx.query_row("SELECT count(*) FROM org_devices", [], |r| {
            r.get::<_, u64>(0)
        })? >= MAX_ORG_DEVICES
    {
        return owner_trust::reject(409, "org_device_limit");
    }

    enforce_single_org(&tx, &od.org_id, &owner, &device, now)?;

    let chain = admit_owner_chain(
        &tx,
        &od.org_id,
        &rosters,
        &od.roster_pin,
        input.resolve_fork,
        now,
    )?;
    if chain.is_closed() {
        return org_reject(OrgError::OrgClosed);
    }
    let ctx = AttachmentContext {
        owner: &owner,
        device_id: &device,
        device_org: Some(&od.org_id),
        now,
    };
    if let Err(e) = org::verify_org_device(&chain, &od, &ctx) {
        return org_reject(e);
    }
    if let Some(p) = &policy_opt {
        if p.org_id != od.org_id || p.org_device_id != od.org_device_id {
            return owner_trust::reject(400, "policy_mismatch");
        }
        if p.issued_at > now + MAX_CLOCK_SKEW_MS {
            return owner_trust::reject(400, "org_record_future");
        }
        if let Err(e) = org::verify_org_device_policy(&chain, p, Admission::New) {
            return org_reject(e);
        }
    }
    let fork: Option<Roster> = tx
        .query_row(
            "SELECT fork_json FROM org_trust_state WHERE org_id=?1 AND forked_at IS NOT NULL",
            [&od.org_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok());
    let admins = admins_of(&chain, fork.as_ref());
    let mut kept = Vec::new();
    for r in sent {
        if r.org_id != od.org_id {
            return org_reject(OrgError::OrgMismatch);
        }
        if !admins.contains(&r.signer_account_key_id) {
            continue;
        }
        if let Err(e) = admit_revocation(&chain, &admins, &r, now) {
            return owner_trust::reject(status_of(&e), revocation_code(&e));
        }
        kept.push(r);
    }
    let mut known = revocations_of(&tx, &od.org_id)?;
    known.extend(kept);
    if Revocations::verified(&chain, &known).org_device_revoked(&od) {
        return org_reject(OrgError::Revoked);
    }
    tx.execute(
        "INSERT INTO org_devices(org_device_id,org_id,record_json,created_at,created_by) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(org_device_id) DO UPDATE SET org_id=excluded.org_id,record_json=excluded.record_json",
        params![id, od.org_id, serde_json::to_string(&od)?, existing.unwrap_or(now), principal.actor()],
    )?;
    if let Some(p) = &policy_opt {
        // Keep a newer stored policy, as `ingest_with` does.
        tx.execute(
            "INSERT INTO org_device_policies(org_device_id,org_id,policy_json,issued_at) VALUES(?1,?2,?3,?4)
             ON CONFLICT(org_device_id) DO UPDATE SET org_id=excluded.org_id,policy_json=excluded.policy_json,issued_at=excluded.issued_at
             WHERE excluded.issued_at>org_device_policies.issued_at",
            params![p.org_device_id, p.org_id, serde_json::to_string(p)?, p.issued_at],
        )?;
    }
    crate::grants::revoke_orphans(&tx, now)?;
    tx.commit()?;
    Ok(json!({
        "orgDevice": od,
        "policy": policy_opt,
        "createdAt": existing.unwrap_or(now),
        "createdBy": principal.actor(),
        "status": "live",
    }))
}

fn remove_org_device(c: &Connection, id: &str, now: i64) -> Result<Value> {
    let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
    let org_id: Option<String> = tx
        .query_row(
            "SELECT org_id FROM org_devices WHERE org_device_id=?1",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    tx.execute(
        "DELETE FROM org_device_policies WHERE org_device_id=?1",
        [id],
    )?;
    tx.execute("DELETE FROM org_devices WHERE org_device_id=?1", [id])?;
    if let Some(org_id) = org_id {
        if count(
            &tx,
            "SELECT count(*) FROM project_attachments WHERE org_id=?1",
            &org_id,
        )? == 0
            && count(
                &tx,
                "SELECT count(*) FROM org_devices WHERE org_id=?1",
                &org_id,
            )? == 0
        {
            purge_org(&tx, &org_id)?;
        }
    }
    crate::grants::revoke_orphans(&tx, now)?;
    tx.commit()?;
    Ok(json!({}))
}

// ---------------------------------------------------------------------------
// Access (cached per database and org-state generation)

struct LoadedOrg {
    chain: VerifiedChain,
    memberships: Vec<MembershipCertificate>,
    approvals: Vec<OwnerApproval>,
    revocations: Vec<OrgRevocation>,
    org_device_policies: Vec<OrgDevicePolicyRecord>,
    /// Org devices whose stored policy is not fork-safe: they fail closed.
    fork_blocked: Vec<String>,
    confirmed_members: Vec<ConfirmedMember>,
}

struct Snapshot {
    generation: i64,
    owner: Option<AccountKey>,
    device: Option<String>,
    /// The next attachment or org-device expiry: access is computed again from then on.
    valid_until: i64,
    attachments: Vec<Attachment>,
    /// Org-level device records installed on this device.
    org_devices: Vec<OrgDeviceRecord>,
    /// A sandbox's org-managed attachments (`sandboxes::managed_attachments`).
    managed: Vec<Attachment>,
    orgs: Vec<LoadedOrg>,
    members: Mutex<HashMap<MemberKey, Arc<Vec<ProjectAccess>>>>,
    org_device_members: Mutex<HashMap<MemberKey, Arc<Vec<OrgDeviceAccessRow>>>>,
}

/// `(userId, accountKeyId)` of a member.
type MemberKey = (String, String);

type Cache = Mutex<HashMap<String, Arc<Snapshot>>>;
static CACHE: OnceLock<Cache> = OnceLock::new();

fn snapshot(c: &Connection, now: i64) -> Result<Arc<Snapshot>> {
    let (generation, owner, device) = c.query_row(
        "SELECT g.generation,t.account_key_id,t.account_public_key,t.relay_device_id FROM org_trust_generation g, device_owner_trust t WHERE g.singleton=1 AND t.singleton=1",
        [],
        |r| {
            let key: Option<String> = r.get(1)?;
            let public: Option<String> = r.get(2)?;
            Ok((
                r.get::<_, i64>(0)?,
                key.zip(public).map(|(account_key_id, account_public_key)| AccountKey {
                    account_key_id,
                    account_public_key,
                }),
                r.get::<_, Option<String>>(3)?.filter(|d| !d.is_empty()),
            ))
        },
    )?;
    let path = c.path().unwrap_or_default().to_string();
    // Inside a transaction the generation may be rolled back, so nothing read
    // there is cached.
    let cacheable = c.is_autocommit() && !path.is_empty();
    if cacheable {
        let cache = CACHE.get_or_init(Mutex::default).lock().unwrap();
        if let Some(hit) = cache.get(&path) {
            if hit.generation == generation
                && hit.owner.as_ref().map(|o| &o.account_key_id)
                    == owner.as_ref().map(|o| &o.account_key_id)
                && hit.device == device
                && now < hit.valid_until
            {
                return Ok(hit.clone());
            }
        }
    }
    let mut attachments: Vec<Attachment> = attachments(c)?.into_iter().map(|(a, _, _)| a).collect();
    let mut stored_org_devices: Vec<OrgDeviceRecord> =
        org_devices(c)?.into_iter().map(|(d, _, _)| d).collect();
    // One org per device: a sandbox honours only its own org's attachments and never normal org devices.
    let sandbox_org = crate::sandboxes::identity_org(c)?;
    if let Some(org) = &sandbox_org {
        attachments.retain(|a| &a.org_id == org);
        stored_org_devices.clear();
    }
    let mut org_ids: Vec<&str> = attachments.iter().map(|a| a.org_id.as_str()).collect();
    org_ids.extend(stored_org_devices.iter().map(|d| d.org_id.as_str()));
    org_ids.extend(sandbox_org.as_deref());
    org_ids.sort_unstable();
    org_ids.dedup();
    let mut orgs = Vec::new();
    for id in org_ids {
        if let Some(stored) = load_org(c, id)? {
            // A frozen org fails closed: only records every branch's
            // admins stand behind still count.
            let fork = stored.fork_roster();
            let memberships = memberships_of(c, id)?
                .into_iter()
                .filter(|m| fork_safe(&stored.chain, fork.as_ref(), &m.signer_account_key_id))
                .collect();
            // A policy not every branch's admins stand behind is not dropped
            // (that would fall back to the unconfigured default): its org
            // device gives no one access.
            let (org_device_policies, fork_blocked): (Vec<_>, Vec<_>) =
                org_device_policies_of(c, id)?.into_iter().partition(|p| {
                    fork_safe(&stored.chain, fork.as_ref(), &p.signer_account_key_id)
                });
            let fork_blocked = fork_blocked.into_iter().map(|p| p.org_device_id).collect();
            orgs.push(LoadedOrg {
                chain: stored.chain,
                memberships,
                approvals: approvals_of(c, id)?,
                revocations: revocations_of(c, id)?,
                org_device_policies,
                fork_blocked,
                confirmed_members: confirmed_members_of(c, id)?,
            });
        }
    }
    let managed = match (&sandbox_org, &owner, &device) {
        (Some(org), Some(owner), Some(device)) => {
            match orgs.iter().find(|o| o.chain.org_id() == org) {
                Some(o) => crate::sandboxes::managed_attachments(c, &o.chain, owner, device, now)?,
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    let valid_until = attachments
        .iter()
        .filter_map(|a| a.expires_at)
        .chain(stored_org_devices.iter().filter_map(|d| d.expires_at))
        .filter(|at| *at > now)
        .min()
        .unwrap_or(i64::MAX);
    let snap = Arc::new(Snapshot {
        generation,
        owner,
        device,
        valid_until,
        attachments,
        org_devices: stored_org_devices,
        managed,
        orgs,
        members: Mutex::default(),
        org_device_members: Mutex::default(),
    });
    if cacheable {
        CACHE
            .get_or_init(Mutex::default)
            .lock()
            .unwrap()
            .insert(path, snap.clone());
    }
    Ok(snap)
}

fn rows_for(
    snap: &Snapshot,
    user_id: &str,
    account_key_id: &str,
    now: i64,
) -> Arc<Vec<ProjectAccess>> {
    let key = (user_id.to_string(), account_key_id.to_string());
    if let Some(rows) = snap.members.lock().unwrap().get(&key) {
        return rows.clone();
    }
    let mut rows = Vec::new();
    if let (Some(owner), Some(device)) = (&snap.owner, &snap.device) {
        // Being the device owner is not a project role.
        if owner.account_key_id != account_key_id {
            for o in &snap.orgs {
                let state = OrgState {
                    chain: &o.chain,
                    attachments: &snap.attachments,
                    memberships: &o.memberships,
                    approvals: &o.approvals,
                    revocations: &o.revocations,
                };
                let member = Member {
                    user_id,
                    account_key_id,
                };
                match org::project_access(&state, owner, device, member, now) {
                    Ok(found) => rows.extend(found),
                    // Attachments of two orgs: nothing at all.
                    Err(_) => {
                        rows.clear();
                        break;
                    }
                }
                rows.extend(crate::sandboxes::managed_access(
                    &OrgState {
                        attachments: &snap.managed,
                        ..state
                    },
                    owner,
                    member,
                ));
            }
        }
    }
    let rows = Arc::new(rows);
    snap.members.lock().unwrap().insert(key, rows.clone());
    rows
}

fn is_org_member(o: &LoadedOrg, user_id: &str, account_key_id: &str) -> bool {
    if o.chain
        .head()
        .admins
        .iter()
        .any(|a| a.user_id == user_id && a.account_key_id == account_key_id)
    {
        return true;
    }
    // Only the relay's confirmed member list (`relay.org-state` over the
    // tunnel) names other members. No fallback to project certificates: the
    // list a member was removed from may be empty, and an empty list must
    // not let the certificates a removed member still holds back in.
    o.confirmed_members
        .iter()
        .any(|m| m.user_id == user_id && m.account_key_id == account_key_id)
}

fn org_device_rows_for(
    snap: &Snapshot,
    user_id: &str,
    account_key_id: &str,
    now: i64,
) -> Arc<Vec<OrgDeviceAccessRow>> {
    let key = (user_id.to_string(), account_key_id.to_string());
    if let Some(rows) = snap.org_device_members.lock().unwrap().get(&key) {
        return rows.clone();
    }
    let mut rows = Vec::new();
    if let (Some(owner), Some(device)) = (&snap.owner, &snap.device) {
        if owner.account_key_id != account_key_id && !snap.org_devices.is_empty() {
            // One org per device across both project attachments and org devices.
            let mut live_orgs = std::collections::HashSet::new();
            for o in &snap.orgs {
                let rev = Revocations::verified(&o.chain, &o.revocations);
                if snap.attachments.iter().any(|a| {
                    a.org_id == o.chain.org_id()
                        && attachment_status(Some(&o.chain), Some(&rev), a, owner, device, now)
                            == "live"
                }) || snap.org_devices.iter().any(|d| {
                    d.org_id == o.chain.org_id()
                        && org_device_status(Some(&o.chain), Some(&rev), d, owner, device, now)
                            == "live"
                }) {
                    live_orgs.insert(o.chain.org_id());
                }
            }
            if live_orgs.len() <= 1 {
                for o in &snap.orgs {
                    let member = Member {
                        user_id,
                        account_key_id,
                    };
                    let in_org = is_org_member(o, user_id, account_key_id);
                    match org::org_device_access(
                        &o.chain,
                        &snap.org_devices,
                        &o.org_device_policies,
                        &o.memberships,
                        &o.revocations,
                        owner,
                        device,
                        member,
                        in_org,
                        now,
                    ) {
                        Ok(found) => rows.extend(
                            found
                                .into_iter()
                                .filter(|row| !o.fork_blocked.contains(&row.org_device_id)),
                        ),
                        Err(_) => {
                            rows.clear();
                            break;
                        }
                    }
                }
            }
        }
    }
    let rows = Arc::new(rows);
    snap.org_device_members
        .lock()
        .unwrap()
        .insert(key, rows.clone());
    rows
}

/// The grant-shaped rows (project attachments + org-level devices) a member gets on this device.
pub(crate) fn member_access(
    c: &Connection,
    user_id: &str,
    account_key_id: &str,
    now: i64,
) -> Result<Vec<EffectiveAccess>> {
    let snap = snapshot(c, now)?;
    let mut out: Vec<EffectiveAccess> = rows_for(&snap, user_id, account_key_id, now)
        .iter()
        .map(|p| p.access.clone())
        .collect();
    out.extend(
        org_device_rows_for(&snap, user_id, account_key_id, now)
            .iter()
            .map(|r| r.access.clone()),
    );
    Ok(out)
}

/// All live project-access and org-device rows held by any non-owner org member on this device.
pub(crate) fn all_member_access(c: &Connection, now: i64) -> Result<Vec<EffectiveAccess>> {
    let snap = snapshot(c, now)?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for org in &snap.orgs {
        let mut keys: Vec<(String, String)> = org
            .memberships
            .iter()
            .map(|m| (m.member.user_id.clone(), m.member.account_key_id.clone()))
            .collect();
        keys.extend(
            org.chain
                .head()
                .admins
                .iter()
                .map(|a| (a.user_id.clone(), a.account_key_id.clone())),
        );
        keys.extend(
            org.confirmed_members
                .iter()
                .map(|m| (m.user_id.clone(), m.account_key_id.clone())),
        );
        for (uid, kid) in keys {
            if seen.insert((uid.clone(), kid.clone())) {
                out.extend(
                    rows_for(&snap, &uid, &kid, now)
                        .iter()
                        .map(|p| p.access.clone()),
                );
                out.extend(
                    org_device_rows_for(&snap, &uid, &kid, now)
                        .iter()
                        .map(|r| r.access.clone()),
                );
            }
        }
    }
    Ok(out)
}

/// The account of a member with live project or org-device access here: the
/// org half of `grants::live_account`.
pub(crate) fn live_member(
    c: &Connection,
    account_key_id: &str,
    now: i64,
) -> Result<Option<(PinnedAccount, String)>> {
    let snap = snapshot(c, now)?;
    let mut candidates: Vec<&MembershipCertificate> = snap
        .orgs
        .iter()
        .flat_map(|o| o.memberships.iter())
        .filter(|m| m.member.account_key_id == account_key_id)
        .collect();
    candidates.sort_by_key(|m| std::cmp::Reverse(m.issued_at));
    for m in candidates {
        if !rows_for(&snap, &m.member.user_id, account_key_id, now).is_empty()
            || !org_device_rows_for(&snap, &m.member.user_id, account_key_id, now).is_empty()
        {
            return Ok(Some((
                PinnedAccount {
                    account_key_id: m.member.account_key_id.clone(),
                    account_public_key: m.member.account_public_key.clone(),
                },
                m.member.user_id.clone(),
            )));
        }
    }
    for o in &snap.orgs {
        for admin in &o.chain.head().admins {
            if admin.account_key_id == account_key_id
                && (!rows_for(&snap, &admin.user_id, account_key_id, now).is_empty()
                    || !org_device_rows_for(&snap, &admin.user_id, account_key_id, now).is_empty())
            {
                return Ok(Some((
                    PinnedAccount {
                        account_key_id: admin.account_key_id.clone(),
                        account_public_key: admin.account_public_key.clone(),
                    },
                    admin.user_id.clone(),
                )));
            }
        }
        for m in &o.confirmed_members {
            if m.account_key_id == account_key_id
                && !org_device_rows_for(&snap, &m.user_id, account_key_id, now).is_empty()
            {
                return Ok(Some((
                    PinnedAccount {
                        account_key_id: m.account_key_id.clone(),
                        account_public_key: m.account_public_key.clone(),
                    },
                    m.user_id.clone(),
                )));
            }
        }
    }
    Ok(None)
}

/// The member keys a certificate, confirmed org member list, or roster head
/// names for this account key.
pub(crate) fn member_keys(
    c: &Connection,
    account_key_id: &str,
    brought: &[Value],
) -> Result<Vec<PinnedAccount>> {
    let mut keys: Vec<String> = c
        .prepare(
            "SELECT DISTINCT json_extract(certificate_json,'$.member.accountPublicKey')
             FROM project_memberships WHERE account_key_id=?1 LIMIT 16",
        )?
        .query_map([account_key_id], |r| r.get::<_, Option<String>>(0))?
        .filter_map(|key| key.transpose())
        .collect::<rusqlite::Result<_>>()?;
    keys.extend(
        c.prepare(
            "SELECT DISTINCT account_public_key FROM org_confirmed_members WHERE account_key_id=?1 LIMIT 16",
        )?
        .query_map([account_key_id], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    // Admins of stored rosters are cryptographically attested in the head revision.
    if let Ok(orgs) = known_orgs(c) {
        for stored in orgs.values() {
            for admin in &stored.chain.head().admins {
                if admin.account_key_id == account_key_id {
                    keys.push(admin.account_public_key.clone());
                }
            }
        }
    }
    keys.extend(
        brought
            .iter()
            .filter(|m| m["member"]["accountKeyId"] == account_key_id)
            .filter_map(|m| m["member"]["accountPublicKey"].as_str().map(str::to_owned))
            .take(16),
    );
    keys.sort();
    keys.dedup();
    Ok(keys
        .into_iter()
        .map(|account_public_key| PinnedAccount {
            account_key_id: account_key_id.to_owned(),
            account_public_key,
        })
        .collect())
}

/// The label an admin certified or confirmed for a member.
pub(crate) fn member_label(c: &Connection, user_id: &str) -> Result<Option<String>> {
    if let Some(label) = c
        .query_row(
            "SELECT json_extract(certificate_json,'$.member.label') FROM project_memberships WHERE json_extract(certificate_json,'$.member.userId')=?1 ORDER BY issued_at DESC LIMIT 1",
            [user_id],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten()
    {
        return Ok(Some(label));
    }
    if let Some(label) = c
        .query_row(
            "SELECT label FROM org_confirmed_members WHERE user_id=?1 ORDER BY received_at DESC LIMIT 1",
            [user_id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(Some(label));
    }
    if let Ok(orgs) = known_orgs(c) {
        for stored in orgs.values() {
            if let Some(admin) = stored
                .chain
                .head()
                .admins
                .iter()
                .find(|a| a.user_id == user_id)
            {
                return Ok(Some(admin.label.clone()));
            }
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Project messaging (docs/orgs-and-projects.md, "Project messaging")

/// What project messaging checks against: this device's own verified records
/// for the org of its live attachments. Everything is verified again here.
pub(crate) struct MessagingView {
    pub chain: VerifiedChain,
    pub revocations: Revocations,
    pub channels: Vec<ProjectChannel>,
    /// This device's live attachments (all of one org).
    pub attachments: Vec<Attachment>,
    /// The owner's own membership certificates in the org, newest first.
    pub owner_memberships: Vec<MembershipCertificate>,
    /// The owner's approvals of members for this device's attachments.
    pub approvals: Vec<OwnerApproval>,
    /// This device's owner key.
    pub owner: AccountKey,
}

/// `None` on an unbound device, or one with no live attachment (or live
/// attachments of two orgs, which give nothing).
pub(crate) fn messaging_view(c: &Connection, now: i64) -> Result<Option<MessagingView>> {
    let Some(owner) = owner_key(c)? else {
        return Ok(None);
    };
    let Ok(device) = owner_trust::device_id(c) else {
        return Ok(None);
    };
    let stored = attachments(c)?;
    let mut org_ids: Vec<String> = stored.iter().map(|(a, _, _)| a.org_id.clone()).collect();
    org_ids.sort_unstable();
    org_ids.dedup();
    let mut found = None;
    for id in org_ids {
        let Some(org) = load_org(c, &id)? else {
            continue;
        };
        let revocations = Revocations::verified(&org.chain, &revocations_of(c, &id)?);
        let live: Vec<Attachment> = stored
            .iter()
            .map(|(a, _, _)| a)
            .filter(|a| {
                a.org_id == id
                    && attachment_status(
                        Some(&org.chain),
                        Some(&revocations),
                        a,
                        &owner,
                        &device,
                        now,
                    ) == "live"
            })
            .cloned()
            .collect();
        if live.is_empty() {
            continue;
        }
        if found.is_some() {
            return Ok(None);
        }
        let channels = json_rows(
            c,
            "SELECT record_json FROM project_channels WHERE org_id=?1 ORDER BY channel_id",
            &id,
        )?;
        let owner_memberships = memberships_of(c, &id)?
            .into_iter()
            .filter(|m| m.member.account_key_id == owner.account_key_id)
            .collect();
        found = Some(MessagingView {
            chain: org.chain,
            revocations,
            channels,
            attachments: live,
            owner_memberships,
            approvals: approvals_of(c, &id)?,
            owner: owner.clone(),
        });
    }
    Ok(found)
}

// ---------------------------------------------------------------------------
// Status (owner trust view, `pockymoe bind --status`)

/// What this device will honour, independent of the relay.
pub(crate) fn summary(c: &Connection, now: i64) -> Result<Value> {
    let Some(owner) = owner_key(c)? else {
        return Ok(json!({"attachments":[],"orgDevices":[],"orgs":[],"memberships":[]}));
    };
    let device: Option<String> = c.query_row(
        "SELECT relay_device_id FROM device_owner_trust WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    let device = device.unwrap_or_default();
    let stored = attachments(c)?;
    let stored_org_devices = org_devices(c)?;
    let mut org_ids: Vec<String> = stored.iter().map(|(a, _, _)| a.org_id.clone()).collect();
    org_ids.extend(stored_org_devices.iter().map(|(d, _, _)| d.org_id.clone()));
    org_ids.sort_unstable();
    org_ids.dedup();
    let snap = snapshot(c, now)?;
    let mut orgs = Vec::new();
    let mut memberships = Vec::new();
    let mut chains = HashMap::new();
    for id in &org_ids {
        let Some(org) = load_org(c, id)? else {
            orgs.push(json!({"orgId":id,"verified":false}));
            continue;
        };
        let head = org.chain.head();
        orgs.push(json!({
            "orgId": id,
            "verified": true,
            "revision": head.revision,
            "rosterHash": org.chain.head_hash(),
            "admins": head.admins.iter().map(|a| json!({"userId":a.user_id,"label":a.label,"accountKeyId":a.account_key_id})).collect::<Vec<_>>(),
            "closed": org.chain.is_closed(),
            "frozen": org.chain.is_frozen(),
            "forkedAt": org.chain.forked_at(),
            "fork": org.fork,
            "ownerPin": org.owner_pin,
        }));
        for m in memberships_of(c, id)? {
            let live = rows_for(&snap, &m.member.user_id, &m.member.account_key_id, now)
                .iter()
                .any(|p| p.project_id == m.project_id);
            memberships.push(json!({"orgId":m.org_id,"projectId":m.project_id,"userId":m.member.user_id,"label":m.member.label,"accountKeyId":m.member.account_key_id,"role":m.role,"issuedAt":m.issued_at,"live":live}));
        }
        let revocations = Revocations::verified(&org.chain, &revocations_of(c, id)?);
        chains.insert(id.clone(), (org.chain, revocations));
    }
    let attachments: Vec<Value> = stored
        .iter()
        .map(|(a, created_at, created_by)| {
            let held = chains.get(&a.org_id);
            let status = attachment_status(
                held.map(|h| &h.0),
                held.map(|h| &h.1),
                a,
                &owner,
                &device,
                now,
            );
            json!({"attachment":a,"createdAt":created_at,"createdBy":created_by,"status":status})
        })
        .collect();
    let policies_by_id: HashMap<String, OrgDevicePolicyRecord> = org_ids
        .iter()
        .flat_map(|id| org_device_policies_of(c, id).unwrap_or_default())
        .map(|p| (p.org_device_id.clone(), p))
        .collect();
    let org_devices_json: Vec<Value> = stored_org_devices
        .iter()
        .map(|(od, created_at, created_by)| {
            let held = chains.get(&od.org_id);
            let status = org_device_status(
                held.map(|h| &h.0),
                held.map(|h| &h.1),
                od,
                &owner,
                &device,
                now,
            );
            let policy = policies_by_id.get(&od.org_device_id);
            json!({
                "orgDevice": od,
                "policy": policy,
                "createdAt": created_at,
                "createdBy": created_by,
                "status": status,
            })
        })
        .collect();
    let revocations: u64 = c.query_row("SELECT count(*) FROM org_revocations", [], |r| r.get(0))?;
    let channels: u64 = c.query_row("SELECT count(*) FROM project_channels", [], |r| r.get(0))?;
    Ok(json!({
        "attachments": attachments,
        "orgDevices": org_devices_json,
        "orgs": orgs,
        "memberships": memberships,
        "revocations": revocations,
        "channels": channels,
    }))
}

// ---------------------------------------------------------------------------
// Endpoints

pub(crate) async fn list_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
) -> Response {
    owner_trust::response(if p.is_owner() {
        state.db.with(|c| summary(c, owner_trust::now()))
    } else {
        owner_trust::reject(403, "owner_required")
    })
}

pub(crate) async fn put_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
    input: Result<Json<AttachInput>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = input else {
        return owner_trust::response(owner_trust::reject(400, "org_record_malformed"));
    };
    // One database turn: no request runs between the attachment and its
    // revocations.
    let result = state.db.with(|c| {
        let now = owner_trust::now();
        let installed = install(c, &id, &input, &p, now)?;
        if !input.revocations.is_empty() {
            let revocations = OrgStateInput {
                revocations: input.revocations.clone(),
                ..Default::default()
            };
            ingest(c, &revocations, now)?;
        }
        Ok(installed)
    });
    if result.is_ok() {
        // A replaced attachment may narrow: close what lost access, as a detach does.
        crate::ports::close_unauthorized(&state);
        if let Some(org) = input.attachment["orgId"].as_str() {
            request_org_state(&state, org);
        }
    }
    crate::secure_transport::invalidate_unauthorized_channels(&state);
    owner_trust::response(result)
}

/// Asks the relay for the org's state once this device holds an attachment of
/// it: the relay cannot know when the owner's browser installs the record, and
/// whatever it pushed before refused here (`org_unknown`). The relay answers
/// with `relay.org-state`; an older relay ignores the frame and nothing waits
/// for it, so members then get in with the certificates their browsers bring.
fn request_org_state(state: &Supervisor, org: &str) {
    crate::peer_link::send_to_relay(
        state,
        json!({"type": "relay.org-state.request", "orgId": org}),
    );
}

pub(crate) async fn delete_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
) -> Response {
    let result = if p.is_owner() {
        state.db.with(|c| remove(c, &id, owner_trust::now()))
    } else {
        owner_trust::reject(403, "owner_required")
    };
    if result.is_ok() {
        crate::ports::close_unauthorized(&state);
        crate::secure_transport::invalidate_unauthorized_channels(&state);
    }
    owner_trust::response(result)
}

pub(crate) async fn org_devices_list_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
) -> Response {
    owner_trust::response(if p.is_owner() {
        state.db.with(|c| summary(c, owner_trust::now()))
    } else {
        owner_trust::reject(403, "owner_required")
    })
}

pub(crate) async fn put_org_device_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
    input: Result<Json<OrgDeviceInstallInput>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = input else {
        return owner_trust::response(owner_trust::reject(400, "org_record_malformed"));
    };
    let result = state.db.with(|c| {
        let now = owner_trust::now();
        let installed = install_org_device(c, &id, &input, &p, now)?;
        if !input.revocations.is_empty() {
            let revocations = OrgStateInput {
                revocations: input.revocations.clone(),
                ..Default::default()
            };
            ingest(c, &revocations, now)?;
        }
        Ok(installed)
    });
    if result.is_ok() {
        crate::ports::close_unauthorized(&state);
        if let Some(org) = input.org_device["orgId"].as_str() {
            request_org_state(&state, org);
        }
    }
    crate::secure_transport::invalidate_unauthorized_channels(&state);
    owner_trust::response(result)
}

pub(crate) async fn delete_org_device_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
) -> Response {
    let result = if p.is_owner() {
        state
            .db
            .with(|c| remove_org_device(c, &id, owner_trust::now()))
    } else {
        owner_trust::reject(403, "owner_required")
    };
    if result.is_ok() {
        crate::ports::close_unauthorized(&state);
        crate::secure_transport::invalidate_unauthorized_channels(&state);
    }
    owner_trust::response(result)
}

/// Encrypted bootstrap like `PUT /api/transport/revocations`: anyone may deliver,
/// since every item verifies on its own.
pub(crate) async fn org_state_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    input: Result<Json<OrgStateInput>, axum::extract::rejection::JsonRejection>,
) -> Response {
    owner_trust::response(
        input
            .map_err(|_| anyhow::anyhow!("Invalid org state"))
            .and_then(|Json(mut input)| {
                // `members` is unsigned: only the relay's own frame
                // (`relay.org-state` over the tunnel) may deliver it.
                input.members = None;
                input.provisioner = None;
                for org in &mut input.orgs {
                    org.members = None;
                    org.provisioner = None;
                }
                apply(&state, &input)
            })
            .and_then(|report| {
                if report.sandbox_actions {
                    crate::sandboxes::spawn(&state, Some(crate::sandboxes::Job::Reconcile));
                }
                Ok(serde_json::to_value(report)?)
            }),
    )
}

#[path = "projects_cli.rs"]
pub(crate) mod cli;

#[cfg(test)]
#[path = "projects_tests.rs"]
pub(crate) mod tests;
