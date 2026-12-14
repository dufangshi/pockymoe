//! Org sandboxes on the relay (docs/sandboxes.md#relay-and-device-wire-contract).
//!
//! An admin creates a sandbox: the relay allocates its device (owned by the
//! assignee) and token, then stores the signed records an admin or the
//! assignee submits after verifying them with `pockymoe_protocol::org`. An
//! admin designates one of their devices as the org's provisioner (P) with a
//! signed delegation. Lifecycle requests reach P through the ordinary
//! encrypted device API; the relay only lets admins and assignees reach P's
//! `/api/transport/sandboxes*` paths (the `sandbox` access source) and never
//! acts for a bound device itself. P reports provider states with the
//! `relay.sandbox-state` frame.
//!
//! References to users and devices are CASCADE or SET NULL, never RESTRICT.
use super::*;
use crate::orgs::{
    self, admin_org, body, caller, fail, internal, membership, not_found, ok, org_error, record,
    sql, Api, Caller, Fail, Org,
};
use axum::routing::put;
use pockymoe_protocol::org::{
    self as records, Admission, OrgAccount, OrgError, OrgRevocation, ProvisionerDelegation,
    RevocationKind, SandboxRecord, SandboxUpdate, VerifiedChain,
};

/// What a provisioner reports in its first heartbeat.
pub(crate) const PROVISIONER_CAPABILITY: &str = "sandbox-provisioner";
/// Live sandboxes per org.
const MAX_SANDBOXES: i64 = 256;
/// Rival hand-offs kept as fork evidence per sandbox.
const MAX_FORKS: usize = 8;
const STATE_FRAMES_PER_MINUTE: u32 = 60;
const MAX_ERROR_CHARS: usize = 500;
const AUDIT_TAIL: i64 = 50;
/// Hand-offs one sandbox takes per hour, so its history stays short.
const HAND_OFFS_PER_HOUR: u32 = 6;
/// Token re-deliveries per sandbox per hour.
const REDELIVERIES_PER_HOUR: u32 = 10;
/// Bytes of sandbox histories one org state carries; past it, the remaining
/// sandboxes' records are left out and `sandboxRecordsTruncated` is set.
const MAX_STATE_RECORD_BYTES: usize = 4 * 1024 * 1024;
/// The designations the relay honours: the device is still its owner's, and
/// the owner is still a live admin of the org with the key that signed the
/// delegation, and the owner's account is enabled. A row that stops
/// qualifying is retired (`retire_stale`).
const LIVE_PROVISIONERS: &str = "(SELECT p.* FROM relay_org_provisioners p
    JOIN relay_devices d ON d.id=p.device_id AND d.owner_user_id=p.owner_user_id
    JOIN relay_users u ON u.id=p.owner_user_id AND u.enabled=1
    JOIN relay_org_members m ON m.org_id=p.org_id AND m.user_id=p.owner_user_id
      AND m.removed_at IS NULL AND m.role='admin'
      AND m.account_key_id=json_extract(p.delegation_json,'$.ownerAccountKeyId'))";
/// `closed`: an assignee's close (container stopped, volumes kept), distinct
/// from `stopped` and `deleted`.
const PROVIDER_STATES: [&str; 7] = [
    "stopped", "starting", "running", "stopping", "error", "closed", "deleted",
];
/// What PR 6's `GitStateSummary` reports, in its order.
const CREDENTIAL_KINDS: [&str; 4] = ["githubCli", "ssh", "credentialHelper", "savedToken"];
const OPERATIONS: [&str; 6] = ["create", "start", "stop", "rebuild", "reassign", "delete"];

pub(crate) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_org_provisioners (
          org_id TEXT PRIMARY KEY REFERENCES relay_orgs(id) ON DELETE CASCADE,
          device_id TEXT NOT NULL REFERENCES relay_devices(id) ON DELETE CASCADE,
          owner_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          delegation_json TEXT NOT NULL,
          provisioner_hash TEXT NOT NULL,
          created_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS relay_org_sandboxes (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          allocated_device_id TEXT NOT NULL UNIQUE,
          device_id TEXT UNIQUE REFERENCES relay_devices(id) ON DELETE SET NULL,
          name TEXT NOT NULL,
          provider TEXT NOT NULL CHECK (provider IN ('dokploy','manual')),
          provisioner_device_id TEXT,
          assigned_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          assignee_account_key_id TEXT,
          record_json TEXT,
          record_revision INTEGER NOT NULL DEFAULT 0,
          history_json TEXT NOT NULL DEFAULT '[]',
          hand_offs_frozen INTEGER NOT NULL DEFAULT 0,
          fork_json TEXT NOT NULL DEFAULT '[]',
          provider_state TEXT NOT NULL DEFAULT 'creating',
          provider_error TEXT,
          operation TEXT,
          status_json TEXT,
          created_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL,
          deleted_at TEXT,
          deleted_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS relay_org_sandboxes_name_idx
          ON relay_org_sandboxes(org_id, name) WHERE deleted_at IS NULL;
        CREATE INDEX IF NOT EXISTS relay_org_sandboxes_user_idx ON relay_org_sandboxes(assigned_user_id);
        CREATE TABLE IF NOT EXISTS relay_org_sandbox_attachments (
          attachment_id TEXT PRIMARY KEY REFERENCES relay_project_attachments(id) ON DELETE CASCADE,
          sandbox_id TEXT NOT NULL REFERENCES relay_org_sandboxes(id) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS relay_org_sandbox_revocations (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          sandbox_id TEXT NOT NULL,
          revocation_json TEXT NOT NULL,
          created_at TEXT NOT NULL,
          PRIMARY KEY (org_id, sandbox_id)
        );
        CREATE TABLE IF NOT EXISTS relay_org_sandbox_token_deliveries (
          sandbox_id TEXT PRIMARY KEY REFERENCES relay_org_sandboxes(id) ON DELETE CASCADE,
          delivery_id TEXT NOT NULL UNIQUE,
          record_hash TEXT,
          created_at TEXT NOT NULL,
          sent_at TEXT,
          acked_at TEXT,
          provisioner_device_id TEXT
        );
        CREATE TABLE IF NOT EXISTS relay_org_former_provisioners (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          device_id TEXT NOT NULL REFERENCES relay_devices(id) ON DELETE CASCADE,
          created_at TEXT NOT NULL,
          PRIMARY KEY (org_id, device_id)
        );
        CREATE TABLE IF NOT EXISTS relay_org_provisioner_revocations (
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          provisioner_hash TEXT NOT NULL,
          revocation_json TEXT NOT NULL,
          created_at TEXT NOT NULL,
          PRIMARY KEY (org_id, provisioner_hash)
        );
        ",
    )?;
    // Databases created before the column (unreleased, but cheap to keep).
    let has_column: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('relay_org_sandbox_token_deliveries') WHERE name='provisioner_device_id')",
        [],
        |r| r.get(0),
    )?;
    if !has_column {
        conn.execute_batch(
            "ALTER TABLE relay_org_sandbox_token_deliveries ADD COLUMN provisioner_device_id TEXT",
        )?;
    }
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/relay/orgs/{org_id}/sandboxes",
            get(list_sandboxes).post(create_sandbox),
        )
        .route(
            "/relay/sandboxes/{id}",
            get(read_sandbox).delete(delete_sandbox),
        )
        .route("/relay/sandboxes/{id}/record", put(put_record))
        .route("/relay/sandboxes/{id}/device-token", post(redeliver_token))
        .route(
            "/relay/orgs/{org_id}/provisioner",
            put(designate).delete(remove_provisioner),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
}

// ---------------------------------------------------------------------------
// Rows

#[derive(Clone)]
pub(crate) struct Sandbox {
    pub(crate) id: String,
    pub(crate) org_id: String,
    pub(crate) allocated_device_id: String,
    pub(crate) device_id: Option<String>,
    name: String,
    provider: String,
    provisioner_device_id: Option<String>,
    pub(crate) assigned_user_id: Option<String>,
    assignee_key: Option<String>,
    record_revision: i64,
    history_json: String,
    frozen: bool,
    forks_json: String,
    provider_state: String,
    provider_error: Option<String>,
    operation: Option<String>,
    status_json: Option<String>,
    created_by: Option<String>,
    created_at: String,
    updated_at: String,
    deleted_at: Option<String>,
}

const COLUMNS: &str = "id,org_id,allocated_device_id,device_id,name,provider,provisioner_device_id,
    assigned_user_id,assignee_account_key_id,record_revision,history_json,hand_offs_frozen,fork_json,
    provider_state,provider_error,operation,status_json,created_by_user_id,created_at,updated_at,deleted_at";

fn sandbox_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Sandbox> {
    Ok(Sandbox {
        id: row.get(0)?,
        org_id: row.get(1)?,
        allocated_device_id: row.get(2)?,
        device_id: row.get(3)?,
        name: row.get(4)?,
        provider: row.get(5)?,
        provisioner_device_id: row.get(6)?,
        assigned_user_id: row.get(7)?,
        assignee_key: row.get(8)?,
        record_revision: row.get(9)?,
        history_json: row.get(10)?,
        frozen: row.get(11)?,
        forks_json: row.get(12)?,
        provider_state: row.get(13)?,
        provider_error: row.get(14)?,
        operation: row.get(15)?,
        status_json: row.get(16)?,
        created_by: row.get(17)?,
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
        deleted_at: row.get(20)?,
    })
}

pub(crate) fn load(conn: &Connection, id: &str) -> Option<Sandbox> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM relay_org_sandboxes WHERE id=?1"),
        [id],
        sandbox_row,
    )
    .optional()
    .ok()
    .flatten()
}

fn records_of(json: &str) -> Vec<SandboxRecord> {
    serde_json::from_str::<Vec<Value>>(json)
        .unwrap_or_default()
        .iter()
        .filter_map(|value| records::parse::<SandboxRecord>(&value.to_string()).ok())
        .collect()
}

impl Sandbox {
    /// The held revisions from the newest admin-signed one, oldest first.
    pub(crate) fn history(&self) -> Vec<SandboxRecord> {
        records_of(&self.history_json)
    }
    fn values(json: &str) -> Value {
        serde_json::from_str(json).unwrap_or_else(|_| json!([]))
    }
}

/// The `sandbox` revocation (tombstone) the relay admitted for a sandbox.
fn tombstone(conn: &Connection, org: &str, sandbox: &str) -> Option<Value> {
    conn.query_row(
        "SELECT revocation_json FROM relay_org_sandbox_revocations WHERE org_id=?1 AND sandbox_id=?2",
        params![org, sandbox],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|json| serde_json::from_str(&json).ok())
}

fn revocations_in(conn: &Connection, table: &str, org: &str) -> Vec<OrgRevocation> {
    conn.prepare(&format!(
        "SELECT revocation_json FROM {table} WHERE org_id=?1 ORDER BY 1"
    ))
    .and_then(|mut stmt| {
        stmt.query_map([org], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()
    })
    .unwrap_or_default()
    .iter()
    .filter_map(|json| records::parse::<OrgRevocation>(json).ok())
    .collect()
}

fn sandbox_tombstones(conn: &Connection, org: &str) -> Vec<OrgRevocation> {
    revocations_in(conn, "relay_org_sandbox_revocations", org)
}

fn provisioner_tombstones(conn: &Connection, org: &str) -> Vec<OrgRevocation> {
    revocations_in(conn, "relay_org_provisioner_revocations", org)
}

/// The org's designated provisioner.
pub(crate) struct Designation {
    delegation: ProvisionerDelegation,
    json: String,
    device_id: String,
    owner_user_id: Option<String>,
    hash: String,
}

fn designation(conn: &Connection, org: &str) -> Option<Designation> {
    let (json, device_id, owner_user_id, hash): (String, String, Option<String>, String) = conn
        .query_row(
            &format!(
                "SELECT delegation_json,device_id,owner_user_id,provisioner_hash FROM {LIVE_PROVISIONERS}
                 WHERE org_id=?1"
            ),
            [org],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    Some(Designation {
        delegation: records::parse(&json).ok()?,
        json,
        device_id,
        owner_user_id,
        hash,
    })
}

/// The org (with a genesis, not disabled by the operator) whose designated
/// provisioner is `device`.
fn provisioner_org(conn: &Connection, device: &str) -> Option<String> {
    conn.query_row(
        &format!(
            "SELECT p.org_id FROM {LIVE_PROVISIONERS} p
             JOIN relay_orgs o ON o.id=p.org_id AND o.disabled_at IS NULL AND o.roster_revision>0
             WHERE p.device_id=?1"
        ),
        [device],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Members with the key an admin confirmed, as `check_hand_off_target` wants
/// them. The label is the username; the check does not compare it.
fn confirmed_members(conn: &Connection, org: &str) -> std::result::Result<Vec<OrgAccount>, Fail> {
    conn.prepare(
        "SELECT m.user_id,u.username,v.account_key_id,v.account_public_key FROM relay_org_members m
         JOIN relay_users u ON u.id=m.user_id AND u.enabled=1
         JOIN relay_account_vaults v ON v.user_id=m.user_id AND v.account_key_id=m.account_key_id
         WHERE m.org_id=?1 AND m.removed_at IS NULL",
    )
    .and_then(|mut stmt| {
        stmt.query_map([org], |row| {
            Ok(OrgAccount {
                user_id: row.get(0)?,
                label: row.get(1)?,
                account_key_id: row.get(2)?,
                account_public_key: row.get(3)?,
            })
        })?
        .collect()
    })
    .map_err(sql)
}

fn live_admin(conn: &Connection, org: &str, user: &str) -> bool {
    membership(conn, org, user).is_some_and(|m| !m.removed && m.role == "admin")
}

fn live_member(conn: &Connection, org: &str, user: &str) -> bool {
    membership(conn, org, user).is_some_and(|m| !m.removed)
}

/// The sandbox, if the caller is an admin of its org or its live assignee.
/// Others, and assignees of a deleted sandbox, learn nothing about it.
fn visible(
    conn: &Connection,
    caller: &Caller,
    id: &str,
) -> std::result::Result<(Sandbox, Org, bool), Fail> {
    let sandbox = load(conn, id).ok_or_else(|| not_found("Sandbox"))?;
    let org = orgs::load_org(conn, &sandbox.org_id).ok_or_else(|| not_found("Sandbox"))?;
    let Some(m) = membership(conn, &org.id, &caller.user.id).filter(|m| !m.removed) else {
        return Err(not_found("Sandbox"));
    };
    let admin = m.role == "admin";
    let assignee = sandbox.assigned_user_id.as_deref() == Some(caller.user.id.as_str())
        && sandbox.deleted_at.is_none();
    if !admin && !assignee {
        return Err(not_found("Sandbox"));
    }
    Ok((sandbox, org, admin))
}

fn username(conn: &Connection, user: &str) -> Option<String> {
    conn.query_row(
        "SELECT username FROM relay_users WHERE id=?1",
        [user],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// The sandbox view of docs/sandboxes.md; `online` and `provisionerOnline`
/// are filled in by `mark_online`, without the database lock.
fn view(conn: &Connection, s: &Sandbox) -> Value {
    let device_name: Option<String> = s.device_id.as_deref().and_then(|device| {
        conn.query_row(
            "SELECT name FROM relay_devices WHERE id=?1",
            [device],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
    });
    let enrolled: bool = s.device_id.as_deref().is_some_and(|device| {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_device_certificates WHERE device_id=?1)",
            [device],
            |r| r.get(0),
        )
        .unwrap_or(false)
    });
    let history = Sandbox::values(&s.history_json);
    let record = history
        .as_array()
        .and_then(|items| items.last().cloned())
        .unwrap_or(Value::Null);
    json!({
        "id": s.id,
        "orgId": s.org_id,
        "name": s.name,
        "provider": s.provider,
        "deviceId": s.allocated_device_id,
        "deviceName": device_name,
        "online": false,
        "provisionerDeviceId": s.provisioner_device_id,
        "provisionerOnline": false,
        "assignee": s.assigned_user_id.as_deref().map(|user| json!({
            "userId": user,
            "username": username(conn, user),
        })),
        "assigneeAccountKeyId": s.assignee_key,
        "recordRevision": s.record_revision,
        "record": record,
        "history": history,
        "handOffsFrozen": s.frozen,
        "revocation": tombstone(conn, &s.org_id, &s.id),
        "providerState": s.provider_state,
        "providerError": s.provider_error,
        "operation": s.operation,
        "status": s.status_json.as_deref().and_then(|json| serde_json::from_str::<Value>(json).ok()),
        "enrolled": enrolled,
        "tokenPending": token_pending(conn, &s.id),
        "createdByUserId": s.created_by,
        "createdAt": s.created_at,
        "updatedAt": s.updated_at,
        "deletedAt": s.deleted_at,
    })
}

async fn mark_online(state: &AppState, items: &mut [Value]) {
    let sockets = state.sockets.read().await;
    for item in items {
        let online = item["deviceName"].is_string()
            && item["deviceId"]
                .as_str()
                .is_some_and(|device| sockets.contains_key(device));
        let provisioner = item["provisionerDeviceId"]
            .as_str()
            .is_some_and(|device| sockets.contains_key(device));
        item["online"] = json!(online);
        item["provisionerOnline"] = json!(provisioner);
    }
}

fn provisioner_view(conn: &Connection, d: &Designation) -> Value {
    let device_name: Option<String> = conn
        .query_row(
            "SELECT name FROM relay_devices WHERE id=?1",
            [&d.device_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    json!({
        "deviceId": d.device_id,
        "deviceName": device_name,
        "ownerUserId": d.owner_user_id,
        "ownerUsername": d.owner_user_id.as_deref().and_then(|user| username(conn, user)),
        "connectionLabel": d.delegation.connection_label,
        "createdAt": d.delegation.created_at,
        "online": false,
        "delegation": serde_json::from_str::<Value>(&d.json).unwrap_or(Value::Null),
    })
}

// ---------------------------------------------------------------------------
// Device tokens

fn recent_sign_in(conn: &Connection, headers: &HeaderMap) -> std::result::Result<(), Fail> {
    let token = extract_session_token(headers, &TokenQuery::default()).unwrap_or_default();
    if auth_factors::recent(conn, &token) {
        Ok(())
    } else {
        Err(fail(
            StatusCode::FORBIDDEN,
            "reauthentication_required",
            "Sign in again to create or reassign a sandbox",
        ))
    }
}

fn new_token() -> String {
    let mut bytes = [0_u8; 24];
    OsRng.fill_bytes(&mut bytes);
    format!(
        "rcd_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

/// Give the sandbox's device row (re-created with the same ID if the
/// previous assignee's account was deleted) to `owner` with a new token, and
/// queue it for the provisioner (`queue_token`); no browser ever gets it. The
/// old token and setup credential stop working; the caller closes the tunnel
/// and pushes the delivery (`schedule_token_push`).
fn install_token(
    conn: &Connection,
    secret: &str,
    sandbox: &Sandbox,
    owner: &str,
    record_hash: Option<&str>,
) -> std::result::Result<String, Fail> {
    let token = new_token();
    let device = &sandbox.allocated_device_id;
    let updated = conn
        .execute(
            "UPDATE relay_devices SET owner_user_id=?2,token=NULL,token_hash=?3,token_preview=?4 WHERE id=?1",
            params![device, owner, hash_device_token(&token), preview_token(&token)],
        )
        .map_err(sql)?;
    if updated == 0 {
        conn.execute(
            "INSERT INTO relay_devices(id,owner_user_id,name,token,token_hash,token_preview,created_at)
             VALUES (?1,?2,?3,NULL,?4,?5,?6)",
            params![
                device,
                owner,
                sandbox.name,
                hash_device_token(&token),
                preview_token(&token),
                now_rfc3339()
            ],
        )
        .map_err(sql)?;
    }
    device_tokens::save(conn, secret, device, &token).map_err(internal)?;
    // A setup code issued for the device before would redeem the new token.
    conn.execute(
        "DELETE FROM relay_bootstrap_codes WHERE device_id=?1",
        [device],
    )
    .map_err(sql)?;
    conn.execute(
        "UPDATE relay_org_sandboxes SET device_id=?2 WHERE id=?1",
        params![sandbox.id, device],
    )
    .map_err(sql)?;
    queue_token(conn, &sandbox.id, record_hash)
}

/// Queue the sandbox's current device token for its org's provisioner under
/// a new delivery ID, replacing (superseding) any earlier delivery. Answers
/// the delivery ID.
fn queue_token(
    conn: &Connection,
    sandbox: &str,
    record_hash: Option<&str>,
) -> std::result::Result<String, Fail> {
    let delivery = Uuid::new_v4().to_string();
    // The designated device the token is minted or re-delivered for: a later
    // designation of another device (also after a designation vanished with
    // its device) rotates it first.
    conn.execute(
        "INSERT INTO relay_org_sandbox_token_deliveries(sandbox_id,delivery_id,record_hash,created_at,provisioner_device_id)
         VALUES (?1,?2,?3,?4,(SELECT p.device_id FROM relay_org_provisioners p
           JOIN relay_org_sandboxes s ON s.org_id=p.org_id WHERE s.id=?1))
         ON CONFLICT(sandbox_id) DO UPDATE SET delivery_id=excluded.delivery_id,
           record_hash=excluded.record_hash,created_at=excluded.created_at,sent_at=NULL,acked_at=NULL,
           provisioner_device_id=excluded.provisioner_device_id",
        params![sandbox, delivery, record_hash, now_rfc3339()],
    )
    .map_err(sql)?;
    Ok(delivery)
}

/// The `relay.sandbox-token` frames waiting for `device`, the designated
/// provisioner of an enabled org: one per live sandbox of that org whose
/// delivery it has not acknowledged, with the token the relay holds now.
fn pending_tokens(
    conn: &Connection,
    secret: &str,
    device: &str,
    only: Option<&str>,
) -> Vec<String> {
    let rows: Vec<(String, String, String, String, Option<String>)> = conn
        .prepare(&format!(
            "SELECT s.id,s.org_id,s.allocated_device_id,t.delivery_id,t.record_hash
             FROM relay_org_sandbox_token_deliveries t
             JOIN relay_org_sandboxes s ON s.id=t.sandbox_id AND s.deleted_at IS NULL
               AND s.device_id=s.allocated_device_id
             JOIN {LIVE_PROVISIONERS} p ON p.org_id=s.org_id AND p.device_id=?1
             JOIN relay_orgs o ON o.id=s.org_id AND o.disabled_at IS NULL
             WHERE t.acked_at IS NULL AND s.provider='dokploy' AND (?2 IS NULL OR s.id=?2)
             ORDER BY t.created_at, s.id"
        ))
        .and_then(|mut stmt| {
            stmt.query_map(params![device, only], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect()
        })
        .unwrap_or_default();
    rows.into_iter()
        .filter_map(|(sandbox, org, device_id, delivery, record_hash)| {
            let token = device_tokens::get_or_create(conn, secret, &device_id)
                .inspect_err(|_| tracing::warn!(%sandbox, "Sandbox token could not be read"))
                .ok()?;
            let _ = conn.execute(
                "UPDATE relay_org_sandbox_token_deliveries SET sent_at=?2 WHERE delivery_id=?1",
                params![delivery, now_rfc3339()],
            );
            Some(
                json!({
                    "type": "relay.sandbox-token",
                    "deliveryId": delivery,
                    "orgId": org,
                    "sandboxId": sandbox,
                    "deviceId": device_id,
                    "token": token,
                    "recordHash": record_hash,
                })
                .to_string(),
            )
        })
        .collect()
}

/// Send `device` its waiting token deliveries, if it is connected: when it
/// connects, and after a token is minted or re-delivered. It runs on its own
/// task: callers may hold the database lock.
pub(crate) fn schedule_device_tokens(state: &Arc<AppState>, device: &str) {
    let state = state.clone();
    let device = device.to_string();
    tokio::spawn(async move {
        let connection = state
            .sockets
            .read()
            .await
            .get(&device)
            .map(|s| s.connection_id);
        let Some(connection) = connection else {
            return;
        };
        let frames = pending_tokens(
            &*state.store.conn.lock().await,
            &state.store.session_secret,
            &device,
            None,
        );
        for frame in frames {
            crate::send_required(&state, &device, connection, frame).await;
        }
    });
}

/// Push the org's waiting token deliveries to its provisioner.
fn schedule_token_push(state: &Arc<AppState>, conn: &Connection, org: &str) {
    if let Some(d) = designation(conn, org) {
        schedule_device_tokens(state, &d.device_id);
    }
}

/// `{"type": "relay.sandbox-token.ack", "deliveryId"}` from the provisioner:
/// it stored the token. Only the current delivery of a sandbox of an org
/// this device is the designated provisioner of counts; a superseded one is
/// ignored, and its newer delivery stays pending.
pub(crate) async fn token_ack(state: &AppState, device: &str, msg: &Value) {
    let Some(delivery) = msg["deliveryId"].as_str() else {
        return;
    };
    let conn = state.store.conn.lock().await;
    let acked: Option<(String, String)> = conn
        .query_row(
            &format!(
                "SELECT s.id,s.org_id FROM relay_org_sandbox_token_deliveries t
                 JOIN relay_org_sandboxes s ON s.id=t.sandbox_id
                 JOIN {LIVE_PROVISIONERS} p ON p.org_id=s.org_id AND p.device_id=?2
                 WHERE t.delivery_id=?1 AND t.acked_at IS NULL"
            ),
            params![delivery, device],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((sandbox, org)) = acked else {
        return;
    };
    if conn
        .execute(
            "UPDATE relay_org_sandbox_token_deliveries SET acked_at=?2 WHERE delivery_id=?1",
            params![delivery, now_rfc3339()],
        )
        .is_ok()
    {
        orgs::audit(
            &conn,
            &org,
            None,
            "sandbox.token_delivered",
            Some(&sandbox),
            json!({"deviceId": device}),
        );
    }
}

/// Whether the sandbox's latest token delivery waits for the provisioner.
fn token_pending(conn: &Connection, sandbox: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_org_sandbox_token_deliveries WHERE sandbox_id=?1 AND acked_at IS NULL)",
        [sandbox],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Close the device's tunnel, after the change that calls this committed. It
/// runs on its own task: the caller still holds the database lock.
fn drop_socket(state: &Arc<AppState>, device: &str, reason: metrics::EndReason) {
    let state = state.clone();
    let device = device.to_string();
    tokio::spawn(async move {
        if let Some(socket) = state.sockets.write().await.remove(&device) {
            state.metrics.disconnected(socket.connection_id, reason);
        }
    });
}

fn too_many(message: &str) -> Fail {
    fail(StatusCode::TOO_MANY_REQUESTS, "rate_limited", message)
}

/// New tokens for every live sandbox of the org (owners unchanged), queued
/// for the org's provisioner: the previous provisioner's copies stop
/// working. Answers the sandbox devices whose tunnels to close.
fn rotate_all(
    conn: &Connection,
    secret: &str,
    org: &str,
) -> std::result::Result<Vec<String>, Fail> {
    let rows: Vec<Sandbox> = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM relay_org_sandboxes WHERE org_id=?1 AND deleted_at IS NULL
               AND device_id IS NOT NULL AND assigned_user_id IS NOT NULL AND provider='dokploy'"
        ))
        .and_then(|mut stmt| stmt.query_map([org], sandbox_row)?.collect())
        .map_err(sql)?;
    let mut devices = Vec::new();
    for s in rows {
        let owner = s.assigned_user_id.clone().expect("assigned");
        let hash = s.history().last().map(records::sandbox_record_hash);
        install_token(conn, secret, &s, &owner, hash.as_deref())?;
        devices.push(s.allocated_device_id.clone());
    }
    Ok(devices)
}

/// A designation whose owner is no longer a live admin with the delegation's
/// key, or no longer owns the device, is not honoured (`LIVE_PROVISIONERS`).
/// Retire it: drop the row, rotate every sandbox token so the old
/// provisioner's copies die, and answer the former device and the sandbox
/// devices to disconnect. Called with each org-state push.
pub(crate) fn retire_stale(
    conn: &Connection,
    secret: &str,
    org: &str,
) -> Option<(String, Vec<String>)> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT device_id FROM relay_org_provisioners WHERE org_id=?1",
            [org],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    let former = raw?;
    if designation(conn, org).is_some() {
        return None;
    }
    let tx = conn.unchecked_transaction().ok()?;
    tx.execute("DELETE FROM relay_org_provisioners WHERE org_id=?1", [org])
        .ok()?;
    let devices = rotate_all(&tx, secret, org).ok()?;
    orgs::audit(
        &tx,
        org,
        None,
        "provisioner.lapsed",
        Some(&former),
        json!({"deviceId": former}),
    );
    tx.commit().ok()?;
    Some((former, devices))
}

/// Retire every designation of `devices` before they are deleted (by their
/// owner, or with the owner's account): the row would vanish by cascade
/// without rotating the tokens the device holds. Call inside the transaction
/// that deletes them; answers `(org, former, rotated)` for `after_retired`.
/// `(org, former provisioner device, sandbox devices to disconnect)`.
pub(crate) type Retired = (String, String, Vec<String>);

pub(crate) fn retire_devices(
    conn: &Connection,
    secret: &str,
    devices: &[String],
) -> std::result::Result<Vec<Retired>, Fail> {
    let mut out = Vec::new();
    for device in devices {
        let orgs: Vec<String> = conn
            .prepare("SELECT org_id FROM relay_org_provisioners WHERE device_id=?1")
            .and_then(|mut stmt| stmt.query_map([device], |r| r.get(0))?.collect())
            .map_err(sql)?;
        for org in orgs {
            conn.execute("DELETE FROM relay_org_provisioners WHERE org_id=?1", [&org])
                .map_err(sql)?;
            let rotated = rotate_all(conn, secret, &org)?;
            orgs::audit(
                conn,
                &org,
                None,
                "provisioner.lapsed",
                Some(device),
                json!({"deviceId": device, "deleted": true}),
            );
            out.push((org, device.clone(), rotated));
        }
    }
    Ok(out)
}

/// After a retired designation: close the sandboxes' tunnels and tell the
/// former provisioner.
pub(crate) fn after_retired(
    state: &Arc<AppState>,
    org: &str,
    former: String,
    devices: Vec<String>,
) {
    for device in devices {
        drop_socket(state, &device, metrics::EndReason::TokenRotated);
    }
    push_to_former(state, former, org.to_string());
}

// ---------------------------------------------------------------------------
// Access to the provisioner (the `sandbox` source)

/// What the `sandbox` access source may reach on P.
#[derive(Debug, PartialEq, Eq)]
enum Target<'a> {
    Key,
    Register,
    /// `PUT /api/transport/revocations`: the caller's browser revocations.
    Revocations,
    List,
    Collection,
    Sandbox(&'a str, Vec<&'a str>),
}

fn target<'a>(method: &str, path: &'a str) -> Option<Target<'a>> {
    let pathname = path.split('?').next().unwrap_or(path);
    if pathname.contains(['%', '\\']) {
        return None;
    }
    let segments: Vec<&str> = pathname.split('/').skip(1).collect();
    if segments.iter().any(|s| matches!(*s, "" | "." | "..")) {
        return None;
    }
    match (method, segments.as_slice()) {
        ("GET", ["api", "transport", "key"]) => Some(Target::Key),
        ("POST", ["api", "transport", "browser"]) => Some(Target::Register),
        ("PUT", ["api", "transport", "revocations"]) => Some(Target::Revocations),
        ("GET", ["api", "transport", "sandboxes"]) => Some(Target::List),
        (_, ["api", "transport", "sandboxes"]) => Some(Target::Collection),
        (_, ["api", "transport", "sandboxes", id, rest @ ..]) => {
            Some(Target::Sandbox(id, rest.to_vec()))
        }
        _ => None,
    }
}

/// The route rule for an access of kind `sandbox` (`route_acl::access_allows`).
/// Registration and revocation pushes pass only encrypted, through
/// `grantee_registration_request`.
pub(crate) fn path_allowed(method: &str, path: &str) -> bool {
    target(method, path).is_some_and(|t| !matches!(t, Target::Register | Target::Revocations))
}

fn sandbox_access() -> EffectiveAccess {
    let mut access = owner_access();
    access.kind = "sandbox";
    access.scope = "sandbox".to_string();
    access.thread_access = "none".to_string();
    access.workspace_access = "none".to_string();
    access.workspace_scope = None;
    access.can_create_threads = false;
    access
}

/// The `sandbox` access source on `device`: it is the designated provisioner
/// of an org (enabled, with a genesis), the caller is a live admin of it, or a
/// live member assigned one of its live sandboxes, and the path is one the
/// docs list for them. Admins reach every sandbox path; an assignee lists and
/// reaches only their own sandboxes.
/// Whether `provisioner_access` can apply to this request at all (it names a
/// provisioner's sandbox route).
pub(crate) fn provisioner_route(method: &str, path: &str) -> bool {
    target(method, path).is_some()
}

pub(crate) fn provisioner_access(
    conn: &Connection,
    user: &str,
    device: &str,
    method: &str,
    path: &str,
) -> Option<EffectiveAccess> {
    let target = target(method, path)?;
    let org = provisioner_org(conn, device)?;
    if !load_user_by_id(conn, user).is_some_and(|u| u.enabled == 1) {
        return None;
    }
    let m = membership(conn, &org, user).filter(|m| !m.removed)?;
    if m.role == "admin" {
        return Some(sandbox_access());
    }
    let mine: Vec<String> = conn
        .prepare(
            "SELECT id FROM relay_org_sandboxes WHERE org_id=?1 AND assigned_user_id=?2 AND deleted_at IS NULL",
        )
        .and_then(|mut stmt| stmt.query_map(params![org, user], |r| r.get(0))?.collect())
        .ok()?;
    let allowed = !mine.is_empty()
        && match target {
            Target::Key | Target::Register | Target::Revocations | Target::List => true,
            Target::Collection => false,
            Target::Sandbox(id, _) => mine.iter().any(|m| m == id),
        };
    allowed.then(sandbox_access)
}

/// Whether `user` may read the provisioner `device`'s certificate, which a
/// browser checks under its owner's key before it talks to it.
pub(crate) fn provisioner_reader(conn: &Connection, user: &str, device: &str) -> bool {
    provisioner_access(conn, user, device, "GET", "/api/transport/key").is_some()
}

/// A sandbox device's relay owner is its assignee, but only while they are a
/// live member of the org, the org is not disabled and the sandbox not
/// deleted. Other devices: always.
pub(crate) fn owner_may_use(conn: &Connection, device: &str, user: &str) -> bool {
    let row: Option<(String, bool, bool)> = conn
        .query_row(
            "SELECT s.org_id,s.deleted_at IS NOT NULL,o.disabled_at IS NOT NULL FROM relay_org_sandboxes s
             JOIN relay_orgs o ON o.id=s.org_id WHERE s.device_id=?1",
            [device],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .ok()
        .flatten();
    match row {
        None => true,
        Some((org, deleted, disabled)) => !deleted && !disabled && live_member(conn, &org, user),
    }
}

pub(crate) fn is_sandbox_device(conn: &Connection, device: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_org_sandboxes WHERE allocated_device_id=?1)",
        [device],
        |r| r.get(0),
    )
    .unwrap_or(true)
}

/// `{sandboxId, orgId, orgName}` for a sandbox device in the device list.
pub(crate) fn device_label(conn: &Connection, device: &str) -> Option<Value> {
    conn.prepare_cached(
        "SELECT s.id,s.org_id,o.name FROM relay_org_sandboxes s JOIN relay_orgs o ON o.id=s.org_id
         WHERE s.device_id=?1",
    )
    .and_then(|mut stmt| {
        stmt.query_row([device], |r| {
            Ok(json!({
                "sandboxId": r.get::<_, String>(0)?,
                "orgId": r.get::<_, String>(1)?,
                "orgName": r.get::<_, String>(2)?,
            }))
        })
    })
    .optional()
    .ok()
    .flatten()
}

// ---------------------------------------------------------------------------
// Org state

/// Which sandbox records an org state carries (`orgs::StateView::sandboxes`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    /// None, and no provisioner.
    #[default]
    None,
    /// Every sandbox (admins, the provisioner's device).
    All,
    /// The sandboxes assigned to this user.
    Assigned(String),
    /// The sandbox of this device.
    Device(String),
    /// Only the provisioner and its revocations (a replaced provisioner).
    ProvisionerOnly,
}

/// The four sandbox keys of an org state (docs/sandboxes.md, Frames).
pub(crate) fn state_parts(
    conn: &Connection,
    org: &str,
    scope: &Scope,
) -> std::result::Result<serde_json::Map<String, Value>, Fail> {
    let mut out = serde_json::Map::new();
    let with_provisioner = *scope != Scope::None;
    out.insert(
        "provisioner".into(),
        match designation(conn, org).filter(|_| with_provisioner) {
            Some(d) => {
                json!({"delegation": serde_json::from_str::<Value>(&d.json).map_err(internal)?})
            }
            None => Value::Null,
        },
    );
    out.insert(
        "provisionerRevocations".into(),
        if with_provisioner {
            json!(provisioner_tombstones(conn, org))
        } else {
            json!([])
        },
    );
    // The verifier's side of `check_hand_off_target`: the members whose key an
    // admin confirmed, for the provisioner (and admins).
    // Not to sandbox devices: they take no hand-offs.
    if matches!(scope, Scope::All) {
        let members: Vec<Value> = confirmed_members(conn, org)?
            .into_iter()
            .map(|m| {
                json!({
                    "userId": m.user_id,
                    "accountKeyId": m.account_key_id,
                    "accountPublicKey": m.account_public_key,
                })
            })
            .collect();
        out.insert("members".into(), json!(members));
    } else {
        out.insert("members".into(), json!([]));
    }
    let (all, user, device) = match scope {
        Scope::All => (true, None, None),
        Scope::Assigned(user) => (false, Some(user.as_str()), None),
        Scope::Device(device) => (false, None, Some(device.as_str())),
        Scope::None | Scope::ProvisionerOnly => {
            out.insert("sandboxRecords".into(), json!([]));
            out.insert("sandboxRecordsTruncated".into(), json!(false));
            out.insert("sandboxRevocations".into(), json!([]));
            return Ok(out);
        }
    };
    let rows: Vec<Sandbox> = conn
        .prepare(&format!(
            "SELECT {COLUMNS} FROM relay_org_sandboxes WHERE org_id=?1
               AND (?2 OR assigned_user_id=?3 OR device_id=?4) ORDER BY created_at, id"
        ))
        .and_then(|mut stmt| {
            stmt.query_map(params![org, all, user, device], sandbox_row)?
                .collect()
        })
        .map_err(sql)?;
    let mut sandbox_records = Vec::new();
    let mut revocations = Vec::new();
    let mut bytes = 0;
    let mut truncated = false;
    for s in &rows {
        if let Some(r) = tombstone(conn, org, &s.id) {
            revocations.push(r);
        }
        if s.deleted_at.is_none() && s.record_revision > 0 {
            bytes += s.history_json.len() + s.forks_json.len();
            if bytes > MAX_STATE_RECORD_BYTES {
                truncated = true;
                continue;
            }
            sandbox_records.push(json!({
                "sandboxId": s.id,
                "history": Sandbox::values(&s.history_json),
                "handOffsFrozen": s.frozen,
                "handOffForks": Sandbox::values(&s.forks_json),
            }));
        }
    }
    out.insert("sandboxRecords".into(), json!(sandbox_records));
    out.insert("sandboxRecordsTruncated".into(), json!(truncated));
    out.insert("sandboxRevocations".into(), json!(revocations));
    Ok(out)
}

/// Orgs a device gets in `relay.org-state` because it is their provisioner or
/// one of their live sandboxes.
pub(crate) fn device_orgs(conn: &Connection, device: &str) -> Vec<String> {
    conn.prepare(&format!(
        "SELECT org_id FROM {LIVE_PROVISIONERS} WHERE device_id=?1
         UNION SELECT org_id FROM relay_org_sandboxes WHERE device_id=?1 AND deleted_at IS NULL"
    ))
    .and_then(|mut stmt| stmt.query_map([device], |r| r.get(0))?.collect())
    .unwrap_or_default()
}

/// The provisioner's and the live sandboxes' devices of an org.
pub(crate) fn org_devices(conn: &Connection, org: &str) -> Vec<String> {
    conn.prepare(&format!(
        "SELECT device_id FROM {LIVE_PROVISIONERS} WHERE org_id=?1
         UNION SELECT device_id FROM relay_org_sandboxes WHERE org_id=?1 AND device_id IS NOT NULL
           AND deleted_at IS NULL"
    ))
    .and_then(|mut stmt| stmt.query_map([org], |r| r.get(0))?.collect())
    .unwrap_or_default()
}

/// What `device` gets of the org's sandboxes in its org state.
pub(crate) fn device_scope(conn: &Connection, device: &str, org: &str) -> Scope {
    if designation(conn, org).is_some_and(|d| d.device_id == device) {
        return Scope::All;
    }
    let sandbox: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_sandboxes WHERE org_id=?1 AND device_id=?2 AND deleted_at IS NULL)",
            params![org, device],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if sandbox {
        Scope::Device(device.to_string())
    } else {
        Scope::None
    }
}

/// Tell a replaced or removed provisioner, which no longer gets the org's
/// state, about the current designation and the provisioner revocations, so
/// it stands down.
fn push_to_former(state: &Arc<AppState>, device: String, org: String) {
    let state = state.clone();
    tokio::spawn(async move {
        let frame = {
            let conn = state.store.conn.lock().await;
            // Sent again each time it connects, until it is designated again
            // (`resend_stand_down`).
            let _ = conn.execute(
                "INSERT OR IGNORE INTO relay_org_former_provisioners(org_id,device_id,created_at) VALUES (?1,?2,?3)",
                params![org, device, now_rfc3339()],
            );
            let Some(o) = orgs::load_org(&conn, &org) else {
                return;
            };
            let view = orgs::StateView {
                sandboxes: Scope::ProvisionerOnly,
                ..Default::default()
            };
            match orgs::state_value(&conn, &o, &view) {
                Ok(value) => json!({"type": "relay.org-state", "orgs": [value]}).to_string(),
                Err(_) => return,
            }
        };
        let connection = state
            .sockets
            .read()
            .await
            .get(&device)
            .map(|s| s.connection_id);
        if let Some(connection) = connection {
            crate::send_required(&state, &device, connection, frame).await;
        }
    });
}

/// On a device's connection: a provisioner that was replaced, removed or
/// lapsed while it was offline gets the stand-down again.
pub(crate) fn resend_stand_down(state: &Arc<AppState>, conn: &Connection, device: &str) {
    let orgs: Vec<String> = conn
        .prepare(
            "SELECT f.org_id FROM relay_org_former_provisioners f WHERE f.device_id=?1
               AND NOT EXISTS(SELECT 1 FROM relay_org_provisioners p WHERE p.org_id=f.org_id AND p.device_id=?1)",
        )
        .and_then(|mut stmt| stmt.query_map([device], |r| r.get(0))?.collect())
        .unwrap_or_default();
    for org in orgs {
        push_to_former(state, device.to_string(), org);
    }
}

// ---------------------------------------------------------------------------
// Org-managed attachments

/// The sandbox an attachment row comes from, if any.
pub(crate) fn attachment_sandbox(conn: &Connection, attachment: &str) -> Option<String> {
    conn.query_row(
        "SELECT sandbox_id FROM relay_org_sandbox_attachments WHERE attachment_id=?1",
        [attachment],
        |r| r.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

/// Whether an org-managed attachment still grants: the sandbox is live and
/// not tombstoned, and the signer of its newest admin-signed revision is an
/// admin of the revision it pins and of the head (the device's rule for a
/// stored record).
pub(crate) fn attachment_counts(
    conn: &Connection,
    signers: &mut crate::org_access::Signers,
    sandbox: &str,
) -> bool {
    let Some(s) = load(conn, sandbox) else {
        return false;
    };
    if s.deleted_at.is_some() || tombstone(conn, &s.org_id, &s.id).is_some() {
        return false;
    }
    let Some(first) = s.history().into_iter().next() else {
        return false;
    };
    signers.admin_counts(
        conn,
        &first.org_id,
        first.roster_pin.revision,
        &first.signer_account_key_id,
    )
}

/// Whether a sandbox project's ceiling gives more than reading: control,
/// file writes or starting conversations. Such an org-managed attachment
/// needs the assignee's approval of each member whatever the record's
/// `requireApproval` says, as the sandbox device enforces too
/// (docs/sandboxes.md, Org-managed attachments).
fn above_read(c: &pockymoe_protocol::org::Ceiling) -> bool {
    c.thread_access == pockymoe_protocol::org::ThreadAccess::Control
        || c.workspace_access == pockymoe_protocol::org::WorkspaceAccess::Write
        || c.can_create_threads
}

/// Make the sandbox's attachment rows match the head's projects: whole-device
/// rows owned by the assignee, linked in `relay_org_sandbox_attachments`.
/// Rows of projects no longer listed go; owner approvals go when the owner
/// key changes or a ceiling widens, as for an owner's replaced attachment.
fn sync_attachments(
    conn: &Connection,
    sandbox: &Sandbox,
    head: &SandboxRecord,
    json: &str,
    owner: &str,
) -> std::result::Result<(), Fail> {
    let now = now_rfc3339();
    let mut wanted = Vec::new();
    for p in &head.projects {
        let project = orgs::load_project(conn, &p.project_id)
            .filter(|project| project.org.id == sandbox.org_id)
            .ok_or_else(|| not_found("Project"))?;
        if project.closed {
            return Err(fail(
                StatusCode::CONFLICT,
                "project_closed",
                "This project is closed",
            ));
        }
        let held: Option<(String, String, String, bool, String)> = conn
            .query_row(
                "SELECT a.owner_account_key_id,a.thread_access,a.workspace_access,a.can_create_threads,
                        COALESCE(sa.sandbox_id,'')
                 FROM relay_project_attachments a
                 LEFT JOIN relay_org_sandbox_attachments sa ON sa.attachment_id=a.id WHERE a.id=?1",
                [&p.attachment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()
            .map_err(sql)?;
        if let Some((key, thread, workspace, create, linked)) = &held {
            if linked != &sandbox.id {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "attachment_exists",
                    "Another attachment uses this attachment ID",
                ));
            }
            let old = crate::org_access::ceiling(thread, workspace, *create);
            let widens = p.ceiling.thread_access > old.thread_access
                || p.ceiling.workspace_access > old.workspace_access
                || (p.ceiling.can_create_threads && !old.can_create_threads);
            if key != &head.assignee.account_key_id || widens {
                conn.execute(
                    "DELETE FROM relay_project_approvals WHERE attachment_id=?1",
                    [&p.attachment_id],
                )
                .map_err(sql)?;
            }
        }
        conn.execute(
            "INSERT INTO relay_project_attachments(id,org_id,project_id,device_id,owner_user_id,owner_account_key_id,
               scope,workspace_id,workspace_label,thread_access,workspace_access,can_create_threads,require_approval,
               record_json,expires_at,created_at,updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,'device',NULL,NULL,?7,?8,?9,?10,?11,NULL,?12,?12)
             ON CONFLICT(id) DO UPDATE SET project_id=excluded.project_id,owner_user_id=excluded.owner_user_id,
               owner_account_key_id=excluded.owner_account_key_id,thread_access=excluded.thread_access,
               workspace_access=excluded.workspace_access,can_create_threads=excluded.can_create_threads,
               require_approval=excluded.require_approval,record_json=excluded.record_json,
               updated_at=excluded.updated_at",
            params![
                p.attachment_id,
                sandbox.org_id,
                p.project_id,
                sandbox.allocated_device_id,
                owner,
                head.assignee.account_key_id,
                p.ceiling.thread_access.as_str(),
                p.ceiling.workspace_access.as_str(),
                p.ceiling.can_create_threads,
                p.require_approval || above_read(&p.ceiling),
                json,
                now
            ],
        )
        .map_err(sql)?;
        conn.execute(
            "INSERT OR IGNORE INTO relay_org_sandbox_attachments(attachment_id,sandbox_id) VALUES (?1,?2)",
            params![p.attachment_id, sandbox.id],
        )
        .map_err(sql)?;
        wanted.push(p.attachment_id.clone());
    }
    conn.execute(
        "DELETE FROM relay_project_attachments WHERE id IN
           (SELECT attachment_id FROM relay_org_sandbox_attachments WHERE sandbox_id=?1)
           AND id NOT IN (SELECT value FROM json_each(?2))",
        params![sandbox.id, json!(wanted).to_string()],
    )
    .map_err(sql)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Routes: sandboxes

/// `GET /relay/orgs/{orgId}/sandboxes`.
async fn list_sandboxes(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let (mut items, mut provisioner) = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let (org, m) = orgs::member_org(&conn, &caller, &org_id)?;
        let admin = m.role == "admin";
        let rows: Vec<Sandbox> = conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM relay_org_sandboxes WHERE org_id=?1
                   AND (?2 OR (assigned_user_id=?3 AND deleted_at IS NULL))
                 ORDER BY deleted_at IS NOT NULL, name COLLATE NOCASE, id"
            ))
            .and_then(|mut stmt| {
                stmt.query_map(params![org.id, admin, caller.user.id], sandbox_row)?
                    .collect()
            })
            .map_err(sql)?;
        let items: Vec<Value> = rows.iter().map(|s| view(&conn, s)).collect();
        let provisioner = designation(&conn, &org.id).map(|d| provisioner_view(&conn, &d));
        (items, provisioner)
    };
    mark_online(&state, &mut items).await;
    if let Some(p) = provisioner.as_mut() {
        let sockets = state.sockets.read().await;
        p["online"] = json!(p["deviceId"]
            .as_str()
            .is_some_and(|d| sockets.contains_key(d)));
    }
    ok(json!({"sandboxes": items, "provisioner": provisioner}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateInput {
    id: String,
    name: String,
    assignee_user_id: String,
    provider: String,
}

fn valid_sandbox_id(id: &str) -> bool {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    B64.decode(id)
        .is_ok_and(|bytes| bytes.len() == 16 && B64.encode(&bytes) == id)
}

/// The account a sandbox may be assigned to: a live, enabled member whose
/// vault key is the one an admin confirmed.
fn assignable(conn: &Connection, org: &str, user: &str) -> std::result::Result<String, Fail> {
    let refused = || {
        fail(
            StatusCode::CONFLICT,
            "assignee_unconfirmed",
            "Assign the sandbox to a member whose account key an admin confirmed",
        )
    };
    let confirmed = membership(conn, org, user)
        .filter(|m| !m.removed)
        .and_then(|m| m.key)
        .ok_or_else(refused)?;
    let enabled = load_user_by_id(conn, user).is_some_and(|u| u.enabled == 1);
    match orgs::account_key(conn, user) {
        Some((current, _)) if enabled && current == confirmed => Ok(confirmed),
        _ => Err(refused()),
    }
}

/// `POST /relay/orgs/{orgId}/sandboxes {id, name, assigneeUserId, provider}`.
async fn create_sandbox(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: CreateInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    recent_sign_in(&conn, &headers)?;
    if !valid_sandbox_id(&input.id) {
        return Err(org_error(OrgError::InvalidField("sandboxId")));
    }
    let name = orgs::valid_name(&input.name)
        .ok_or_else(|| orgs::bad_request("A sandbox name has 1 to 80 characters"))?;
    // Manual (bare-metal) sandboxes come later (design PR 9).
    if input.provider != "dokploy" {
        return Err(orgs::bad_request("provider must be dokploy"));
    }
    let key = assignable(&conn, &org.id, &input.assignee_user_id)?;
    let provisioner = if input.provider == "dokploy" {
        Some(
            designation(&conn, &org.id)
                .ok_or_else(|| {
                    fail(
                        StatusCode::CONFLICT,
                        "provisioner_required",
                        "Designate a provisioner before creating a Dokploy sandbox",
                    )
                })?
                .device_id,
        )
    } else {
        None
    };
    if load(&conn, &input.id).is_some() {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_exists",
            "A sandbox with this ID exists; a new sandbox needs a new ID",
        ));
    }
    let live: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_org_sandboxes WHERE org_id=?1 AND deleted_at IS NULL",
            [&org.id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if live >= MAX_SANDBOXES {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_limit",
            "This organization has the most sandboxes it can have",
        ));
    }
    let taken: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_sandboxes WHERE org_id=?1 AND name=?2 AND deleted_at IS NULL)",
            params![org.id, name],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if taken {
        return Err(fail(
            StatusCode::CONFLICT,
            "name_taken",
            "This organization has a sandbox with this name",
        ));
    }
    let now = now_rfc3339();
    let device = Uuid::new_v4().to_string();
    let tx = conn.unchecked_transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO relay_org_sandboxes(id,org_id,allocated_device_id,name,provider,provisioner_device_id,
           assigned_user_id,assignee_account_key_id,created_by_user_id,created_at,updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10)",
        params![
            input.id,
            org.id,
            device,
            name,
            input.provider,
            provisioner,
            input.assignee_user_id,
            key,
            caller.user.id,
            now
        ],
    )
    .map_err(sql)?;
    let sandbox = load(&tx, &input.id).ok_or_else(|| internal("lost"))?;
    install_token(
        &tx,
        &state.store.session_secret,
        &sandbox,
        &input.assignee_user_id,
        None,
    )?;
    orgs::audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "sandbox.created",
        Some(&input.id),
        json!({"provider": input.provider, "assigneeUserId": input.assignee_user_id, "deviceId": device}),
    );
    security::audit(&tx, Some(&caller.user.id), "device.created", Some(&device));
    tx.commit().map_err(sql)?;
    let sandbox = load(&conn, &input.id).ok_or_else(|| internal("lost"))?;
    let value = view(&conn, &sandbox);
    // The token goes to the provisioner over its own tunnel, never here.
    schedule_token_push(&state, &conn, &org.id);
    Ok((
        StatusCode::CREATED,
        Json(json!({"sandbox": value, "deviceId": device})),
    )
        .into_response())
}

/// `GET /relay/sandboxes/{id}`: the view and the audit entries naming it.
async fn read_sandbox(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let mut value = {
        let conn = state.store.conn.lock().await;
        let caller = caller(&conn, &state, &headers)?;
        let (sandbox, org, _) = visible(&conn, &caller, &id)?;
        let audit: Vec<Value> = conn
            .prepare(
                "SELECT a.id,a.event,a.actor_user_id,u.username,a.detail_json,a.created_at
                 FROM relay_org_audit a LEFT JOIN relay_users u ON u.id=a.actor_user_id
                 WHERE a.org_id=?1 AND a.subject=?2 ORDER BY a.id DESC LIMIT ?3",
            )
            .and_then(|mut stmt| {
                stmt.query_map(params![org.id, sandbox.id, AUDIT_TAIL], |row| {
                    Ok(json!({
                        "id": row.get::<_, i64>(0)?,
                        "event": row.get::<_, String>(1)?,
                        "actorUserId": row.get::<_, Option<String>>(2)?,
                        "actorUsername": row.get::<_, Option<String>>(3)?,
                        "detail": row.get::<_, Option<String>>(4)?
                            .and_then(|json| serde_json::from_str::<Value>(&json).ok()),
                        "at": admin::rfc3339_from_ms(row.get(5)?),
                    }))
                })?
                .collect()
            })
            .map_err(sql)?;
        json!({"sandbox": view(&conn, &sandbox), "audit": audit})
    };
    let mut items = [value["sandbox"].take()];
    mark_online(&state, &mut items).await;
    let [sandbox] = items;
    value["sandbox"] = sandbox;
    ok(value)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordInput {
    record: Value,
}

fn signer_not_caller(what: &str) -> Fail {
    fail(
        StatusCode::FORBIDDEN,
        "signer_not_caller",
        &format!("Sign the {what} with your own account key"),
    )
}

/// Whether `r` is signed by an admin of the revision it pins and of the head.
fn admin_signed(chain: &VerifiedChain, r: &SandboxRecord) -> bool {
    chain
        .roster_at(r.roster_pin.revision)
        .is_some_and(|roster| {
            roster
                .admins
                .iter()
                .any(|a| a.account_key_id == r.signer_account_key_id)
        })
        && chain.is_admin(&r.signer_account_key_id)
}

/// What changed from the previous head, for the audit.
fn changed(prev: Option<&SandboxRecord>, next: &SandboxRecord) -> Vec<&'static str> {
    let Some(prev) = prev else {
        return vec!["created"];
    };
    let mut out = Vec::new();
    if prev.assignee != next.assignee {
        out.push("assignee");
    }
    if prev.projects != next.projects {
        out.push("projects");
    }
    if prev.spec != next.spec {
        out.push("spec");
    }
    if prev.provisioner_device_id != next.provisioner_device_id {
        out.push("provisioner");
    }
    if prev.roster_pin != next.roster_pin {
        out.push("rosterPin");
    }
    out
}

/// `PUT /relay/sandboxes/{id}/record {record}` (docs/sandboxes.md, Storing a
/// record).
async fn put_record(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RecordInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (sandbox, org, admin) = visible(&conn, &caller, &id)?;
    if sandbox.deleted_at.is_some() {
        return Err(org_error(OrgError::Revoked));
    }
    org.writable()?;
    let (next, json) = record::<SandboxRecord>(&input.record)?;
    if next.signer_account_key_id != caller.key_id {
        return Err(signer_not_caller("sandbox record"));
    }
    if next.org_id != org.id
        || next.sandbox_id != sandbox.id
        || next.device_id != sandbox.allocated_device_id
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_device_mismatch",
            "The record must name this sandbox, its organization and the device the relay allocated to it",
        ));
    }
    let chain = orgs::chain(&conn, &org)?;
    let by_admin = admin_signed(&chain, &next);
    if by_admin && !admin {
        return Err(org_error(OrgError::SignerNotAdmin));
    }
    let history = sandbox.history();
    if !by_admin && sandbox.assigned_user_id.as_deref() != Some(caller.user.id.as_str()) {
        return Err(org_error(OrgError::SignerNotAdmin));
    }
    if by_admin {
        let expected = if sandbox.provider == "dokploy" {
            designation(&conn, &org.id).map(|d| d.device_id)
        } else {
            None
        };
        if next.provisioner_device_id != expected
            || (sandbox.provider == "dokploy") != next.spec.is_some()
        {
            return Err(fail(
                StatusCode::CONFLICT,
                "provisioner_mismatch",
                "The record must name the organization's provisioner (none for a manual sandbox)",
            ));
        }
    }
    let members = confirmed_members(&conn, &org.id)?;
    records::check_hand_off_target(&next, &members).map_err(org_error)?;
    let tombstones = sandbox_tombstones(&conn, &org.id);
    let now = orgs::now_ms();
    let update = if history.is_empty() {
        if next.revision != 1 {
            return Err(org_error(OrgError::InvalidField("revision")));
        }
        records::verify_sandbox_history(
            &chain,
            std::slice::from_ref(&next),
            &tombstones,
            Admission::New,
            now,
        )
        .map_err(org_error)?;
        SandboxUpdate::Advanced {
            history: vec![next.clone()],
            hand_offs_frozen: false,
        }
    } else {
        match records::verify_sandbox_update(
            &chain,
            &history,
            &next,
            &tombstones,
            sandbox.frozen,
            Admission::New,
            now,
        ) {
            Ok(update) => update,
            Err(
                error @ OrgError::SandboxConflict {
                    hand_off_fork: true,
                },
            ) => {
                let mut forks = records_of(&sandbox.forks_json);
                if forks.len() < MAX_FORKS && !forks.contains(&next) {
                    forks.push(next.clone());
                }
                let tx = conn.unchecked_transaction().map_err(sql)?;
                tx.execute(
                    "UPDATE relay_org_sandboxes SET hand_offs_frozen=1,fork_json=?2,updated_at=?3 WHERE id=?1",
                    params![sandbox.id, json!(forks).to_string(), now_rfc3339()],
                )
                .map_err(sql)?;
                orgs::audit(
                    &tx,
                    &org.id,
                    Some(&caller.user.id),
                    "sandbox.handoff_fork",
                    Some(&sandbox.id),
                    json!({"revision": next.revision}),
                );
                tx.commit().map_err(sql)?;
                crate::org_access::schedule_org_push(&state, &org.id);
                return Err(org_error(error));
            }
            Err(error) => return Err(org_error(error)),
        }
    };
    let SandboxUpdate::Advanced {
        history: kept,
        hand_offs_frozen,
    } = update
    else {
        let value = view(&conn, &sandbox);
        return ok(json!({"sandbox": value, "update": "unchanged", "reassigned": false}));
    };
    let head = kept.last().expect("not empty").clone();
    let reassigned = sandbox.assigned_user_id.as_deref() != Some(head.assignee.user_id.as_str())
        || sandbox.assignee_key.as_deref() != Some(head.assignee.account_key_id.as_str());
    // Checked before the rate limit, so a stale session spends none of it.
    if reassigned {
        recent_sign_in(&conn, &headers)?;
    }
    // Accepted hand-offs per sandbox are limited, so histories stay short.
    if !by_admin
        && !state.admission.allow(
            format!("sandbox-handoff:{}", sandbox.id),
            HAND_OFFS_PER_HOUR,
            3600,
        )
    {
        return Err(too_many(
            "Too many hand-offs of this sandbox; try again later",
        ));
    }
    let forks = if by_admin {
        json!([])
    } else {
        Sandbox::values(&sandbox.forks_json)
    };
    let tx = conn.unchecked_transaction().map_err(sql)?;
    tx.execute(
        "UPDATE relay_org_sandboxes SET record_json=?2,record_revision=?3,history_json=?4,hand_offs_frozen=?5,
           fork_json=?6,provisioner_device_id=COALESCE(?7,provisioner_device_id),updated_at=?8 WHERE id=?1",
        params![
            sandbox.id,
            json,
            head.revision as i64,
            serde_json::to_string(&kept).map_err(internal)?,
            hand_offs_frozen,
            forks.to_string(),
            head.provisioner_device_id,
            now_rfc3339()
        ],
    )
    .map_err(sql)?;
    if reassigned {
        let device = &sandbox.allocated_device_id;
        // The previous assignee's shares, grants and links on the device end
        // with the old state volume; so does the certificate copy.
        for table in [
            "relay_device_certificates",
            "relay_shares",
            "relay_access_grants",
            "relay_public_links",
        ] {
            tx.execute(&format!("DELETE FROM {table} WHERE device_id=?1"), [device])
                .map_err(sql)?;
        }
        tx.execute(
            "DELETE FROM relay_project_approvals WHERE attachment_id IN
               (SELECT attachment_id FROM relay_org_sandbox_attachments WHERE sandbox_id=?1)",
            [&sandbox.id],
        )
        .map_err(sql)?;
        install_token(
            &tx,
            &state.store.session_secret,
            &sandbox,
            &head.assignee.user_id,
            Some(&records::sandbox_record_hash(&head)),
        )?;
        tx.execute(
            "UPDATE relay_org_sandboxes SET assigned_user_id=?2,assignee_account_key_id=?3,status_json=NULL
             WHERE id=?1",
            params![
                sandbox.id,
                head.assignee.user_id,
                head.assignee.account_key_id
            ],
        )
        .map_err(sql)?;
    }
    sync_attachments(&tx, &sandbox, &head, &json, &head.assignee.user_id)?;
    let prev = history.last();
    // An admin revision naming another provisioner (after a designation
    // change): queue the current token again for that head, so the new
    // provisioner, which holds only revisions that name it, can use it.
    let requeued = !reassigned
        && sandbox.provider == "dokploy"
        && prev.is_some_and(|p| p.provisioner_device_id != head.provisioner_device_id);
    if requeued {
        queue_token(&tx, &sandbox.id, Some(&records::sandbox_record_hash(&head)))?;
    }
    orgs::audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "sandbox.record",
        Some(&sandbox.id),
        json!({"revision": head.revision, "handOff": !by_admin, "changed": changed(prev, &head)}),
    );
    if reassigned && prev.is_some() {
        orgs::audit(
            &tx,
            &org.id,
            Some(&caller.user.id),
            "sandbox.reassigned",
            Some(&sandbox.id),
            json!({"fromUserId": sandbox.assigned_user_id, "toUserId": head.assignee.user_id}),
        );
    }
    tx.commit().map_err(sql)?;
    let sandbox = load(&conn, &sandbox.id).ok_or_else(|| internal("lost"))?;
    let value = view(&conn, &sandbox);
    if reassigned {
        drop_socket(
            &state,
            &sandbox.allocated_device_id,
            metrics::EndReason::TokenRotated,
        );
    }
    crate::org_access::schedule_org_push(&state, &org.id);
    if reassigned || requeued {
        schedule_token_push(&state, &conn, &org.id);
    }
    ok(json!({"sandbox": value, "update": "advanced", "reassigned": reassigned}))
}

/// `POST /relay/sandboxes/{id}/device-token`: deliver the device's current
/// token to the provisioner again, under a new delivery ID. Nothing secret is
/// answered.
async fn redeliver_token(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (sandbox, org, _) = visible(&conn, &caller, &id)?;
    if sandbox.deleted_at.is_some() {
        return Err(org_error(OrgError::Revoked));
    }
    if sandbox.device_id.is_none() {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_unassigned",
            "Reassign this sandbox first; its assignee's account was deleted",
        ));
    }
    let provisioner = designation(&conn, &org.id).ok_or_else(|| {
        fail(
            StatusCode::CONFLICT,
            "provisioner_required",
            "The organization has no provisioner to deliver the token to",
        )
    })?;
    if !state.admission.allow(
        format!("sandbox-redeliver:{}", sandbox.id),
        REDELIVERIES_PER_HOUR,
        3600,
    ) {
        return Err(too_many(
            "Too many deliveries of this token; try again later",
        ));
    }
    let record_hash = sandbox.history().last().map(records::sandbox_record_hash);
    let delivery = queue_token(&conn, &sandbox.id, record_hash.as_deref())?;
    orgs::audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "sandbox.token_redelivered",
        Some(&sandbox.id),
        Value::Null,
    );
    schedule_device_tokens(&state, &provisioner.device_id);
    ok(json!({"deliveryId": delivery, "provisionerDeviceId": provisioner.device_id}))
}

// ---------------------------------------------------------------------------
// Revocations

/// A verified `sandbox` or `provisioner` revocation, ready to store.
pub(crate) enum Revoke {
    Sandbox(Box<Sandbox>, OrgRevocation, String),
    Provisioner(OrgRevocation, String, Box<Designation>),
}

/// What to do after the transaction committed.
pub(crate) enum Effect {
    DropDevice(String),
    /// A former provisioner, and the sandbox devices whose tokens rotated.
    Former(String, Vec<String>),
}

/// Verify a `sandbox` or `provisioner` revocation from `caller` (docs/sandboxes.md).
pub(crate) fn verify_revocation(
    conn: &Connection,
    org: &Org,
    caller: &Caller,
    chain: &VerifiedChain,
    revocation: OrgRevocation,
    json: String,
) -> std::result::Result<Revoke, Fail> {
    if revocation.signer_account_key_id != caller.key_id {
        return Err(signer_not_caller("revocation"));
    }
    if revocation.org_id != org.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    let now = orgs::now_ms();
    match revocation.kind {
        RevocationKind::Sandbox => {
            let id = revocation
                .subject_id
                .split_once('/')
                .map(|(id, _)| id.to_string())
                .ok_or_else(|| org_error(OrgError::InvalidField("subjectId")))?;
            let sandbox = load(conn, &id)
                .filter(|s| s.org_id == org.id)
                .ok_or_else(|| not_found("Sandbox"))?;
            let admin = live_admin(conn, &org.id, &caller.user.id);
            let assignee = sandbox.assigned_user_id.as_deref() == Some(caller.user.id.as_str());
            if !admin && !assignee {
                return Err(not_found("Sandbox"));
            }
            if tombstone(conn, &org.id, &id).is_some() {
                return Err(org_error(OrgError::Revoked));
            }
            records::verify_sandbox_revocation(
                chain,
                &id,
                &sandbox.history(),
                &revocation,
                Admission::New,
                now,
            )
            .map_err(org_error)?;
            Ok(Revoke::Sandbox(Box::new(sandbox), revocation, json))
        }
        RevocationKind::Provisioner => {
            if !live_admin(conn, &org.id, &caller.user.id) {
                return Err(fail(
                    StatusCode::FORBIDDEN,
                    "org_admin_required",
                    "Only the organization's admins can do this",
                ));
            }
            if records::provisioner_revoked(
                &provisioner_tombstones(conn, &org.id),
                &org.id,
                &revocation.subject_id,
            ) {
                return Err(org_error(OrgError::Revoked));
            }
            let held = designation(conn, &org.id)
                .filter(|d| d.hash == revocation.subject_id)
                .ok_or_else(|| {
                    fail(
                        StatusCode::CONFLICT,
                        "revocation_mismatch",
                        "The revocation must end the organization's current provisioner",
                    )
                })?;
            records::verify_provisioner_revocation(chain, &revocation, Admission::New, now)
                .map_err(org_error)?;
            Ok(Revoke::Provisioner(revocation, json, Box::new(held)))
        }
        _ => Err(orgs::bad_request("Not a sandbox or provisioner revocation")),
    }
}

/// Store a verified revocation and end what it ends.
pub(crate) fn apply_revocation(
    conn: &Connection,
    secret: &str,
    caller: &Caller,
    revoke: Revoke,
) -> std::result::Result<Effect, Fail> {
    let now = now_rfc3339();
    match revoke {
        Revoke::Sandbox(sandbox, r, json) => {
            conn.execute(
                "INSERT OR IGNORE INTO relay_org_sandbox_revocations(org_id,sandbox_id,revocation_json,created_at)
                 VALUES (?1,?2,?3,?4)",
                params![sandbox.org_id, sandbox.id, json, now],
            )
            .map_err(sql)?;
            // The token, setup codes, the certificate copy and the
            // org-managed attachments go with the device row.
            conn.execute(
                "DELETE FROM relay_bootstrap_codes WHERE device_id=?1",
                [&sandbox.allocated_device_id],
            )
            .map_err(sql)?;
            conn.execute(
                "DELETE FROM relay_devices WHERE id=?1",
                [&sandbox.allocated_device_id],
            )
            .map_err(sql)?;
            conn.execute(
                "UPDATE relay_org_sandboxes SET deleted_at=COALESCE(deleted_at,?2),
                   deleted_by_user_id=COALESCE(deleted_by_user_id,?3),updated_at=?2 WHERE id=?1",
                params![sandbox.id, now, caller.user.id],
            )
            .map_err(sql)?;
            let by_admin = live_admin(conn, &sandbox.org_id, &caller.user.id)
                && sandbox.assigned_user_id.as_deref() != Some(caller.user.id.as_str());
            orgs::audit(
                conn,
                &sandbox.org_id,
                Some(&caller.user.id),
                "sandbox.deleted",
                Some(&sandbox.id),
                json!({"subjectId": r.subject_id, "byAdmin": by_admin}),
            );
            Ok(Effect::DropDevice(sandbox.allocated_device_id.clone()))
        }
        Revoke::Provisioner(r, json, held) => {
            conn.execute(
                "INSERT OR IGNORE INTO relay_org_provisioner_revocations(org_id,provisioner_hash,revocation_json,created_at)
                 VALUES (?1,?2,?3,?4)",
                params![r.org_id, r.subject_id, json, now],
            )
            .map_err(sql)?;
            conn.execute(
                "DELETE FROM relay_org_provisioners WHERE org_id=?1 AND provisioner_hash=?2",
                params![r.org_id, r.subject_id],
            )
            .map_err(sql)?;
            orgs::audit(
                conn,
                &r.org_id,
                Some(&caller.user.id),
                "provisioner.removed",
                Some(&held.device_id),
                json!({"deviceId": held.device_id}),
            );
            // The removed provisioner's copies of the tokens stop working;
            // the next one gets new ones.
            let rotated = rotate_all(conn, secret, &r.org_id)?;
            Ok(Effect::Former(held.device_id, rotated))
        }
    }
}

/// After commit: close a deleted device's tunnel, tell a former provisioner.
pub(crate) fn after(state: &Arc<AppState>, org: &str, effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::DropDevice(device) => drop_socket(state, &device, metrics::EndReason::Deleted),
            Effect::Former(device, rotated) => after_retired(state, org, device, rotated),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevocationInput {
    revocation: Value,
}

/// `DELETE /relay/sandboxes/{id} {revocation}`.
async fn delete_sandbox(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RevocationInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (sandbox, org, _) = visible(&conn, &caller, &id)?;
    let (revocation, json) = record::<OrgRevocation>(&input.revocation)?;
    if revocation.kind != RevocationKind::Sandbox
        || revocation.subject_id.split_once('/').map(|(s, _)| s) != Some(sandbox.id.as_str())
    {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "revocation_mismatch",
            "The revocation must end this sandbox",
        ));
    }
    let chain = orgs::chain(&conn, &org)?;
    let revoke = verify_revocation(&conn, &org, &caller, &chain, revocation, json)?;
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let effect = apply_revocation(&tx, &state.store.session_secret, &caller, revoke)?;
    tx.commit().map_err(sql)?;
    let deleted_at = load(&conn, &sandbox.id).and_then(|s| s.deleted_at);
    after(&state, &org.id, vec![effect]);
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"id": sandbox.id, "deletedAt": deleted_at}))
}

// ---------------------------------------------------------------------------
// Routes: provisioner

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DesignateInput {
    delegation: Value,
}

/// `PUT /relay/orgs/{orgId}/provisioner {delegation}`.
async fn designate(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: DesignateInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    let (d, json) = record::<ProvisionerDelegation>(&input.delegation)?;
    if d.owner_account_key_id != caller.key_id {
        return Err(signer_not_caller("delegation"));
    }
    if d.org_id != org.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    let owned: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_devices WHERE id=?1 AND owner_user_id=?2)",
            params![d.device_id, caller.user.id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if !owned {
        return Err(not_found("Device"));
    }
    if is_sandbox_device(&conn, &d.device_id) {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_device",
            "A sandbox cannot be a provisioner",
        ));
    }
    let other: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_provisioners WHERE device_id=?1 AND org_id<>?2)",
            params![d.device_id, org.id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if other {
        return Err(fail(
            StatusCode::CONFLICT,
            "device_in_other_org",
            "This device provisions sandboxes for another organization",
        ));
    }
    if !crate::org_access::capabilities(&conn, &d.device_id)
        .iter()
        .any(|c| c == PROVISIONER_CAPABILITY)
    {
        return Err(fail(
            StatusCode::CONFLICT,
            "device_update_required",
            "Update this device to provision sandboxes",
        ));
    }
    let hash = records::provisioner_hash(&d);
    let tombstones = provisioner_tombstones(&conn, &org.id);
    if records::provisioner_revoked(&tombstones, &org.id, &hash) {
        return Err(org_error(OrgError::Revoked));
    }
    let chain = orgs::chain(&conn, &org)?;
    let now = orgs::now_ms();
    records::verify_provisioner(&chain, &d, Admission::New, now).map_err(org_error)?;
    // A designation no longer honoured is retired first, so its device's
    // tokens are rotated before anything is queued for the new one.
    let retired = retire_stale(&conn, &state.store.session_secret, &org.id);
    let held = designation(&conn, &org.id);
    if let Some(held) = &held {
        let both = [held.delegation.clone(), d.clone()];
        let current = records::current_provisioner(
            &chain,
            &both,
            &tombstones,
            Admission::New,
            now,
            |_, _| true,
        );
        if current.map(records::provisioner_hash) != Some(hash.clone()) {
            return Err(fail(
                StatusCode::CONFLICT,
                "provisioner_stale",
                "The organization's provisioner was designated more recently",
            ));
        }
    }
    let tx = conn.unchecked_transaction().map_err(sql)?;
    tx.execute(
        "INSERT INTO relay_org_provisioners(org_id,device_id,owner_user_id,delegation_json,provisioner_hash,created_at)
         VALUES (?1,?2,?3,?4,?5,?6)
         ON CONFLICT(org_id) DO UPDATE SET device_id=excluded.device_id,owner_user_id=excluded.owner_user_id,
           delegation_json=excluded.delegation_json,provisioner_hash=excluded.provisioner_hash,
           created_at=excluded.created_at",
        params![org.id, d.device_id, caller.user.id, json, hash, now_rfc3339()],
    )
    .map_err(sql)?;
    let replaced = held.as_ref().is_some_and(|h| h.hash != hash);
    // Another provisioner device: new tokens for every sandbox, so the
    // previous device's copies die. A first designation (or one after a
    // removal, which rotated them already) gets the current ones.
    let mut rotated = Vec::new();
    match &held {
        Some(h) if h.device_id != d.device_id => {
            rotated = rotate_all(&tx, &state.store.session_secret, &org.id)?;
        }
        Some(_) => {}
        None => {
            // No designation now. Tokens last minted for this very device
            // (a removal rotated them, then it is designated again) are
            // delivered as they are; any other copy (a designation that
            // vanished with its device or owner) is rotated first.
            let live: Vec<Sandbox> = tx
                .prepare(&format!(
                    "SELECT {COLUMNS} FROM relay_org_sandboxes WHERE org_id=?1 AND deleted_at IS NULL
                       AND device_id IS NOT NULL AND provider='dokploy'"
                ))
                .and_then(|mut stmt| stmt.query_map([&org.id], sandbox_row)?.collect())
                .map_err(sql)?;
            for s in live {
                let hash = s.history().last().map(records::sandbox_record_hash);
                let minted_for: Option<String> = tx
                    .query_row(
                        "SELECT provisioner_device_id FROM relay_org_sandbox_token_deliveries WHERE sandbox_id=?1",
                        [&s.id],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(sql)?
                    .flatten();
                match &s.assigned_user_id {
                    Some(owner) if minted_for.as_deref() != Some(d.device_id.as_str()) => {
                        install_token(
                            &tx,
                            &state.store.session_secret,
                            &s,
                            owner,
                            hash.as_deref(),
                        )?;
                        rotated.push(s.allocated_device_id.clone());
                    }
                    _ => {
                        queue_token(&tx, &s.id, hash.as_deref())?;
                    }
                }
            }
        }
    }
    tx.execute(
        "DELETE FROM relay_org_former_provisioners WHERE org_id=?1 AND device_id=?2",
        params![org.id, d.device_id],
    )
    .map_err(sql)?;
    orgs::audit(
        &tx,
        &org.id,
        Some(&caller.user.id),
        "provisioner.designated",
        Some(&d.device_id),
        json!({"deviceId": d.device_id, "replaced": replaced}),
    );
    tx.commit().map_err(sql)?;
    let value = designation(&conn, &org.id)
        .map(|d| provisioner_view(&conn, &d))
        .ok_or_else(|| internal("lost"))?;
    if let Some((former, devices)) = retired {
        after_retired(&state, &org.id, former, devices);
    }
    match held.filter(|h| h.device_id != d.device_id) {
        Some(former) => after_retired(&state, &org.id, former.device_id, rotated),
        None => {
            for device in rotated {
                drop_socket(&state, &device, metrics::EndReason::TokenRotated);
            }
        }
    }
    crate::org_access::schedule_org_push(&state, &org.id);
    schedule_device_tokens(&state, &d.device_id);
    ok(json!({"provisioner": value}))
}

/// `DELETE /relay/orgs/{orgId}/provisioner {revocation}`.
async fn remove_provisioner(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RevocationInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    let (revocation, json) = record::<OrgRevocation>(&input.revocation)?;
    if revocation.kind != RevocationKind::Provisioner {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "revocation_mismatch",
            "The revocation must end the organization's current provisioner",
        ));
    }
    let chain = orgs::chain(&conn, &org)?;
    let revoke = verify_revocation(&conn, &org, &caller, &chain, revocation, json)?;
    let tx = conn.unchecked_transaction().map_err(sql)?;
    let effect = apply_revocation(&tx, &state.store.session_secret, &caller, revoke)?;
    tx.commit().map_err(sql)?;
    after(&state, &org.id, vec![effect]);
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"ok": true}))
}

// ---------------------------------------------------------------------------
// Frames and reports from devices

/// `relay.sandbox-state` from P: accepted only from the org's designated
/// provisioner for a sandbox of its org, rate-limited; for a deleted sandbox
/// only `closed` and `deleted`. Anything else is ignored.
pub(crate) async fn state_frame(state: &Arc<AppState>, device: &str, msg: &Value) {
    let Some(id) = msg["sandboxId"].as_str() else {
        return;
    };
    let Some(provider_state) = msg["state"]
        .as_str()
        .filter(|s| PROVIDER_STATES.contains(s))
    else {
        return;
    };
    let operation = match &msg["operation"] {
        Value::Null => None,
        Value::String(op) if OPERATIONS.contains(&op.as_str()) => Some(op.clone()),
        _ => return,
    };
    let error = match &msg["error"] {
        Value::Null => None,
        Value::String(text)
            if text.chars().count() <= MAX_ERROR_CHARS && !text.chars().any(char::is_control) =>
        {
            Some(text.clone())
        }
        _ => return,
    };
    if !state.admission.allow(
        format!("sandbox-state:{device}"),
        STATE_FRAMES_PER_MINUTE,
        60,
    ) {
        tracing::info!(%device, "Sandbox state frames over the limit");
        return;
    }
    let conn = state.store.conn.lock().await;
    let Some(sandbox) = load(&conn, id) else {
        return;
    };
    // A deleted sandbox takes only the provisioner's last word on it: the
    // container stopped with the volumes kept (`closed`, the assignee's close)
    // or the volumes gone (`deleted`), so admins see what is left.
    let after_deletion = matches!(provider_state, "closed" | "deleted");
    if provisioner_org(&conn, device).as_deref() != Some(sandbox.org_id.as_str())
        || (sandbox.deleted_at.is_some() && !after_deletion)
    {
        tracing::info!(%device, "Sandbox state from a device that does not provision it");
        return;
    }
    let state_changed = sandbox.provider_state != provider_state;
    if !state_changed && sandbox.provider_error == error && sandbox.operation == operation {
        return;
    }
    if conn
        .execute(
            "UPDATE relay_org_sandboxes SET provider_state=?2,provider_error=?3,operation=?4,updated_at=?5
             WHERE id=?1",
            params![sandbox.id, provider_state, error, operation, now_rfc3339()],
        )
        .is_err()
    {
        tracing::warn!("Sandbox state could not be stored");
        return;
    }
    if state_changed {
        let event = if provider_state == "error" {
            "sandbox.failed"
        } else {
            "sandbox.state"
        };
        orgs::audit(
            &conn,
            &sandbox.org_id,
            None,
            event,
            Some(&sandbox.id),
            json!({"state": provider_state, "operation": operation}),
        );
    }
}

/// Keep the coarse `sandboxStatus` of a sandbox device's heartbeat, with only
/// the documented keys.
pub(crate) async fn record_status(state: &AppState, device: &str, value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return true;
    };
    let harnesses: Vec<Value> = object
        .get("harnesses")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|h| {
                    let id = h["id"].as_str().filter(|id| {
                        !id.is_empty() && id.len() <= 64 && !id.contains(char::is_control)
                    })?;
                    let sign_in = h["signIn"]
                        .as_str()
                        .filter(|s| matches!(*s, "signedIn" | "needed"))
                        .unwrap_or("unknown");
                    Some(json!({"id": id, "signIn": sign_in}))
                })
                .take(32)
                .collect()
        })
        .unwrap_or_default();
    let git = object.get("git");
    let sent: Vec<&str> = git
        .and_then(|g| g["credentials"].as_array())
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let credentials: Vec<&str> = CREDENTIAL_KINDS
        .into_iter()
        .filter(|kind| sent.contains(kind))
        .collect();
    let status = json!({
        "enrolled": object.get("enrolled").and_then(Value::as_bool).unwrap_or(false),
        "harnesses": harnesses,
        "git": {
            "identity": git.and_then(|g| g["identity"].as_bool()).unwrap_or(false),
            "credentials": credentials,
            "repositories": git.and_then(|g| g["repositories"].as_u64()).unwrap_or(0).min(100_000),
        },
    });
    let conn = state.store.conn.lock().await;
    conn.execute(
        "UPDATE relay_org_sandboxes SET status_json=?2 WHERE device_id=?1 AND deleted_at IS NULL",
        params![device, status.to_string()],
    )
    .is_ok()
}

/// After P answered a lifecycle request with a 2xx, note who asked in the org
/// audit (the relay sees the method and path, never the body).
pub(crate) async fn note_lifecycle(
    state: &AppState,
    user: &str,
    device: &str,
    method: &Method,
    path: &str,
    status: StatusCode,
) {
    if !status.is_success() {
        return;
    }
    let Some(Target::Sandbox(id, rest)) = target(method.as_str(), path) else {
        return;
    };
    let event = match (method.as_str(), rest.as_slice()) {
        ("POST", ["start"]) => "sandbox.start",
        ("POST", ["stop"]) => "sandbox.stop",
        ("POST", ["rebuild"]) => "sandbox.rebuild",
        ("PUT", ["record"]) => "sandbox.update",
        ("DELETE", []) => "sandbox.delete",
        _ => return,
    };
    let conn = state.store.conn.lock().await;
    let Some(sandbox) = load(&conn, id) else {
        return;
    };
    if provisioner_org(&conn, device).as_deref() != Some(sandbox.org_id.as_str()) {
        return;
    }
    orgs::audit(
        &conn,
        &sandbox.org_id,
        Some(user),
        event,
        Some(&sandbox.id),
        json!({"deviceId": device}),
    );
}

/// A sandbox assigned to a user, for their Site Inbox.
pub(crate) struct InboxSandboxAssignment {
    pub(crate) sandbox_id: String,
    pub(crate) org_id: String,
    pub(crate) org_name: String,
    pub(crate) device_id: String,
    pub(crate) name: String,
    pub(crate) provider: String,
    pub(crate) provider_state: String,
    pub(crate) provisioner_device_id: Option<String>,
    pub(crate) record_revision: i64,
    pub(crate) enrolled: bool,
    pub(crate) deleted_at: Option<String>,
    pub(crate) actor_username: Option<String>,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

/// Sandboxes assigned to `user_id` that have a signed record (pending
/// enrollment as actionable items; enrolled or closed/deleted as history).
pub(crate) fn inbox_sandbox_assignments(
    conn: &Connection,
    user_id: &str,
) -> Vec<InboxSandboxAssignment> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT s.id,s.org_id,o.name,s.allocated_device_id,s.name,s.provider,s.provider_state,
                s.provisioner_device_id,s.record_revision,
                (s.device_id IS NOT NULL AND EXISTS(
                  SELECT 1 FROM relay_device_certificates c WHERE c.device_id=s.device_id
                )) AS enrolled,
                s.deleted_at,cu.username,s.created_at,s.updated_at,
                (o.disabled_at IS NULL AND o.closed_at IS NULL AND m.user_id IS NOT NULL) AS org_live
         FROM relay_org_sandboxes s
         JOIN relay_orgs o ON o.id=s.org_id
         LEFT JOIN relay_org_members m ON m.org_id=s.org_id AND m.user_id=?1 AND m.removed_at IS NULL
         LEFT JOIN relay_users cu ON cu.id=s.created_by_user_id
         WHERE s.assigned_user_id=?1 AND s.record_json IS NOT NULL
         ORDER BY s.updated_at DESC, s.id LIMIT 100",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((
            InboxSandboxAssignment {
                sandbox_id: row.get(0)?,
                org_id: row.get(1)?,
                org_name: row.get(2)?,
                device_id: row.get(3)?,
                name: row.get(4)?,
                provider: row.get(5)?,
                provider_state: row.get(6)?,
                provisioner_device_id: row.get(7)?,
                record_revision: row.get(8)?,
                enrolled: row.get::<_, i64>(9)? != 0,
                deleted_at: row.get(10)?,
                actor_username: row.get(11)?,
                created_at: row.get(12)?,
                updated_at: row.get(13)?,
            },
            row.get::<_, i64>(14)? != 0,
        ))
    }) else {
        return Vec::new();
    };
    rows.flatten()
        .filter(|(item, org_live)| {
            // Pending items only surface while the org & membership are live;
            // already-enrolled or closed/deleted items stay visible in history.
            let pending = item.deleted_at.is_none()
                && !item.enrolled
                && !matches!(item.provider_state.as_str(), "closed" | "deleted");
            !pending || *org_live
        })
        .map(|(item, _)| item)
        .collect()
}

/// A device certificate stored for a sandbox device: the assignee enrolled it.
pub(crate) fn note_enrolled(conn: &Connection, device: &str, user: &str) {
    let Some((id, org)) = conn
        .query_row(
            "SELECT id,org_id FROM relay_org_sandboxes WHERE device_id=?1 AND deleted_at IS NULL",
            [device],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .ok()
        .flatten()
    else {
        return;
    };
    orgs::audit(
        conn,
        &org,
        Some(user),
        "sandbox.enrolled",
        Some(&id),
        Value::Null,
    );
}

#[cfg(test)]
#[path = "sandboxes_tests.rs"]
mod tests;
