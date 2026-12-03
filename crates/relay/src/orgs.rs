//! Orgs, members, invitations and projects on the relay: metadata and the
//! signed records devices verify (docs/orgs-and-projects.md#the-relay).
//!
//! Only a relay operator creates an org, and names its first admin. The
//! operator signs nothing: the named admin's browser signs the genesis roster
//! with their own account key, and the relay accepts it only from that person,
//! signed by their current key and listing exactly them. Every later write that
//! carries a signed record (roster revisions, membership certificates, org
//! revocations) is verified here with `pockymoe_protocol::org` before it is
//! stored, and stored verbatim so devices can verify it again.
//!
//! Attachments and the device access projects give are in `org_access`.
use super::*;
use axum::routing::put;
use pockymoe_protocol::org::{
    self as records, membership_subject, Admission, ChainUpdate, MembershipCertificate, OrgError,
    OrgRecord, OrgRevocation, ProjectRole, RevocationKind, Revocations, Roster, VerifiedChain,
};
use serde::de::DeserializeOwned;

/// Live (sent or accepted) invitations per org, real or not.
const MAX_LIVE_INVITATIONS: i64 = 100;
/// Open projects per org.
const MAX_PROJECTS: i64 = 256;
/// Stored org revocations per org, as devices hold at most.
const MAX_REVOCATIONS: i64 = 4096;
/// Records in one request.
pub(crate) const MAX_BATCH: usize = 64;
/// Projects an invitation may name.
const MAX_INVITATION_PROJECTS: usize = 32;
const INVITATION_DAYS: i64 = 14;
/// How far ahead of the relay's clock a signed time may be.
pub(crate) const CLOCK_SKEW_MS: i64 = 5 * 60 * 1000;
const MAX_NAME_CHARS: usize = 80;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    // User references are CASCADE or SET NULL, never RESTRICT: a restricting
    // reference blocked user deletion once (store.rs, retired hosted tables).
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_orgs (
          id TEXT PRIMARY KEY,
          name TEXT NOT NULL,
          created_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          first_admin_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          created_at TEXT NOT NULL,
          disabled_at TEXT,
          closed_at TEXT,
          roster_revision INTEGER NOT NULL DEFAULT 0,
          forked_at_revision INTEGER,
          require_safety_code INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE IF NOT EXISTS relay_org_rosters (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          revision INTEGER NOT NULL,
          roster_json TEXT NOT NULL,
          roster_hash TEXT NOT NULL,
          created_at TEXT NOT NULL,
          PRIMARY KEY (org_id, revision)
        );
        CREATE TABLE IF NOT EXISTS relay_org_roster_forks (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          revision INTEGER NOT NULL,
          roster_hash TEXT NOT NULL,
          roster_json TEXT NOT NULL,
          submitted_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          created_at TEXT NOT NULL,
          PRIMARY KEY (org_id, roster_hash)
        );
        CREATE TABLE IF NOT EXISTS relay_org_members (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          role TEXT NOT NULL CHECK (role IN ('admin','member')),
          account_key_id TEXT,
          joined_at TEXT NOT NULL,
          removed_at TEXT,
          PRIMARY KEY (org_id, user_id)
        );
        CREATE INDEX IF NOT EXISTS relay_org_members_user_idx ON relay_org_members(user_id);
        CREATE TABLE IF NOT EXISTS relay_org_invitations (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          invited_login TEXT NOT NULL,
          invited_user_id TEXT REFERENCES relay_users(id) ON DELETE CASCADE,
          invited_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          role TEXT NOT NULL CHECK (role IN ('admin','member')),
          project_ids TEXT NOT NULL DEFAULT '[]',
          status TEXT NOT NULL CHECK (status IN ('sent','accepted','approved','declined','cancelled','expired')),
          created_at TEXT NOT NULL,
          accepted_at TEXT, accepted_account_key_id TEXT, invitee_verified_at TEXT,
          approved_at TEXT, verified_at TEXT,
          expires_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS relay_org_invitations_user_idx ON relay_org_invitations(invited_user_id,status);
        CREATE INDEX IF NOT EXISTS relay_org_invitations_org_idx ON relay_org_invitations(org_id,status);
        CREATE TABLE IF NOT EXISTS relay_projects (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          name TEXT NOT NULL,
          created_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          created_at TEXT NOT NULL,
          closed_at TEXT,
          UNIQUE (org_id, name)
        );
        CREATE TABLE IF NOT EXISTS relay_project_members (
          project_id TEXT NOT NULL REFERENCES relay_projects(id) ON DELETE CASCADE,
          user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          role TEXT NOT NULL CHECK (role IN ('viewer','contributor')),
          account_key_id TEXT,
          certificate_json TEXT,
          certificate_issued_at INTEGER,
          added_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          added_at TEXT NOT NULL,
          removed_at TEXT,
          PRIMARY KEY (project_id, user_id)
        );
        CREATE INDEX IF NOT EXISTS relay_project_members_user_idx ON relay_project_members(user_id);
        CREATE TABLE IF NOT EXISTS relay_org_revocations (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          kind TEXT NOT NULL CHECK (kind IN ('membership','attachment','project','channel','orgDevice')),
          subject_id TEXT NOT NULL,
          revocation_json TEXT NOT NULL,
          revoked_at INTEGER NOT NULL,
          created_at TEXT NOT NULL,
          PRIMARY KEY (org_id, kind, subject_id)
        );
        CREATE TABLE IF NOT EXISTS relay_org_audit (
          id INTEGER PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          actor_user_id TEXT,
          event TEXT NOT NULL,
          subject TEXT,
          detail_json TEXT,
          created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS relay_org_audit_org_idx ON relay_org_audit(org_id, created_at DESC);
        CREATE TABLE IF NOT EXISTS relay_org_admin_invitations (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          target_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          invited_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          roster_revision INTEGER NOT NULL,
          roster_hash TEXT NOT NULL,
          roster_json TEXT NOT NULL,
          status TEXT NOT NULL CHECK (status IN ('pending','accepted','declined','cancelled','expired')),
          created_at TEXT NOT NULL,
          responded_at TEXT,
          expires_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS relay_org_admin_invitations_target_idx
          ON relay_org_admin_invitations(target_user_id, status);
        CREATE INDEX IF NOT EXISTS relay_org_admin_invitations_org_idx
          ON relay_org_admin_invitations(org_id, status);
        ",
    )?;
    // Upgrade existing relay DBs whose relay_org_revocations CHECK constraint
    // predates `orgDevice`.
    let rev_sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='relay_org_revocations'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if rev_sql
        .as_deref()
        .is_some_and(|s| !s.contains("'orgDevice'"))
    {
        // One transaction: a failure leaves the old table as it was.
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(
            "DROP TABLE IF EXISTS relay_org_revocations_new;
             CREATE TABLE relay_org_revocations_new (
               org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
               kind TEXT NOT NULL CHECK (kind IN ('membership','attachment','project','channel','orgDevice')),
               subject_id TEXT NOT NULL,
               revocation_json TEXT NOT NULL,
               revoked_at INTEGER NOT NULL,
               created_at TEXT NOT NULL,
               PRIMARY KEY (org_id, kind, subject_id)
             );
             INSERT INTO relay_org_revocations_new(org_id,kind,subject_id,revocation_json,revoked_at,created_at)
               SELECT org_id,kind,subject_id,revocation_json,revoked_at,created_at FROM relay_org_revocations;
             DROP TABLE relay_org_revocations;
             ALTER TABLE relay_org_revocations_new RENAME TO relay_org_revocations;",
        )?;
        tx.commit()?;
    }
    if conn
        .prepare("SELECT first_admin_declined_at FROM relay_orgs LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_orgs ADD COLUMN first_admin_declined_at TEXT",
            [],
        )?;
    }
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/relay/orgs", get(list_orgs))
        .route("/relay/orgs/{org_id}", get(read_org).patch(update_org))
        .route("/relay/orgs/{org_id}/state", get(org_state))
        .route("/relay/orgs/{org_id}/rosters", post(submit_roster))
        .route(
            "/relay/orgs/{org_id}/genesis/decline",
            post(decline_genesis),
        )
        .route(
            "/relay/orgs/{org_id}/admin-invitations",
            get(list_admin_invitations).post(create_admin_invitation),
        )
        .route(
            "/relay/orgs/{org_id}/admin-invitations/{id}",
            delete(cancel_admin_invitation),
        )
        .route(
            "/relay/orgs/{org_id}/admin-invitations/{id}/accept",
            post(accept_admin_invitation),
        )
        .route(
            "/relay/orgs/{org_id}/admin-invitations/{id}/decline",
            post(decline_admin_invitation),
        )
        .route("/relay/orgs/{org_id}/members", get(list_members))
        .route(
            "/relay/orgs/{org_id}/members/{user_id}",
            delete(remove_member),
        )
        .route(
            "/relay/orgs/{org_id}/members/{user_id}/confirm",
            post(confirm_member),
        )
        .route("/relay/orgs/{org_id}/leave", post(leave_org))
        .route(
            "/relay/orgs/{org_id}/invitations",
            get(list_org_invitations).post(invite),
        )
        .route(
            "/relay/orgs/{org_id}/invitations/{id}",
            delete(cancel_invitation),
        )
        .route(
            "/relay/orgs/{org_id}/invitations/{id}/recipient-account",
            get(invitation_account),
        )
        .route(
            "/relay/orgs/{org_id}/invitations/{id}/approve",
            post(approve_invitation),
        )
        .route("/relay/invitations", get(my_invitations))
        .route("/relay/invitations/{id}/accept", post(accept_invitation))
        .route("/relay/invitations/{id}/decline", post(decline_invitation))
        .route(
            "/relay/orgs/{org_id}/projects",
            get(list_projects).post(create_project),
        )
        .route(
            "/relay/projects/{project_id}",
            patch(rename_project).delete(close_project),
        )
        .route("/relay/projects/{project_id}/members", get(project_members))
        .route(
            "/relay/projects/{project_id}/members/{user_id}",
            put(put_project_member).delete(remove_project_member),
        )
        .route("/relay/orgs/{org_id}/revocations", post(submit_revocations))
        .route("/relay/orgs/{org_id}/audit", get(read_audit))
        .layer(DefaultBodyLimit::max(1024 * 1024))
}

// ---------------------------------------------------------------------------
// Responses

/// Small enough to return everywhere; `ApiError`'s shape (`code`, `message`).
pub(crate) type Fail = (StatusCode, Json<Value>);
pub(crate) type Api = std::result::Result<Response, Fail>;

pub(crate) fn fail(status: StatusCode, code: &str, message: &str) -> Fail {
    (status, Json(json!({"code": code, "message": message})))
}

fn signed_out() -> Fail {
    fail(StatusCode::UNAUTHORIZED, "unauthorized", "login required")
}

pub(crate) fn ok(value: Value) -> Api {
    Ok(Json(value).into_response())
}

pub(crate) fn internal(error: impl std::fmt::Display) -> Fail {
    tracing::warn!(%error, "Org operation failed");
    fail(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Org operation failed",
    )
}

pub(crate) fn not_found(what: &str) -> Fail {
    fail(
        StatusCode::NOT_FOUND,
        "not_found",
        &format!("{what} not found"),
    )
}

pub(crate) fn bad_request(message: &str) -> Fail {
    fail(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// A record the protocol refuses, with its stable code.
pub(crate) fn org_error(error: OrgError) -> Fail {
    use OrgError::*;
    let status = match error {
        TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        BadSignature | SignerNotAdmin => StatusCode::FORBIDDEN,
        RosterGap
        | RosterBroken
        | RosterFork { .. }
        | PinMismatch
        | RosterBelowPin
        | OrgClosed
        | OrgFrozen
        | RevisionNotInChain
        | TooManyRevisions
        | Revoked
        | SandboxStale
        | SandboxConflict { .. }
        | HandOffsFrozen
        | SandboxHistoryFull => StatusCode::CONFLICT,
        _ => StatusCode::BAD_REQUEST,
    };
    fail(status, error.code(), &error.to_string())
}

pub(crate) fn sql(error: rusqlite::Error) -> Fail {
    internal(error)
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn rfc3339_in_days(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// The request body as `T`; an empty body reads as `{}`.
pub(crate) fn body<T: DeserializeOwned>(bytes: &Bytes) -> std::result::Result<T, Fail> {
    let text = if bytes.is_empty() {
        &b"{}"[..]
    } else {
        &bytes[..]
    };
    serde_json::from_slice(text).map_err(|error| bad_request(&format!("Invalid request: {error}")))
}

/// A signed record from the body, parsed and size-checked, with the JSON that
/// is stored verbatim.
pub(crate) fn record<T: OrgRecord>(value: &Value) -> std::result::Result<(T, String), Fail> {
    let json = value.to_string();
    let parsed = records::parse::<T>(&json).map_err(org_error)?;
    Ok((parsed, json))
}

pub(crate) fn valid_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= MAX_NAME_CHARS
        && !name.chars().any(char::is_control))
    .then(|| name.to_string())
}

// ---------------------------------------------------------------------------
// Callers, orgs and members

/// A signed-in person with a full session and an account key. The relay
/// operator is never one: its sessions are refused here like on other user
/// routes, so `role = 'admin'` never makes anyone an org admin.
pub(crate) struct Caller {
    pub(crate) user: UserRow,
    pub(crate) key_id: String,
}

pub(crate) fn caller(
    conn: &Connection,
    state: &AppState,
    headers: &HeaderMap,
) -> std::result::Result<Caller, Fail> {
    let token = extract_session_token(headers, &TokenQuery::default()).ok_or_else(signed_out)?;
    let user = load_user_by_session(conn, &state.store.session_secret, &token)
        .filter(|user| user.role != "admin")
        .ok_or_else(signed_out)?;
    if account::session_mode(conn, &token) != account::FULL {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Secure your account first",
        ));
    }
    let Some((key_id, _)) = account_key(conn, &user.id) else {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "account_key_required",
            "Orgs need an account key",
        ));
    };
    metrics::note_user_activity(conn, &user.id);
    Ok(Caller { user, key_id })
}

/// The account key a user's vault holds: `(accountKeyId, accountPublicKey)`.
pub(crate) fn account_key(conn: &Connection, user_id: &str) -> Option<(String, String)> {
    conn.query_row(
        "SELECT account_key_id,account_public_key FROM relay_account_vaults WHERE user_id=?1",
        [user_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

#[derive(Clone)]
pub(crate) struct Org {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) first_admin: Option<String>,
    pub(crate) first_admin_declined_at: Option<String>,
    pub(crate) created_at: String,
    pub(crate) disabled_at: Option<String>,
    pub(crate) closed_at: Option<String>,
    pub(crate) revision: i64,
    pub(crate) forked_at: Option<i64>,
    pub(crate) require_code: bool,
}

pub(crate) fn load_org(conn: &Connection, id: &str) -> Option<Org> {
    conn.query_row(
        "SELECT id,name,first_admin_user_id,first_admin_declined_at,created_at,disabled_at,closed_at,
                roster_revision,forked_at_revision,require_safety_code
         FROM relay_orgs WHERE id=?1",
        [id],
        |row| {
            Ok(Org {
                id: row.get(0)?,
                name: row.get(1)?,
                first_admin: row.get(2)?,
                first_admin_declined_at: row.get(3)?,
                created_at: row.get(4)?,
                disabled_at: row.get(5)?,
                closed_at: row.get(6)?,
                revision: row.get(7)?,
                forked_at: row.get(8)?,
                require_code: row.get::<_, i64>(9)? == 1,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

impl Org {
    /// `awaitingGenesis`, `active`, `frozen`, `closed` or `disabled`.
    pub(crate) fn state(&self) -> &'static str {
        if self.disabled_at.is_some() {
            "disabled"
        } else if self.closed_at.is_some() {
            "closed"
        } else if self.revision == 0 {
            "awaitingGenesis"
        } else if self.forked_at.is_some() {
            "frozen"
        } else {
            "active"
        }
    }
    /// Admin writes need a genesis, an enabled and an open org.
    pub(crate) fn writable(&self) -> std::result::Result<(), Fail> {
        if self.disabled_at.is_some() {
            return Err(fail(
                StatusCode::FORBIDDEN,
                "org_disabled",
                "The relay operator disabled this organization",
            ));
        }
        if self.closed_at.is_some() {
            return Err(fail(
                StatusCode::CONFLICT,
                "org_closed",
                "This organization is closed",
            ));
        }
        if self.revision == 0 {
            return Err(fail(
                StatusCode::CONFLICT,
                "org_awaiting_genesis",
                "The first admin has not signed the organization's roster yet",
            ));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Membership {
    pub(crate) role: String,
    pub(crate) key: Option<String>,
    pub(crate) removed: bool,
}

pub(crate) fn membership(conn: &Connection, org: &str, user: &str) -> Option<Membership> {
    conn.query_row(
        "SELECT role,account_key_id,removed_at IS NOT NULL FROM relay_org_members WHERE org_id=?1 AND user_id=?2",
        params![org, user],
        |row| {
            Ok(Membership {
                role: row.get(0)?,
                key: row.get(1)?,
                removed: row.get(2)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
}

/// The org, if the caller is a live member. Others learn nothing about it.
pub(crate) fn member_org(
    conn: &Connection,
    caller: &Caller,
    org_id: &str,
) -> std::result::Result<(Org, Membership), Fail> {
    let org = load_org(conn, org_id).ok_or_else(|| not_found("Organization"))?;
    match membership(conn, org_id, &caller.user.id) {
        Some(m) if !m.removed => Ok((org, m)),
        _ => Err(not_found("Organization")),
    }
}

pub(crate) fn admin_org(
    conn: &Connection,
    caller: &Caller,
    org_id: &str,
) -> std::result::Result<Org, Fail> {
    let (org, m) = member_org(conn, caller, org_id)?;
    if m.role != "admin" {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "org_admin_required",
            "Only the organization's admins can do this",
        ));
    }
    Ok(org)
}

/// The stored roster chain, verified again from its genesis.
fn load_chain(conn: &Connection, org: &Org) -> std::result::Result<Option<VerifiedChain>, Fail> {
    if org.revision == 0 {
        return Ok(None);
    }
    let rows: Vec<String> = conn
        .prepare("SELECT roster_json FROM relay_org_rosters WHERE org_id=?1 ORDER BY revision")
        .and_then(|mut stmt| stmt.query_map([&org.id], |row| row.get(0))?.collect())
        .map_err(sql)?;
    let rosters = rows
        .iter()
        .map(|json| records::parse::<Roster>(json))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(internal)?;
    let mut chain = VerifiedChain::verify(&rosters, None).map_err(internal)?;
    if let Some(revision) = org.forked_at {
        chain.mark_forked(revision as u64);
    }
    Ok(Some(chain))
}

pub(crate) fn chain(conn: &Connection, org: &Org) -> std::result::Result<VerifiedChain, Fail> {
    load_chain(conn, org)?.ok_or_else(|| {
        fail(
            StatusCode::CONFLICT,
            "org_awaiting_genesis",
            "The first admin has not signed the organization's roster yet",
        )
    })
}

fn stored_revocations(
    conn: &Connection,
    org: &str,
) -> std::result::Result<Vec<OrgRevocation>, Fail> {
    let rows: Vec<String> = conn
        .prepare("SELECT revocation_json FROM relay_org_revocations WHERE org_id=?1")
        .and_then(|mut stmt| stmt.query_map([org], |row| row.get(0))?.collect())
        .map_err(sql)?;
    Ok(rows
        .iter()
        .filter_map(|json| records::parse::<OrgRevocation>(json).ok())
        .collect())
}

// ---------------------------------------------------------------------------
// Audit

/// One entry of the org's own audit (admins read it), mirrored as an ID-only
/// relay security event for the operator. `detail` holds IDs, roles, revisions
/// and booleans only: never safety codes, signatures, keys or emails.
pub(crate) fn audit(
    conn: &Connection,
    org: &str,
    actor: Option<&str>,
    event: &str,
    subject: Option<&str>,
    detail: Value,
) {
    let detail = (!detail.is_null()).then(|| detail.to_string());
    if conn
        .execute(
            "INSERT INTO relay_org_audit(org_id,actor_user_id,event,subject,detail_json,created_at)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![org, actor, event, subject, detail, now_ms()],
        )
        .is_err()
    {
        tracing::warn!(event, "Org audit write failed");
    }
    let category = match event.split('.').next().unwrap_or_default() {
        "org" => event,
        "roster" if event == "roster.fork" => "org.fork",
        "roster" => "org.roster",
        "invitation" | "admin_invitation" => "org.invitation",
        "member" => "org.member",
        "project" => "org.project",
        "attachment" => "org.attachment",
        "channel" => "org.channel",
        "sandbox" => "org.sandbox",
        "provisioner" => "org.provisioner",
        _ => "org.revocation",
    };
    security::audit(conn, actor, category, Some(org));
}

// ---------------------------------------------------------------------------
// Rosters

enum Applied {
    Genesis,
    Extended {
        added: Vec<String>,
        removed: Vec<String>,
    },
    Unchanged,
    Fork(u64),
}

/// Offer one roster revision. `expected_admins`, when given, is the exact set
/// of admin user IDs the revision must list (member removal and leaving).
///
/// Genesis: the org has no roster yet; only the admin the operator named may
/// submit it, signed by their current account key and listing exactly them.
/// Later revisions extend the stored chain; every admin they list must be a
/// member whose account key an admin confirmed. A validly signed alternative
/// to a stored revision is a fork: it is kept as evidence and freezes the org.
fn apply_roster(
    conn: &Connection,
    org: &Org,
    caller: &Caller,
    value: &Value,
    expected_admins: Option<&[String]>,
) -> std::result::Result<(Roster, Applied), Fail> {
    let (roster, json) = record::<Roster>(value)?;
    if roster.org_id != org.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    if roster.signer_account_key_id != caller.key_id {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "signer_not_caller",
            "Sign the roster with your own account key",
        ));
    }
    let hash = records::roster_hash(&roster);
    let now = now_rfc3339();
    if org.revision == 0 {
        if org.first_admin.as_deref() != Some(caller.user.id.as_str())
            || org.first_admin_declined_at.is_some()
        {
            return Err(not_found("Organization"));
        }
        VerifiedChain::verify(std::slice::from_ref(&roster), None).map_err(org_error)?;
        let exactly_me = matches!(roster.admins.as_slice(),
            [admin] if admin.user_id == caller.user.id && admin.account_key_id == caller.key_id);
        if !exactly_me {
            return Err(fail(
                StatusCode::FORBIDDEN,
                "genesis_signer_mismatch",
                "The first roster must be signed by the admin the relay operator named and list only them",
            ));
        }
        conn.execute(
            "INSERT INTO relay_org_rosters(org_id,revision,roster_json,roster_hash,created_at) VALUES (?1,1,?2,?3,?4)",
            params![org.id, json, hash, now],
        )
        .map_err(sql)?;
        conn.execute(
            "INSERT INTO relay_org_members(org_id,user_id,role,account_key_id,joined_at) VALUES (?1,?2,'admin',?3,?4)
             ON CONFLICT(org_id,user_id) DO UPDATE SET role='admin',account_key_id=excluded.account_key_id,removed_at=NULL",
            params![org.id, caller.user.id, caller.key_id, now],
        )
        .map_err(sql)?;
        conn.execute(
            "UPDATE relay_orgs SET roster_revision=1 WHERE id=?1",
            [&org.id],
        )
        .map_err(sql)?;
        return Ok((roster, Applied::Genesis));
    }
    let mut chain = chain(conn, org)?;
    let before: Vec<String> = chain
        .head()
        .admins
        .iter()
        .map(|a| a.user_id.clone())
        .collect();
    match chain.accept(&roster) {
        Ok(ChainUpdate::Unchanged) => Ok((roster, Applied::Unchanged)),
        Ok(ChainUpdate::Extended) => {
            let after: Vec<String> = roster.admins.iter().map(|a| a.user_id.clone()).collect();
            // Nobody becomes an admin without saying yes: adding one goes
            // through an admin invitation the member accepts
            // (`accept_admin_invitation`), or through approving an invitation
            // to join as admin that they accepted (`approve_as_admin`, which
            // passes `expected_admins`), never through a plain revision.
            if expected_admins.is_none() && after.iter().any(|u| !before.contains(u)) {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "admin_invitation_required",
                    "Invite the member to become an admin; they become one when they accept",
                ));
            }
            if let Some(expected) = expected_admins {
                let mut want = expected.to_vec();
                let mut got = after.clone();
                want.sort();
                got.sort();
                if want != got {
                    return Err(fail(
                        StatusCode::BAD_REQUEST,
                        "roster_mismatch",
                        "The roster revision must change only this admin",
                    ));
                }
            }
            for admin in &roster.admins {
                match membership(conn, &org.id, &admin.user_id) {
                    Some(m)
                        if !m.removed
                            && m.key.as_deref() == Some(admin.account_key_id.as_str()) => {}
                    _ => {
                        return Err(fail(
                            StatusCode::CONFLICT,
                            "admin_not_member",
                            "Every admin must be a member whose account key an admin confirmed",
                        ))
                    }
                }
            }
            conn.execute(
                "INSERT INTO relay_org_rosters(org_id,revision,roster_json,roster_hash,created_at) VALUES (?1,?2,?3,?4,?5)",
                params![org.id, roster.revision as i64, json, hash, now],
            )
            .map_err(sql)?;
            conn.execute(
                "UPDATE relay_orgs SET roster_revision=?2,
                   closed_at=CASE WHEN ?3 THEN ?4 ELSE closed_at END WHERE id=?1",
                params![org.id, roster.revision as i64, roster.closed, now],
            )
            .map_err(sql)?;
            conn.execute(
                "UPDATE relay_org_members SET role=CASE WHEN user_id IN (SELECT value FROM json_each(?2)) THEN 'admin' ELSE 'member' END
                 WHERE org_id=?1 AND removed_at IS NULL",
                params![org.id, serde_json::to_string(&after).map_err(internal)?],
            )
            .map_err(sql)?;
            let added = after
                .iter()
                .filter(|u| !before.contains(u))
                .cloned()
                .collect();
            let removed = before
                .iter()
                .filter(|u| !after.contains(u))
                .cloned()
                .collect();
            Ok((roster, Applied::Extended { added, removed }))
        }
        Err(OrgError::RosterFork { revision }) => {
            conn.execute(
                "INSERT OR IGNORE INTO relay_org_roster_forks(org_id,revision,roster_hash,roster_json,submitted_by_user_id,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6)",
                params![org.id, roster.revision as i64, hash, json, caller.user.id, now],
            )
            .map_err(sql)?;
            conn.execute(
                "UPDATE relay_orgs SET forked_at_revision=MIN(COALESCE(forked_at_revision,?2),?2) WHERE id=?1",
                params![org.id, revision as i64],
            )
            .map_err(sql)?;
            Ok((roster, Applied::Fork(revision)))
        }
        Err(error) => Err(org_error(error)),
    }
}

fn fork_response(revision: u64) -> Fail {
    fail(
        StatusCode::CONFLICT,
        "org_fork",
        &format!("Two different roster revisions {revision} are signed by admins; the organization is frozen"),
    )
}

/// Audit an applied revision and say whether it was a fork (which the caller
/// must commit and then refuse).
fn audit_roster(
    conn: &Connection,
    org: &Org,
    caller: &Caller,
    roster: &Roster,
    applied: &Applied,
) -> Option<u64> {
    let actor = Some(caller.user.id.as_str());
    let revision = roster.revision.to_string();
    match applied {
        Applied::Genesis => audit(
            conn,
            &org.id,
            actor,
            "roster.genesis",
            Some(&revision),
            json!({"revision": 1}),
        ),
        Applied::Extended { added, removed } => audit(
            conn,
            &org.id,
            actor,
            if roster.closed {
                "org.closed"
            } else {
                "roster.revision"
            },
            Some(&revision),
            json!({"revision": roster.revision, "addedAdmins": added, "removedAdmins": removed}),
        ),
        Applied::Unchanged => {}
        Applied::Fork(at) => {
            audit(
                conn,
                &org.id,
                actor,
                "roster.fork",
                Some(&revision),
                json!({"revision": at}),
            );
            return Some(*at);
        }
    }
    None
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RosterInput {
    roster: Value,
}

async fn submit_roster(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RosterInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = load_org(&conn, &org_id).ok_or_else(|| not_found("Organization"))?;
    // Anyone who is or was a member may offer a revision signed by their own
    // key; the chain decides whether it extends, repeats or forks it.
    let known = (org.first_admin.as_deref() == Some(caller.user.id.as_str())
        && org.first_admin_declined_at.is_none())
        || membership(&conn, &org.id, &caller.user.id).is_some();
    if !known {
        return Err(not_found("Organization"));
    }
    if org.disabled_at.is_some() {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "org_disabled",
            "The relay operator disabled this organization",
        ));
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let (roster, applied) = apply_roster(&tx, &org, &caller, &input.roster, None)?;
    let fork = audit_roster(&tx, &org, &caller, &roster, &applied);
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &org.id);
    if let Some(revision) = fork {
        return Err(fork_response(revision));
    }
    let org = load_org(&conn, &org.id).ok_or_else(|| not_found("Organization"))?;
    ok(json!({
        "org": org_json(&conn, &org, Some("admin")),
        "unchanged": matches!(applied, Applied::Unchanged),
        "rosterPin": {"revision": roster.revision, "rosterHash": records::roster_hash(&roster)},
    }))
}

// ---------------------------------------------------------------------------
// Orgs

pub(crate) fn org_json(conn: &Connection, org: &Org, role: Option<&str>) -> Value {
    let head_hash: Option<String> = conn
        .query_row(
            "SELECT roster_hash FROM relay_org_rosters WHERE org_id=?1 AND revision=?2",
            params![org.id, org.revision],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten();
    json!({
        "id": org.id,
        "name": org.name,
        "role": role,
        "state": org.state(),
        "awaitingGenesis": org.revision == 0,
        "rosterRevision": org.revision,
        "rosterHash": head_hash,
        "frozenAtRevision": org.forked_at,
        "closedAt": org.closed_at,
        "disabledAt": org.disabled_at,
        "requireSafetyCode": org.require_code,
        "createdAt": org.created_at,
    })
}

/// Orgs I am in (and the one I was named the first admin of, before its
/// genesis), and invitations waiting for me.
async fn list_orgs(headers: HeaderMap, State(state): State<Arc<AppState>>) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let rows: Vec<(String, Option<String>)> = conn
        .prepare(
            "SELECT o.id,m.role FROM relay_orgs o
             LEFT JOIN relay_org_members m ON m.org_id=o.id AND m.user_id=?1 AND m.removed_at IS NULL
             WHERE m.user_id IS NOT NULL
               OR (o.roster_revision=0 AND o.first_admin_user_id=?1 AND o.first_admin_declined_at IS NULL)
             ORDER BY o.name COLLATE NOCASE, o.id",
        )
        .and_then(|mut stmt| {
            stmt.query_map([&caller.user.id], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect()
        })
        .map_err(sql)?;
    let orgs: Vec<Value> = rows
        .iter()
        .filter_map(|(id, role)| {
            let org = load_org(&conn, id)?;
            let mut value = org_json(&conn, &org, role.as_deref());
            value["namedFirstAdmin"] = json!(role.is_none());
            if role.is_some() {
                let count = |sql: &str| -> i64 {
                    conn.query_row(sql, [&org.id], |row| row.get(0)).unwrap_or(0)
                };
                value["memberCount"] = json!(count(
                    "SELECT COUNT(*) FROM relay_org_members WHERE org_id=?1 AND removed_at IS NULL"
                ));
                value["projectCount"] = json!(count(
                    "SELECT COUNT(*) FROM relay_projects WHERE org_id=?1 AND closed_at IS NULL"
                ));
                let org_dev_count = count(
                    "SELECT COUNT(*) FROM relay_org_devices WHERE org_id=?1 AND revoked_at IS NULL",
                );
                let sb_count = count(
                    "SELECT COUNT(*) FROM relay_org_sandboxes WHERE org_id=?1 AND deleted_at IS NULL",
                );
                value["deviceCount"] = json!(org_dev_count + sb_count);
            }
            Some(value)
        })
        .collect();
    let invitations = invitations_for(&conn, &caller)?;
    ok(json!({"orgs": orgs, "invitations": invitations}))
}

async fn read_org(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = load_org(&conn, &org_id).ok_or_else(|| not_found("Organization"))?;
    let role = match membership(&conn, &org.id, &caller.user.id) {
        Some(m) if !m.removed => Some(m.role),
        _ if org.revision == 0
            && org.first_admin.as_deref() == Some(caller.user.id.as_str())
            && org.first_admin_declined_at.is_none() =>
        {
            None
        }
        _ => return Err(not_found("Organization")),
    };
    let mut value = org_json(&conn, &org, role.as_deref());
    let count = |sql: &str| -> i64 {
        conn.query_row(sql, [&org.id], |row| row.get(0))
            .unwrap_or(0)
    };
    value["memberCount"] = json!(count(
        "SELECT COUNT(*) FROM relay_org_members WHERE org_id=?1 AND removed_at IS NULL"
    ));
    value["projectCount"] = json!(count(
        "SELECT COUNT(*) FROM relay_projects WHERE org_id=?1 AND closed_at IS NULL"
    ));
    let org_dev_count =
        count("SELECT COUNT(*) FROM relay_org_devices WHERE org_id=?1 AND revoked_at IS NULL");
    let sb_count =
        count("SELECT COUNT(*) FROM relay_org_sandboxes WHERE org_id=?1 AND deleted_at IS NULL");
    value["deviceCount"] = json!(org_dev_count + sb_count);
    ok(value)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateOrgInput {
    name: Option<String>,
    require_safety_code: Option<bool>,
}

async fn update_org(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: UpdateOrgInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    let name = match input.name.as_deref() {
        Some(name) => Some(
            valid_name(name).ok_or_else(|| bad_request("Enter a name of 1 to 80 characters"))?,
        ),
        None => None,
    };
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let mut changes = serde_json::Map::new();
    if let Some(name) = &name {
        tx.execute(
            "UPDATE relay_orgs SET name=?2 WHERE id=?1",
            params![org.id, name],
        )
        .map_err(sql)?;
        changes.insert("renamed".into(), json!(true));
    }
    if let Some(require) = input.require_safety_code {
        tx.execute(
            "UPDATE relay_orgs SET require_safety_code=?2 WHERE id=?1",
            params![org.id, require],
        )
        .map_err(sql)?;
        changes.insert("requireSafetyCode".into(), json!(require));
    }
    if !changes.is_empty() {
        audit(
            &tx,
            &org.id,
            Some(&caller.user.id),
            "org.updated",
            None,
            Value::Object(changes),
        );
    }
    tx.commit().map_err(sql)?;
    let org = load_org(&conn, &org.id).ok_or_else(|| not_found("Organization"))?;
    ok(org_json(&conn, &org, Some("admin")))
}

/// Which certificates and owner approvals an org state carries.
#[derive(Default)]
pub(crate) struct StateView<'a> {
    /// Every certificate and approval (admins).
    pub(crate) all: bool,
    /// This user's own certificates, and approvals naming their key.
    pub(crate) member: Option<(&'a str, Option<&'a str>)>,
    /// Every certificate of these projects (those a device, or a device
    /// owner's devices, are attached to).
    pub(crate) projects: Vec<String>,
    /// Approvals of this owner's attachments.
    pub(crate) owner: Option<&'a str>,
    /// Approvals of this device's attachments.
    pub(crate) device: Option<&'a str>,
    /// Membership revocations of these projects (and of the member's own
    /// key); revocations of other kinds name no member and are always
    /// included. `all` includes every one.
    pub(crate) revocation_projects: Vec<String>,
    /// Channels with one of these projects at either end (`all`: every one).
    pub(crate) channel_projects: Vec<String>,
    /// Sandbox records, sandbox and provisioner revocations and the
    /// provisioner (docs/sandboxes.md, Frames).
    pub(crate) sandboxes: crate::sandboxes::Scope,
    /// Include the confirmed member list for a device with live org-level device records.
    pub(crate) org_device_members: bool,
}

/// The org state browsers verify, pin and push to devices, and the relay sends
/// in `relay.org-state`: the roster chain, fork evidence, revocations, the
/// certificates, revocations and owner approvals `view` selects. Every record
/// is the stored signed JSON, verbatim (revocations in `kind`, `subjectId`
/// order). Certificates are left out once their signer no longer counts
/// (`org_access::Signers::certificate_counts`); stored revocations are all
/// kept, whoever signed them.
pub(crate) fn state_value(
    conn: &Connection,
    org: &Org,
    view: &StateView,
) -> std::result::Result<Value, Fail> {
    let texts =
        |query: &str, args: &[&dyn rusqlite::ToSql]| -> std::result::Result<Vec<Value>, Fail> {
            let rows: Vec<String> = conn
                .prepare(query)
                .and_then(|mut stmt| stmt.query_map(args, |row| row.get(0))?.collect())
                .map_err(sql)?;
            Ok(rows
                .iter()
                .filter_map(|json| serde_json::from_str(json).ok())
                .collect())
        };
    let rosters = texts(
        "SELECT roster_json FROM relay_org_rosters WHERE org_id=?1 ORDER BY revision",
        &[&org.id],
    )?;
    let forks = texts(
        "SELECT roster_json FROM relay_org_roster_forks WHERE org_id=?1 ORDER BY revision, roster_hash",
        &[&org.id],
    )?;
    let member = view.member.map(|(user, _)| user);
    let member_key = view.member.and_then(|(_, key)| key);
    let mut signers = crate::org_access::Signers::default();
    // Stored revocations stay valid whoever signed them (they only narrow);
    // membership ones name a member's key, so others see only their projects'.
    let revocations: Vec<Value> = conn
        .prepare(
            "SELECT kind,subject_id,revocation_json FROM relay_org_revocations WHERE org_id=?1
             ORDER BY kind, subject_id",
        )
        .and_then(|mut stmt| {
            stmt.query_map([&org.id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(sql)?
        .into_iter()
        .filter(|(kind, subject, _)| {
            view.all
                || kind != "membership"
                || subject.split_once('/').is_some_and(|(project, key)| {
                    view.revocation_projects.iter().any(|p| p == project) || member_key == Some(key)
                })
        })
        .filter_map(|(_, _, json)| serde_json::from_str(&json).ok())
        .collect();
    let projects = serde_json::to_string(&view.projects).map_err(internal)?;
    let memberships = texts(
        "SELECT pm.certificate_json FROM relay_project_members pm JOIN relay_projects p ON p.id=pm.project_id
         WHERE p.org_id=?1 AND pm.removed_at IS NULL AND pm.certificate_json IS NOT NULL
           AND (?2 OR pm.user_id=?3 OR pm.project_id IN (SELECT value FROM json_each(?4)))
         ORDER BY pm.project_id, pm.user_id",
        &[&org.id, &view.all, &member, &projects],
    )?
    .into_iter()
    .filter(|value| {
        serde_json::from_value::<MembershipCertificate>(value.clone())
            .is_ok_and(|c| signers.certificate_counts(conn, &c))
    })
    .collect::<Vec<_>>();
    let approvals = texts(
        "SELECT ap.approval_json FROM relay_project_approvals ap
         JOIN relay_project_attachments a ON a.id=ap.attachment_id
         WHERE a.org_id=?1 AND a.revoked_at IS NULL
           AND (?2 OR a.owner_user_id=?3 OR a.device_id=?4 OR ap.member_account_key_id=?5)
         ORDER BY ap.attachment_id, ap.certificate_hash",
        &[&org.id, &view.all, &view.owner, &view.device, &member_key],
    )?;
    let channel_projects = serde_json::to_string(&view.channel_projects).map_err(internal)?;
    let channels = texts(
        "SELECT record_json FROM relay_project_channels WHERE org_id=?1
           AND (?2 OR project_a IN (SELECT value FROM json_each(?3))
                OR project_b IN (SELECT value FROM json_each(?3)))
         ORDER BY created_at, id",
        &[&org.id, &view.all, &channel_projects],
    )?;
    let mut value = json!({
        "orgId": org.id,
        "state": org.state(),
        "frozenAtRevision": org.forked_at,
        "rosters": rosters,
        "forks": forks,
        "revocations": revocations,
        "memberships": memberships,
        "approvals": approvals,
        "channels": channels,
    });
    if let Value::Object(map) = &mut value {
        map.extend(crate::sandboxes::state_parts(
            conn,
            &org.id,
            &view.sandboxes,
        )?);
        let has_members = map
            .get("members")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty());
        let dev_parts = crate::org_devices::state_parts(
            conn,
            &org.id,
            view.all,
            view.device,
            view.org_device_members && !has_members,
        )?;
        map.extend(dev_parts);
    }
    Ok(value)
}

/// What browsers verify, pin and push to devices: the roster chain, fork
/// evidence, revocations and certificates. Admins get all of them. A member
/// gets their own certificates and the membership revocations of their own
/// projects; as the owner of an attached device also every certificate and
/// membership revocation of the projects their devices are attached to, and
/// their attachments' approvals. Revocations of other kinds name no member
/// and go to everyone. An owner who left the org gets only their attachments,
/// to detach them.
async fn org_state(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = load_org(&conn, &org_id).ok_or_else(|| not_found("Organization"))?;
    let member = membership(&conn, &org.id, &caller.user.id).filter(|m| !m.removed);
    let attached = crate::org_access::owner_projects(&conn, &org.id, &caller.user.id)?;
    let Some(member) = member else {
        // An owner no longer in the org reads only what detaching needs.
        if attached.is_empty() {
            return Err(not_found("Organization"));
        }
        return ok(json!({
            "orgId": org.id,
            "state": org.state(),
            "frozenAtRevision": org.forked_at,
            "rosters": [], "forks": [], "revocations": [], "memberships": [], "approvals": [], "channels": [],
            "provisioner": null, "provisionerRevocations": [], "sandboxRecords": [], "sandboxRevocations": [], "members": [],
            "attachments": crate::org_access::owner_attachments(&conn, &org.id, &caller.user.id)?,
        }));
    };
    let mine: Vec<String> = conn
        .prepare(
            "SELECT pm.project_id FROM relay_project_members pm JOIN relay_projects p ON p.id=pm.project_id
             WHERE p.org_id=?1 AND pm.user_id=?2 AND pm.removed_at IS NULL",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![org.id, caller.user.id], |row| row.get(0))?
                .collect()
        })
        .map_err(sql)?;
    let mut revocation_projects = attached.clone();
    revocation_projects.extend(mine);
    // What the member's own devices verify: membership revocations of the
    // projects a channel links to theirs (project messaging senders).
    revocation_projects.extend(crate::project_peer::linked_projects(
        &conn, &org.id, &attached,
    ));
    let view = StateView {
        all: member.role == "admin",
        member: Some((caller.user.id.as_str(), member.key.as_deref())),
        channel_projects: revocation_projects.clone(),
        projects: attached,
        owner: Some(caller.user.id.as_str()),
        device: None,
        revocation_projects,
        sandboxes: if member.role == "admin" {
            crate::sandboxes::Scope::All
        } else {
            crate::sandboxes::Scope::Assigned(caller.user.id.clone())
        },
        org_device_members: member.role == "admin",
    };
    ok(state_value(&conn, &org, &view)?)
}

// ---------------------------------------------------------------------------
// Members

async fn list_members(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, m) = member_org(&conn, &caller, &org_id)?;
    let admin = m.role == "admin";
    // Members see who is in the org and their role; admins also see the
    // confirmed key and the key the member's vault holds now, with its public
    // key, which admins' browsers put in the certificates and roster revisions
    // they sign (after checking it hashes to the confirmed key).
    let members: Vec<Value> = conn
        .prepare(
            "SELECT m.user_id,u.username,m.role,m.account_key_id,m.joined_at,v.account_key_id,v.account_public_key
             FROM relay_org_members m
             JOIN relay_users u ON u.id=m.user_id
             LEFT JOIN relay_account_vaults v ON v.user_id=m.user_id
             WHERE m.org_id=?1 AND m.removed_at IS NULL ORDER BY u.username COLLATE NOCASE",
        )
        .and_then(|mut stmt| {
            stmt.query_map([&org.id], |row| {
                let mut value = json!({
                    "userId": row.get::<_, String>(0)?,
                    "username": row.get::<_, String>(1)?,
                    "role": row.get::<_, String>(2)?,
                });
                if admin {
                    value["accountKeyId"] = json!(row.get::<_, Option<String>>(3)?);
                    value["joinedAt"] = json!(row.get::<_, String>(4)?);
                    value["currentAccountKeyId"] = json!(row.get::<_, Option<String>>(5)?);
                    value["accountPublicKey"] = json!(row.get::<_, Option<String>>(6)?);
                }
                Ok(value)
            })?
            .collect()
        })
        .map_err(sql)?;
    ok(json!({"members": members}))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveMemberInput {
    roster: Option<Value>,
    #[serde(default)]
    revocations: Vec<Value>,
}

/// The live, certified project memberships of a user in an org:
/// `(projectId, accountKeyId, issuedAt)`.
fn certified_memberships(
    conn: &Connection,
    org: &str,
    user: &str,
) -> std::result::Result<Vec<(String, String, i64)>, Fail> {
    conn.prepare(
        "SELECT pm.project_id,pm.account_key_id,pm.certificate_issued_at FROM relay_project_members pm
         JOIN relay_projects p ON p.id=pm.project_id
         WHERE p.org_id=?1 AND pm.user_id=?2 AND pm.removed_at IS NULL
           AND pm.certificate_json IS NOT NULL AND p.closed_at IS NULL",
    )
    .and_then(|mut stmt| {
        stmt.query_map(params![org, user], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect()
    })
    .map_err(sql)
}

/// Verify an admin-signed revocation from `caller` against the stored chain.
pub(crate) fn verified_revocation(
    chain: &VerifiedChain,
    caller: &Caller,
    value: &Value,
) -> std::result::Result<(OrgRevocation, String), Fail> {
    let (revocation, json) = record::<OrgRevocation>(value)?;
    if revocation.signer_account_key_id != caller.key_id {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "signer_not_caller",
            "Sign the revocation with your own account key",
        ));
    }
    // Sandbox and provisioner revocations are checked against the sandbox's
    // records and kept as tombstones (`sandboxes::verify_revocation`); only
    // the revocations batch and the sandbox routes take them.
    if matches!(
        revocation.kind,
        RevocationKind::Sandbox | RevocationKind::Provisioner
    ) {
        return Err(bad_request(
            "Send sandbox and provisioner revocations to the revocations batch or the sandbox routes",
        ));
    }
    records::verify_revocation(chain, &revocation).map_err(org_error)?;
    // A new revocation needs an admin of the head, like on a device; stored
    // ones stay valid after their signer leaves, and the removing admin
    // re-signs pending ones (the newest per subject is kept).
    if !chain.is_admin(&revocation.signer_account_key_id) {
        return Err(org_error(OrgError::SignerNotAdmin));
    }
    if revocation.revoked_at > now_ms() + CLOCK_SKEW_MS {
        return Err(org_error(OrgError::InvalidField("revokedAt")));
    }
    Ok((revocation, json))
}

/// Store a revocation. Per subject the newest `revokedAt` is kept: a later
/// membership revocation ends everything an earlier one ended.
pub(crate) fn store_revocation(
    conn: &Connection,
    revocation: &OrgRevocation,
    json: &str,
) -> std::result::Result<(), Fail> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_org_revocations WHERE org_id=?1",
            [&revocation.org_id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_revocations WHERE org_id=?1 AND kind=?2 AND subject_id=?3)",
            params![revocation.org_id, revocation.kind.as_str(), revocation.subject_id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if !exists && count >= MAX_REVOCATIONS {
        return Err(fail(
            StatusCode::CONFLICT,
            "revocation_limit",
            "This organization holds the most revocations a device accepts",
        ));
    }
    conn.execute(
        "INSERT INTO relay_org_revocations(org_id,kind,subject_id,revocation_json,revoked_at,created_at)
         VALUES (?1,?2,?3,?4,?5,?6)
         ON CONFLICT(org_id,kind,subject_id) DO UPDATE SET revocation_json=excluded.revocation_json,
           revoked_at=excluded.revoked_at,created_at=excluded.created_at
         WHERE excluded.revoked_at>relay_org_revocations.revoked_at",
        params![
            revocation.org_id,
            revocation.kind.as_str(),
            revocation.subject_id,
            json,
            revocation.revoked_at,
            now_rfc3339()
        ],
    )
    .map_err(sql)?;
    Ok(())
}

/// Revocations given for a removal must cover every certified project
/// membership the person has; they are verified and stored.
fn revoke_memberships(
    conn: &Connection,
    org: &Org,
    caller: &Caller,
    user: &str,
    values: &[Value],
) -> std::result::Result<usize, Fail> {
    if values.len() > MAX_BATCH {
        return Err(bad_request("Too many revocations in one request"));
    }
    let certified = certified_memberships(conn, &org.id, user)?;
    let chain = chain(conn, org)?;
    let mut given = Vec::new();
    for value in values {
        given.push(verified_revocation(&chain, caller, value)?);
    }
    for (project, key, issued_at) in &certified {
        let subject = membership_subject(project, key);
        let covered = given.iter().any(|(r, _)| {
            r.kind == RevocationKind::Membership
                && r.subject_id == subject
                && r.revoked_at > *issued_at
        });
        if !covered {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "revocation_required",
                "Sign a membership revocation for each project this person is in",
            ));
        }
    }
    for (revocation, json) in &given {
        store_revocation(conn, revocation, json)?;
    }
    Ok(given.len())
}

fn end_membership(conn: &Connection, org: &str, user: &str) -> std::result::Result<(), Fail> {
    let now = now_rfc3339();
    conn.execute(
        "UPDATE relay_org_members SET removed_at=?3,role='member' WHERE org_id=?1 AND user_id=?2",
        params![org, user, now],
    )
    .map_err(sql)?;
    conn.execute(
        "UPDATE relay_project_members SET removed_at=?3 WHERE user_id=?2 AND removed_at IS NULL
           AND project_id IN (SELECT id FROM relay_projects WHERE org_id=?1)",
        params![org, user, now],
    )
    .map_err(sql)?;
    conn.execute(
        "UPDATE relay_org_invitations SET status='cancelled' WHERE org_id=?1 AND invited_user_id=?2
           AND status IN ('sent','accepted')",
        params![org, user],
    )
    .map_err(sql)?;
    conn.execute(
        "UPDATE relay_org_admin_invitations SET status='cancelled', responded_at=?3
         WHERE org_id=?1 AND target_user_id=?2 AND status='pending'",
        params![org, user, now],
    )
    .map_err(sql)?;
    Ok(())
}

/// Remove an admin's admin role with a revision listing everyone else.
fn drop_admin(
    conn: &Connection,
    org: &Org,
    caller: &Caller,
    user: &str,
    roster: Option<&Value>,
) -> std::result::Result<Option<u64>, Fail> {
    let chain = chain(conn, org)?;
    let head = chain.head();
    if !head.admins.iter().any(|a| a.user_id == user) {
        return Ok(None);
    }
    let others: Vec<String> = head
        .admins
        .iter()
        .filter(|a| a.user_id != user)
        .map(|a| a.user_id.clone())
        .collect();
    if others.is_empty() {
        return Err(fail(
            StatusCode::CONFLICT,
            "last_admin",
            "The last admin cannot leave; add another admin first",
        ));
    }
    let Some(roster) = roster else {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "roster_required",
            "Removing an admin needs a signed roster revision without them",
        ));
    };
    let (roster, applied) = apply_roster(conn, org, caller, roster, Some(&others))?;
    if matches!(applied, Applied::Unchanged) {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "roster_required",
            "Removing an admin needs a new roster revision without them",
        ));
    }
    Ok(audit_roster(conn, org, caller, &roster, &applied))
}

async fn remove_member(
    Path((org_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RemoveMemberInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    match membership(&conn, &org.id, &user_id) {
        Some(m) if !m.removed => {}
        _ => return Err(not_found("Member")),
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    if let Some(fork) = drop_admin(&tx, &org, &caller, &user_id, input.roster.as_ref())? {
        tx.commit().map_err(sql)?;
        crate::org_access::schedule_org_push(&state, &org.id);
        return Err(fork_response(fork));
    }
    let revoked = revoke_memberships(&tx, &org, &caller, &user_id, &input.revocations)?;
    end_membership(&tx, &org.id, &user_id)?;
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "member.removed",
        Some(&user_id),
        json!({"revocations": revoked}),
    );
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"ok": true}))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeaveInput {
    roster: Option<Value>,
}

/// A member leaves. An admin signs the roster revision without themselves; the
/// last admin cannot leave. Certificates of the leaver's project memberships
/// stay valid on devices until an admin signs their revocation (listed as
/// `revocationPending` to admins).
async fn leave_org(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: LeaveInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, _) = member_org(&conn, &caller, &org_id)?;
    let tx = conn.unchecked_transaction().map_err(sql)?;
    if org.revision > 0 && org.closed_at.is_none() {
        if let Some(fork) = drop_admin(&tx, &org, &caller, &caller.user.id, input.roster.as_ref())?
        {
            tx.commit().map_err(sql)?;
            crate::org_access::schedule_org_push(&state, &org.id);
            return Err(fork_response(fork));
        }
    }
    end_membership(&tx, &org.id, &caller.user.id)?;
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "member.left",
        Some(&caller.user.id),
        Value::Null,
    );
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"ok": true}))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CodeInput {
    safety_code: Option<String>,
}

/// Check a typed safety code against an account key. `required` follows the
/// org's `requireSafetyCode`; a code that is given is always checked.
fn check_code(
    key: &str,
    code: Option<&str>,
    required: bool,
    whose: &str,
) -> std::result::Result<bool, Fail> {
    match code {
        Some(code) => {
            if share_verification::normalize_code(code)
                != share_verification::normalize_code(&share_verification::safety_code(key))
            {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "safety_code_mismatch",
                    &format!("This code does not match {whose} account key."),
                ));
            }
            Ok(true)
        }
        None if required => Err(fail(
            StatusCode::BAD_REQUEST,
            "safety_code_required",
            &format!("Enter the safety code of {whose} account key."),
        )),
        None => Ok(false),
    }
}

/// An admin confirms a member's current account key by its safety code, for
/// example after the member started their account over.
async fn confirm_member(
    Path((org_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: CodeInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    match membership(&conn, &org.id, &user_id) {
        Some(m) if !m.removed => {}
        _ => return Err(not_found("Member")),
    }
    let (key, _) = account_key(&conn, &user_id).ok_or_else(|| {
        fail(
            StatusCode::CONFLICT,
            "recipient_account_missing",
            "This member has no account key.",
        )
    })?;
    let verified = check_code(&key, input.safety_code.as_deref(), true, "the member's")?;
    conn.execute(
        "UPDATE relay_org_members SET account_key_id=?3 WHERE org_id=?1 AND user_id=?2",
        params![org.id, user_id, key],
    )
    .map_err(sql)?;
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "member.key_confirmed",
        Some(&user_id),
        json!({"verified": verified}),
    );
    // A provisioner's owner confirmed under another key no longer holds the
    // delegation's key: the push retires it (`sandboxes::retire_stale`).
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"userId": user_id, "accountKeyId": key}))
}

// ---------------------------------------------------------------------------
// Invitations

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InvitedProject {
    project_id: String,
    role: ProjectRole,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InviteInput {
    login: String,
    role: String,
    #[serde(default)]
    projects: Vec<InvitedProject>,
}

const LIVE: &str = "status IN ('sent','accepted') AND expires_at>?";

/// Invite a person by username or email. The answer is the same whether the
/// login names an account or not, and whether they are already in the org: an
/// unknown login is kept as an invitation nobody can accept, so the admins'
/// invitation list does not tell them apart either.
async fn invite(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: InviteInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    let login = input.login.trim().to_ascii_lowercase();
    if login.is_empty() || login.len() > 254 || login.chars().any(char::is_control) {
        return Err(bad_request("Enter a username or email"));
    }
    if !matches!(input.role.as_str(), "admin" | "member") {
        return Err(bad_request("role must be admin or member"));
    }
    if input.projects.len() > MAX_INVITATION_PROJECTS {
        return Err(bad_request("Too many projects"));
    }
    for project in &input.projects {
        let open: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM relay_projects WHERE id=?1 AND org_id=?2 AND closed_at IS NULL)",
                params![project.project_id, org.id],
                |row| row.get(0),
            )
            .map_err(sql)?;
        if !open {
            return Err(not_found("Project"));
        }
    }
    let now = now_rfc3339();
    let live: i64 = conn
        .query_row(
            &format!(
                "SELECT COUNT(*) FROM relay_org_invitations WHERE org_id=?1 AND {}",
                LIVE.replace('?', "?2")
            ),
            params![org.id, now],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if live >= MAX_LIVE_INVITATIONS {
        return Err(fail(
            StatusCode::TOO_MANY_REQUESTS,
            "invitation_limit",
            "Too many invitations are waiting; cancel some first",
        ));
    }
    let target: Option<String> = conn
        .query_row(
            "SELECT id FROM relay_users WHERE enabled=1 AND role='user' AND (username=?1 OR email=?1)",
            [&login],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    let duplicate = match &target {
        Some(user) => {
            let member = membership(&conn, &org.id, user).is_some_and(|m| !m.removed);
            let waiting: bool = conn
                .query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM relay_org_invitations WHERE org_id=?1 AND invited_user_id=?2 AND {})",
                        LIVE.replace('?', "?3")
                    ),
                    params![org.id, user, now],
                    |row| row.get(0),
                )
                .map_err(sql)?;
            member || waiting
        }
        None => conn
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM relay_org_invitations WHERE org_id=?1 AND invited_login=?2 AND {})",
                    LIVE.replace('?', "?3")
                ),
                params![org.id, login, now],
                |row| row.get(0),
            )
            .map_err(sql)?,
    };
    if !duplicate {
        let id = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO relay_org_invitations(id,org_id,invited_login,invited_user_id,invited_by_user_id,role,project_ids,status,created_at,expires_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,'sent',?8,?9)",
            params![
                id,
                org.id,
                login,
                target,
                caller.user.id,
                input.role,
                serde_json::to_string(&input.projects).map_err(internal)?,
                now,
                rfc3339_in_days(INVITATION_DAYS)
            ],
        )
        .map_err(sql)?;
        audit(
            &conn,
            &org.id,
            Some(&caller.user.id),
            "invitation.sent",
            Some(&id),
            json!({"role": input.role}),
        );
    }
    Ok((StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response())
}

fn effective_status(status: &str, expires_at: &str, now: &str) -> String {
    if matches!(status, "sent" | "accepted") && expires_at <= now {
        "expired".into()
    } else {
        status.into()
    }
}

async fn list_org_invitations(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let now = now_rfc3339();
    let items: Vec<Value> = conn
        .prepare(
            "SELECT i.id,i.invited_login,i.role,i.project_ids,i.status,i.created_at,i.accepted_at,i.approved_at,
                    i.verified_at,i.invitee_verified_at,i.expires_at,inv.username,
                    CASE WHEN i.status IN ('accepted','approved') THEN i.invited_user_id END,
                    CASE WHEN i.status IN ('accepted','approved') THEN u.username END
             FROM relay_org_invitations i
             LEFT JOIN relay_users inv ON inv.id=i.invited_by_user_id
             LEFT JOIN relay_users u ON u.id=i.invited_user_id
             WHERE i.org_id=?1 ORDER BY i.created_at DESC, i.id LIMIT 500",
        )
        .and_then(|mut stmt| {
            stmt.query_map([&org.id], |row| {
                let status: String = row.get(4)?;
                let expires: String = row.get(10)?;
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "login": row.get::<_, String>(1)?,
                    "role": row.get::<_, String>(2)?,
                    "projects": serde_json::from_str::<Value>(&row.get::<_, String>(3)?).unwrap_or(json!([])),
                    "status": effective_status(&status, &expires, &now),
                    "createdAt": row.get::<_, String>(5)?,
                    "acceptedAt": row.get::<_, Option<String>>(6)?,
                    "approvedAt": row.get::<_, Option<String>>(7)?,
                    "verifiedAt": row.get::<_, Option<String>>(8)?,
                    "inviteeVerifiedAt": row.get::<_, Option<String>>(9)?,
                    "expiresAt": expires,
                    "invitedByUsername": row.get::<_, Option<String>>(11)?,
                    "userId": row.get::<_, Option<String>>(12)?,
                    "username": row.get::<_, Option<String>>(13)?,
                }))
            })?
            .collect()
        })
        .map_err(sql)?;
    ok(json!({"invitations": items}))
}

async fn cancel_invitation(
    Path((org_id, id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let changed = conn
        .execute(
            "UPDATE relay_org_invitations SET status='cancelled' WHERE id=?1 AND org_id=?2 AND status IN ('sent','accepted')",
            params![id, org.id],
        )
        .map_err(sql)?;
    if changed == 0 {
        return Err(not_found("Invitation"));
    }
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "invitation.cancelled",
        Some(&id),
        Value::Null,
    );
    ok(json!({"ok": true}))
}

/// The org's current admins as an invitee checks them: who they are and the
/// keys whose safety codes they compare.
pub(crate) fn roster_admins(
    conn: &Connection,
    org: &Org,
) -> std::result::Result<(Value, Value), Fail> {
    let chain = chain(conn, org)?;
    let admins: Vec<Value> = chain
        .head()
        .admins
        .iter()
        .map(|a| {
            let username: Option<String> = conn
                .query_row(
                    "SELECT username FROM relay_users WHERE id=?1",
                    [&a.user_id],
                    |row| row.get(0),
                )
                .optional()
                .ok()
                .flatten();
            json!({
                "userId": a.user_id,
                "username": username,
                "label": a.label,
                "accountKeyId": a.account_key_id,
                "accountPublicKey": a.account_public_key,
            })
        })
        .collect();
    Ok((json!(admins), json!(chain.head_pin())))
}

fn invitations_for(conn: &Connection, caller: &Caller) -> std::result::Result<Vec<Value>, Fail> {
    let now = now_rfc3339();
    let rows: Vec<(String, String, String, String, Option<String>, String)> = conn
        .prepare(
            "SELECT i.id,i.org_id,i.role,i.status,inv.username,i.expires_at FROM relay_org_invitations i
             LEFT JOIN relay_users inv ON inv.id=i.invited_by_user_id
             WHERE i.invited_user_id=?1 AND i.status IN ('sent','accepted') AND i.expires_at>?2
             ORDER BY i.created_at DESC",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![caller.user.id, now], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?))
            })?
            .collect()
        })
        .map_err(sql)?;
    let mut out = Vec::new();
    for (id, org_id, role, status, by, expires) in rows {
        let Some(org) = load_org(conn, &org_id) else {
            continue;
        };
        if org.writable().is_err() {
            continue;
        }
        let (admins, pin) = roster_admins(conn, &org)?;
        out.push(json!({
            "id": id,
            "orgId": org.id,
            "orgName": org.name,
            "role": role,
            "status": status,
            "invitedByUsername": by,
            "expiresAt": expires,
            "requireSafetyCode": org.require_code,
            "admins": admins,
            "rosterPin": pin,
        }));
    }
    Ok(out)
}

async fn my_invitations(headers: HeaderMap, State(state): State<Arc<AppState>>) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    ok(json!({"invitations": invitations_for(&conn, &caller)?}))
}

/// A live invitation addressed to the caller, with its org.
fn my_invitation(
    conn: &Connection,
    caller: &Caller,
    id: &str,
    status: &str,
) -> std::result::Result<(Org, String), Fail> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT org_id,role FROM relay_org_invitations WHERE id=?1 AND invited_user_id=?2 AND status=?3 AND expires_at>?4",
            params![id, caller.user.id, status, now_rfc3339()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sql)?;
    let (org_id, role) = row.ok_or_else(|| not_found("Invitation"))?;
    let org = load_org(conn, &org_id).ok_or_else(|| not_found("Invitation"))?;
    org.writable()?;
    Ok((org, role))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AcceptInput {
    admin_account_key_id: Option<String>,
    safety_code: Option<String>,
    roster_pin: Option<records::RosterPin>,
}

/// The invitee accepts, confirming one admin's safety code (the mutual half of
/// the check). The answer carries the roster chain for the invitee's browser
/// to verify and pin.
async fn accept_invitation(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: AcceptInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, _) = my_invitation(&conn, &caller, &id, "sent")?;
    let chain = chain(&conn, &org)?;
    if let Some(pin) = &input.roster_pin {
        if chain.check_pin(pin).is_err() || pin.revision != chain.head().revision {
            return Err(fail(
                StatusCode::CONFLICT,
                "roster_changed",
                "The organization's admins changed; check their safety codes again",
            ));
        }
    }
    let verified = match input.admin_account_key_id.as_deref() {
        Some(key) => {
            if !chain.is_admin(key) {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    "not_an_admin",
                    "That key is not one of the organization's admins",
                ));
            }
            check_code(key, input.safety_code.as_deref(), true, "the admin's")?
        }
        None if org.require_code => {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "safety_code_required",
                "Enter the safety code of one of the organization's admins.",
            ))
        }
        None => false,
    };
    let now = now_rfc3339();
    conn.execute(
        "UPDATE relay_org_invitations SET status='accepted',accepted_at=?2,accepted_account_key_id=?3,
           invitee_verified_at=CASE WHEN ?4 THEN ?2 END WHERE id=?1",
        params![id, now, caller.key_id, verified],
    )
    .map_err(sql)?;
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "invitation.accepted",
        Some(&id),
        json!({"verified": verified}),
    );
    let rosters: Vec<Value> = chain
        .revisions()
        .iter()
        .filter_map(|r| serde_json::to_value(r).ok())
        .collect();
    ok(json!({
        "id": id,
        "status": "accepted",
        "orgId": org.id,
        "rosters": rosters,
        "rosterPin": chain.head_pin(),
    }))
}

async fn decline_invitation(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let row: Option<String> = conn
        .query_row(
            "SELECT org_id FROM relay_org_invitations WHERE id=?1 AND invited_user_id=?2 AND status IN ('sent','accepted')",
            params![id, caller.user.id],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)?;
    let org = row.ok_or_else(|| not_found("Invitation"))?;
    conn.execute(
        "UPDATE relay_org_invitations SET status='declined' WHERE id=?1",
        [&id],
    )
    .map_err(sql)?;
    audit(
        &conn,
        &org,
        Some(&caller.user.id),
        "invitation.declined",
        Some(&id),
        Value::Null,
    );
    ok(json!({"id": id, "status": "declined"}))
}

/// An accepted invitation of the admin's org: `(userId, acceptedKey, role, projects)`.
fn accepted_invitation(
    conn: &Connection,
    org: &Org,
    id: &str,
) -> std::result::Result<(String, Option<String>, String, Value), Fail> {
    conn.query_row(
        "SELECT invited_user_id,accepted_account_key_id,role,project_ids FROM relay_org_invitations
         WHERE id=?1 AND org_id=?2 AND status='accepted' AND expires_at>?3 AND invited_user_id IS NOT NULL",
        params![id, org.id, now_rfc3339()],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or(json!([])),
            ))
        },
    )
    .optional()
    .map_err(sql)?
    .ok_or_else(|| not_found("Invitation"))
}

async fn invitation_account(
    Path((org_id, id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let (user, _, _, _) = accepted_invitation(&conn, &org, &id)?;
    let (key, public) = account_key(&conn, &user).ok_or_else(|| {
        fail(
            StatusCode::NOT_FOUND,
            "recipient_account_missing",
            "Account key is not available",
        )
    })?;
    ok(json!({"accountKeyId": key, "accountPublicKey": public}))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApproveInput {
    safety_code: Option<String>,
    /// Roster revision n+1 adding the invitee as an admin, signed by the
    /// approving admin. Only for an invitation whose role is `admin`.
    roster: Option<Value>,
}

/// The admin confirms the invitee's safety code; the invitee becomes a member
/// whose account key is the one confirmed.
///
/// An invitation with role `admin` said "join as admin", so the invitee's
/// acceptance is their consent: the approving admin may send `roster`, the
/// next revision adding exactly this invitee (with the key they accepted with)
/// to the head's admins, and it is committed in the same step. This is the
/// only way a revision adds an admin without an admin invitation
/// (`apply_roster`); it is bound to this accepted admin-role invitation and
/// nothing else. Without `roster` the invitee joins as a member.
async fn approve_invitation(
    Path((org_id, id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: ApproveInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    let (user, accepted_key, role, projects) = accepted_invitation(&conn, &org, &id)?;
    if membership(&conn, &org.id, &user).is_some_and(|m| !m.removed) {
        return Err(fail(
            StatusCode::CONFLICT,
            "already_member",
            "This person is already a member",
        ));
    }
    let current = account_key(&conn, &user).map(|(key, _)| key);
    let key =
        match (&current, &accepted_key) {
            (Some(current), Some(accepted)) if current == accepted => current.clone(),
            (None, _) => {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "recipient_account_missing",
                    "The invitee has no account key.",
                ))
            }
            _ => return Err(fail(
                StatusCode::CONFLICT,
                "account_key_changed",
                "The invitee's account key changed after they accepted; ask them to accept again.",
            )),
        };
    if input.roster.is_some() && role != "admin" {
        return Err(fail(
            StatusCode::CONFLICT,
            "admin_invitation_required",
            "This invitation asks them to join as a member; invite them to become an admin after they join",
        ));
    }
    let verified = check_code(
        &key,
        input.safety_code.as_deref(),
        org.require_code,
        "the invitee's",
    )?;
    let now = now_rfc3339();
    let tx = conn.unchecked_transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO relay_org_members(org_id,user_id,role,account_key_id,joined_at) VALUES (?1,?2,'member',?3,?4)
         ON CONFLICT(org_id,user_id) DO UPDATE SET role='member',account_key_id=excluded.account_key_id,
           joined_at=excluded.joined_at,removed_at=NULL",
        params![org.id, user, key, now],
    )
    .map_err(sql)?;
    let promoted = match &input.roster {
        Some(value) => Some(approve_as_admin(&tx, &org, &caller, value, &user, &key)?),
        None => None,
    };
    tx.execute(
        "UPDATE relay_org_invitations SET status='approved',approved_at=?2,verified_at=CASE WHEN ?3 THEN ?2 END WHERE id=?1",
        params![id, now, verified],
    )
    .map_err(sql)?;
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "invitation.approved",
        Some(&id),
        json!({"verified": verified}),
    );
    let joined_as = if promoted.is_some() {
        "admin"
    } else {
        "member"
    };
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "member.added",
        Some(&user),
        json!({"role": joined_as}),
    );
    if let Some((roster, applied)) = &promoted {
        audit_roster(&tx, &org, &caller, roster, applied);
    }
    tx.commit().map_err(sql)?;
    if promoted.is_some() {
        crate::org_access::schedule_org_push(&state, &org.id);
    }
    let verified_at: Option<String> = conn
        .query_row(
            "SELECT verified_at FROM relay_org_invitations WHERE id=?1",
            [&id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    let mut answer = json!({
        "id": id,
        "status": "approved",
        "userId": user,
        "role": joined_as,
        "accountKeyId": key,
        "verifiedAt": verified_at,
        "invitedRole": role,
        "projects": projects,
    });
    if let Some((roster, _)) = &promoted {
        answer["rosterPin"] =
            json!({"revision": roster.revision, "rosterHash": records::roster_hash(roster)});
    }
    ok(answer)
}

/// Commit the revision that makes the invitee of an accepted admin-role
/// invitation an admin, inside the approval's transaction (the invitee is
/// already a member with `key`). It must follow the head directly (a moved
/// head is `409 roster_changed`, never a fork), keep every admin of the head
/// as they are and add only this invitee with the key they accepted with.
fn approve_as_admin(
    conn: &Connection,
    org: &Org,
    caller: &Caller,
    value: &Value,
    user: &str,
    key: &str,
) -> std::result::Result<(Roster, Applied), Fail> {
    let (roster, _) = record::<Roster>(value)?;
    let chain = chain(conn, org)?;
    let head = chain.head();
    if roster.revision != head.revision + 1
        || roster.prev_hash.as_deref() != Some(chain.head_hash())
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "roster_changed",
            "The organization's admin list changed; approve again",
        ));
    }
    let mut want: Vec<(&str, &str)> = head
        .admins
        .iter()
        .map(|a| (a.user_id.as_str(), a.account_key_id.as_str()))
        .collect();
    want.push((user, key));
    want.sort();
    let mut got: Vec<(&str, &str)> = roster
        .admins
        .iter()
        .map(|a| (a.user_id.as_str(), a.account_key_id.as_str()))
        .collect();
    got.sort();
    if roster.closed || head.admins.iter().any(|a| a.user_id == user) || want != got {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "roster_mismatch",
            "The roster revision must only add this invitee as an admin",
        ));
    }
    let expected: Vec<String> = want.iter().map(|(u, _)| u.to_string()).collect();
    let (roster, applied) = apply_roster(conn, org, caller, value, Some(&expected))?;
    if !matches!(applied, Applied::Extended { .. }) {
        return Err(fail(
            StatusCode::CONFLICT,
            "roster_changed",
            "The organization's admin list changed; approve again",
        ));
    }
    Ok((roster, applied))
}

// ---------------------------------------------------------------------------
// First-admin genesis decline & member-to-admin promotion invitations

/// The named first admin declines to initialize the org's genesis roster.
async fn decline_genesis(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = load_org(&conn, &org_id).ok_or_else(|| not_found("Organization"))?;
    if org.revision != 0
        || org.first_admin.as_deref() != Some(caller.user.id.as_str())
        || org.first_admin_declined_at.is_some()
        || org.disabled_at.is_some()
        || org.closed_at.is_some()
    {
        return Err(not_found("Organization"));
    }
    let now = now_rfc3339();
    conn.execute(
        "UPDATE relay_orgs SET first_admin_declined_at=?2
         WHERE id=?1 AND roster_revision=0 AND first_admin_user_id=?3 AND first_admin_declined_at IS NULL",
        params![org.id, now, caller.user.id],
    )
    .map_err(sql)?;
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "roster.genesis_declined",
        Some(&caller.user.id),
        Value::Null,
    );
    ok(json!({ "orgId": org.id, "status": "declined", "declinedAt": now }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdminInvitationInput {
    target_user_id: String,
    roster: Value,
}

fn effective_admin_invite_status(status: &str, expires_at: &str, now: &str) -> String {
    if status == "pending" && expires_at <= now {
        "expired".into()
    } else {
        status.into()
    }
}

/// Lists pending and recent admin promotion invitations for an org (admins only).
async fn list_admin_invitations(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let now = now_rfc3339();
    let items: Vec<Value> = conn
        .prepare(
            "SELECT a.id,a.target_user_id,u.username,a.invited_by_user_id,inv.username,
                    a.roster_revision,a.roster_hash,a.status,a.created_at,a.responded_at,a.expires_at
             FROM relay_org_admin_invitations a
             JOIN relay_users u ON u.id=a.target_user_id
             LEFT JOIN relay_users inv ON inv.id=a.invited_by_user_id
             WHERE a.org_id=?1 ORDER BY a.created_at DESC, a.id LIMIT 200",
        )
        .and_then(|mut stmt| {
            stmt.query_map([&org.id], |row| {
                let status: String = row.get(7)?;
                let expires_at: String = row.get(10)?;
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "orgId": org.id,
                    "targetUserId": row.get::<_, String>(1)?,
                    "targetUsername": row.get::<_, String>(2)?,
                    "invitedByUserId": row.get::<_, Option<String>>(3)?,
                    "invitedByUsername": row.get::<_, Option<String>>(4)?,
                    "rosterRevision": row.get::<_, i64>(5)?,
                    "rosterHash": row.get::<_, String>(6)?,
                    "status": effective_admin_invite_status(&status, &expires_at, &now),
                    "createdAt": row.get::<_, String>(8)?,
                    "respondedAt": row.get::<_, Option<String>>(9)?,
                    "expiresAt": expires_at,
                }))
            })?
            .collect()
        })
        .map_err(sql)?;
    ok(json!({ "adminInvitations": items }))
}

/// An existing admin pre-signs `revision n+1` adding `targetUserId` to the admin
/// list. The relay verifies it validly extends the current head without
/// committing it to `relay_org_rosters` yet, storing it as `status = 'pending'`
/// until the target member explicitly accepts in their Site Inbox.
async fn create_admin_invitation(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: AdminInvitationInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;

    let target_member = match membership(&conn, &org.id, &input.target_user_id) {
        Some(m) if !m.removed => m,
        _ => return Err(not_found("Member")),
    };
    let Some(target_key) = target_member.key.clone() else {
        return Err(fail(
            StatusCode::CONFLICT,
            "member_unconfirmed",
            "Confirm this member's account key before inviting them to become an admin",
        ));
    };

    let (roster, json) = record::<Roster>(&input.roster)?;
    if roster.org_id != org.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    if roster.signer_account_key_id != caller.key_id {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "signer_not_caller",
            "Sign the roster with your own account key",
        ));
    }
    if roster.closed {
        return Err(bad_request(
            "An admin promotion invitation cannot close the organization",
        ));
    }

    let mut chain = chain(&conn, &org)?;
    let before: Vec<String> = chain
        .head()
        .admins
        .iter()
        .map(|a| a.user_id.clone())
        .collect();
    if before.iter().any(|uid| uid == &input.target_user_id) {
        return Err(fail(
            StatusCode::CONFLICT,
            "already_admin",
            "This member is already an admin",
        ));
    }
    match chain.accept(&roster) {
        Ok(ChainUpdate::Extended) => {}
        Ok(ChainUpdate::Unchanged) => {
            return Err(fail(
                StatusCode::CONFLICT,
                "roster_changed",
                "The roster revision must extend the current head",
            ));
        }
        Err(error) => return Err(org_error(error)),
    }

    // Verify that this pre-signed revision ONLY adds `targetUserId` (with their
    // confirmed key) and keeps all existing admins intact.
    let mut expected_admins = before.clone();
    expected_admins.push(input.target_user_id.clone());
    expected_admins.sort();
    let mut actual_admins: Vec<String> = roster.admins.iter().map(|a| a.user_id.clone()).collect();
    actual_admins.sort();
    if actual_admins != expected_admins {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "roster_mismatch",
            "The pre-signed roster revision must only add this member as an admin",
        ));
    }
    for admin in &roster.admins {
        match membership(&conn, &org.id, &admin.user_id) {
            Some(m) if !m.removed && m.key.as_deref() == Some(admin.account_key_id.as_str()) => {}
            _ => {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "admin_not_member",
                    "Every admin must be a member whose account key an admin confirmed",
                ))
            }
        }
    }
    if !roster
        .admins
        .iter()
        .any(|a| a.user_id == input.target_user_id && a.account_key_id == target_key)
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "account_key_changed",
            "The target member's account key does not match their confirmed key",
        ));
    }

    let id = Uuid::new_v4().to_string();
    let hash = records::roster_hash(&roster);
    let now = now_rfc3339();
    let expires_at = rfc3339_in_days(INVITATION_DAYS);
    let tx = conn.unchecked_transaction().map_err(sql)?;
    // Supersede any previous pending admin invitation for the same member.
    tx.execute(
        "UPDATE relay_org_admin_invitations SET status='cancelled', responded_at=?3
         WHERE org_id=?1 AND target_user_id=?2 AND status='pending'",
        params![org.id, input.target_user_id, now],
    )
    .map_err(sql)?;
    tx.execute(
        "INSERT INTO relay_org_admin_invitations
         (id,org_id,target_user_id,invited_by_user_id,roster_revision,roster_hash,roster_json,status,created_at,expires_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9)",
        params![
            id,
            org.id,
            input.target_user_id,
            caller.user.id,
            roster.revision as i64,
            hash,
            json,
            now,
            expires_at,
        ],
    )
    .map_err(sql)?;
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "admin_invitation.sent",
        Some(&id),
        json!({"targetUserId": input.target_user_id, "revision": roster.revision}),
    );
    tx.commit().map_err(sql)?;
    ok(json!({
        "id": id,
        "orgId": org.id,
        "targetUserId": input.target_user_id,
        "status": "pending",
        "rosterRevision": roster.revision,
        "rosterHash": hash,
        "createdAt": now,
        "expiresAt": expires_at,
    }))
}

/// The target member accepts an admin promotion invitation. Re-verifies that the
/// pre-signed roster still chains cleanly to the current head, then atomically
/// commits it to `relay_org_rosters`, updates member roles, pushes org state,
/// and records audit. Returns `409 roster_changed` if the head moved meanwhile.
async fn accept_admin_invitation(
    Path((org_id, id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, member) = member_org(&conn, &caller, &org_id)?;
    org.writable()?;
    if member.key.as_deref() != Some(caller.key_id.as_str()) {
        return Err(fail(
            StatusCode::CONFLICT,
            "account_key_changed",
            "Your account key changed since it was confirmed; ask an admin to confirm it again",
        ));
    }
    let now = now_rfc3339();
    let row: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT roster_json,invited_by_user_id FROM relay_org_admin_invitations
             WHERE id=?1 AND org_id=?2 AND target_user_id=?3 AND status='pending' AND expires_at>?4",
            params![id, org.id, caller.user.id, now],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((roster_json, _invited_by)) = row else {
        return Err(not_found("Admin invitation"));
    };
    let roster: Roster = records::parse(&roster_json).map_err(org_error)?;
    if roster.org_id != org.id || roster.closed {
        return Err(org_error(OrgError::OrgMismatch));
    }

    let mut chain = chain(&conn, &org)?;
    if roster.revision != chain.head().revision + 1
        || roster.prev_hash.as_deref() != Some(chain.head_hash())
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "roster_changed",
            "The organization's admin list changed since this invitation was sent; ask an admin to re-issue it",
        ));
    }
    let before: Vec<String> = chain
        .head()
        .admins
        .iter()
        .map(|a| a.user_id.clone())
        .collect();
    match chain.accept(&roster) {
        Ok(ChainUpdate::Extended) => {}
        Ok(ChainUpdate::Unchanged)
        | Err(OrgError::RosterGap | OrgError::RosterBroken | OrgError::RosterFork { .. }) => {
            return Err(fail(
                StatusCode::CONFLICT,
                "roster_changed",
                "The organization's admin list changed since this invitation was sent; ask an admin to re-issue it",
            ));
        }
        Err(error) => return Err(org_error(error)),
    }
    for admin in &roster.admins {
        match membership(&conn, &org.id, &admin.user_id) {
            Some(m) if !m.removed && m.key.as_deref() == Some(admin.account_key_id.as_str()) => {}
            _ => {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "admin_not_member",
                    "Every admin must be a member whose account key an admin confirmed",
                ))
            }
        }
    }

    let hash = records::roster_hash(&roster);
    let after: Vec<String> = roster.admins.iter().map(|a| a.user_id.clone()).collect();
    let added: Vec<String> = after
        .iter()
        .filter(|u| !before.contains(u))
        .cloned()
        .collect();
    let removed: Vec<String> = before
        .iter()
        .filter(|u| !after.contains(u))
        .cloned()
        .collect();
    let revision_str = roster.revision.to_string();

    let tx = conn.unchecked_transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO relay_org_rosters(org_id,revision,roster_json,roster_hash,created_at) VALUES (?1,?2,?3,?4,?5)",
        params![org.id, roster.revision as i64, roster_json, hash, now],
    )
    .map_err(sql)?;
    tx.execute(
        "UPDATE relay_orgs SET roster_revision=?2 WHERE id=?1",
        params![org.id, roster.revision as i64],
    )
    .map_err(sql)?;
    tx.execute(
        "UPDATE relay_org_members SET role=CASE WHEN user_id IN (SELECT value FROM json_each(?2)) THEN 'admin' ELSE 'member' END
         WHERE org_id=?1 AND removed_at IS NULL",
        params![org.id, serde_json::to_string(&after).map_err(internal)?],
    )
    .map_err(sql)?;
    tx.execute(
        "UPDATE relay_org_admin_invitations SET status='accepted', responded_at=?2
         WHERE id=?1 AND status='pending'",
        params![id, now],
    )
    .map_err(sql)?;
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "admin_invitation.accepted",
        Some(&id),
        json!({"revision": roster.revision}),
    );
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "roster.revision",
        Some(&revision_str),
        json!({"revision": roster.revision, "addedAdmins": added, "removedAdmins": removed}),
    );
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &org.id);

    let org = load_org(&conn, &org.id).ok_or_else(|| not_found("Organization"))?;
    let rosters: Vec<Value> = chain
        .revisions()
        .iter()
        .filter_map(|r| serde_json::to_value(r).ok())
        .collect();
    ok(json!({
        "id": id,
        "status": "accepted",
        "org": org_json(&conn, &org, Some("admin")),
        "rosterPin": { "revision": roster.revision, "rosterHash": hash },
        "rosters": rosters,
    }))
}

/// The target member declines an admin promotion invitation.
async fn decline_admin_invitation(
    Path((org_id, id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, _) = member_org(&conn, &caller, &org_id)?;
    let now = now_rfc3339();
    let changed = conn
        .execute(
            "UPDATE relay_org_admin_invitations SET status='declined', responded_at=?4
             WHERE id=?1 AND org_id=?2 AND target_user_id=?3 AND status='pending'",
            params![id, org.id, caller.user.id, now],
        )
        .map_err(sql)?;
    if changed == 0 {
        return Err(not_found("Admin invitation"));
    }
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "admin_invitation.declined",
        Some(&id),
        Value::Null,
    );
    ok(json!({ "id": id, "status": "declined", "respondedAt": now }))
}

/// An org admin cancels a pending admin promotion invitation.
async fn cancel_admin_invitation(
    Path((org_id, id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let now = now_rfc3339();
    let changed = conn
        .execute(
            "UPDATE relay_org_admin_invitations SET status='cancelled', responded_at=?3
             WHERE id=?1 AND org_id=?2 AND status='pending'",
            params![id, org.id, now],
        )
        .map_err(sql)?;
    if changed == 0 {
        return Err(not_found("Admin invitation"));
    }
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "admin_invitation.cancelled",
        Some(&id),
        Value::Null,
    );
    ok(json!({ "ok": true }))
}

// ---------------------------------------------------------------------------
// Projects

pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) org: Org,
    pub(crate) name: String,
    pub(crate) closed: bool,
}

pub(crate) fn load_project(conn: &Connection, id: &str) -> Option<Project> {
    let (org_id, name, closed): (String, String, bool) = conn
        .query_row(
            "SELECT org_id,name,closed_at IS NOT NULL FROM relay_projects WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    Some(Project {
        id: id.to_string(),
        org: load_org(conn, &org_id)?,
        name,
        closed,
    })
}

/// The project and the caller's org role, for live org members only.
pub(crate) fn member_project(
    conn: &Connection,
    caller: &Caller,
    id: &str,
) -> std::result::Result<(Project, bool), Fail> {
    let project = load_project(conn, id).ok_or_else(|| not_found("Project"))?;
    match membership(conn, &project.org.id, &caller.user.id) {
        Some(m) if !m.removed => {
            let admin = m.role == "admin";
            Ok((project, admin))
        }
        _ => Err(not_found("Project")),
    }
}

fn admin_project(
    conn: &Connection,
    caller: &Caller,
    id: &str,
) -> std::result::Result<Project, Fail> {
    let (project, admin) = member_project(conn, caller, id)?;
    if !admin {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "org_admin_required",
            "Only the organization's admins can do this",
        ));
    }
    project.org.writable()?;
    if project.closed {
        return Err(fail(
            StatusCode::CONFLICT,
            "project_closed",
            "This project is closed",
        ));
    }
    Ok(project)
}

/// Members see every project's name (and their own role in it); admins also
/// see counts and closed projects.
async fn list_projects(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, m) = member_org(&conn, &caller, &org_id)?;
    let admin = m.role == "admin";
    let devices = crate::org_access::project_device_counts(&conn, &org.id, &caller.user.id, admin)?;
    let mut projects: Vec<Value> = conn
        .prepare(
            "SELECT p.id,p.name,p.created_at,p.closed_at,
                    (SELECT COUNT(*) FROM relay_project_members pm WHERE pm.project_id=p.id AND pm.removed_at IS NULL),
                    (SELECT role FROM relay_project_members pm WHERE pm.project_id=p.id AND pm.user_id=?2 AND pm.removed_at IS NULL)
             FROM relay_projects p WHERE p.org_id=?1 AND (?3 OR p.closed_at IS NULL)
             ORDER BY p.name COLLATE NOCASE",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![org.id, caller.user.id, admin], |row| {
                let mut value = json!({
                    "id": row.get::<_, String>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "myRole": row.get::<_, Option<String>>(5)?,
                });
                if admin {
                    value["createdAt"] = json!(row.get::<_, String>(2)?);
                    value["closedAt"] = json!(row.get::<_, Option<String>>(3)?);
                    value["memberCount"] = json!(row.get::<_, i64>(4)?);
                }
                Ok(value)
            })?
            .collect()
        })
        .map_err(sql)?;
    // Attached devices, for the admins and for the project's own members (who
    // may open its device list); a closed project has none.
    for project in &mut projects {
        if project["closedAt"].is_string() || !(admin || project["myRole"].is_string()) {
            continue;
        }
        let id = project["id"].as_str().unwrap_or_default();
        project["deviceCount"] = json!(devices.get(id).copied().unwrap_or(0));
    }
    ok(json!({"projects": projects}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectInput {
    name: String,
}

fn name_conflict(error: rusqlite::Error) -> Fail {
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        fail(
            StatusCode::CONFLICT,
            "project_name_taken",
            "Another project of this organization has that name",
        )
    } else {
        sql(error)
    }
}

async fn create_project(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: ProjectInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    let name =
        valid_name(&input.name).ok_or_else(|| bad_request("Enter a name of 1 to 80 characters"))?;
    let open: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_projects WHERE org_id=?1 AND closed_at IS NULL",
            [&org.id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    if open >= MAX_PROJECTS {
        return Err(fail(
            StatusCode::CONFLICT,
            "project_limit",
            "This organization has the most projects it can have",
        ));
    }
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    conn.execute(
        "INSERT INTO relay_projects(id,org_id,name,created_by_user_id,created_at) VALUES (?1,?2,?3,?4,?5)",
        params![id, org.id, name, caller.user.id, now],
    )
    .map_err(name_conflict)?;
    audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "project.created",
        Some(&id),
        Value::Null,
    );
    ok(json!({"id": id, "orgId": org.id, "name": name, "createdAt": now, "closedAt": null}))
}

async fn rename_project(
    Path(project_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: ProjectInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let project = admin_project(&conn, &caller, &project_id)?;
    let name =
        valid_name(&input.name).ok_or_else(|| bad_request("Enter a name of 1 to 80 characters"))?;
    conn.execute(
        "UPDATE relay_projects SET name=?2 WHERE id=?1",
        params![project.id, name],
    )
    .map_err(name_conflict)?;
    audit(
        &conn,
        &project.org.id,
        Some(&caller.user.id),
        "project.renamed",
        Some(&project.id),
        Value::Null,
    );
    ok(json!({"id": project.id, "orgId": project.org.id, "name": name}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CloseInput {
    revocation: Value,
}

/// Closing a project needs the admin's signed `project` revocation, which
/// devices use to drop everything of the project.
async fn close_project(
    Path(project_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: CloseInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let project = admin_project(&conn, &caller, &project_id)?;
    let chain = chain(&conn, &project.org)?;
    let (revocation, json) = verified_revocation(&chain, &caller, &input.revocation)?;
    if revocation.kind != RevocationKind::Project || revocation.subject_id != project.id {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "revocation_mismatch",
            "The revocation must close this project",
        ));
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    store_revocation(&tx, &revocation, &json)?;
    tx.execute(
        "UPDATE relay_projects SET closed_at=?2 WHERE id=?1",
        params![project.id, now_rfc3339()],
    )
    .map_err(sql)?;
    audit(
        &tx,
        &project.org.id,
        Some(&caller.user.id),
        "project.closed",
        Some(&project.id),
        Value::Null,
    );
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &project.org.id);
    ok(json!({"id": project.id, "closed": true}))
}

/// Admins see every member with their certificate (and removed members whose
/// certificate no revocation ends yet); a project's own members see who else
/// is in it and their roles. Other org members are refused.
async fn project_members(
    Path(project_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (project, admin) = member_project(&conn, &caller, &project_id)?;
    if !admin {
        let inside: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM relay_project_members WHERE project_id=?1 AND user_id=?2 AND removed_at IS NULL)",
                params![project.id, caller.user.id],
                |row| row.get(0),
            )
            .map_err(sql)?;
        if !inside {
            return Err(fail(
                StatusCode::FORBIDDEN,
                "project_member_required",
                "Only this project's members and the organization's admins see its members",
            ));
        }
    }
    let members: Vec<Value> = conn
        .prepare(
            "SELECT pm.user_id,u.username,pm.role,pm.account_key_id,pm.certificate_json,pm.added_at,pm.removed_at,
                    NOT EXISTS(SELECT 1 FROM relay_org_revocations r WHERE r.org_id=?2 AND r.kind='membership'
                      AND r.subject_id=pm.project_id||'/'||pm.account_key_id AND r.revoked_at>pm.certificate_issued_at)
             FROM relay_project_members pm JOIN relay_users u ON u.id=pm.user_id
             WHERE pm.project_id=?1 AND (pm.removed_at IS NULL OR (?3 AND pm.certificate_json IS NOT NULL))
             ORDER BY u.username COLLATE NOCASE",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![project.id, project.org.id, admin], |row| {
                let removed: Option<String> = row.get(6)?;
                let unrevoked: bool = row.get(7)?;
                if removed.is_some() && !unrevoked {
                    return Ok(None);
                }
                let mut value = json!({
                    "userId": row.get::<_, String>(0)?,
                    "username": row.get::<_, String>(1)?,
                    "role": row.get::<_, String>(2)?,
                });
                if admin {
                    value["accountKeyId"] = json!(row.get::<_, Option<String>>(3)?);
                    value["certificate"] = row
                        .get::<_, Option<String>>(4)?
                        .and_then(|json| serde_json::from_str(&json).ok())
                        .unwrap_or(Value::Null);
                    value["addedAt"] = json!(row.get::<_, String>(5)?);
                    value["removedAt"] = json!(removed);
                    value["revocationPending"] = json!(removed.is_some());
                }
                Ok(Some(value))
            })?
            .filter_map(|row| row.transpose())
            .collect()
        })
        .map_err(sql)?;
    // Whether each certificate still grants: a demoted admin's or an old
    // key's need an admin to sign them again.
    let mut members = members;
    if admin {
        let mut signers = crate::org_access::Signers::default();
        for member in &mut members {
            let current =
                serde_json::from_value::<MembershipCertificate>(member["certificate"].clone())
                    .is_ok_and(|c| signers.certificate_counts(&conn, &c));
            member["signerCurrent"] = json!(current);
        }
    }
    ok(json!({"projectId": project.id, "name": project.name, "members": members}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PutMemberInput {
    role: ProjectRole,
    certificate: Value,
    revocation: Option<Value>,
}

/// Add a member to a project or change their role, with the admin's signed
/// membership certificate. It must be signed by the caller's own key, by an
/// admin of the stored chain's head, name this project and this member's
/// confirmed key, and be newer than the certificate it replaces. Lowering a
/// role also needs a membership revocation dated after the old certificate
/// (at the latest at the new one), so the old one cannot be replayed.
async fn put_project_member(
    Path((project_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: PutMemberInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let project = admin_project(&conn, &caller, &project_id)?;
    let org = &project.org;
    let key = match membership(&conn, &org.id, &user_id) {
        Some(m) if !m.removed => m.key,
        _ => return Err(not_found("Member")),
    };
    let key = key.ok_or_else(|| {
        fail(
            StatusCode::CONFLICT,
            "member_unconfirmed",
            "Confirm this member's safety code first",
        )
    })?;
    if account_key(&conn, &user_id)
        .map(|(current, _)| current)
        .as_deref()
        != Some(key.as_str())
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "account_key_changed",
            "This member's account key changed; confirm their new safety code first",
        ));
    }
    let chain = chain(&conn, org)?;
    let (certificate, json) = record::<MembershipCertificate>(&input.certificate)?;
    if certificate.signer_account_key_id != caller.key_id {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "signer_not_caller",
            "Sign the certificate with your own account key",
        ));
    }
    records::verify_membership(&chain, &certificate, Admission::New).map_err(org_error)?;
    if certificate.project_id != project.id
        || certificate.member.user_id != user_id
        || certificate.member.account_key_id != key
        || certificate.role != input.role
    {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "certificate_mismatch",
            "The certificate must name this project, this member's confirmed key and this role",
        ));
    }
    if certificate.issued_at > now_ms() + CLOCK_SKEW_MS {
        return Err(org_error(OrgError::InvalidField("issuedAt")));
    }
    let previous: Option<(String, Option<i64>, bool)> = conn
        .query_row(
            "SELECT role,certificate_issued_at,removed_at IS NULL FROM relay_project_members
             WHERE project_id=?1 AND user_id=?2 AND account_key_id=?3",
            params![project.id, user_id, key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    if let Some((_, Some(issued), _)) = &previous {
        if certificate.issued_at <= *issued {
            return Err(fail(
                StatusCode::CONFLICT,
                "stale_certificate",
                "A newer certificate for this member is already stored",
            ));
        }
    }
    let mut revocation = None;
    if let Some(value) = &input.revocation {
        let (r, r_json) = verified_revocation(&chain, &caller, value)?;
        let subject = membership_subject(&project.id, &key);
        let after_old = previous
            .as_ref()
            .and_then(|p| p.1)
            .is_none_or(|old| r.revoked_at > old);
        if r.kind != RevocationKind::Membership
            || r.subject_id != subject
            || !after_old
            || r.revoked_at > certificate.issued_at
        {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "revocation_mismatch",
                "The revocation must end this member's older certificates and not the new one",
            ));
        }
        revocation = Some((r, r_json));
    }
    let downgrade = matches!(&previous, Some((role, Some(_), true)) if role == "contributor")
        && certificate.role == ProjectRole::Viewer;
    if downgrade && revocation.is_none() {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "revocation_required",
            "Lowering a role needs a membership revocation of the older certificate",
        ));
    }
    let mut stored = stored_revocations(&conn, &org.id)?;
    if let Some((r, _)) = &revocation {
        stored.push(r.clone());
    }
    if Revocations::verified(&chain, &stored).membership_revoked(&certificate) {
        return Err(org_error(OrgError::Revoked));
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    if let Some((r, r_json)) = &revocation {
        store_revocation(&tx, r, r_json)?;
    }
    tx.execute(
        "INSERT INTO relay_project_members(project_id,user_id,role,account_key_id,certificate_json,certificate_issued_at,added_by_user_id,added_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(project_id,user_id) DO UPDATE SET role=excluded.role,account_key_id=excluded.account_key_id,
           certificate_json=excluded.certificate_json,certificate_issued_at=excluded.certificate_issued_at,
           added_by_user_id=excluded.added_by_user_id,added_at=excluded.added_at,removed_at=NULL",
        params![
            project.id,
            user_id,
            certificate.role.as_str(),
            key,
            json,
            certificate.issued_at,
            caller.user.id,
            now_rfc3339()
        ],
    )
    .map_err(sql)?;
    let live_before = previous.as_ref().filter(|p| p.2).map(|p| p.0.clone());
    let event = if live_before.is_some() {
        "project.member_role_changed"
    } else {
        "project.member_added"
    };
    audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        event,
        Some(&project.id),
        json!({"userId": user_id, "role": certificate.role.as_str(), "previousRole": live_before, "self": user_id == caller.user.id}),
    );
    // The owners of devices attached to the project learn who the admins let
    // in, including an admin who added themselves.
    let raised = live_before.as_deref() != Some(certificate.role.as_str())
        && (live_before.is_none() || certificate.role == ProjectRole::Contributor);
    if raised {
        crate::org_access::notify_member_added(
            &tx,
            &project,
            &caller.user.id,
            &user_id,
            certificate.role,
            certificate.issued_at,
        )
        .map_err(sql)?;
    }
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(
        json!({"projectId": project.id, "userId": user_id, "role": certificate.role.as_str(), "certificate": serde_json::from_str::<Value>(&json).unwrap_or(Value::Null)}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveProjectMemberInput {
    revocation: Value,
}

async fn remove_project_member(
    Path((project_id, user_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RemoveProjectMemberInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let project = admin_project(&conn, &caller, &project_id)?;
    let row: Option<(Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT account_key_id,certificate_issued_at FROM relay_project_members WHERE project_id=?1 AND user_id=?2 AND removed_at IS NULL",
            params![project.id, user_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((Some(key), Some(issued))) = row else {
        return Err(not_found("Project member"));
    };
    let chain = chain(&conn, &project.org)?;
    let (revocation, json) = verified_revocation(&chain, &caller, &input.revocation)?;
    if revocation.kind != RevocationKind::Membership
        || revocation.subject_id != membership_subject(&project.id, &key)
        || revocation.revoked_at <= issued
    {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "revocation_mismatch",
            "The revocation must end this member's certificate",
        ));
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    store_revocation(&tx, &revocation, &json)?;
    tx.execute(
        "UPDATE relay_project_members SET removed_at=?3 WHERE project_id=?1 AND user_id=?2",
        params![project.id, user_id, now_rfc3339()],
    )
    .map_err(sql)?;
    audit(
        &tx,
        &project.org.id,
        Some(&caller.user.id),
        "project.member_removed",
        Some(&project.id),
        json!({"userId": user_id}),
    );
    tx.commit().map_err(sql)?;
    crate::org_access::schedule_org_push(&state, &project.org.id);
    ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------
// Revocations

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevocationsInput {
    revocations: Vec<Value>,
}

/// A batch of admin-signed revocations, all verified before any is stored.
/// They only narrow, so a frozen or closed org still takes them. Membership
/// revocations end the relay's matching memberships; project revocations
/// close the project; attachment revocations detach the attachment (the relay
/// stops forwarding for it at once); channel revocations are kept for devices.
async fn submit_revocations(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RevocationsInput = body(&bytes)?;
    if input.revocations.is_empty() || input.revocations.len() > MAX_BATCH {
        return Err(bad_request("Send 1 to 64 revocations"));
    }
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let chain = chain(&conn, &org)?;
    let mut verified = Vec::new();
    let mut sandbox_revocations = Vec::new();
    for value in &input.revocations {
        let (parsed, json) = record::<OrgRevocation>(value)?;
        if matches!(
            parsed.kind,
            RevocationKind::Sandbox | RevocationKind::Provisioner
        ) {
            if sandbox_revocations.iter().any(|r| match r {
                crate::sandboxes::Revoke::Sandbox(_, held, _)
                | crate::sandboxes::Revoke::Provisioner(held, _, _) => {
                    held.kind == parsed.kind && held.subject_id == parsed.subject_id
                }
            }) {
                continue;
            }
            sandbox_revocations.push(crate::sandboxes::verify_revocation(
                &conn, &org, &caller, &chain, parsed, json,
            )?);
            continue;
        }
        let (revocation, json) = verified_revocation(&chain, &caller, value)?;
        let project = match revocation.kind {
            RevocationKind::Membership => revocation
                .subject_id
                .split_once('/')
                .map(|(p, _)| p.to_string()),
            RevocationKind::Project => Some(revocation.subject_id.clone()),
            RevocationKind::Attachment
            | RevocationKind::OrgDevice
            | RevocationKind::Channel
            | RevocationKind::Sandbox
            | RevocationKind::Provisioner => None,
        };
        if let Some(project) = project {
            let ours: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM relay_projects WHERE id=?1 AND org_id=?2)",
                    params![project, org.id],
                    |row| row.get(0),
                )
                .map_err(sql)?;
            if !ours {
                return Err(not_found("Project"));
            }
        }
        verified.push((revocation, json));
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let now = now_rfc3339();
    for (revocation, json) in &verified {
        store_revocation(&tx, revocation, json)?;
        match revocation.kind {
            RevocationKind::Membership => {
                if let Some((project, key)) = revocation.subject_id.split_once('/') {
                    tx.execute(
                        "UPDATE relay_project_members SET removed_at=COALESCE(removed_at,?4)
                         WHERE project_id=?1 AND account_key_id=?2 AND certificate_issued_at<?3",
                        params![project, key, revocation.revoked_at, now],
                    )
                    .map_err(sql)?;
                }
            }
            RevocationKind::Project => {
                tx.execute(
                    "UPDATE relay_projects SET closed_at=COALESCE(closed_at,?2) WHERE id=?1",
                    params![revocation.subject_id, now],
                )
                .map_err(sql)?;
            }
            RevocationKind::Attachment => {
                tx.execute(
                    "UPDATE relay_project_attachments SET revoked_at=COALESCE(revoked_at,?3),
                       revoked_by_user_id=COALESCE(revoked_by_user_id,?4)
                     WHERE id=?1 AND org_id=?2",
                    params![revocation.subject_id, org.id, now, caller.user.id],
                )
                .map_err(sql)?;
            }
            RevocationKind::OrgDevice => {
                tx.execute(
                    "UPDATE relay_org_devices SET revoked_at=COALESCE(revoked_at,?3),
                       revoked_by_user_id=COALESCE(revoked_by_user_id,?4)
                     WHERE id=?1 AND org_id=?2",
                    params![revocation.subject_id, org.id, now, caller.user.id],
                )
                .map_err(sql)?;
            }
            RevocationKind::Channel | RevocationKind::Sandbox | RevocationKind::Provisioner => {}
        }
        audit(
            &tx,
            &org.id,
            Some(&caller.user.id),
            "revocation.stored",
            Some(&revocation.subject_id),
            json!({"kind": revocation.kind.as_str()}),
        );
    }
    let stored = verified.len() + sandbox_revocations.len();
    let mut effects = Vec::new();
    for revoke in sandbox_revocations {
        effects.push(crate::sandboxes::apply_revocation(
            &tx,
            &state.store.session_secret,
            &caller,
            revoke,
        )?);
    }
    tx.commit().map_err(sql)?;
    crate::sandboxes::after(&state, &org.id, effects);
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"stored": stored}))
}

// ---------------------------------------------------------------------------
// Audit log

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AuditQuery {
    before: Option<i64>,
    limit: Option<i64>,
}

async fn read_audit(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<AuditQuery>,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let limit = query.limit.unwrap_or(100).clamp(1, 500);
    let items: Vec<Value> = conn
        .prepare(
            "SELECT a.id,a.event,a.actor_user_id,u.username,a.subject,a.detail_json,a.created_at
             FROM relay_org_audit a LEFT JOIN relay_users u ON u.id=a.actor_user_id
             WHERE a.org_id=?1 AND (?2 IS NULL OR a.id<?2) ORDER BY a.id DESC LIMIT ?3",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![org.id, query.before, limit], |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?,
                    "event": row.get::<_, String>(1)?,
                    "actorUserId": row.get::<_, Option<String>>(2)?,
                    "actorUsername": row.get::<_, Option<String>>(3)?,
                    "subject": row.get::<_, Option<String>>(4)?,
                    "detail": row.get::<_, Option<String>>(5)?
                        .and_then(|json| serde_json::from_str::<Value>(&json).ok()),
                    "at": admin::rfc3339_from_ms(row.get(6)?),
                }))
            })?
            .collect()
        })
        .map_err(sql)?;
    ok(json!({"items": items}))
}

#[cfg(test)]
#[path = "orgs_tests.rs"]
pub(crate) mod tests;
