//! Project attachments and the device access projects give, on the relay
//! (docs/orgs-and-projects.md#attachments-and-project-access).
//!
//! A device owner attaches a device, or one workspace of it, to a project of
//! one org with an owner-signed record. The relay verifies it against the
//! owner's current account key and the org's roster chain, stores it verbatim,
//! and from then on forwards a project member's requests within the owner's
//! ceiling, their role clamped to it. The device verifies the same records on
//! its own (the relay's `relay.org-state` frame delivers them), so the relay
//! can only withhold, never widen; for a device that is not bound to an
//! account key the relay's answer is the only check, as for shares.
use super::*;
use crate::orgs::{
    self, bad_request, body, caller, fail, internal, not_found, ok, org_error, record, sql, Api,
    Caller, Fail, Project, StateView,
};
use axum::routing::put;
use pockymoe_protocol::org::{
    self as records, AccountKey, Attachment, AttachmentContext, Ceiling, MembershipCertificate,
    OrgError, OwnerApproval, ProjectRole, RevocationKind, Roster, ThreadAccess, WorkspaceAccess,
};

/// What a device reports in its first heartbeat when it verifies project
/// records itself and accepts `relay.org-state`.
pub(crate) const PROJECTS_CAPABILITY: &str = "projects";
/// Live attachments per device, as a device holds at most.
const MAX_DEVICE_ATTACHMENTS: i64 = 64;
/// Owner approvals per attachment, as a device holds at most.
const MAX_APPROVALS: i64 = 1024;
const MAX_LABEL_CHARS: usize = 200;
/// `relay.org-state.request` frames a device may send per minute. Each answer
/// builds one org's state, so a device cannot make the relay do unbounded work;
/// an owner attaching many workspaces at once stays well below it.
const ORG_STATE_REQUESTS_PER_MINUTE: u32 = 30;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    // User and device references cascade or are set to null, never RESTRICT.
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_project_attachments (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          project_id TEXT NOT NULL REFERENCES relay_projects(id) ON DELETE CASCADE,
          device_id TEXT NOT NULL REFERENCES relay_devices(id) ON DELETE CASCADE,
          owner_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          owner_account_key_id TEXT NOT NULL,
          scope TEXT NOT NULL CHECK (scope IN ('device','workspace')),
          workspace_id TEXT,
          workspace_label TEXT,
          thread_access TEXT NOT NULL CHECK (thread_access IN ('read','control')),
          workspace_access TEXT NOT NULL CHECK (workspace_access IN ('none','read','write')),
          can_create_threads INTEGER NOT NULL DEFAULT 0,
          require_approval INTEGER NOT NULL DEFAULT 0,
          record_json TEXT NOT NULL,
          expires_at INTEGER,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL,
          revoked_at TEXT,
          revoked_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          CHECK (scope <> 'workspace' OR workspace_id IS NOT NULL)
        );
        CREATE INDEX IF NOT EXISTS relay_project_attachments_device_idx
          ON relay_project_attachments(device_id, revoked_at);
        CREATE INDEX IF NOT EXISTS relay_project_attachments_project_idx
          ON relay_project_attachments(project_id, revoked_at);
        CREATE TABLE IF NOT EXISTS relay_project_approvals (
          attachment_id TEXT NOT NULL REFERENCES relay_project_attachments(id) ON DELETE CASCADE,
          member_account_key_id TEXT NOT NULL,
          certificate_hash TEXT NOT NULL,
          approval_json TEXT NOT NULL,
          approved_at INTEGER NOT NULL,
          created_at TEXT NOT NULL,
          PRIMARY KEY (attachment_id, certificate_hash)
        );
        CREATE TABLE IF NOT EXISTS relay_device_capabilities (
          device_id TEXT PRIMARY KEY REFERENCES relay_devices(id) ON DELETE CASCADE,
          capabilities TEXT NOT NULL,
          reported_at TEXT NOT NULL
        );
        ",
    )?;
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/relay/projects/{project_id}/attachments",
            get(project_attachments).post(attach),
        )
        .route(
            "/relay/devices/{device_id}/attachments",
            get(device_attachments),
        )
        .route(
            "/relay/attachments/{attachment_id}",
            patch(replace).delete(detach),
        )
        .route("/relay/attachments/{attachment_id}/approvals", put(approve))
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

fn now_ms() -> i64 {
    orgs::now_ms()
}

// ---------------------------------------------------------------------------
// Device capabilities

/// Remember what the device announced in the first heartbeat of a connection.
/// A heartbeat without `capabilities` (an older Supervisor) clears them, so a
/// downgraded device cannot be attached any more.
pub(crate) async fn record_capabilities(state: &AppState, device: &str, value: &Value) {
    let capabilities: Vec<&str> = value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .filter(|item| !item.is_empty() && item.len() <= 64)
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    let conn = state.store.conn.lock().await;
    // A device without a row (the legacy default) simply records nothing.
    let _ = conn.execute(
        "INSERT INTO relay_device_capabilities(device_id,capabilities,reported_at) VALUES (?1,?2,?3)
         ON CONFLICT(device_id) DO UPDATE SET capabilities=excluded.capabilities,reported_at=excluded.reported_at",
        params![device, json!(capabilities).to_string(), now_rfc3339()],
    );
}

pub(crate) fn capabilities(conn: &Connection, device: &str) -> Vec<String> {
    conn.query_row(
        "SELECT capabilities FROM relay_device_capabilities WHERE device_id=?1",
        [device],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|json| serde_json::from_str(&json).ok())
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Stored attachments

/// An attachment row; the signed record is `record_json`, verbatim.
struct Stored {
    id: String,
    org_id: String,
    project_id: String,
    device_id: String,
    owner_user_id: String,
    owner_key: String,
    scope: String,
    workspace_id: Option<String>,
    workspace_label: Option<String>,
    thread_access: String,
    workspace_access: String,
    can_create_threads: bool,
    require_approval: bool,
    record_json: String,
    expires_at: Option<i64>,
    created_at: String,
    updated_at: String,
    revoked_at: Option<String>,
}

const COLUMNS: &str =
    "a.id,a.org_id,a.project_id,a.device_id,a.owner_user_id,a.owner_account_key_id,a.scope,
    a.workspace_id,a.workspace_label,a.thread_access,a.workspace_access,a.can_create_threads,
    a.require_approval,a.record_json,a.expires_at,a.created_at,a.updated_at,a.revoked_at";

fn stored_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    Ok(Stored {
        id: row.get(0)?,
        org_id: row.get(1)?,
        project_id: row.get(2)?,
        device_id: row.get(3)?,
        owner_user_id: row.get(4)?,
        owner_key: row.get(5)?,
        scope: row.get(6)?,
        workspace_id: row.get(7)?,
        workspace_label: row.get(8)?,
        thread_access: row.get(9)?,
        workspace_access: row.get(10)?,
        can_create_threads: row.get(11)?,
        require_approval: row.get(12)?,
        record_json: row.get(13)?,
        expires_at: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        revoked_at: row.get(17)?,
    })
}

fn load(conn: &Connection, id: &str) -> std::result::Result<Option<Stored>, Fail> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM relay_project_attachments a WHERE a.id=?1"),
        [id],
        stored_row,
    )
    .optional()
    .map_err(sql)
}

impl Stored {
    fn expired(&self) -> bool {
        self.expires_at.is_some_and(|at| at <= now_ms())
    }
    fn ceiling(&self) -> Ceiling {
        ceiling(
            &self.thread_access,
            &self.workspace_access,
            self.can_create_threads,
        )
    }
    fn json(&self, with_record: bool) -> Value {
        let mut value = json!({
            "id": self.id,
            "orgId": self.org_id,
            "projectId": self.project_id,
            "deviceId": self.device_id,
            "ownerUserId": self.owner_user_id,
            "scope": self.scope,
            "workspaceId": self.workspace_id,
            "workspaceLabel": self.workspace_label,
            "ceiling": {
                "threadAccess": self.thread_access,
                "workspaceAccess": self.workspace_access,
                "canCreateThreads": self.can_create_threads,
            },
            "requireApproval": self.require_approval,
            "expiresAt": self.expires_at,
            "createdAt": self.created_at,
            "updatedAt": self.updated_at,
            "revokedAt": self.revoked_at,
        });
        if with_record {
            value["record"] = serde_json::from_str(&self.record_json).unwrap_or(Value::Null);
        }
        value
    }
}

pub(crate) fn ceiling(
    thread_access: &str,
    workspace_access: &str,
    can_create_threads: bool,
) -> Ceiling {
    Ceiling {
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
    }
}

fn role_of(value: &str) -> ProjectRole {
    if value == "contributor" {
        ProjectRole::Contributor
    } else {
        ProjectRole::Viewer
    }
}

/// The grant-shaped row a member gets from one attachment, their role clamped
/// to the ceiling (`org::clamp`): a device row covers all workspaces, a
/// workspace row one workspace, so the shared matching and route rules apply
/// unchanged. Built from `owner_access` so it keeps up with new fields.
fn row_access(
    scope: &str,
    workspace_id: Option<String>,
    ceiling: &Ceiling,
    role: ProjectRole,
) -> EffectiveAccess {
    let clamped = records::clamp(role, ceiling);
    let mut access = owner_access();
    access.kind = "shared";
    access.scope = scope.to_string();
    access.thread_id = None;
    access.thread_access = clamped.thread_access.as_str().to_string();
    access.workspace_access = clamped.workspace_access.as_str().to_string();
    access.workspace_id = (scope == "workspace").then_some(workspace_id).flatten();
    access.workspace_scope = Some("all".to_string());
    access.workspace_ids = Vec::new();
    access.can_create_threads = clamped.can_create_threads;
    access
}

// ---------------------------------------------------------------------------
// Signer rules

/// The org's stored rosters, read as needed and kept for one lookup pass. They
/// were verified as a chain when they were accepted, so they are only parsed
/// here.
/// An org's head revision, its fork revision and the other revisions at it.
type OrgHeads = (u64, Option<u64>, Vec<Roster>);

#[derive(Default)]
pub(crate) struct Signers {
    rosters: HashMap<(String, u64), Option<Roster>>,
    /// Per org: the head revision, the fork revision and the other revisions
    /// at it (fork evidence).
    orgs: HashMap<String, Option<OrgHeads>>,
}

fn lists(roster: Option<&Roster>, key: &str) -> bool {
    roster.is_some_and(|r| r.admins.iter().any(|a| a.account_key_id == key))
}

impl Signers {
    fn org(&mut self, conn: &Connection, org: &str) -> Option<OrgHeads> {
        self.orgs
            .entry(org.to_string())
            .or_insert_with(|| {
                let (head, fork): (i64, Option<i64>) = conn
                    .query_row(
                        "SELECT roster_revision,forked_at_revision FROM relay_orgs WHERE id=?1",
                        [org],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .ok()?;
                let forks = fork
                    .map(|at| {
                        conn.prepare(
                            "SELECT roster_json FROM relay_org_roster_forks WHERE org_id=?1 AND revision=?2",
                        )
                        .and_then(|mut stmt| {
                            stmt.query_map(params![org, at], |row| row.get::<_, String>(0))?
                                .collect::<rusqlite::Result<Vec<_>>>()
                        })
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|json| records::parse::<Roster>(json).ok())
                        .collect()
                    })
                    .unwrap_or_default();
                (head > 0).then_some((head as u64, fork.map(|at| at as u64), forks))
            })
            .clone()
    }

    fn roster(&mut self, conn: &Connection, org: &str, revision: u64) -> Option<Roster> {
        self.rosters
            .entry((org.to_string(), revision))
            .or_insert_with(|| {
                conn.query_row(
                    "SELECT roster_json FROM relay_org_rosters WHERE org_id=?1 AND revision=?2",
                    params![org, revision as i64],
                    |row| row.get::<_, String>(0),
                )
                .ok()
                .and_then(|json| records::parse::<Roster>(&json).ok())
            })
            .clone()
    }

    /// Whether a stored certificate grants, by the device's rule
    /// (`verify_membership` with `Admission::Stored`): its signer is an admin of
    /// the revision it names and of the head, so a demoted admin's or an old
    /// key's certificates stop counting until an admin signs them again. While
    /// the org is frozen, the signer must also be an admin of the revision
    /// before the fork and of every revision at it, so nothing only one
    /// branch's admins signed grants. A certificate dated more than five
    /// minutes ahead never counts.
    pub(crate) fn certificate_counts(
        &mut self,
        conn: &Connection,
        c: &MembershipCertificate,
    ) -> bool {
        if c.issued_at > now_ms() + orgs::CLOCK_SKEW_MS {
            // It starts to count then: a cached decision is computed again.
            crate::authz::note_change_at(c.issued_at - orgs::CLOCK_SKEW_MS);
            return false;
        }
        let Some((head, fork, forks)) = self.org(conn, &c.org_id) else {
            return false;
        };
        let key = c.signer_account_key_id.as_str();
        if !lists(
            self.roster(conn, &c.org_id, c.roster_revision).as_ref(),
            key,
        ) || !lists(self.roster(conn, &c.org_id, head).as_ref(), key)
        {
            return false;
        }
        match fork {
            None => true,
            Some(at) => {
                at > 1
                    && lists(self.roster(conn, &c.org_id, at - 1).as_ref(), key)
                    && lists(self.roster(conn, &c.org_id, at).as_ref(), key)
                    && !forks.is_empty()
                    && forks.iter().all(|f| lists(Some(f), key))
            }
        }
    }
}

impl Signers {
    /// Whether `key` is an admin of `revision` and of the head: the rule for a
    /// stored sandbox record's admin signer.
    pub(crate) fn admin_counts(
        &mut self,
        conn: &Connection,
        org: &str,
        revision: u64,
        key: &str,
    ) -> bool {
        let Some((head, _, _)) = self.org(conn, org) else {
            return false;
        };
        lists(self.roster(conn, org, revision).as_ref(), key)
            && lists(self.roster(conn, org, head).as_ref(), key)
    }

    /// Whether a stored channel still opens anything, by the device's rule
    /// (`verify_channel` with `Admission::Stored`): its signer is an admin of
    /// the revision it names and of the head. A frozen org routes nothing.
    pub(crate) fn channel_counts(
        &mut self,
        conn: &Connection,
        c: &pockymoe_protocol::org::ProjectChannel,
    ) -> bool {
        let Some((head, None, _)) = self.org(conn, &c.org_id) else {
            return false;
        };
        let key = c.signer_account_key_id.as_str();
        lists(
            self.roster(conn, &c.org_id, c.roster_revision).as_ref(),
            key,
        ) && lists(self.roster(conn, &c.org_id, head).as_ref(), key)
    }

    /// Whether a stored org-device policy still grants, by the device's rule
    /// (same signer rule as `certificate_counts`).
    pub(crate) fn policy_counts(
        &mut self,
        conn: &Connection,
        p: &pockymoe_protocol::org::OrgDevicePolicyRecord,
    ) -> bool {
        if p.issued_at > now_ms() + orgs::CLOCK_SKEW_MS {
            crate::authz::note_change_at(p.issued_at - orgs::CLOCK_SKEW_MS);
            return false;
        }
        let Some((head, fork, forks)) = self.org(conn, &p.org_id) else {
            return false;
        };
        let key = p.signer_account_key_id.as_str();
        if !lists(
            self.roster(conn, &p.org_id, p.roster_revision).as_ref(),
            key,
        ) || !lists(self.roster(conn, &p.org_id, head).as_ref(), key)
        {
            return false;
        }
        match fork {
            None => true,
            Some(at) => {
                at > 1
                    && lists(self.roster(conn, &p.org_id, at - 1).as_ref(), key)
                    && lists(self.roster(conn, &p.org_id, at).as_ref(), key)
                    && !forks.is_empty()
                    && forks.iter().all(|f| lists(Some(f), key))
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Access rows

/// Where project access comes from, for `/relay/access` and device lists.
#[derive(Clone, Debug)]
pub(crate) struct ProjectRow {
    pub(crate) access: EffectiveAccess,
    pub(crate) attachment_id: String,
    pub(crate) org_id: String,
    pub(crate) org_name: String,
    pub(crate) project_id: String,
    pub(crate) project_name: String,
    pub(crate) device_id: String,
    pub(crate) device_name: String,
    pub(crate) owner_user_id: String,
    pub(crate) owner_username: String,
    pub(crate) workspace_label: Option<String>,
    pub(crate) role: ProjectRole,
    /// False while an attachment with `requireApproval` waits for the owner's
    /// approval of the member's current certificate: such a row gives nothing.
    pub(crate) approved: bool,
}

impl ProjectRow {
    pub(crate) fn via(&self) -> Value {
        json!({
            "orgId": self.org_id,
            "orgName": self.org_name,
            "projectId": self.project_id,
            "projectName": self.project_name,
            "attachmentId": self.attachment_id,
        })
    }
    /// A member still waiting for the owner's approval learns only that: not
    /// which device, whose, or which workspace.
    fn device_json(&self) -> Value {
        if !self.approved {
            return json!({
                "attachmentId": self.attachment_id,
                "role": self.role.as_str(),
                "approvalPending": true,
                "via": self.via(),
            });
        }
        json!({
            "attachmentId": self.attachment_id,
            "deviceId": self.device_id,
            "deviceName": self.device_name,
            "ownerUserId": self.owner_user_id,
            "ownerUsername": self.owner_username,
            "scope": self.access.scope,
            "workspaceId": self.access.workspace_id,
            "workspaceLabel": self.workspace_label,
            "role": self.role.as_str(),
            "threadAccess": self.access.thread_access,
            "workspaceAccess": self.access.workspace_access,
            "canCreateThreads": self.access.can_create_threads,
            "approvalPending": !self.approved,
            "via": self.via(),
        })
    }
}

/// The project rows `user` has on `device` (every device with `None`): one per
/// live attachment of a project they are a live member of. Live means the
/// attachment is neither detached, revoked nor expired, was signed by the
/// owner's current account key on a device they still own, its project is
/// open, its org has a genesis and is neither closed nor disabled by the
/// relay operator, the owner and the user are still in the org, the user's
/// certificate names their current key, its signer still counts
/// (`Signers::certificate_counts`) and no stored revocation ends it. The
/// device owner's own rows are left out: owners have owner access.
pub(crate) fn project_rows(conn: &Connection, user: &str, device: Option<&str>) -> Vec<ProjectRow> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT a.id,a.org_id,o.name,a.project_id,p.name,a.device_id,d.name,a.owner_user_id,ou.username,
                a.scope,a.workspace_id,a.workspace_label,a.thread_access,a.workspace_access,
                a.can_create_threads,a.require_approval,pm.role,pm.certificate_json,sa.sandbox_id,
                a.expires_at
         FROM relay_project_attachments a
         LEFT JOIN relay_org_sandbox_attachments sa ON sa.attachment_id=a.id
         JOIN relay_devices d ON d.id=a.device_id AND d.owner_user_id=a.owner_user_id
         JOIN relay_users ou ON ou.id=a.owner_user_id
         JOIN relay_account_vaults ov ON ov.user_id=a.owner_user_id AND ov.account_key_id=a.owner_account_key_id
         JOIN relay_projects p ON p.id=a.project_id AND p.closed_at IS NULL
         JOIN relay_orgs o ON o.id=a.org_id AND o.closed_at IS NULL AND o.disabled_at IS NULL
           AND o.roster_revision>0
         JOIN relay_org_members om ON om.org_id=a.org_id AND om.user_id=?1 AND om.removed_at IS NULL
         JOIN relay_org_members oom ON oom.org_id=a.org_id AND oom.user_id=a.owner_user_id
           AND oom.removed_at IS NULL
         JOIN relay_project_members pm ON pm.project_id=a.project_id AND pm.user_id=?1
           AND pm.removed_at IS NULL AND pm.certificate_json IS NOT NULL
         JOIN relay_account_vaults mv ON mv.user_id=?1 AND mv.account_key_id=pm.account_key_id
         WHERE (?2 IS NULL OR a.device_id=?2) AND a.owner_user_id<>?1
           AND a.revoked_at IS NULL AND (a.expires_at IS NULL OR a.expires_at>?3)
           AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r WHERE r.org_id=a.org_id AND (
             (r.kind='attachment' AND r.subject_id=a.id)
             OR (r.kind='project' AND r.subject_id=a.project_id)
             OR (r.kind='membership' AND r.subject_id=a.project_id||'/'||pm.account_key_id
                 AND r.revoked_at>pm.certificate_issued_at)))
         ORDER BY CASE a.scope WHEN 'device' THEN 2 ELSE 1 END DESC, a.created_at DESC, a.id",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![user, device, now_ms()], |row| {
        if let Some(expires) = row.get::<_, Option<i64>>(19)? {
            crate::authz::note_change_at(expires);
        }
        Ok((
            [
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
            ],
            row.get::<_, Option<String>>(10)?,
            row.get::<_, Option<String>>(11)?,
            (
                row.get::<_, String>(12)?,
                row.get::<_, String>(13)?,
                row.get::<_, bool>(14)?,
            ),
            row.get::<_, bool>(15)?,
            row.get::<_, String>(16)?,
            row.get::<_, String>(17)?,
            row.get::<_, Option<String>>(18)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut signers = Signers::default();
    rows.flatten()
        .filter(|row| {
            records::parse::<MembershipCertificate>(&row.6)
                .is_ok_and(|c| signers.certificate_counts(conn, &c))
                // An org-managed attachment grants while its sandbox record does.
                && row.7.as_deref().is_none_or(|sandbox| {
                    crate::sandboxes::attachment_counts(conn, &mut signers, sandbox)
                })
        })
        .map(
            |(text, workspace_id, workspace_label, limits, require, role, certificate, _)| {
                let [attachment_id, org_id, org_name, project_id, project_name, device_id, device_name, owner_user_id, owner_username, scope] =
                    text;
                let role = role_of(&role);
                let approved = !require || approved(conn, &attachment_id, &certificate);
                ProjectRow {
                    access: row_access(
                        &scope,
                        workspace_id,
                        &ceiling(&limits.0, &limits.1, limits.2),
                        role,
                    ),
                    attachment_id,
                    org_id,
                    org_name,
                    project_id,
                    project_name,
                    device_id,
                    device_name,
                    owner_user_id,
                    owner_username,
                    workspace_label,
                    role,
                    approved,
                }
            },
        )
        .collect()
}

/// A member on an attachment with `requireApproval: true`, for the device
/// owner's Site Inbox (both pending approvals and already-approved history).
pub(crate) struct OwnerApprovalCandidate {
    pub(crate) attachment_id: String,
    pub(crate) org_id: String,
    pub(crate) org_name: String,
    pub(crate) project_id: String,
    pub(crate) project_name: String,
    pub(crate) device_id: String,
    pub(crate) device_name: String,
    pub(crate) scope: String,
    pub(crate) workspace_id: Option<String>,
    pub(crate) workspace_label: Option<String>,
    pub(crate) member_user_id: String,
    pub(crate) member_username: String,
    pub(crate) role: String,
    pub(crate) thread_access: String,
    pub(crate) workspace_access: String,
    pub(crate) can_create_threads: bool,
    pub(crate) added_at: String,
    pub(crate) approved_at: Option<String>,
    pub(crate) certificate_hash: String,
    pub(crate) certificate: Value,
}

/// Live members on `owner_user_id`'s attachments with `requireApproval: true`.
/// Uses the exact same liveness, key, revocation and signer checks as
/// `project_rows`.
pub(crate) fn owner_approval_candidates(
    conn: &Connection,
    owner_user_id: &str,
) -> Vec<OwnerApprovalCandidate> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT a.id,a.org_id,o.name,a.project_id,p.name,a.device_id,d.name,
                a.scope,a.workspace_id,a.workspace_label,a.thread_access,a.workspace_access,
                a.can_create_threads,pm.user_id,mu.username,pm.role,pm.added_at,pm.certificate_json,
                sa.sandbox_id
         FROM relay_project_attachments a
         LEFT JOIN relay_org_sandbox_attachments sa ON sa.attachment_id=a.id
         JOIN relay_devices d ON d.id=a.device_id AND d.owner_user_id=a.owner_user_id
         JOIN relay_account_vaults ov ON ov.user_id=a.owner_user_id AND ov.account_key_id=a.owner_account_key_id
         JOIN relay_projects p ON p.id=a.project_id AND p.closed_at IS NULL
         JOIN relay_orgs o ON o.id=a.org_id AND o.closed_at IS NULL AND o.disabled_at IS NULL
           AND o.roster_revision>0
         JOIN relay_org_members oom ON oom.org_id=a.org_id AND oom.user_id=a.owner_user_id
           AND oom.removed_at IS NULL
         JOIN relay_project_members pm ON pm.project_id=a.project_id
           AND pm.user_id<>a.owner_user_id AND pm.removed_at IS NULL AND pm.certificate_json IS NOT NULL
         JOIN relay_users mu ON mu.id=pm.user_id AND mu.enabled=1
         JOIN relay_org_members om ON om.org_id=a.org_id AND om.user_id=pm.user_id AND om.removed_at IS NULL
         JOIN relay_account_vaults mv ON mv.user_id=pm.user_id AND mv.account_key_id=pm.account_key_id
         WHERE a.owner_user_id=?1 AND a.require_approval=1
           AND a.revoked_at IS NULL AND (a.expires_at IS NULL OR a.expires_at>?2)
           AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r WHERE r.org_id=a.org_id AND (
             (r.kind='attachment' AND r.subject_id=a.id)
             OR (r.kind='project' AND r.subject_id=a.project_id)
             OR (r.kind='membership' AND r.subject_id=a.project_id||'/'||pm.account_key_id
                 AND r.revoked_at>pm.certificate_issued_at)))
         ORDER BY pm.added_at DESC, a.id, pm.user_id",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map(params![owner_user_id, now_ms()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, bool>(12)?,
            row.get::<_, String>(13)?,
            row.get::<_, String>(14)?,
            row.get::<_, String>(15)?,
            row.get::<_, String>(16)?,
            row.get::<_, String>(17)?,
            row.get::<_, Option<String>>(18)?,
        ))
    }) else {
        return Vec::new();
    };
    let mut signers = Signers::default();
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (
            attachment_id,
            org_id,
            org_name,
            project_id,
            project_name,
            device_id,
            device_name,
            scope,
            workspace_id,
            workspace_label,
            ceil_thread,
            ceil_ws,
            ceil_create,
            member_user_id,
            member_username,
            role,
            added_at,
            cert_json,
            sandbox_id,
        ) = row;
        if let Some(sandbox) = sandbox_id.as_deref() {
            if !crate::sandboxes::attachment_counts(conn, &mut signers, sandbox) {
                continue;
            }
        }
        let Ok(cert) = records::parse::<MembershipCertificate>(&cert_json) else {
            continue;
        };
        if !signers.certificate_counts(conn, &cert) {
            continue;
        }
        let hash = records::membership_hash(&cert);
        let approved_at: Option<String> = conn
            .query_row(
                "SELECT created_at FROM relay_project_approvals
                 WHERE attachment_id=?1 AND certificate_hash=?2 AND member_account_key_id=?3",
                params![attachment_id, hash, cert.member.account_key_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let ceil = ceiling(&ceil_thread, &ceil_ws, ceil_create);
        let clamped = records::clamp(role_of(&role), &ceil);
        out.push(OwnerApprovalCandidate {
            attachment_id,
            org_id,
            org_name,
            project_id,
            project_name,
            device_id,
            device_name,
            scope,
            workspace_id,
            workspace_label,
            member_user_id,
            member_username,
            role,
            thread_access: clamped.thread_access.as_str().to_string(),
            workspace_access: clamped.workspace_access.as_str().to_string(),
            can_create_threads: clamped.can_create_threads,
            added_at,
            approved_at,
            certificate_hash: hash,
            certificate: serde_json::from_str(&cert_json).unwrap_or(Value::Null),
        });
    }
    out
}

/// The owner approved exactly this certificate for this attachment. The
/// approval's signature was verified when it was stored.
pub(crate) fn approved(conn: &Connection, attachment: &str, certificate_json: &str) -> bool {
    let Ok(certificate) = records::parse::<MembershipCertificate>(certificate_json) else {
        return false;
    };
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_project_approvals WHERE attachment_id=?1 AND certificate_hash=?2
           AND member_account_key_id=?3)",
        params![
            attachment,
            records::membership_hash(&certificate),
            certificate.member.account_key_id
        ],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

/// Any live, approved project row on the device: browser registration and
/// revocation or org-state pushes name no thread or workspace (the device
/// verifies them itself), like `registration_access` for shares and grants.
pub(crate) fn registration_row(
    conn: &Connection,
    user: &str,
    device: &str,
) -> Option<EffectiveAccess> {
    project_rows(conn, user, Some(device))
        .into_iter()
        .find(|row| row.approved)
        .map(|row| row.access)
}

/// Whether `user` is an admin of an org the device is attached to, for the
/// self-verifying `PUT /api/transport/org-state` only: admins deliver
/// revocations and new certificates even when they are no project member. The
/// row this answers gives no route by itself.
pub(crate) fn org_state_pusher(
    conn: &Connection,
    user: &str,
    device: &str,
) -> Option<EffectiveAccess> {
    let admin: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_project_attachments a
               JOIN relay_org_members m ON m.org_id=a.org_id AND m.user_id=?1 AND m.removed_at IS NULL AND m.role='admin'
               JOIN relay_orgs o ON o.id=a.org_id AND o.disabled_at IS NULL
               WHERE a.device_id=?2 AND a.revoked_at IS NULL)",
            params![user, device],
            |row| row.get(0),
        )
        .unwrap_or(false)
        || crate::org_devices::org_state_pusher(conn, user, device);
    admin.then(|| {
        let mut access = owner_access();
        access.kind = "shared";
        access.scope = "thread".to_string();
        access.thread_access = "read".to_string();
        access.workspace_access = "none".to_string();
        access.can_create_threads = false;
        access
    })
}

/// The projects of an org the user's devices are attached to (live
/// attachments), for the org state an attached device owner may read.
pub(crate) fn owner_projects(
    conn: &Connection,
    org: &str,
    user: &str,
) -> std::result::Result<Vec<String>, Fail> {
    conn.prepare(
        "SELECT DISTINCT a.project_id FROM relay_project_attachments a
         JOIN relay_devices d ON d.id=a.device_id AND d.owner_user_id=a.owner_user_id
         WHERE a.org_id=?1 AND a.owner_user_id=?2 AND a.revoked_at IS NULL ORDER BY 1",
    )
    .and_then(|mut stmt| {
        stmt.query_map(params![org, user], |row| row.get(0))?
            .collect()
    })
    .map_err(sql)
}

/// The user's live attachments in an org, for an owner who left it.
pub(crate) fn owner_attachments(
    conn: &Connection,
    org: &str,
    user: &str,
) -> std::result::Result<Vec<Value>, Fail> {
    let rows: Vec<Stored> = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM relay_project_attachments a
             WHERE a.org_id=?1 AND a.owner_user_id=?2 AND a.revoked_at IS NULL ORDER BY a.created_at"
        ))
        .and_then(|mut stmt| stmt.query_map(params![org, user], stored_row)?.collect())
        .map_err(sql)?;
    Ok(rows.iter().map(|stored| stored.json(false)).collect())
}

/// Devices reached through projects, for the device switcher: listed under
/// their project (`via`), not as "shared with me".
pub(crate) fn project_devices(conn: &Connection, user: &str) -> Vec<Value> {
    project_rows(conn, user, None)
        .iter()
        .map(ProjectRow::device_json)
        .collect()
}

// ---------------------------------------------------------------------------
// Org state for devices

/// Orgs whose records go to the device: those it has an attachment of that
/// the owner did not detach (an admin's attachment revocation still has to
/// reach it).
fn device_orgs(conn: &Connection, device: &str) -> std::result::Result<Vec<String>, Fail> {
    conn.prepare(
        "SELECT DISTINCT org_id FROM relay_project_attachments
         WHERE device_id=?1 AND (revoked_at IS NULL OR revoked_by_user_id IS NULL OR revoked_by_user_id<>owner_user_id)
         ORDER BY 1",
    )
    .and_then(|mut stmt| stmt.query_map([device], |row| row.get::<_, String>(0))?.collect())
    .map_err(sql)
    .map(|mut orgs: Vec<String>| {
        // A provisioner, sandbox, or org-level device gets its org without a project attachment.
        for org in crate::sandboxes::device_orgs(conn, device)
            .into_iter()
            .chain(crate::org_devices::device_orgs(conn, device))
        {
            if !orgs.contains(&org) {
                orgs.push(org);
            }
        }
        orgs.sort();
        orgs
    })
}

fn org_devices(conn: &Connection, org: &str) -> Vec<String> {
    let mut devices: Vec<String> = conn
        .prepare(
            "SELECT DISTINCT device_id FROM relay_project_attachments
             WHERE org_id=?1 AND (revoked_at IS NULL OR revoked_by_user_id IS NULL OR revoked_by_user_id<>owner_user_id)",
        )
        .and_then(|mut stmt| stmt.query_map([org], |row| row.get(0))?.collect())
        .unwrap_or_default();
    for device in crate::sandboxes::org_devices(conn, org)
        .into_iter()
        .chain(crate::org_devices::org_device_ids(conn, org))
    {
        if !devices.contains(&device) {
            devices.push(device);
        }
    }
    devices
}

/// `{"type": "relay.org-state", "orgs": [state, …]}` for the device: per org,
/// the `GET /relay/orgs/{orgId}/state` object with every certificate of the
/// projects it is attached to and the owner approvals of its attachments.
/// `None` when the device has nothing to receive.
pub(crate) fn device_frame(
    conn: &Connection,
    device: &str,
) -> std::result::Result<Option<String>, Fail> {
    org_frame(conn, device, None)
}

/// [`device_frame`], limited to one org when `only` names it.
fn org_frame(
    conn: &Connection,
    device: &str,
    only: Option<&str>,
) -> std::result::Result<Option<String>, Fail> {
    let mut states = Vec::new();
    for org_id in device_orgs(conn, device)? {
        if only.is_some_and(|only| only != org_id) {
            continue;
        }
        let Some(org) = orgs::load_org(conn, &org_id) else {
            continue;
        };
        if org.revision == 0 {
            continue;
        }
        let mut projects: Vec<String> = conn
            .prepare(
                "SELECT DISTINCT project_id FROM relay_project_attachments
                 WHERE device_id=?1 AND org_id=?2 AND revoked_at IS NULL ORDER BY 1",
            )
            .and_then(|mut stmt| {
                stmt.query_map(params![device, org.id], |row| row.get(0))?
                    .collect()
            })
            .map_err(sql)?;
        let has_org_device = crate::org_devices::has_live_in_org(conn, device, &org.id);
        let channel_projects = projects.clone();
        for pid in crate::org_devices::policy_projects(conn, device, &org.id) {
            if !projects.contains(&pid) {
                projects.push(pid);
            }
        }
        // An owner no longer in the org: the device still gets the rosters and
        // revocations it needs to process a detach, but no certificates or
        // approvals.
        let owner_in_org: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM relay_devices d JOIN relay_org_members m
                   ON m.org_id=?2 AND m.user_id=d.owner_user_id AND m.removed_at IS NULL WHERE d.id=?1)",
                params![device, org.id],
                |row| row.get(0),
            )
            .map_err(sql)?;
        // A sender in a project a channel links to this device's is checked
        // against its membership revocations too (project messaging).
        let mut revocation_projects = projects.clone();
        revocation_projects.extend(crate::project_peer::linked_projects(
            conn,
            &org.id,
            &channel_projects,
        ));
        let view = StateView {
            revocation_projects,
            channel_projects,
            projects: if owner_in_org { projects } else { Vec::new() },
            device: owner_in_org.then_some(device),
            sandboxes: crate::sandboxes::device_scope(conn, device, &org.id),
            org_device_members: owner_in_org && has_org_device,
            ..Default::default()
        };
        states.push(orgs::state_value(conn, &org, &view)?);
    }
    Ok(
        (!states.is_empty())
            .then(|| json!({"type": "relay.org-state", "orgs": states}).to_string()),
    )
}

/// `{"type": "relay.org-state.request", "orgId"}`: a device that has just
/// installed or replaced an attachment asks for that org's state, since the
/// relay cannot know when the owner's browser installs the record there. The
/// answer is the `relay.org-state` frame for that org alone, or `None` when the
/// device has no live attachment in the org, or asked more often than
/// [`ORG_STATE_REQUESTS_PER_MINUTE`].
pub(crate) async fn org_state_request(
    state: &AppState,
    device: &str,
    message: &Value,
) -> Option<String> {
    let org = message.get("orgId").and_then(Value::as_str)?;
    if !state.admission.allow(
        format!("org-state-request:{device}"),
        ORG_STATE_REQUESTS_PER_MINUTE,
        60,
    ) {
        tracing::info!(%device, "Org state request over the limit");
        return None;
    }
    let conn = state.store.conn.lock().await;
    let live = live_attachment_in(&conn, device, org)
        .inspect_err(|_| tracing::warn!(%device, "Org state request could not be checked"))
        .ok()?;
    if !live
        && !crate::org_devices::has_live_in_org(&conn, device, org)
        && crate::sandboxes::device_scope(&conn, device, org) == crate::sandboxes::Scope::None
    {
        return None;
    }
    org_frame(&conn, device, Some(org))
        .inspect_err(|_| tracing::warn!(%device, "Org state for a device could not be built"))
        .ok()
        .flatten()
}

/// Whether the device has a live attachment (not detached or expired, its
/// project and org open and enabled) in the org.
fn live_attachment_in(
    conn: &Connection,
    device: &str,
    org: &str,
) -> std::result::Result<bool, Fail> {
    let ids: Vec<String> = conn
        .prepare(
            "SELECT id FROM relay_project_attachments
             WHERE device_id=?1 AND org_id=?2 AND revoked_at IS NULL LIMIT 64",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![device, org], |row| row.get(0))?
                .collect()
        })
        .map_err(sql)?;
    for id in ids {
        if let Some(stored) = load(conn, &id)? {
            if status(conn, &stored) == "live" {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Push the org state to every connected device attached to the org, after
/// the change that calls this has committed. It runs on its own task: the
/// caller still holds the database lock.
pub(crate) fn schedule_org_push(state: &Arc<AppState>, org: &str) {
    let state = state.clone();
    let org = org.to_string();
    tokio::spawn(async move {
        let (devices, retired) = {
            let conn = state.store.conn.lock().await;
            // A provisioner whose owner stopped being an admin is retired
            // before the push, so it is no longer sent the org.
            let retired = crate::sandboxes::retire_stale(&conn, &state.store.session_secret, &org);
            (org_devices(&conn, &org), retired)
        };
        if let Some((former, rotated)) = retired {
            crate::sandboxes::after_retired(&state, &org, former, rotated);
        }
        push(&state, devices).await;
    });
}

pub(crate) fn schedule_device_push(state: &Arc<AppState>, device: &str) {
    let state = state.clone();
    let device = device.to_string();
    tokio::spawn(async move { push(&state, vec![device]).await });
}

async fn push(state: &AppState, devices: Vec<String>) {
    if devices.is_empty() {
        return;
    }
    // The database lock and the socket map are never held together.
    let frames: Vec<(String, String)> = {
        let conn = state.store.conn.lock().await;
        devices
            .into_iter()
            .filter_map(|device| match device_frame(&conn, &device) {
                Ok(Some(frame)) => Some((device, frame)),
                Ok(None) => None,
                Err(_) => {
                    tracing::warn!(%device, "Org state for a device could not be built");
                    None
                }
            })
            .collect()
    };
    let senders: Vec<_> = {
        let sockets = state.sockets.read().await;
        frames
            .into_iter()
            .filter_map(|(device, frame)| sockets.get(&device).map(|s| (s.tx.clone(), frame)))
            .collect()
    };
    for (tx, frame) in senders {
        let _ = tokio::time::timeout(Duration::from_secs(10), tx.send(frame)).await;
    }
}

// ---------------------------------------------------------------------------
// Notifying device owners

/// Tell the owners of devices attached to the project that an admin let
/// someone in (or raised them to contributor), including an admin adding
/// themselves: a push and an entry in the account's notifications, through
/// the relay's existing outbox (`relay_push_events`). The actor and the added
/// person are not told about their own devices.
pub(crate) fn notify_member_added(
    conn: &Connection,
    project: &Project,
    actor: &str,
    member: &str,
    role: ProjectRole,
    issued_at: i64,
) -> rusqlite::Result<()> {
    let now = now_ms();
    let rows: Vec<(String, String, String, bool)> = conn
        .prepare(
            "SELECT a.owner_user_id,a.device_id,d.name,a.require_approval FROM relay_project_attachments a
             JOIN relay_devices d ON d.id=a.device_id AND d.owner_user_id=a.owner_user_id
             JOIN relay_org_members m ON m.org_id=a.org_id AND m.user_id=a.owner_user_id AND m.removed_at IS NULL
             WHERE a.project_id=?1 AND a.revoked_at IS NULL AND (a.expires_at IS NULL OR a.expires_at>?2)
               AND a.owner_user_id<>?3 AND a.owner_user_id<>?4
             ORDER BY a.owner_user_id, d.name, a.device_id",
        )?
        .query_map(params![project.id, now, actor, member], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if rows.is_empty() {
        return Ok(());
    }
    let username = |id: &str| -> String {
        conn.query_row("SELECT username FROM relay_users WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .unwrap_or_else(|_| "someone".to_string())
    };
    let (actor_name, member_name) = (username(actor), username(member));
    let mut owners: Vec<(String, String, Vec<String>, bool)> = Vec::new();
    for (owner, device, name, require) in rows {
        match owners.last_mut() {
            Some(last) if last.0 == owner => {
                if !last.2.contains(&name) {
                    last.2.push(name);
                }
                last.3 |= require;
            }
            _ => owners.push((owner, device, vec![name], require)),
        }
    }
    for (owner, device, names, require) in owners {
        let who = if actor == member {
            format!("{actor_name} (admin) joined project {}", project.name)
        } else {
            format!(
                "{actor_name} added {member_name} to project {}",
                project.name
            )
        };
        let mut text = format!(
            "{who} as a {}. The project can use {}.",
            role.as_str(),
            names.join(", ")
        );
        if require {
            text.push_str(" New members need your approval first.");
        }
        let id = format!(
            "{device}:project-member:{}:{member}:{issued_at}",
            project.id
        );
        let payload = json!({
            "title": "Pockymoe",
            "body": text,
            "url": format!("/desktop/projects/{}", project.id),
            "tag": id,
            "kind": "projectMember",
            "deviceId": device,
            "userId": owner,
            "orgId": project.org.id,
            "projectId": project.id,
            "memberUserId": member,
            "actorUserId": actor,
            "role": role.as_str(),
            "approvalRequired": require,
            // For the Web to word the entry in the reader's language.
            "projectName": project.name,
            "actorUsername": actor_name,
            "memberUsername": member_name,
            "deviceNames": names,
            "occurredAt": now,
        });
        if conn.execute(
            "INSERT OR IGNORE INTO relay_push_events VALUES (?1,?2,?3,?4,?5)",
            params![id, device, owner, payload.to_string(), now],
        )? > 0
        {
            conn.execute(
                "INSERT INTO relay_push_deliveries(event_id,subscription_id)
                 SELECT ?1,p.id FROM relay_push_subscriptions p
                 JOIN relay_auth_sessions s ON s.token_hash=p.session_hash
                 JOIN relay_users u ON u.id=p.user_id
                 WHERE p.user_id=?2 AND s.expires_at>?3 AND u.enabled=1",
                params![id, owner, now],
            )?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Routes

fn owned_device(
    conn: &Connection,
    caller: &Caller,
    device: &str,
) -> std::result::Result<String, Fail> {
    if !crate::owns_device(conn, device, &caller.user.id) {
        return Err(not_found("Device"));
    }
    conn.query_row(
        "SELECT name FROM relay_devices WHERE id=?1",
        [device],
        |row| row.get(0),
    )
    .optional()
    .map_err(sql)?
    .ok_or_else(|| not_found("Device"))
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

/// The org of the device's other live attachments or org-level device records:
/// one device serves at most one org, whatever the scope, since workspaces on
/// one device are not a boundary. Detached, revoked, expired records and those
/// of closed projects or orgs give way.
pub(crate) fn device_org_for_any(
    conn: &Connection,
    device: &str,
    except: &str,
) -> std::result::Result<Option<String>, Fail> {
    device_org(conn, device, except)
}

fn device_org(
    conn: &Connection,
    device: &str,
    except: &str,
) -> std::result::Result<Option<String>, Fail> {
    // A sandbox belongs to its org, with or without projects.
    let sandbox: Option<String> = conn
        .query_row(
            "SELECT org_id FROM relay_org_sandboxes WHERE device_id=?1 AND deleted_at IS NULL",
            [device],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    if sandbox.is_some() {
        return Ok(sandbox);
    }
    let project_org: Option<String> = conn
        .query_row(
            "SELECT a.org_id FROM relay_project_attachments a
             JOIN relay_projects p ON p.id=a.project_id AND p.closed_at IS NULL
             JOIN relay_orgs o ON o.id=a.org_id AND o.closed_at IS NULL
             WHERE a.device_id=?1 AND a.id<>?2 AND a.revoked_at IS NULL
               AND (a.expires_at IS NULL OR a.expires_at>?3)
             ORDER BY a.created_at LIMIT 1",
            params![device, except, now_ms()],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    if project_org.is_some() {
        return Ok(project_org);
    }
    crate::org_devices::device_org(conn, device, except)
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttachInput {
    attachment: Value,
    workspace_label: Option<String>,
}

/// Verify an owner-signed attachment record for `project` against the
/// caller's current key, the org's chain, this device and the one-org rule.
fn verify(
    conn: &Connection,
    caller: &Caller,
    project: &Project,
    attachment: &Attachment,
) -> std::result::Result<(), Fail> {
    if attachment.org_id != project.org.id || attachment.project_id != project.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    owned_device(conn, caller, &attachment.device_id)?;
    // A sandbox is in projects only through its record (org-managed).
    if crate::sandboxes::is_sandbox_device(conn, &attachment.device_id) {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_device",
            "A sandbox joins projects through its record, which an admin signs",
        ));
    }
    let owner = owner_key(conn, caller)?;
    let chain = orgs::chain(conn, &project.org)?;
    let other = device_org(conn, &attachment.device_id, &attachment.attachment_id)?;
    let context = AttachmentContext {
        owner: &owner,
        device_id: &attachment.device_id,
        device_org: other.as_deref(),
        now: now_ms(),
    };
    records::verify_attachment(&chain, attachment, &context).map_err(|error| match error {
        OrgError::OtherOrg => fail(
            StatusCode::CONFLICT,
            "device_in_other_org",
            "This device is already in a project of another organization",
        ),
        error => org_error(error),
    })?;
    if attachment.created_at > now_ms() + orgs::CLOCK_SKEW_MS {
        return Err(org_error(OrgError::InvalidField("createdAt")));
    }
    let duplicate: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_project_attachments WHERE device_id=?1 AND project_id=?2
               AND id<>?3 AND scope=?4 AND COALESCE(workspace_id,'')=COALESCE(?5,'')
               AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?6))",
            params![
                attachment.device_id,
                project.id,
                attachment.attachment_id,
                attachment.scope.as_str(),
                attachment.workspace_id,
                now_ms()
            ],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if duplicate {
        return Err(fail(
            StatusCode::CONFLICT,
            "already_attached",
            "This device or workspace is already attached to the project",
        ));
    }
    Ok(())
}

/// The new record gives no member more than the old one: same org, project,
/// scope and workspace, and a ceiling no higher in any field (the device's rule).
fn narrows(old: &Attachment, new: &Attachment) -> bool {
    old.org_id == new.org_id
        && old.project_id == new.project_id
        && old.scope == new.scope
        && old.workspace_id == new.workspace_id
        && new.ceiling.thread_access <= old.ceiling.thread_access
        && new.ceiling.workspace_access <= old.ceiling.workspace_access
        && (old.ceiling.can_create_threads || !new.ceiling.can_create_threads)
}

/// The body of the device's `PUT /api/transport/project-attachments/{id}`:
/// the record, the org's roster chain and the org's revocations the device
/// should hold: those of the attached project and those naming no member.
fn device_install(
    conn: &Connection,
    project: &Project,
    record_json: &str,
) -> std::result::Result<Value, Fail> {
    // The attached project's membership revocations and those naming no
    // member, as `device_frame` sends: not other projects' member keys.
    let view = StateView {
        revocation_projects: vec![project.id.clone()],
        ..Default::default()
    };
    let org = &project.org;
    let state = orgs::state_value(conn, org, &view)?;
    Ok(json!({
        "attachment": serde_json::from_str::<Value>(record_json).map_err(internal)?,
        "rosters": state["rosters"],
        "revocations": state["revocations"],
    }))
}

fn writable_project(project: &Project) -> std::result::Result<(), Fail> {
    project.org.writable()?;
    if project.closed {
        return Err(fail(
            StatusCode::CONFLICT,
            "project_closed",
            "This project is closed",
        ));
    }
    Ok(())
}

fn audit_detail(attachment: &Attachment) -> Value {
    json!({
        "projectId": attachment.project_id,
        "deviceId": attachment.device_id,
        "scope": attachment.scope.as_str(),
        "threadAccess": attachment.ceiling.thread_access.as_str(),
        "workspaceAccess": attachment.ceiling.workspace_access.as_str(),
        "canCreateThreads": attachment.ceiling.can_create_threads,
        "requireApproval": attachment.require_approval,
    })
}

/// `POST /relay/projects/{projectId}/attachments {attachment, workspaceLabel?}`:
/// the device owner, a member of the project's org, attaches a device or one
/// workspace with their signed record. The device must have reported the
/// `projects` capability: an older Supervisor cannot verify project records,
/// so it has to be updated first. The owner's browser installs the same
/// record on the device with an owner-signed
/// `PUT /api/transport/project-attachments/{attachmentId}`.
async fn attach(
    Path(project_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: AttachInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (project, _) = orgs::member_project(&conn, &caller, &project_id)?;
    writable_project(&project)?;
    let (attachment, json) = record::<Attachment>(&input.attachment)?;
    let workspace_label = label(input.workspace_label.as_deref())?;
    verify(&conn, &caller, &project, &attachment)?;
    if !capabilities(&conn, &attachment.device_id)
        .iter()
        .any(|c| c == PROJECTS_CAPABILITY)
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "device_update_required",
            "Update this device to use it in a project",
        ));
    }
    if load(&conn, &attachment.attachment_id)?.is_some() {
        return Err(fail(
            StatusCode::CONFLICT,
            "attachment_exists",
            "An attachment with this ID exists; a new attachment needs a new ID",
        ));
    }
    let live: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_project_attachments WHERE device_id=?1 AND revoked_at IS NULL",
            [&attachment.device_id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if live >= MAX_DEVICE_ATTACHMENTS {
        return Err(fail(
            StatusCode::CONFLICT,
            "attachment_limit",
            "This device has the most attachments it can hold",
        ));
    }
    let now = now_rfc3339();
    let tx = conn.unchecked_transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO relay_project_attachments(id,org_id,project_id,device_id,owner_user_id,owner_account_key_id,
           scope,workspace_id,workspace_label,thread_access,workspace_access,can_create_threads,require_approval,
           record_json,expires_at,created_at,updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?16)",
        params![
            attachment.attachment_id,
            project.org.id,
            project.id,
            attachment.device_id,
            caller.user.id,
            attachment.owner_account_key_id,
            attachment.scope.as_str(),
            attachment.workspace_id,
            workspace_label,
            attachment.ceiling.thread_access.as_str(),
            attachment.ceiling.workspace_access.as_str(),
            attachment.ceiling.can_create_threads,
            attachment.require_approval,
            json,
            attachment.expires_at,
            now
        ],
    )
    .map_err(sql)?;
    orgs::audit(
        &tx,
        &project.org.id,
        Some(&caller.user.id),
        "attachment.created",
        Some(&attachment.attachment_id),
        audit_detail(&attachment),
    );
    tx.commit().map_err(sql)?;
    // No push here: the device does not hold the attachment until the owner's
    // browser installs it, after this answer, so it would refuse the org
    // (`org_unknown`). The device asks with `relay.org-state.request` once
    // the install succeeded.
    let stored = load(&conn, &attachment.attachment_id)?.ok_or_else(|| internal("lost"))?;
    let mut value = stored.json(true);
    value["deviceInstall"] = device_install(&conn, &project, &stored.record_json)?;
    Ok((StatusCode::CREATED, Json(value)).into_response())
}

/// The live attachment the caller owns, on a device they still own.
fn owned_attachment(
    conn: &Connection,
    caller: &Caller,
    id: &str,
) -> std::result::Result<Stored, Fail> {
    let stored = load(conn, id)?
        .filter(|s| s.owner_user_id == caller.user.id)
        .ok_or_else(|| not_found("Attachment"))?;
    owned_device(conn, caller, &stored.device_id)?;
    if stored.revoked_at.is_some() {
        return Err(fail(
            StatusCode::CONFLICT,
            "attachment_revoked",
            "This attachment was detached; attach again with a new ID",
        ));
    }
    Ok(stored)
}

/// `PATCH /relay/attachments/{id} {attachment, workspaceLabel?}`: the owner
/// replaces the record (another ceiling, scope or approval setting) under the
/// same ID, device, org and project, as the device does for the same ID.
async fn replace(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: AttachInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let stored = owned_attachment(&conn, &caller, &id)?;
    if crate::sandboxes::attachment_sandbox(&conn, &stored.id).is_some() {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_attachment",
            "This attachment comes from the sandbox's record; an admin changes it",
        ));
    }
    let project =
        orgs::load_project(&conn, &stored.project_id).ok_or_else(|| not_found("Project"))?;
    writable_project(&project)?;
    let (attachment, json) = record::<Attachment>(&input.attachment)?;
    if attachment.attachment_id != stored.id || attachment.device_id != stored.device_id {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "attachment_mismatch",
            "The record must keep this attachment's ID, device, org and project",
        ));
    }
    let workspace_label = match input.workspace_label.as_deref() {
        Some(text) => label(Some(text))?,
        None => stored.workspace_label.clone(),
    };
    verify(&conn, &caller, &project, &attachment)?;
    let tx = conn.unchecked_transaction().map_err(sql)?;
    // Approvals name the attachment, not its key or ceiling: like the device,
    // a record under another owner key or one that widens anything needs the
    // members approved again.
    let keeps_approvals = records::parse::<Attachment>(&stored.record_json).is_ok_and(|old| {
        old.owner_account_key_id == attachment.owner_account_key_id && narrows(&old, &attachment)
    });
    if !keeps_approvals {
        tx.execute(
            "DELETE FROM relay_project_approvals WHERE attachment_id=?1",
            [&stored.id],
        )
        .map_err(sql)?;
    }
    tx.execute(
        "UPDATE relay_project_attachments SET owner_account_key_id=?2,scope=?3,workspace_id=?4,workspace_label=?5,
           thread_access=?6,workspace_access=?7,can_create_threads=?8,require_approval=?9,record_json=?10,
           expires_at=?11,updated_at=?12 WHERE id=?1",
        params![
            stored.id,
            attachment.owner_account_key_id,
            attachment.scope.as_str(),
            attachment.workspace_id,
            workspace_label,
            attachment.ceiling.thread_access.as_str(),
            attachment.ceiling.workspace_access.as_str(),
            attachment.ceiling.can_create_threads,
            attachment.require_approval,
            json,
            attachment.expires_at,
            now_rfc3339()
        ],
    )
    .map_err(sql)?;
    orgs::audit(
        &tx,
        &project.org.id,
        Some(&caller.user.id),
        "attachment.changed",
        Some(&stored.id),
        audit_detail(&attachment),
    );
    tx.commit().map_err(sql)?;
    schedule_device_push(&state, &stored.device_id);
    let stored = load(&conn, &stored.id)?.ok_or_else(|| internal("lost"))?;
    let mut value = stored.json(true);
    value["deviceInstall"] = device_install(&conn, &project, &stored.record_json)?;
    ok(value)
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DetachInput {
    revocation: Option<Value>,
}

/// `DELETE /relay/attachments/{id}`: the owner detaches (no body), or an org
/// admin does with `{revocation}`, their signed `attachment` revocation, which
/// devices honour too. Either way the relay stops forwarding at once. The
/// owner's browser also removes the record from the device with an
/// owner-signed `DELETE /api/transport/project-attachments/{id}`.
async fn detach(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: DetachInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let stored = load(&conn, &id)?.ok_or_else(|| not_found("Attachment"))?;
    // The raw owner of a sandbox's device (its assignee) detaches only while
    // the relay still lets them use it (`owns_device`).
    let owner = stored.owner_user_id == caller.user.id
        && crate::owns_device(&conn, &stored.device_id, &caller.user.id);
    let admin = orgs::membership(&conn, &stored.org_id, &caller.user.id)
        .is_some_and(|m| !m.removed && m.role == "admin");
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let by_admin = match (&input.revocation, owner, admin) {
        (None, true, _) => false,
        (Some(value), _, true) => {
            let org = orgs::load_org(&tx, &stored.org_id).ok_or_else(|| not_found("Attachment"))?;
            let chain = orgs::chain(&tx, &org)?;
            let (revocation, json) = orgs::verified_revocation(&chain, &caller, value)?;
            if revocation.kind != RevocationKind::Attachment || revocation.subject_id != stored.id {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    "revocation_mismatch",
                    "The revocation must detach this attachment",
                ));
            }
            orgs::store_revocation(&tx, &revocation, &json)?;
            true
        }
        (None, false, true) => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "revocation_required",
                "Sign an attachment revocation to detach someone else's device",
            ))
        }
        _ => return Err(not_found("Attachment")),
    };
    tx.execute(
        "UPDATE relay_project_attachments SET revoked_at=COALESCE(revoked_at,?2),
           revoked_by_user_id=COALESCE(revoked_by_user_id,?3) WHERE id=?1",
        params![stored.id, now_rfc3339(), caller.user.id],
    )
    .map_err(sql)?;
    orgs::audit(
        &tx,
        &stored.org_id,
        Some(&caller.user.id),
        "attachment.detached",
        Some(&stored.id),
        json!({"projectId": stored.project_id, "deviceId": stored.device_id, "byAdmin": by_admin}),
    );
    tx.commit().map_err(sql)?;
    schedule_device_push(&state, &stored.device_id);
    let stored = load(&conn, &stored.id)?.ok_or_else(|| internal("lost"))?;
    ok(json!({"id": stored.id, "revokedAt": stored.revoked_at}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApprovalsInput {
    approvals: Vec<Value>,
}

/// `PUT /relay/attachments/{id}/approvals {approvals}`: the owner's signed
/// approvals of members' current certificates, for an attachment with "New
/// members need my approval". Each must verify under the owner's key for this
/// attachment and name a certificate the relay holds; a role change is a new
/// certificate and needs a new approval.
async fn approve(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: ApprovalsInput = body(&bytes)?;
    if input.approvals.is_empty() || input.approvals.len() > orgs::MAX_BATCH {
        return Err(bad_request("Send 1 to 64 approvals"));
    }
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let stored = owned_attachment(&conn, &caller, &id)?;
    let owner = owner_key(&conn, &caller)?;
    if owner.account_key_id != stored.owner_key {
        return Err(fail(
            StatusCode::CONFLICT,
            "account_key_changed",
            "Your account key changed since you attached; attach again",
        ));
    }
    // An org-managed attachment has the sandbox record, not an owner-signed
    // one; the approval names its ID, org, project and the assignee's key.
    let attachment = if crate::sandboxes::attachment_sandbox(&conn, &stored.id).is_some() {
        Attachment {
            version: 1,
            attachment_id: stored.id.clone(),
            device_id: stored.device_id.clone(),
            owner_account_key_id: stored.owner_key.clone(),
            org_id: stored.org_id.clone(),
            project_id: stored.project_id.clone(),
            roster_pin: pockymoe_protocol::org::RosterPin {
                revision: 1,
                roster_hash: String::new(),
            },
            scope: pockymoe_protocol::org::AttachmentScope::Device,
            workspace_id: None,
            ceiling: stored.ceiling(),
            require_approval: stored.require_approval,
            created_at: 0,
            expires_at: None,
            signature: String::new(),
        }
    } else {
        records::parse::<Attachment>(&stored.record_json).map_err(internal)?
    };
    let mut verified = Vec::new();
    for value in &input.approvals {
        let (approval, json) = record::<OwnerApproval>(value)?;
        if approval.attachment_id != stored.id {
            return Err(org_error(OrgError::ApprovalMismatch));
        }
        let held: Option<(String, String)> = conn
            .query_row(
                "SELECT user_id,certificate_json FROM relay_project_members
                 WHERE project_id=?1 AND account_key_id=?2 AND removed_at IS NULL AND certificate_json IS NOT NULL",
                params![stored.project_id, approval.member_account_key_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(sql)?;
        let (member, certificate) = held.ok_or_else(|| {
            fail(
                StatusCode::CONFLICT,
                "certificate_unknown",
                "Approve the member's current certificate",
            )
        })?;
        let certificate =
            records::parse::<MembershipCertificate>(&certificate).map_err(internal)?;
        records::verify_approval(&owner, &attachment, &certificate, &approval).map_err(
            |error| match error {
                OrgError::ApprovalMismatch => fail(
                    StatusCode::CONFLICT,
                    "owner_approval_mismatch",
                    "The approval does not name this member's current certificate",
                ),
                error => org_error(error),
            },
        )?;
        if approval.approved_at > now_ms() + orgs::CLOCK_SKEW_MS {
            return Err(org_error(OrgError::InvalidField("approvedAt")));
        }
        verified.push((approval, json, member));
    }
    let held: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_project_approvals WHERE attachment_id=?1",
            [&stored.id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if held + verified.len() as i64 > MAX_APPROVALS {
        return Err(fail(
            StatusCode::CONFLICT,
            "approval_limit",
            "This attachment holds the most approvals a device accepts",
        ));
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    for (approval, json, member) in &verified {
        tx.execute(
            "INSERT INTO relay_project_approvals(attachment_id,member_account_key_id,certificate_hash,approval_json,approved_at,created_at)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(attachment_id,certificate_hash) DO UPDATE SET approval_json=excluded.approval_json,
               approved_at=excluded.approved_at",
            params![
                stored.id,
                approval.member_account_key_id,
                approval.certificate_hash,
                json,
                approval.approved_at,
                now_rfc3339()
            ],
        )
        .map_err(sql)?;
        orgs::audit(
            &tx,
            &stored.org_id,
            Some(&caller.user.id),
            "attachment.approved",
            Some(&stored.id),
            json!({"userId": member, "projectId": stored.project_id}),
        );
    }
    tx.commit().map_err(sql)?;
    schedule_device_push(&state, &stored.device_id);
    ok(json!({"stored": verified.len()}))
}

fn status(conn: &Connection, stored: &Stored) -> &'static str {
    if stored.revoked_at.is_some() {
        return "revoked";
    }
    if stored.expired() {
        return "expired";
    }
    let project = orgs::load_project(conn, &stored.project_id);
    match project {
        Some(p) if p.closed || p.org.closed_at.is_some() => "closed",
        Some(p) if p.org.disabled_at.is_some() => "disabled",
        Some(_) => "live",
        None => "closed",
    }
}

/// `(userId, username, role, certificate, addedAt, addedBy, current)`.
type MemberRow = (String, String, String, String, String, Option<String>, bool);

/// The members an attachment lets in, as its owner reviews them: each with
/// their role, the access the ceiling leaves them, their current certificate
/// (and its hash, which an approval signs) and whether it is approved.
fn attachment_members(
    conn: &Connection,
    stored: &Stored,
    live: bool,
) -> std::result::Result<Vec<Value>, Fail> {
    let ceiling = stored.ceiling();
    let rows: Vec<MemberRow> = conn
        .prepare(
            "SELECT pm.user_id,u.username,pm.role,pm.certificate_json,pm.added_at,ab.username,
                    (mv.user_id IS NOT NULL AND om.user_id IS NOT NULL AND u.enabled=1)
             FROM relay_project_members pm JOIN relay_users u ON u.id=pm.user_id
             LEFT JOIN relay_users ab ON ab.id=pm.added_by_user_id
             LEFT JOIN relay_account_vaults mv ON mv.user_id=pm.user_id AND mv.account_key_id=pm.account_key_id
             LEFT JOIN relay_org_members om ON om.org_id=?2 AND om.user_id=pm.user_id AND om.removed_at IS NULL
             WHERE pm.project_id=?1 AND pm.removed_at IS NULL AND pm.certificate_json IS NOT NULL
             ORDER BY u.username COLLATE NOCASE",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![stored.project_id, stored.org_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })?
            .collect()
        })
        .map_err(sql)?;
    let mut signers = Signers::default();
    Ok(rows
        .into_iter()
        .map(
            |(user, username, role, certificate, added_at, added_by, current)| {
                let parsed = records::parse::<MembershipCertificate>(&certificate).ok();
                let hash = parsed.as_ref().map(records::membership_hash);
                let signer_current = parsed
                    .as_ref()
                    .is_some_and(|c| signers.certificate_counts(conn, c));
                let current = current && signer_current;
                let is_approved = !stored.require_approval || approved(conn, &stored.id, &certificate);
                let access = records::clamp(role_of(&role), &ceiling);
                json!({
                    "userId": user,
                    "username": username,
                    "role": role,
                    "threadAccess": access.thread_access.as_str(),
                    "workspaceAccess": access.workspace_access.as_str(),
                    "canCreateThreads": access.can_create_threads,
                    "addedAt": added_at,
                    "addedByUsername": added_by,
                    "certificate": serde_json::from_str::<Value>(&certificate).unwrap_or(Value::Null),
                    "certificateHash": hash,
                    "approved": is_approved,
                    "signerCurrent": signer_current,
                    "live": live && current && is_approved && user != stored.owner_user_id,
                })
            },
        )
        .collect())
}

/// `GET /relay/devices/{deviceId}/attachments`: the device's attachments, for
/// its owner only: each with its project and org, status, record and the
/// members it lets in, plus whether the device can be attached at all.
async fn device_attachments(
    Path(device_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    owned_device(&conn, &caller, &device_id)?;
    let rows: Vec<Stored> = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM relay_project_attachments a WHERE a.device_id=?1
             ORDER BY a.revoked_at IS NOT NULL, a.created_at DESC LIMIT 256"
        ))
        .and_then(|mut stmt| stmt.query_map([&device_id], stored_row)?.collect())
        .map_err(sql)?;
    let mut attachments = Vec::new();
    for stored in &rows {
        let status = status(&conn, stored);
        let project = orgs::load_project(&conn, &stored.project_id);
        let mut value = stored.json(true);
        value["status"] = json!(status);
        value["sandboxId"] = json!(crate::sandboxes::attachment_sandbox(&conn, &stored.id));
        value["projectName"] = json!(project.as_ref().map(|p| p.name.clone()));
        value["orgName"] = json!(project.as_ref().map(|p| p.org.name.clone()));
        // An owner no longer in the org sees what detaching needs, not who
        // the org's admins let in.
        let in_org =
            orgs::membership(&conn, &stored.org_id, &caller.user.id).is_some_and(|m| !m.removed);
        value["members"] = if in_org {
            json!(attachment_members(&conn, stored, status == "live")?)
        } else {
            json!([])
        };
        attachments.push(value);
    }
    let capabilities = capabilities(&conn, &device_id);
    ok(json!({
        "deviceId": device_id,
        "capabilities": capabilities,
        "projectsSupported": capabilities.iter().any(|c| c == PROJECTS_CAPABILITY),
        "orgId": device_org(&conn, &device_id, "")?,
        "attachments": attachments,
    }))
}

/// `GET /relay/projects/{projectId}/attachments`: the devices and workspaces
/// attached to a project, for its members and the org's admins, with whether
/// each device is online. Admins also get the signed records.
/// How many devices each project of `org` has attached, as the project's
/// device list (`project_attachments`) shows them to `user`: live attachments
/// (not detached or expired) whose owner is still in the org. Devices are
/// counted distinctly: a workspace-scoped attachment counts as its device, and
/// a device with several attached workspaces counts once. A member who is not
/// an admin counts only what that list shows them: their own devices,
/// attachments without `requireApproval` and those whose owner approved them.
pub(crate) fn project_device_counts(
    conn: &Connection,
    org: &str,
    user: &str,
    admin: bool,
) -> std::result::Result<HashMap<String, usize>, Fail> {
    use std::collections::HashSet;
    let rows: Vec<(String, String, String, String, bool)> = conn
        .prepare(
            "SELECT a.id,a.project_id,a.device_id,a.owner_user_id,a.require_approval
             FROM relay_project_attachments a
             JOIN relay_devices d ON d.id=a.device_id
             JOIN relay_org_members m ON m.org_id=a.org_id AND m.user_id=a.owner_user_id AND m.removed_at IS NULL
             WHERE a.org_id=?1 AND a.revoked_at IS NULL AND (a.expires_at IS NULL OR a.expires_at>?2)",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![org, now_ms()], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
            })?
            .collect()
        })
        .map_err(sql)?;
    let approved: HashSet<String> = if admin {
        HashSet::new()
    } else {
        project_rows(conn, user, None)
            .into_iter()
            .filter(|row| row.approved)
            .map(|row| row.attachment_id)
            .collect()
    };
    let mut devices: HashMap<String, HashSet<String>> = HashMap::new();
    for (id, project, device, owner, require_approval) in rows {
        if admin || owner == user || !require_approval || approved.contains(&id) {
            devices.entry(project).or_default().insert(device);
        }
    }
    Ok(devices.into_iter().map(|(p, d)| (p, d.len())).collect())
}

async fn project_attachments(
    Path(project_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let mut items = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let (project, admin) = orgs::member_project(&conn, &caller, &project_id)?;
        let inside: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM relay_project_members WHERE project_id=?1 AND user_id=?2 AND removed_at IS NULL)",
                params![project.id, caller.user.id],
                |row| row.get(0),
            )
            .map_err(sql)?;
        if !admin && !inside {
            return Err(fail(
                StatusCode::FORBIDDEN,
                "project_member_required",
                "Only this project's members and the organization's admins see its devices",
            ));
        }
        let rows: Vec<(Stored, String, String)> = conn
            .prepare(&format!(
                "SELECT {COLUMNS},d.name,u.username FROM relay_project_attachments a
                 JOIN relay_devices d ON d.id=a.device_id JOIN relay_users u ON u.id=a.owner_user_id
                 JOIN relay_org_members m ON m.org_id=a.org_id AND m.user_id=a.owner_user_id AND m.removed_at IS NULL
                 WHERE a.project_id=?1 AND a.revoked_at IS NULL AND (a.expires_at IS NULL OR a.expires_at>?2)
                 ORDER BY d.name COLLATE NOCASE, a.created_at"
            ))
            .and_then(|mut stmt| {
                stmt.query_map(params![project.id, now_ms()], |row| {
                    Ok((stored_row(row)?, row.get(18)?, row.get(19)?))
                })?
                .collect()
            })
            .map_err(sql)?;
        // A member waiting for the owner's approval sees no device of it.
        let approved: Vec<String> = if admin {
            Vec::new()
        } else {
            project_rows(&conn, &caller.user.id, None)
                .into_iter()
                .filter(|row| row.approved)
                .map(|row| row.attachment_id)
                .collect()
        };
        rows.into_iter()
            .filter(|(stored, _, _)| {
                admin
                    || stored.owner_user_id == caller.user.id
                    || !stored.require_approval
                    || approved.contains(&stored.id)
            })
            .map(|(stored, device_name, owner_username)| {
                let mut value = stored.json(admin);
                value["deviceName"] = json!(device_name);
                value["ownerUsername"] = json!(owner_username);
                value
            })
            .collect::<Vec<_>>()
    };
    let sockets = state.sockets.read().await;
    share_presence::mark_connected(|device| sockets.contains_key(device), &mut items);
    drop(sockets);
    ok(json!({"projectId": project_id, "attachments": items}))
}

#[cfg(test)]
#[path = "org_access_tests.rs"]
mod tests;
