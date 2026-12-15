//! Org-level devices and admin-signed visibility/permission policies on the
//! relay (docs/orgs-and-projects.md#org-level-devices).
//!
//! A device owner who is a member of an org may add a normal registered device
//! (or one workspace of it) directly to the org with an owner-signed
//! `OrgDeviceRecord` that sets the owner's ceiling (including optional
//! `allowTerminal`). An org admin configures who sees it (`allMembers`,
//! `projects`, or `members`), default permissions, and per-member overrides/denies
//! via an admin-signed `OrgDevicePolicyRecord`. Effective access is always
//! clamped to the owner's ceiling, and terminal routes remain strictly forbidden
//! unless BOTH the owner's ceiling AND an active verified admin policy
//! explicitly grant `allowTerminal: true` with `threadAccess: "control"`.
use super::*;
use crate::org_access::{self, Signers, PROJECTS_CAPABILITY};
use crate::orgs::{
    self, bad_request, body, caller, fail, internal, not_found, ok, org_error, record, sql, Api,
    Caller, Fail, Org, StateView,
};
use axum::routing::put;
use pockymoe_protocol::org::{
    self as records, AccountKey, Admission, AttachmentContext, MembershipCertificate,
    OrgDeviceAccess, OrgDevicePolicyRecord, OrgDeviceRecord, OrgDeviceVisibility, OrgError,
    RevocationKind, ThreadAccess, WorkspaceAccess,
};

/// Live org-level device records per physical device.
const MAX_DEVICE_ORG_RECORDS: i64 = 64;
const MAX_LABEL_CHARS: usize = 200;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_org_devices (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          device_id TEXT NOT NULL REFERENCES relay_devices(id) ON DELETE CASCADE,
          owner_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          owner_account_key_id TEXT NOT NULL,
          scope TEXT NOT NULL CHECK (scope IN ('device','workspace')),
          workspace_id TEXT,
          workspace_label TEXT,
          thread_access TEXT NOT NULL CHECK (thread_access IN ('read','control')),
          workspace_access TEXT NOT NULL CHECK (workspace_access IN ('none','read','write')),
          can_create_threads INTEGER NOT NULL DEFAULT 0,
          allow_terminal INTEGER NOT NULL DEFAULT 0,
          record_json TEXT NOT NULL,
          expires_at INTEGER,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL,
          revoked_at TEXT,
          revoked_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          CHECK (scope <> 'workspace' OR workspace_id IS NOT NULL)
        );
        CREATE INDEX IF NOT EXISTS relay_org_devices_org_idx
          ON relay_org_devices(org_id, revoked_at);
        CREATE INDEX IF NOT EXISTS relay_org_devices_device_idx
          ON relay_org_devices(device_id, revoked_at);
        CREATE TABLE IF NOT EXISTS relay_org_device_policies (
          org_device_id TEXT PRIMARY KEY REFERENCES relay_org_devices(id) ON DELETE CASCADE,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          visibility TEXT NOT NULL CHECK (visibility IN ('allMembers','projects','members')),
          policy_json TEXT NOT NULL,
          issued_at INTEGER NOT NULL,
          signer_account_key_id TEXT NOT NULL,
          updated_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS relay_org_device_policies_org_idx
          ON relay_org_device_policies(org_id);
        ",
    )?;
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/relay/orgs/{org_id}/devices",
            get(list_org_devices).post(add_org_device),
        )
        .route(
            "/relay/orgs/{org_id}/devices/{org_device_id}",
            patch(update_org_device).delete(delete_org_device),
        )
        .route(
            "/relay/orgs/{org_id}/devices/{org_device_id}/policy",
            put(put_org_device_policy),
        )
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

fn now_ms() -> i64 {
    orgs::now_ms()
}

// ---------------------------------------------------------------------------
// Stored rows

struct StoredDevice {
    id: String,
    org_id: String,
    device_id: String,
    owner_user_id: String,
    owner_key: String,
    scope: String,
    workspace_id: Option<String>,
    workspace_label: Option<String>,
    thread_access: String,
    workspace_access: String,
    can_create_threads: bool,
    allow_terminal: bool,
    record_json: String,
    expires_at: Option<i64>,
    created_at: String,
    updated_at: String,
    revoked_at: Option<String>,
}

const COLUMNS: &str = "d.id,d.org_id,d.device_id,d.owner_user_id,d.owner_account_key_id,d.scope,
     d.workspace_id,d.workspace_label,d.thread_access,d.workspace_access,
     d.can_create_threads,d.allow_terminal,d.record_json,d.expires_at,
     d.created_at,d.updated_at,d.revoked_at";

fn stored_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredDevice> {
    Ok(StoredDevice {
        id: row.get(0)?,
        org_id: row.get(1)?,
        device_id: row.get(2)?,
        owner_user_id: row.get(3)?,
        owner_key: row.get(4)?,
        scope: row.get(5)?,
        workspace_id: row.get(6)?,
        workspace_label: row.get(7)?,
        thread_access: row.get(8)?,
        workspace_access: row.get(9)?,
        can_create_threads: row.get(10)?,
        allow_terminal: row.get(11)?,
        record_json: row.get(12)?,
        expires_at: row.get(13)?,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        revoked_at: row.get(16)?,
    })
}

fn load_device(conn: &Connection, id: &str) -> std::result::Result<Option<StoredDevice>, Fail> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM relay_org_devices d WHERE d.id=?1"),
        [id],
        stored_row,
    )
    .optional()
    .map_err(sql)
}

fn load_policy(
    conn: &Connection,
    org_device_id: &str,
) -> std::result::Result<Option<OrgDevicePolicyRecord>, Fail> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT policy_json FROM relay_org_device_policies WHERE org_device_id=?1",
            [org_device_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    Ok(raw.and_then(|s| records::parse::<OrgDevicePolicyRecord>(&s).ok()))
}

fn access_of(
    thread_access: &str,
    workspace_access: &str,
    can_create_threads: bool,
    allow_terminal: bool,
) -> OrgDeviceAccess {
    OrgDeviceAccess {
        thread_access: if thread_access == "control" {
            ThreadAccess::Control
        } else {
            ThreadAccess::Read
        },
        workspace_access: match workspace_access {
            "write" => WorkspaceAccess::Write,
            "read" => WorkspaceAccess::Read,
            _ => WorkspaceAccess::None,
        },
        can_create_threads,
        allow_terminal,
    }
}

fn access_to_json(a: &OrgDeviceAccess) -> Value {
    json!({
        "threadAccess": a.thread_access.as_str(),
        "workspaceAccess": a.workspace_access.as_str(),
        "canCreateThreads": a.can_create_threads,
        "allowTerminal": a.allow_terminal,
    })
}

impl StoredDevice {
    fn record(&self) -> Option<OrgDeviceRecord> {
        records::parse::<OrgDeviceRecord>(&self.record_json).ok()
    }
    fn ceiling(&self) -> OrgDeviceAccess {
        access_of(
            &self.thread_access,
            &self.workspace_access,
            self.can_create_threads,
            self.allow_terminal,
        )
    }
    fn status(&self, conn: &Connection, org: &Org) -> &'static str {
        if self.revoked_at.is_some() || is_revoked_in_org(conn, &self.org_id, &self.id) {
            return "revoked";
        }
        if org.closed_at.is_some() {
            return "closed";
        }
        if org.disabled_at.is_some() {
            return "disabled";
        }
        if self.expires_at.is_some_and(|at| at <= now_ms()) {
            return "expired";
        }
        "live"
    }
}

fn is_revoked_in_org(conn: &Connection, org_id: &str, org_device_id: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_org_revocations
           WHERE org_id=?1 AND kind='orgDevice' AND subject_id=?2)",
        params![org_id, org_device_id],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

fn label(value: Option<&str>) -> std::result::Result<Option<String>, Fail> {
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some(text)
            if text.chars().count() <= MAX_LABEL_CHARS && !text.chars().any(char::is_control) =>
        {
            Ok(Some(text.to_string()))
        }
        Some(_) => Err(bad_request(
            "Enter a workspace label of at most 200 characters",
        )),
    }
}

fn owner_key(conn: &Connection, caller: &Caller) -> std::result::Result<AccountKey, Fail> {
    let (account_key_id, account_public_key) = orgs::account_key(conn, &caller.user.id)
        .ok_or_else(|| {
            fail(
                StatusCode::FORBIDDEN,
                "account_key_required",
                "Orgs need an account key",
            )
        })?;
    Ok(AccountKey {
        account_key_id,
        account_public_key,
    })
}

/// Live project IDs `user` belongs to in `org_id` with a counting certificate.
fn user_live_projects(
    conn: &Connection,
    signers: &mut Signers,
    org_id: &str,
    user_id: &str,
) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT pm.project_id, pm.certificate_json
         FROM relay_project_members pm
         JOIN relay_projects p ON p.id=pm.project_id AND p.org_id=?1 AND p.closed_at IS NULL
         JOIN relay_account_vaults mv ON mv.user_id=?2 AND mv.account_key_id=pm.account_key_id
         WHERE pm.user_id=?2 AND pm.removed_at IS NULL AND pm.certificate_json IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r WHERE r.org_id=?1 AND (
             (r.kind='project' AND r.subject_id=pm.project_id)
             OR (r.kind='membership' AND r.subject_id=pm.project_id||'/'||pm.account_key_id
                 AND r.revoked_at>pm.certificate_issued_at)))",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![org_id, user_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })
    .ok()
    .into_iter()
    .flatten()
    .flatten()
    .filter(|(_, cert_json)| {
        records::parse::<MembershipCertificate>(cert_json)
            .is_ok_and(|c| signers.certificate_counts(conn, &c))
    })
    .map(|(pid, _)| pid)
    .collect()
}

// ---------------------------------------------------------------------------
// Access rows (integrated into relay effective_access, devices, portal)

#[derive(Clone, Debug)]
pub(crate) struct OrgDeviceRow {
    pub(crate) access: EffectiveAccess,
    pub(crate) org_device_id: String,
    pub(crate) org_id: String,
    pub(crate) org_name: String,
    pub(crate) device_id: String,
    pub(crate) device_name: String,
    pub(crate) owner_user_id: String,
    pub(crate) owner_username: String,
    pub(crate) workspace_label: Option<String>,
    pub(crate) visibility: OrgDeviceVisibility,
    pub(crate) effective: OrgDeviceAccess,
}

impl OrgDeviceRow {
    pub(crate) fn via(&self) -> Value {
        json!({
            "orgId": self.org_id,
            "orgName": self.org_name,
            "kind": "orgDevice",
            "orgDeviceId": self.org_device_id,
        })
    }
    pub(crate) fn device_json(&self) -> Value {
        json!({
            "orgDeviceId": self.org_device_id,
            "deviceId": self.device_id,
            "deviceName": self.device_name,
            "ownerUserId": self.owner_user_id,
            "ownerUsername": self.owner_username,
            "scope": self.access.scope,
            "workspaceId": self.access.workspace_id,
            "workspaceLabel": self.workspace_label,
            "visibility": self.visibility.as_str(),
            "threadAccess": self.effective.thread_access.as_str(),
            "workspaceAccess": self.effective.workspace_access.as_str(),
            "canCreateThreads": self.effective.can_create_threads,
            "allowTerminal": self.effective.allow_terminal,
            "via": self.via(),
        })
    }
}

/// Org-level device access rows `user` gets on `device` (or every device when
/// `None`). The device owner's own rows are left out (owners have owner access).
pub(crate) fn member_rows(
    conn: &Connection,
    user: &str,
    device: Option<&str>,
) -> Vec<OrgDeviceRow> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT od.id,od.org_id,o.name,od.device_id,d.name,od.owner_user_id,ou.username,
                od.workspace_label,od.record_json,p.policy_json,od.expires_at
         FROM relay_org_devices od
         JOIN relay_devices d ON d.id=od.device_id AND d.owner_user_id=od.owner_user_id
         JOIN relay_users ou ON ou.id=od.owner_user_id
         JOIN relay_account_vaults ov ON ov.user_id=od.owner_user_id AND ov.account_key_id=od.owner_account_key_id
         JOIN relay_orgs o ON o.id=od.org_id AND o.closed_at IS NULL AND o.disabled_at IS NULL
           AND o.roster_revision>0
         JOIN relay_org_members om ON om.org_id=od.org_id AND om.user_id=?1 AND om.removed_at IS NULL
         -- Only a confirmed member key counts, as on the device (`members` in
         -- `state_parts`): an unconfirmed or rotated key gets nothing.
         JOIN relay_account_vaults mv ON mv.user_id=om.user_id AND mv.account_key_id=om.account_key_id
         JOIN relay_org_members oom ON oom.org_id=od.org_id AND oom.user_id=od.owner_user_id
           AND oom.removed_at IS NULL
         LEFT JOIN relay_org_device_policies p ON p.org_device_id=od.id
         WHERE (?2 IS NULL OR od.device_id=?2) AND od.owner_user_id<>?1
           AND od.revoked_at IS NULL AND (od.expires_at IS NULL OR od.expires_at>?3)
           AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r
             WHERE r.org_id=od.org_id AND r.kind='orgDevice' AND r.subject_id=od.id)
         ORDER BY CASE od.scope WHEN 'device' THEN 2 ELSE 1 END DESC, od.created_at DESC, od.id",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![user, device, now_ms()], |row| {
        if let Some(expires) = row.get::<_, Option<i64>>(10)? {
            crate::authz::note_change_at(expires);
        }
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, Option<String>>(9)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut signers = Signers::default();
    let mut project_cache: HashMap<String, Vec<String>> = HashMap::new();
    let mut out = Vec::new();
    for (
        org_device_id,
        org_id,
        org_name,
        device_id,
        device_name,
        owner_user_id,
        owner_username,
        workspace_label,
        record_json,
        policy_json,
    ) in rows.flatten()
    {
        let Ok(rec) = records::parse::<OrgDeviceRecord>(&record_json) else {
            continue;
        };
        // A policy only counts while its admin signer still counts (same rule
        // as membership certificates). If a stored policy's signer was removed,
        // it stops granting (fail closed — never falls back to allMembers!).
        let (policy, visibility) = match policy_json {
            Some(ref json) => match records::parse::<OrgDevicePolicyRecord>(json) {
                Ok(pol) if signers.policy_counts(conn, &pol) => {
                    let vis = pol.visibility;
                    (Some(pol), vis)
                }
                _ => continue,
            },
            None => (None, OrgDeviceVisibility::AllMembers),
        };
        let member_projects = if policy
            .as_ref()
            .is_some_and(|p| p.visibility == OrgDeviceVisibility::Projects)
        {
            project_cache
                .entry(org_id.clone())
                .or_insert_with(|| user_live_projects(conn, &mut signers, &org_id, user))
                .as_slice()
        } else {
            &[]
        };
        let Some(effective) = records::org_device_member_effective_access(
            &rec,
            policy.as_ref(),
            user,
            true,
            member_projects,
        ) else {
            continue;
        };
        out.push(OrgDeviceRow {
            access: records::org_device_row_access(&rec, &effective),
            org_device_id,
            org_id,
            org_name,
            device_id,
            device_name,
            owner_user_id,
            owner_username,
            workspace_label,
            visibility,
            effective,
        });
    }
    out
}

pub(crate) fn registration_row(
    conn: &Connection,
    user: &str,
    device: &str,
) -> Option<EffectiveAccess> {
    member_rows(conn, user, Some(device))
        .into_iter()
        .next()
        .map(|row| row.access)
}

pub(crate) fn accessible_devices_json(conn: &Connection, user: &str) -> Vec<Value> {
    member_rows(conn, user, None)
        .iter()
        .map(OrgDeviceRow::device_json)
        .collect()
}

// ---------------------------------------------------------------------------
// Integration helpers for org_access, orgs, and peer

/// One-org-per-device helper: returns the org of another live org-device row
/// on `device`, if any.
pub(crate) fn device_org(
    conn: &Connection,
    device: &str,
    except: &str,
) -> std::result::Result<Option<String>, Fail> {
    conn.query_row(
        "SELECT od.org_id FROM relay_org_devices od
         JOIN relay_orgs o ON o.id=od.org_id AND o.closed_at IS NULL
         WHERE od.device_id=?1 AND od.id<>?2 AND od.revoked_at IS NULL
           AND (od.expires_at IS NULL OR od.expires_at>?3)
           AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r
             WHERE r.org_id=od.org_id AND r.kind='orgDevice' AND r.subject_id=od.id)
         ORDER BY od.created_at LIMIT 1",
        params![device, except, now_ms()],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql)
}

/// Orgs whose org-device records or admin revocations should be pushed to `device`.
pub(crate) fn device_orgs(conn: &Connection, device: &str) -> Vec<String> {
    conn.prepare(
        "SELECT DISTINCT org_id FROM relay_org_devices
         WHERE device_id=?1 AND (revoked_at IS NULL OR revoked_by_user_id IS NULL OR revoked_by_user_id<>owner_user_id)",
    )
    .and_then(|mut stmt| stmt.query_map([device], |r| r.get(0))?.collect())
    .unwrap_or_default()
}

/// Devices in `org` that hold an org-level device record (or need an admin revocation).
pub(crate) fn org_device_ids(conn: &Connection, org: &str) -> Vec<String> {
    conn.prepare(
        "SELECT DISTINCT device_id FROM relay_org_devices
         WHERE org_id=?1 AND (revoked_at IS NULL OR revoked_by_user_id IS NULL OR revoked_by_user_id<>owner_user_id)",
    )
    .and_then(|mut stmt| stmt.query_map([org], |r| r.get(0))?.collect())
    .unwrap_or_default()
}

/// Whether `device` has a live org-device row in `org` (open & enabled org, not expired or revoked).
pub(crate) fn has_live_in_org(conn: &Connection, device: &str, org: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_org_devices od
           JOIN relay_orgs o ON o.id=od.org_id AND o.closed_at IS NULL AND o.disabled_at IS NULL AND o.roster_revision>0
           WHERE od.device_id=?1 AND od.org_id=?2 AND od.revoked_at IS NULL
             AND (od.expires_at IS NULL OR od.expires_at>?3)
             AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r
               WHERE r.org_id=od.org_id AND r.kind='orgDevice' AND r.subject_id=od.id))",
        params![device, org, now_ms()],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Projects referenced by policies of live org-device rows on `device` in `org`.
pub(crate) fn policy_projects(conn: &Connection, device: &str, org: &str) -> Vec<String> {
    let jsons: Vec<String> = conn
        .prepare(
            "SELECT p.policy_json FROM relay_org_device_policies p
             JOIN relay_org_devices od ON od.id=p.org_device_id
             WHERE od.device_id=?1 AND od.org_id=?2 AND od.revoked_at IS NULL",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![device, org], |r| r.get(0))?
                .collect()
        })
        .unwrap_or_default();
    let mut projects = Vec::new();
    for raw in jsons {
        if let Ok(pol) = records::parse::<OrgDevicePolicyRecord>(&raw) {
            if pol.visibility == OrgDeviceVisibility::Projects {
                for pid in pol.project_ids {
                    if !projects.contains(&pid) {
                        projects.push(pid);
                    }
                }
            }
        }
    }
    projects
}

/// Whether `user` is an admin of an org with a live org-level device row on `device`.
pub(crate) fn org_state_pusher(conn: &Connection, user: &str, device: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_org_devices od
           JOIN relay_org_members m ON m.org_id=od.org_id AND m.user_id=?1 AND m.removed_at IS NULL AND m.role='admin'
           JOIN relay_orgs o ON o.id=od.org_id AND o.disabled_at IS NULL
           WHERE od.device_id=?2 AND od.revoked_at IS NULL)",
        params![user, device],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Whether a live org-level device record grants someone other than the owner
/// control (or terminal) on `device`, for same-owner peer isolation (`peer.rs`).
pub(crate) fn device_shared_for_control(conn: &Connection, device: &str) -> bool {
    // Err on the closed side (matching `PROJECT_CONTROL` in `peer.rs`): any live
    // org-device row with control ceiling in an unclosed org with another live
    // org member counts, unless an active policy explicitly limits to read-only
    // with no control override.
    let rows: Vec<(String, String, Option<String>)> = conn
        .prepare_cached(
            "SELECT od.org_id, od.owner_user_id, p.policy_json
             FROM relay_org_devices od
             JOIN relay_devices d ON d.id=od.device_id AND d.owner_user_id=od.owner_user_id
             JOIN relay_orgs o ON o.id=od.org_id AND o.closed_at IS NULL
             LEFT JOIN relay_org_device_policies p ON p.org_device_id=od.id
             WHERE od.device_id=?1 AND od.revoked_at IS NULL
               AND (od.expires_at IS NULL OR od.expires_at>?2)
               AND (od.thread_access='control' OR od.allow_terminal=1)
               AND EXISTS (SELECT 1 FROM relay_org_members m
                 WHERE m.org_id=od.org_id AND m.removed_at IS NULL AND m.user_id<>od.owner_user_id)",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![device, now_ms()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect()
        })
        .unwrap_or_default();
    for (_org_id, owner_id, policy_json) in rows {
        let Some(raw) = policy_json else {
            // Without a policy, unconfigured fallback is strictly read-only.
            continue;
        };
        let Ok(pol) = records::parse::<OrgDevicePolicyRecord>(&raw) else {
            continue;
        };
        let default_control = pol.default_access.thread_access == ThreadAccess::Control;
        let any_override_control = pol.overrides.iter().any(|o| {
            o.user_id != owner_id
                && !o.deny
                && (o.thread_access == Some(ThreadAccess::Control)
                    || o.allow_terminal == Some(true))
        });
        if default_control || any_override_control {
            return true;
        }
    }
    false
}

/// Org-state fields added for `state_value`: `orgDevices`, `orgDevicePolicies`,
/// and (when pushing to a device with live org devices) `members`.
pub(crate) fn state_parts(
    conn: &Connection,
    org_id: &str,
    all: bool,
    device: Option<&str>,
    include_members: bool,
) -> std::result::Result<serde_json::Map<String, Value>, Fail> {
    let mut map = serde_json::Map::new();
    let org_devices: Vec<Value> = if all || device.is_some() {
        conn.prepare(
            "SELECT record_json FROM relay_org_devices
             WHERE org_id=?1 AND revoked_at IS NULL AND (?2 OR device_id=?3)
             ORDER BY created_at, id",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![org_id, all, device], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(sql)?
        .iter()
        .filter_map(|s| serde_json::from_str(s).ok())
        .collect()
    } else {
        Vec::new()
    };
    let mut signers = Signers::default();
    let org_device_policies: Vec<Value> = if all || device.is_some() {
        conn.prepare(
            "SELECT p.policy_json FROM relay_org_device_policies p
             JOIN relay_org_devices od ON od.id=p.org_device_id
             WHERE p.org_id=?1 AND od.revoked_at IS NULL AND (?2 OR od.device_id=?3)
             ORDER BY p.issued_at DESC, p.org_device_id",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![org_id, all, device], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(sql)?
        .into_iter()
        .filter_map(|s| {
            let pol = records::parse::<OrgDevicePolicyRecord>(&s).ok()?;
            signers
                .policy_counts(conn, &pol)
                .then(|| serde_json::from_str(&s).ok())
                .flatten()
        })
        .collect()
    } else {
        Vec::new()
    };
    map.insert("orgDevices".into(), Value::Array(org_devices));
    map.insert(
        "orgDevicePolicies".into(),
        Value::Array(org_device_policies),
    );
    if include_members {
        let members: Vec<Value> = conn
            .prepare(
                "SELECT m.user_id, u.username, m.account_key_id, v.account_public_key
                 FROM relay_org_members m
                 JOIN relay_users u ON u.id=m.user_id
                 JOIN relay_account_vaults v ON v.user_id=m.user_id AND v.account_key_id=m.account_key_id
                 WHERE m.org_id=?1 AND m.removed_at IS NULL AND m.account_key_id IS NOT NULL
                 ORDER BY m.user_id",
            )
            .and_then(|mut stmt| {
                stmt.query_map([org_id], |r| {
                    Ok(json!({
                        "userId": r.get::<_, String>(0)?,
                        "label": r.get::<_, String>(1)?,
                        "accountKeyId": r.get::<_, String>(2)?,
                        "accountPublicKey": r.get::<_, String>(3)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql)?;
        map.insert("members".into(), Value::Array(members));
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// Response builder for org device views

fn policy_json_view(
    conn: &Connection,
    signers: &mut Signers,
    policy: &OrgDevicePolicyRecord,
    with_record: bool,
) -> Value {
    let mut v = json!({
        "visibility": policy.visibility.as_str(),
        "projectIds": policy.project_ids,
        "memberUserIds": policy.member_user_ids,
        "defaultAccess": access_to_json(&policy.default_access),
        "overrides": policy.overrides,
        "issuedAt": policy.issued_at,
        "rosterRevision": policy.roster_revision,
        "signerAccountKeyId": policy.signer_account_key_id,
        "signerCurrent": signers.policy_counts(conn, policy),
    });
    if with_record {
        v["record"] = serde_json::to_value(policy).unwrap_or(Value::Null);
    }
    v
}

#[allow(clippy::too_many_arguments)]
fn device_view_json(
    conn: &Connection,
    org: &Org,
    stored: &StoredDevice,
    policy: Option<&OrgDevicePolicyRecord>,
    signers: &mut Signers,
    device_name: &str,
    owner_username: &str,
    connected: bool,
    with_record: bool,
    effective: Option<&OrgDeviceAccess>,
) -> Value {
    let mut value = json!({
        "id": stored.id,
        "orgId": stored.org_id,
        "deviceId": stored.device_id,
        "deviceName": device_name,
        "deviceConnected": connected,
        "ownerUserId": stored.owner_user_id,
        "ownerUsername": owner_username,
        "ownerAccountKeyId": stored.owner_key,
        "scope": stored.scope,
        "workspaceId": stored.workspace_id,
        "workspaceLabel": stored.workspace_label,
        "ceiling": access_to_json(&stored.ceiling()),
        "expiresAt": stored.expires_at,
        "createdAt": stored.created_at,
        "updatedAt": stored.updated_at,
        "revokedAt": stored.revoked_at,
        "status": stored.status(conn, org),
        "policy": policy.map(|p| policy_json_view(conn, signers, p, with_record)),
        "effectiveAccess": effective.map(access_to_json),
    });
    if with_record {
        value["record"] = serde_json::from_str(&stored.record_json).unwrap_or(Value::Null);
    }
    value
}

fn device_install(
    conn: &Connection,
    org: &Org,
    record_json: &str,
    policy: Option<&OrgDevicePolicyRecord>,
) -> std::result::Result<Value, Fail> {
    let view = StateView::default();
    let state = orgs::state_value(conn, org, &view)?;
    Ok(json!({
        "orgDevice": serde_json::from_str::<Value>(record_json).map_err(internal)?,
        "policy": policy.map(|p| serde_json::to_value(p).unwrap_or(Value::Null)),
        "rosters": state["rosters"],
        "revocations": state["revocations"],
    }))
}

fn verify_org_device_submission(
    conn: &Connection,
    caller: &Caller,
    org: &Org,
    rec: &OrgDeviceRecord,
) -> std::result::Result<(), Fail> {
    if rec.org_id != org.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    if !crate::owns_device(conn, &rec.device_id, &caller.user.id) {
        return Err(not_found("Device"));
    }
    if crate::sandboxes::is_sandbox_device(conn, &rec.device_id) {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_device",
            "A sandbox is already managed by its organization",
        ));
    }
    let owner = owner_key(conn, caller)?;
    let chain = orgs::chain(conn, org)?;
    let other = org_access::device_org_for_any(conn, &rec.device_id, &rec.org_device_id)?;
    let ctx = AttachmentContext {
        owner: &owner,
        device_id: &rec.device_id,
        device_org: other.as_deref(),
        now: now_ms(),
    };
    records::verify_org_device(&chain, rec, &ctx).map_err(|e| match e {
        OrgError::OtherOrg => fail(
            StatusCode::CONFLICT,
            "device_in_other_org",
            "This device already serves another organization",
        ),
        e => org_error(e),
    })?;
    if rec.created_at > now_ms() + orgs::CLOCK_SKEW_MS {
        return Err(org_error(OrgError::InvalidField("createdAt")));
    }
    let duplicate: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_devices WHERE device_id=?1 AND org_id=?2
               AND id<>?3 AND scope=?4 AND COALESCE(workspace_id,'')=COALESCE(?5,'')
               AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?6))",
            params![
                rec.device_id,
                org.id,
                rec.org_device_id,
                rec.scope.as_str(),
                rec.workspace_id,
                now_ms()
            ],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if duplicate {
        return Err(fail(
            StatusCode::CONFLICT,
            "already_attached",
            "This device or workspace is already added to this organization",
        ));
    }
    Ok(())
}

fn verify_policy_submission(
    conn: &Connection,
    caller: &Caller,
    org: &Org,
    org_device_id: &str,
    value: &Value,
) -> std::result::Result<(OrgDevicePolicyRecord, String), Fail> {
    let (policy, policy_json) = record::<OrgDevicePolicyRecord>(value)?;
    if policy.org_id != org.id || policy.org_device_id != org_device_id {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "policy_mismatch",
            "The policy must name this organization and org device",
        ));
    }
    let caller_key = owner_key(conn, caller)?;
    if policy.signer_account_key_id != caller_key.account_key_id {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "signer_not_caller",
            "Sign the policy with your own account key",
        ));
    }
    if policy.issued_at > now_ms() + orgs::CLOCK_SKEW_MS {
        return Err(org_error(OrgError::InvalidField("issuedAt")));
    }
    let chain = orgs::chain(conn, org)?;
    records::verify_org_device_policy(&chain, &policy, Admission::New).map_err(org_error)?;
    Ok((policy, policy_json))
}

// ---------------------------------------------------------------------------
// HTTP Handlers

/// `GET /relay/orgs/{orgId}/devices`: admins see all org devices with policy,
/// ceiling & records; members see their own org devices and org devices they
/// have effective access to.
async fn list_org_devices(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let (items, device_ids) = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let (org, member) = orgs::member_org(&conn, &caller, &org_id)?;
        let admin = member.role == "admin";
        // Access needs the member's confirmed key, as in `member_rows`.
        let confirmed = member.key.as_deref() == Some(caller.key_id.as_str());
        let rows: Vec<(StoredDevice, String, String)> = conn
            .prepare(&format!(
                "SELECT {COLUMNS}, rd.name, u.username
                 FROM relay_org_devices d
                 JOIN relay_devices rd ON rd.id=d.device_id AND rd.owner_user_id=d.owner_user_id
                 JOIN relay_users u ON u.id=d.owner_user_id
                 WHERE d.org_id=?1 AND d.revoked_at IS NULL
                 ORDER BY d.created_at DESC, d.id"
            ))
            .and_then(|mut stmt| {
                stmt.query_map([&org.id], |row| {
                    Ok((stored_row(row)?, row.get(17)?, row.get(18)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(sql)?;
        let mut signers = Signers::default();
        let my_projects = user_live_projects(&conn, &mut signers, &org.id, &caller.user.id);
        let mut out = Vec::new();
        let mut ids = Vec::new();
        for (stored, device_name, owner_username) in rows {
            if is_revoked_in_org(&conn, &org.id, &stored.id) {
                continue;
            }
            let policy = load_policy(&conn, &stored.id)?;
            let is_owner = stored.owner_user_id == caller.user.id;
            let live_policy = policy.as_ref().filter(|p| signers.policy_counts(&conn, p));
            // A stored policy whose signer no longer counts gives members
            // nothing (fail closed), as in `member_rows`.
            let effective = if is_owner || (policy.is_some() && live_policy.is_none()) {
                None
            } else if stored.status(&conn, &org) == "live" {
                stored.record().and_then(|rec| {
                    records::org_device_member_effective_access(
                        &rec,
                        live_policy,
                        &caller.user.id,
                        confirmed,
                        &my_projects,
                    )
                })
            } else {
                None
            };
            if !admin && !is_owner && effective.is_none() {
                continue;
            }
            ids.push(stored.device_id.clone());
            // Other members' overrides and lists are for admins and the owner.
            let shown_policy = policy.as_ref().filter(|_| admin || is_owner);
            out.push(device_view_json(
                &conn,
                &org,
                &stored,
                shown_policy,
                &mut signers,
                &device_name,
                &owner_username,
                false,
                admin || is_owner,
                effective.as_ref(),
            ));
        }
        (out, ids)
    };
    let sockets = state.sockets.read().await;
    let mut items = items;
    for (item, dev_id) in items.iter_mut().zip(device_ids.iter()) {
        item["deviceConnected"] = json!(sockets.contains_key(dev_id));
    }
    ok(json!({ "devices": items }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddOrgDeviceInput {
    org_device: Value,
    workspace_label: Option<String>,
    policy: Option<Value>,
}

/// `POST /relay/orgs/{orgId}/devices`: device owner (who is in the org) adds a
/// device with signed `OrgDeviceRecord`, and optional initial
/// `OrgDevicePolicyRecord` (if the caller is also an org admin).
async fn add_org_device(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: AddOrgDeviceInput = body(&bytes)?;
    let (mut response, device_id) = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let (org, member) = orgs::member_org(&conn, &caller, &org_id)?;
        org.writable()?;
        let (rec, rec_json) = record::<OrgDeviceRecord>(&input.org_device)?;
        let workspace_label = label(input.workspace_label.as_deref())?;
        verify_org_device_submission(&conn, &caller, &org, &rec)?;
        if !org_access::capabilities(&conn, &rec.device_id)
            .iter()
            .any(|c| c == PROJECTS_CAPABILITY)
        {
            return Err(fail(
                StatusCode::CONFLICT,
                "device_update_required",
                "Update this device before adding it to an organization",
            ));
        }
        if load_device(&conn, &rec.org_device_id)?.is_some() {
            return Err(fail(
                StatusCode::CONFLICT,
                "org_device_exists",
                "An organization device record with this ID already exists",
            ));
        }
        let live: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM relay_org_devices WHERE device_id=?1 AND revoked_at IS NULL",
                [&rec.device_id],
                |r| r.get(0),
            )
            .map_err(sql)?;
        if live >= MAX_DEVICE_ORG_RECORDS {
            return Err(fail(
                StatusCode::CONFLICT,
                "org_device_limit",
                "This device has the most organization records it can hold",
            ));
        }
        let initial_policy = match input.policy.as_ref() {
            Some(val) => {
                if member.role != "admin" {
                    return Err(fail(
                        StatusCode::FORBIDDEN,
                        "org_admin_required",
                        "Only organization admins can sign a device policy",
                    ));
                }
                Some(verify_policy_submission(
                    &conn,
                    &caller,
                    &org,
                    &rec.org_device_id,
                    val,
                )?)
            }
            None => None,
        };
        let now = now_rfc3339();
        let tx = conn.unchecked_transaction().map_err(sql)?;
        tx.execute(
            "INSERT INTO relay_org_devices
             (id,org_id,device_id,owner_user_id,owner_account_key_id,scope,workspace_id,workspace_label,
              thread_access,workspace_access,can_create_threads,allow_terminal,record_json,expires_at,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?15)",
            params![
                rec.org_device_id,
                org.id,
                rec.device_id,
                caller.user.id,
                rec.owner_account_key_id,
                rec.scope.as_str(),
                rec.workspace_id,
                workspace_label,
                rec.ceiling.thread_access.as_str(),
                rec.ceiling.workspace_access.as_str(),
                rec.ceiling.can_create_threads,
                rec.ceiling.allow_terminal,
                rec_json,
                rec.expires_at,
                now
            ],
        )
        .map_err(sql)?;
        orgs::audit(
            &tx,
            &org.id,
            Some(&caller.user.id),
            "org_device.added",
            Some(&rec.org_device_id),
            json!({
                "deviceId": rec.device_id,
                "scope": rec.scope.as_str(),
                "threadAccess": rec.ceiling.thread_access.as_str(),
                "workspaceAccess": rec.ceiling.workspace_access.as_str(),
                "canCreateThreads": rec.ceiling.can_create_threads,
                "allowTerminal": rec.ceiling.allow_terminal,
            }),
        );
        if let Some((pol, pol_json)) = &initial_policy {
            tx.execute(
                "INSERT INTO relay_org_device_policies
                 (org_device_id,org_id,visibility,policy_json,issued_at,signer_account_key_id,updated_by_user_id,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    pol.org_device_id,
                    org.id,
                    pol.visibility.as_str(),
                    pol_json,
                    pol.issued_at,
                    pol.signer_account_key_id,
                    caller.user.id,
                    now
                ],
            )
            .map_err(sql)?;
            orgs::audit(
                &tx,
                &org.id,
                Some(&caller.user.id),
                "org_device.policy_updated",
                Some(&rec.org_device_id),
                json!({
                    "deviceId": rec.device_id,
                    "visibility": pol.visibility.as_str(),
                    "allowTerminal": pol.default_access.allow_terminal
                        || pol.overrides.iter().any(|o| !o.deny && o.allow_terminal == Some(true)),
                }),
            );
        }
        tx.commit().map_err(sql)?;
        let stored = load_device(&conn, &rec.org_device_id)?.ok_or_else(|| internal("lost"))?;
        let device_name: String = conn
            .query_row(
                "SELECT name FROM relay_devices WHERE id=?1",
                [&stored.device_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        let mut signers = Signers::default();
        let pol_ref = initial_policy.as_ref().map(|(p, _)| p);
        let mut view = device_view_json(
            &conn,
            &org,
            &stored,
            pol_ref,
            &mut signers,
            &device_name,
            &caller.user.username,
            false,
            true,
            None,
        );
        view["deviceInstall"] = device_install(&conn, &org, &stored.record_json, pol_ref)?;
        // The device also asks once the owner's browser installs the record
        // (`relay.org-state.request`); this covers a policy signed with it.
        org_access::schedule_device_push(&state, &stored.device_id);
        (view, stored.device_id)
    };
    response["deviceConnected"] = json!(state.sockets.read().await.contains_key(&device_id));
    Ok((StatusCode::CREATED, Json(response)).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateOrgDeviceInput {
    org_device: Value,
    workspace_label: Option<String>,
}

/// `PATCH /relay/orgs/{orgId}/devices/{orgDeviceId}`: device owner updates
/// ceiling, scope or expiry under the same `orgDeviceId`.
async fn update_org_device(
    Path((org_id, org_device_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: UpdateOrgDeviceInput = body(&bytes)?;
    let (mut response, device_id) = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let (org, _) = orgs::member_org(&conn, &caller, &org_id)?;
        org.writable()?;
        let stored = load_device(&conn, &org_device_id)?
            .filter(|s| s.org_id == org.id && s.owner_user_id == caller.user.id)
            .ok_or_else(|| not_found("Organization device"))?;
        if stored.revoked_at.is_some() || is_revoked_in_org(&conn, &org.id, &stored.id) {
            return Err(fail(
                StatusCode::CONFLICT,
                "org_device_revoked",
                "This organization device record was removed; add it again with a new ID",
            ));
        }
        let (rec, rec_json) = record::<OrgDeviceRecord>(&input.org_device)?;
        if rec.org_device_id != stored.id || rec.device_id != stored.device_id {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "org_device_mismatch",
                "The record must keep this orgDeviceId, deviceId and orgId",
            ));
        }
        // Devices keep the newest record (`createdAt`), so an older one would
        // never reach them.
        if stored
            .record()
            .is_some_and(|prev| rec.created_at <= prev.created_at)
        {
            return Err(fail(
                StatusCode::CONFLICT,
                "stale_org_device",
                "A newer record is already stored; sign again",
            ));
        }
        let workspace_label = match input.workspace_label.as_deref() {
            Some(text) => label(Some(text))?,
            None => stored.workspace_label.clone(),
        };
        verify_org_device_submission(&conn, &caller, &org, &rec)?;
        let tx = conn.unchecked_transaction().map_err(sql)?;
        tx.execute(
            "UPDATE relay_org_devices
             SET owner_account_key_id=?2, scope=?3, workspace_id=?4, workspace_label=?5,
                 thread_access=?6, workspace_access=?7, can_create_threads=?8, allow_terminal=?9,
                 record_json=?10, expires_at=?11, updated_at=?12
             WHERE id=?1",
            params![
                stored.id,
                rec.owner_account_key_id,
                rec.scope.as_str(),
                rec.workspace_id,
                workspace_label,
                rec.ceiling.thread_access.as_str(),
                rec.ceiling.workspace_access.as_str(),
                rec.ceiling.can_create_threads,
                rec.ceiling.allow_terminal,
                rec_json,
                rec.expires_at,
                now_rfc3339()
            ],
        )
        .map_err(sql)?;
        orgs::audit(
            &tx,
            &org.id,
            Some(&caller.user.id),
            "org_device.updated",
            Some(&stored.id),
            json!({
                "deviceId": rec.device_id,
                "scope": rec.scope.as_str(),
                "threadAccess": rec.ceiling.thread_access.as_str(),
                "workspaceAccess": rec.ceiling.workspace_access.as_str(),
                "canCreateThreads": rec.ceiling.can_create_threads,
                "allowTerminal": rec.ceiling.allow_terminal,
            }),
        );
        tx.commit().map_err(sql)?;
        org_access::schedule_device_push(&state, &stored.device_id);
        let updated = load_device(&conn, &stored.id)?.ok_or_else(|| internal("lost"))?;
        let policy = load_policy(&conn, &stored.id)?;
        let device_name: String = conn
            .query_row(
                "SELECT name FROM relay_devices WHERE id=?1",
                [&updated.device_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        let mut signers = Signers::default();
        let mut view = device_view_json(
            &conn,
            &org,
            &updated,
            policy.as_ref(),
            &mut signers,
            &device_name,
            &caller.user.username,
            false,
            true,
            None,
        );
        view["deviceInstall"] = device_install(&conn, &org, &updated.record_json, policy.as_ref())?;
        (view, updated.device_id)
    };
    response["deviceConnected"] = json!(state.sockets.read().await.contains_key(&device_id));
    ok(response)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutPolicyInput {
    policy: Value,
}

/// `PUT /relay/orgs/{orgId}/devices/{orgDeviceId}/policy`: org admin updates
/// visibility, defaultAccess, overrides, and allowTerminal (clamped to owner ceiling).
async fn put_org_device_policy(
    Path((org_id, org_device_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: PutPolicyInput = body(&bytes)?;
    let (mut response, device_id) = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let org = orgs::admin_org(&conn, &caller, &org_id)?;
        org.writable()?;
        let stored = load_device(&conn, &org_device_id)?
            .filter(|s| s.org_id == org.id)
            .ok_or_else(|| not_found("Organization device"))?;
        if stored.revoked_at.is_some() || is_revoked_in_org(&conn, &org.id, &stored.id) {
            return Err(fail(
                StatusCode::CONFLICT,
                "org_device_revoked",
                "This organization device record was removed",
            ));
        }
        let (policy, policy_json) =
            verify_policy_submission(&conn, &caller, &org, &stored.id, &input.policy)?;
        if let Some(prev) = load_policy(&conn, &stored.id)? {
            if policy.issued_at <= prev.issued_at {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "stale_policy",
                    "A newer policy is already stored; reload and sign again",
                ));
            }
        }
        let tx = conn.unchecked_transaction().map_err(sql)?;
        tx.execute(
            "INSERT INTO relay_org_device_policies
             (org_device_id,org_id,visibility,policy_json,issued_at,signer_account_key_id,updated_by_user_id,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(org_device_id) DO UPDATE SET
               visibility=excluded.visibility,
               policy_json=excluded.policy_json,
               issued_at=excluded.issued_at,
               signer_account_key_id=excluded.signer_account_key_id,
               updated_by_user_id=excluded.updated_by_user_id,
               updated_at=excluded.updated_at",
            params![
                policy.org_device_id,
                org.id,
                policy.visibility.as_str(),
                policy_json,
                policy.issued_at,
                policy.signer_account_key_id,
                caller.user.id,
                now_rfc3339()
            ],
        )
        .map_err(sql)?;
        orgs::audit(
            &tx,
            &org.id,
            Some(&caller.user.id),
            "org_device.policy_updated",
            Some(&stored.id),
            json!({
                "deviceId": stored.device_id,
                "visibility": policy.visibility.as_str(),
                "allowTerminal": policy.default_access.allow_terminal
                    || policy.overrides.iter().any(|o| !o.deny && o.allow_terminal == Some(true)),
            }),
        );
        tx.commit().map_err(sql)?;
        org_access::schedule_device_push(&state, &stored.device_id);
        let (device_name, owner_username): (String, String) = conn
            .query_row(
                "SELECT d.name, u.username FROM relay_devices d JOIN relay_users u ON u.id=d.owner_user_id WHERE d.id=?1",
                [&stored.device_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or_default();
        let mut signers = Signers::default();
        let view = device_view_json(
            &conn,
            &org,
            &stored,
            Some(&policy),
            &mut signers,
            &device_name,
            &owner_username,
            false,
            true,
            None,
        );
        (view, stored.device_id)
    };
    response["deviceConnected"] = json!(state.sockets.read().await.contains_key(&device_id));
    ok(response)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteOrgDeviceInput {
    revocation: Option<Value>,
}

/// `DELETE /relay/orgs/{orgId}/devices/{orgDeviceId}`: owner detaches (no body),
/// or org admin revokes with signed `orgDevice` revocation.
async fn delete_org_device(
    Path((org_id, org_device_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: DeleteOrgDeviceInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let stored = load_device(&conn, &org_device_id)?
        .filter(|s| s.org_id == org_id)
        .ok_or_else(|| not_found("Organization device"))?;
    let owner = stored.owner_user_id == caller.user.id
        && crate::owns_device(&conn, &stored.device_id, &caller.user.id);
    let admin = orgs::membership(&conn, &stored.org_id, &caller.user.id)
        .is_some_and(|m| !m.removed && m.role == "admin");
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let by_admin = match (&input.revocation, owner, admin) {
        (None, true, _) => false,
        (Some(value), _, true) => {
            let org =
                orgs::load_org(&tx, &stored.org_id).ok_or_else(|| not_found("Organization"))?;
            let chain = orgs::chain(&tx, &org)?;
            let (revocation, json) = orgs::verified_revocation(&chain, &caller, value)?;
            if revocation.kind != RevocationKind::OrgDevice || revocation.subject_id != stored.id {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    "revocation_mismatch",
                    "The revocation must target this organization device",
                ));
            }
            orgs::store_revocation(&tx, &revocation, &json)?;
            true
        }
        (None, false, true) => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "revocation_required",
                "Sign an orgDevice revocation to remove someone else's device",
            ))
        }
        _ => return Err(not_found("Organization device")),
    };
    tx.execute(
        "UPDATE relay_org_devices
         SET revoked_at=COALESCE(revoked_at,?2), revoked_by_user_id=COALESCE(revoked_by_user_id,?3)
         WHERE id=?1",
        params![stored.id, now_rfc3339(), caller.user.id],
    )
    .map_err(sql)?;
    orgs::audit(
        &tx,
        &stored.org_id,
        Some(&caller.user.id),
        "org_device.removed",
        Some(&stored.id),
        json!({"deviceId": stored.device_id, "byAdmin": by_admin}),
    );
    tx.commit().map_err(sql)?;
    org_access::schedule_device_push(&state, &stored.device_id);
    let stored = load_device(&conn, &stored.id)?.ok_or_else(|| internal("lost"))?;
    ok(json!({"id": stored.id, "revokedAt": stored.revoked_at}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orgs::tests::{account, sign, Fixture};
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    use pockymoe_protocol::org::{
        org_device_policy_signing_input, org_device_signing_input, revocation_signing_input,
        AttachmentScope, OrgDeviceMemberOverride, OrgRevocation, RosterPin,
    };

    async fn add_device_for(f: &Fixture, owner_name: &str, device_id: &str, name: &str) {
        let owner_user = account(owner_name).user_id;
        let conn = f.state.store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
             VALUES (?1,?2,?3,?4,'prev',?5)",
            params![
                device_id,
                owner_user,
                name,
                format!("hash-{device_id}"),
                now_rfc3339()
            ],
        )
        .unwrap();
        drop(conn);
        crate::org_access::record_capabilities(&f.state, device_id, &json!(["projects"])).await;
    }

    fn sign_org_device(
        owner_name: &str,
        org_id: &str,
        device_id: &str,
        org_device_id: &str,
        pin: RosterPin,
        ceiling: OrgDeviceAccess,
        created_at: i64,
    ) -> OrgDeviceRecord {
        let mut rec = OrgDeviceRecord {
            version: 1,
            org_device_id: org_device_id.into(),
            device_id: device_id.into(),
            owner_account_key_id: account(owner_name).account_key_id,
            org_id: org_id.into(),
            roster_pin: pin,
            scope: AttachmentScope::Device,
            workspace_id: None,
            ceiling,
            created_at,
            expires_at: None,
            signature: String::new(),
        };
        rec.signature = sign(owner_name, &org_device_signing_input(&rec));
        rec
    }

    #[allow(clippy::too_many_arguments)]
    fn sign_policy(
        admin_name: &str,
        org_id: &str,
        org_device_id: &str,
        roster_revision: u64,
        visibility: OrgDeviceVisibility,
        project_ids: Vec<String>,
        member_user_ids: Vec<String>,
        default_access: OrgDeviceAccess,
        overrides: Vec<OrgDeviceMemberOverride>,
        issued_at: i64,
    ) -> OrgDevicePolicyRecord {
        let mut p = OrgDevicePolicyRecord {
            version: 1,
            org_id: org_id.into(),
            org_device_id: org_device_id.into(),
            visibility,
            project_ids,
            member_user_ids,
            default_access,
            overrides,
            issued_at,
            roster_revision,
            signer_account_key_id: account(admin_name).account_key_id,
            signature: String::new(),
        };
        p.signature = sign(admin_name, &org_device_policy_signing_input(&p));
        p
    }

    #[tokio::test]
    async fn org_device_lifecycle_policies_clamping_and_terminal_acl() {
        let f = Fixture::new("org-devices").await;
        let (org_id, genesis) = f.org().await;
        let pin = RosterPin {
            revision: genesis.revision,
            roster_hash: pockymoe_protocol::org::roster_hash(&genesis),
        };
        f.join(&org_id, "member").await;
        f.join(&org_id, "admin2").await;
        f.join(&org_id, "outsider").await;

        add_device_for(&f, "founder", "dev-org-1", "Org Mac").await;

        let od_id = B64.encode([41u8; 16]);
        let ceiling_no_term = OrgDeviceAccess {
            thread_access: ThreadAccess::Control,
            workspace_access: WorkspaceAccess::Write,
            can_create_threads: true,
            allow_terminal: false,
        };
        let rec = sign_org_device(
            "founder",
            &org_id,
            "dev-org-1",
            &od_id,
            pin.clone(),
            ceiling_no_term,
            now_ms(),
        );
        let (status, created) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/devices"),
                "founder",
                Some(json!({ "orgDevice": rec })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["id"], od_id);
        assert!(created["deviceInstall"]["orgDevice"].is_object());

        // Before any policy: allMembers read-only, never terminal.
        let (status, access) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev-org-1",
                "member",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{access}");
        assert_eq!(access["source"], "orgDevice");
        assert_eq!(access["via"]["kind"], "orgDevice");
        assert_eq!(access["threadAccess"], "read");
        assert_eq!(access["allowTerminal"], false);

        // Policy requests allowTerminal: true, but owner ceiling has allowTerminal: false -> clamped to false!
        let mut member_ids = vec![account("member").user_id, account("outsider").user_id];
        member_ids.sort();
        let pol1 = sign_policy(
            "founder",
            &org_id,
            &od_id,
            pin.revision,
            OrgDeviceVisibility::Members,
            vec![],
            member_ids.clone(),
            OrgDeviceAccess {
                thread_access: ThreadAccess::Control,
                workspace_access: WorkspaceAccess::Read,
                can_create_threads: true,
                allow_terminal: true,
            },
            vec![OrgDeviceMemberOverride {
                user_id: account("outsider").user_id,
                deny: true,
                thread_access: None,
                workspace_access: None,
                can_create_threads: None,
                allow_terminal: None,
            }],
            now_ms() + 10,
        );
        let (status, updated) = f
            .call(
                Method::PUT,
                &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
                "founder",
                Some(json!({ "policy": pol1 })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{updated}");

        // Member gets control, but allowTerminal is clamped to false because ceiling lacks allowTerminal!
        let (status, access) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev-org-1",
                "member",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(access["threadAccess"], "control");
        assert_eq!(access["allowTerminal"], false);
        // Denied member gets 403, and unlisted admin2 gets 403.
        for who in ["outsider", "admin2"] {
            let (status, _) = f
                .call(Method::GET, "/relay/access?deviceId=dev-org-1", who, None)
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{who}");
        }

        // Owner widens ceiling to allowTerminal: true via PATCH.
        let rec2 = sign_org_device(
            "founder",
            &org_id,
            "dev-org-1",
            &od_id,
            pin.clone(),
            OrgDeviceAccess {
                thread_access: ThreadAccess::Control,
                workspace_access: WorkspaceAccess::Write,
                can_create_threads: true,
                allow_terminal: true,
            },
            now_ms() + 20,
        );
        let (status, _) = f
            .call(
                Method::PATCH,
                &format!("/relay/orgs/{org_id}/devices/{od_id}"),
                "founder",
                Some(json!({ "orgDevice": rec2 })),
            )
            .await;
        assert_eq!(status, StatusCode::OK);

        // Now BOTH ceiling AND policy allow terminal -> allowTerminal is true!
        let (status, access) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev-org-1",
                "member",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(access["allowTerminal"], true);

        // Verify route_acl permits terminal route for this member.
        {
            let conn = f.state.store.conn.lock().await;
            let eff = crate::effective_access(
                &conn,
                &f.state.store.lineage,
                &account("member").user_id,
                "dev-org-1",
                Some("t1"),
                None,
            )
            .unwrap();
            assert!(eff.allow_terminal);
            assert!(crate::route_acl::access_allows(
                &eff,
                &Method::POST,
                "/api/threads/t1/shell"
            ));
            // relay.org-state frame carries orgDevices, orgDevicePolicies, and members.
            let frame = crate::org_access::device_frame(&conn, "dev-org-1")
                .unwrap()
                .unwrap();
            let frame_val: Value = serde_json::from_str(&frame).unwrap();
            assert_eq!(
                frame_val["orgs"][0]["orgDevices"].as_array().unwrap().len(),
                1
            );
            assert_eq!(
                frame_val["orgs"][0]["orgDevicePolicies"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            assert!(!frame_val["orgs"][0]["members"]
                .as_array()
                .unwrap()
                .is_empty());
        }

        // GET /relay/devices & /relay/portal list orgDevices for member.
        let (status, devs) = f.call(Method::GET, "/relay/devices", "member", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(devs["orgDevices"].as_array().unwrap().len(), 1);
        assert_eq!(devs["orgDevices"][0]["allowTerminal"], true);
        let (status, portal) = f.call(Method::GET, "/relay/portal", "member", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(portal["orgDevices"].as_array().unwrap().len(), 1);

        // Admin (founder) lists all; member lists accessible; outsider sees none.
        let (status, list_admin) = f
            .call(
                Method::GET,
                &format!("/relay/orgs/{org_id}/devices"),
                "founder",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list_admin["devices"].as_array().unwrap().len(), 1);
        let (status, list_out) = f
            .call(
                Method::GET,
                &format!("/relay/orgs/{org_id}/devices"),
                "outsider",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list_out["devices"].as_array().unwrap().len(), 0);

        // Revoking via admin signed `orgDevice` revocation removes access immediately.
        let mut rev = OrgRevocation {
            version: 1,
            org_id: org_id.clone(),
            kind: RevocationKind::OrgDevice,
            subject_id: od_id.clone(),
            revoked_at: now_ms() + 30,
            roster_revision: pin.revision,
            signer_account_key_id: account("founder").account_key_id,
            signature: String::new(),
        };
        rev.signature = sign("founder", &revocation_signing_input(&rev));
        let (status, _) = f
            .call(
                Method::DELETE,
                &format!("/relay/orgs/{org_id}/devices/{od_id}"),
                "founder",
                Some(json!({ "revocation": rev })),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev-org-1",
                "member",
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    fn ceiling(thread: ThreadAccess, terminal: bool) -> OrgDeviceAccess {
        OrgDeviceAccess {
            thread_access: thread,
            workspace_access: WorkspaceAccess::Write,
            can_create_threads: thread == ThreadAccess::Control,
            allow_terminal: terminal,
        }
    }

    fn all_members_policy(
        signer: &str,
        org_id: &str,
        od_id: &str,
        revision: u64,
        terminal: bool,
        issued_at: i64,
    ) -> OrgDevicePolicyRecord {
        sign_policy(
            signer,
            org_id,
            od_id,
            revision,
            OrgDeviceVisibility::AllMembers,
            vec![],
            vec![],
            ceiling(ThreadAccess::Control, terminal),
            vec![],
            issued_at,
        )
    }

    async fn status_of(f: &Fixture, who: &str, path: &str) -> (StatusCode, Value) {
        f.call(Method::GET, path, who, None).await
    }

    #[tokio::test]
    async fn org_device_writes_are_owner_or_admin_only_and_stay_in_their_org() {
        let f = Fixture::new("org-devices-authz").await;
        let (org_id, genesis) = f.org().await;
        let pin = RosterPin {
            revision: genesis.revision,
            roster_hash: pockymoe_protocol::org::roster_hash(&genesis),
        };
        f.join(&org_id, "member").await;
        f.join(&org_id, "admin2").await;
        add_device_for(&f, "member", "dev-member", "Member PC").await;
        add_device_for(&f, "founder", "dev-founder", "Founder PC").await;

        // A record for a device the signer does not own is refused, and so is
        // a record for the caller's own device signed with someone else's key.
        let od_id = B64.encode([51u8; 16]);
        let foreign = sign_org_device(
            "founder",
            &org_id,
            "dev-member",
            &od_id,
            pin.clone(),
            ceiling(ThreadAccess::Control, true),
            now_ms(),
        );
        let (status, body) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/devices"),
                "founder",
                Some(json!({ "orgDevice": foreign })),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let mut forged = foreign.clone();
        forged.owner_account_key_id = account("member").account_key_id;
        let (status, body) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/devices"),
                "member",
                Some(json!({ "orgDevice": forged })),
            )
            .await;
        assert!(status.is_client_error(), "{status} {body}");
        // An outsider of the org cannot add even their own device.
        add_device_for(&f, "outsider", "dev-outsider", "Outsider PC").await;
        let outsider_rec = sign_org_device(
            "outsider",
            &org_id,
            "dev-outsider",
            &B64.encode([52u8; 16]),
            pin.clone(),
            ceiling(ThreadAccess::Read, false),
            now_ms(),
        );
        let (status, _) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/devices"),
                "outsider",
                Some(json!({ "orgDevice": outsider_rec })),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // A plain member adds their own device, but may not sign its policy.
        let rec = sign_org_device(
            "member",
            &org_id,
            "dev-member",
            &od_id,
            pin.clone(),
            ceiling(ThreadAccess::Control, true),
            now_ms(),
        );
        let member_policy =
            all_members_policy("member", &org_id, &od_id, pin.revision, true, now_ms());
        let (status, body) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/devices"),
                "member",
                Some(json!({ "orgDevice": rec, "policy": member_policy })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = f
            .call(
                Method::POST,
                &format!("/relay/orgs/{org_id}/devices"),
                "member",
                Some(json!({ "orgDevice": rec })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let (status, body) = f
            .call(
                Method::PUT,
                &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
                "member",
                Some(json!({ "policy": member_policy })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(
            f.sql::<i64>("SELECT COUNT(*) FROM relay_org_device_policies")
                .await,
            0
        );
        // Unconfigured: read-only for other members, never a terminal.
        let (status, access) = status_of(&f, "admin2", "/relay/access?deviceId=dev-member").await;
        assert_eq!(status, StatusCode::OK, "{access}");
        assert_eq!(access["threadAccess"], "read");
        assert_eq!(access["allowTerminal"], false);

        // Only the owner patches the record; an admin is not the owner.
        let patched = sign_org_device(
            "member",
            &org_id,
            "dev-member",
            &od_id,
            pin.clone(),
            ceiling(ThreadAccess::Control, false),
            now_ms() + 5,
        );
        let (status, _) = f
            .call(
                Method::PATCH,
                &format!("/relay/orgs/{org_id}/devices/{od_id}"),
                "founder",
                Some(json!({ "orgDevice": patched })),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // An older record than the stored one is refused.
        let stale = sign_org_device(
            "member",
            &org_id,
            "dev-member",
            &od_id,
            pin.clone(),
            ceiling(ThreadAccess::Read, false),
            now_ms() - 60_000,
        );
        let (status, body) = f
            .call(
                Method::PATCH,
                &format!("/relay/orgs/{org_id}/devices/{od_id}"),
                "member",
                Some(json!({ "orgDevice": stale })),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        // The admin of another org cannot reach this org's device through
        // their own org, and is not an admin here.
        let other = f
            .ok(
                Method::POST,
                "/relay/admin/orgs",
                "op",
                Some(json!({"name": "Other", "firstAdmin": "outsider"})),
            )
            .await;
        let other_id = other["id"].as_str().unwrap().to_string();
        let other_genesis =
            crate::orgs::tests::roster(&other_id, 1, None, &["outsider"], "outsider");
        f.ok(
            Method::POST,
            &format!("/relay/orgs/{other_id}/rosters"),
            "outsider",
            Some(json!({"roster": serde_json::to_value(&other_genesis).unwrap()})),
        )
        .await;
        let other_policy = all_members_policy("outsider", &other_id, &od_id, 1, true, now_ms() + 6);
        let (status, _) = f
            .call(
                Method::PUT,
                &format!("/relay/orgs/{other_id}/devices/{od_id}/policy"),
                "outsider",
                Some(json!({ "policy": other_policy })),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = f
            .call(
                Method::PUT,
                &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
                "outsider",
                Some(json!({ "policy": other_policy })),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = f
            .call(
                Method::DELETE,
                &format!("/relay/orgs/{other_id}/devices/{od_id}"),
                "outsider",
                Some(json!({})),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = status_of(&f, "outsider", "/relay/access?deviceId=dev-member").await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // An admin's policy for this org is accepted, signed by the caller only.
        let by_founder =
            all_members_policy("founder", &org_id, &od_id, pin.revision, true, now_ms() + 7);
        let (status, body) = f
            .call(
                Method::PUT,
                &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
                "admin2",
                Some(json!({ "policy": by_founder })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        f.ok(
            Method::PUT,
            &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
            "founder",
            Some(json!({ "policy": by_founder })),
        )
        .await;
        // A plain member lists the device with their access, without the policy.
        let listed = f
            .ok(
                Method::GET,
                &format!("/relay/orgs/{org_id}/devices"),
                "admin2",
                None,
            )
            .await;
        assert_eq!(listed["devices"].as_array().unwrap().len(), 1);
        assert!(listed["devices"][0]["policy"].is_null());
        assert_eq!(
            listed["devices"][0]["effectiveAccess"]["threadAccess"],
            "control"
        );
        // A non-member of the org is refused the list.
        let (status, _) = f
            .call(
                Method::GET,
                &format!("/relay/orgs/{org_id}/devices"),
                "nokey",
                None,
            )
            .await;
        assert!(status.is_client_error());

        // An admin removes someone else's device only with a signed revocation.
        let (status, body) = f
            .call(
                Method::DELETE,
                &format!("/relay/orgs/{org_id}/devices/{od_id}"),
                "founder",
                Some(json!({})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        // A plain member who is not the owner cannot remove it at all.
        let (status, _) = f
            .call(
                Method::DELETE,
                &format!("/relay/orgs/{org_id}/devices/{od_id}"),
                "admin2",
                Some(json!({})),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // The owner detaches without a signature.
        f.ok(
            Method::DELETE,
            &format!("/relay/orgs/{org_id}/devices/{od_id}"),
            "member",
            Some(json!({})),
        )
        .await;
        let (status, _) = status_of(&f, "admin2", "/relay/access?deviceId=dev-member").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn terminal_needs_both_ceiling_and_policy_and_removed_members_lose_access() {
        let f = Fixture::new("org-devices-terminal").await;
        let (org_id, genesis) = f.org().await;
        let pin = RosterPin {
            revision: genesis.revision,
            roster_hash: pockymoe_protocol::org::roster_hash(&genesis),
        };
        f.join(&org_id, "member").await;
        add_device_for(&f, "founder", "dev-t", "Terminal box").await;
        let od_id = B64.encode([61u8; 16]);
        let terminal_allowed = |access: &Value| access["allowTerminal"] == true;
        let mut at = now_ms();
        let mut next = || {
            at += 10;
            at
        };

        // Ceiling allows a terminal, the policy does not: no terminal.
        let rec = sign_org_device(
            "founder",
            &org_id,
            "dev-t",
            &od_id,
            pin.clone(),
            ceiling(ThreadAccess::Control, true),
            next(),
        );
        let no_terminal =
            all_members_policy("founder", &org_id, &od_id, pin.revision, false, next());
        f.ok(
            Method::POST,
            &format!("/relay/orgs/{org_id}/devices"),
            "founder",
            Some(json!({ "orgDevice": rec, "policy": no_terminal })),
        )
        .await;
        let access = f
            .ok(Method::GET, "/relay/access?deviceId=dev-t", "member", None)
            .await;
        assert_eq!(access["threadAccess"], "control");
        assert!(!terminal_allowed(&access));
        let check = |terminal: bool| {
            let f = &f;
            async move {
                let conn = f.state.store.conn.lock().await;
                let eff = crate::effective_access(
                    &conn,
                    &f.state.store.lineage,
                    &account("member").user_id,
                    "dev-t",
                    Some("t1"),
                    None,
                )
                .unwrap();
                assert_eq!(eff.allow_terminal, terminal);
                assert_eq!(
                    crate::route_acl::access_allows(&eff, &Method::POST, "/api/threads/t1/shell"),
                    terminal
                );
                assert_eq!(
                    pockymoe_protocol::access::client_message_allowed(&eff, "shell.input"),
                    terminal
                );
            }
        };
        check(false).await;

        // Both allow it: a terminal, with control.
        let both = all_members_policy("founder", &org_id, &od_id, pin.revision, true, next());
        f.ok(
            Method::PUT,
            &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
            "founder",
            Some(json!({ "policy": both })),
        )
        .await;
        check(true).await;

        // A per-member override takes it away again (read, still clamped).
        let with_override = sign_policy(
            "founder",
            &org_id,
            &od_id,
            pin.revision,
            OrgDeviceVisibility::AllMembers,
            vec![],
            vec![],
            ceiling(ThreadAccess::Control, true),
            vec![OrgDeviceMemberOverride {
                user_id: account("member").user_id,
                deny: false,
                thread_access: Some(ThreadAccess::Read),
                workspace_access: None,
                can_create_threads: None,
                allow_terminal: None,
            }],
            next(),
        );
        f.ok(
            Method::PUT,
            &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
            "founder",
            Some(json!({ "policy": with_override })),
        )
        .await;
        check(false).await;
        // A replayed older policy is refused.
        let (status, _) = f
            .call(
                Method::PUT,
                &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
                "founder",
                Some(json!({ "policy": both })),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let both = all_members_policy("founder", &org_id, &od_id, pin.revision, true, next());
        f.ok(
            Method::PUT,
            &format!("/relay/orgs/{org_id}/devices/{od_id}/policy"),
            "founder",
            Some(json!({ "policy": both })),
        )
        .await;
        check(true).await;

        // The device push carries the record, the policy and the members.
        {
            let conn = f.state.store.conn.lock().await;
            // Members with control isolate the device from the owner's others
            // and keep it from being a project messaging source.
            assert!(crate::peer::device_shared_for_control(&conn, "dev-t"));
            assert!(crate::peer::shared_outside_projects(&conn, "dev-t"));
            let frame: Value = serde_json::from_str(
                &crate::org_access::device_frame(&conn, "dev-t")
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            let members = frame["orgs"][0]["members"].as_array().unwrap().clone();
            assert!(members
                .iter()
                .any(|m| m["userId"] == account("member").user_id.as_str()));
        }

        // Only a confirmed member key counts, as on the device.
        let set_key = |key: Option<String>| {
            let f = &f;
            let org_id = org_id.clone();
            async move {
                f.state
                    .store
                    .conn
                    .lock()
                    .await
                    .execute(
                        "UPDATE relay_org_members SET account_key_id=?2 WHERE org_id=?1 AND user_id=?3",
                        params![org_id, key, account("member").user_id],
                    )
                    .unwrap();
            }
        };
        set_key(None).await;
        let (status, _) = status_of(&f, "member", "/relay/access?deviceId=dev-t").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        set_key(Some(account("member").account_key_id)).await;
        check(true).await;

        // Removing the member from the org takes the access away at once, and
        // the next push no longer names them.
        f.ok(
            Method::DELETE,
            &format!("/relay/orgs/{org_id}/members/{}", account("member").user_id),
            "founder",
            Some(json!({})),
        )
        .await;
        let (status, _) = status_of(&f, "member", "/relay/access?deviceId=dev-t").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let devices = f.ok(Method::GET, "/relay/devices", "member", None).await;
        assert_eq!(devices["orgDevices"].as_array().unwrap().len(), 0);
        {
            let conn = f.state.store.conn.lock().await;
            assert!(crate::effective_access(
                &conn,
                &f.state.store.lineage,
                &account("member").user_id,
                "dev-t",
                Some("t1"),
                None
            )
            .is_none());
            let frame: Value = serde_json::from_str(
                &crate::org_access::device_frame(&conn, "dev-t")
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
            assert!(!frame["orgs"][0]["members"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["userId"] == account("member").user_id.as_str()));
        }
    }

    #[test]
    fn an_old_revocations_table_gains_the_org_device_kind_and_keeps_its_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        conn.execute_batch(
            "CREATE TABLE relay_users (id TEXT PRIMARY KEY);
             CREATE TABLE relay_devices (id TEXT PRIMARY KEY);",
        )
        .unwrap();
        crate::orgs::ensure_schema(&conn).unwrap();
        // A relay from before org devices: the old CHECK, with a stored row.
        conn.execute_batch(
            "INSERT INTO relay_orgs(id,name,created_at) VALUES ('o1','Acme','now');
             DROP TABLE relay_org_revocations;
             CREATE TABLE relay_org_revocations (
               org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
               kind TEXT NOT NULL CHECK (kind IN ('membership','attachment','project','channel')),
               subject_id TEXT NOT NULL,
               revocation_json TEXT NOT NULL,
               revoked_at INTEGER NOT NULL,
               created_at TEXT NOT NULL,
               PRIMARY KEY (org_id, kind, subject_id)
             );
             INSERT INTO relay_org_revocations VALUES ('o1','project','p1','{}',5,'now');",
        )
        .unwrap();
        let insert =
            "INSERT INTO relay_org_revocations VALUES ('o1','orgDevice','d1','{}',6,'now')";
        assert!(conn.execute(insert, []).is_err());
        crate::orgs::ensure_schema(&conn).unwrap();
        crate::orgs::ensure_schema(&conn).unwrap();
        ensure_schema(&conn).unwrap();
        let kept: String = conn
            .query_row(
                "SELECT subject_id FROM relay_org_revocations WHERE kind='project'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, "p1");
        conn.execute(insert, []).unwrap();
        // Foreign keys still hold after the rebuild.
        conn.execute("DELETE FROM relay_orgs WHERE id='o1'", [])
            .unwrap();
        let left: i64 = conn
            .query_row("SELECT COUNT(*) FROM relay_org_revocations", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(left, 0);
    }
}
