//! Project messaging on the relay (docs/orgs-and-projects.md, "Project
//! messaging"): admin-signed channels between projects, the directory a device
//! sends from, and the routing of encrypted `/api/project-peer/*` requests to
//! devices of other accounts in the same project or over a live channel.
//!
//! The relay only routes. Every record is self-verifying, and a bound
//! receiving device checks them all itself; for an unbound one the relay's
//! `projectPeer` object is the only check, as for shares.
use super::*;
use crate::org_access::Signers;
use crate::orgs::{
    self, admin_org, body, caller, fail, member_org, not_found, ok, org_error, record, sql, Api,
    Fail,
};
use pockymoe_protocol::org::{
    self as records, Admission, MembershipCertificate, OrgError, ProjectChannel, RevocationKind,
};

/// Channels per org, as a device holds at most.
const MAX_CHANNELS: i64 = 256;
/// A project message is at most 16 KiB of text; the rest is the proof, the
/// encryption and base64.
const MAX_BODY: usize = 256 * 1024;
const REQUESTS_PER_MINUTE: u32 = 60;
const DIRECTORY_PER_MINUTE: u32 = 20;
const KEY_PATH: &str = "/api/project-peer/transport/key";
const ROUTES: [&str; 2] = ["/api/project-peer/threads", "/api/project-peer/send"];

pub(crate) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_project_channels (
          id TEXT PRIMARY KEY,
          org_id TEXT NOT NULL REFERENCES relay_orgs(id) ON DELETE CASCADE,
          project_a TEXT NOT NULL,
          project_b TEXT NOT NULL,
          direction TEXT NOT NULL CHECK (direction IN ('both','aToB')),
          record_json TEXT NOT NULL,
          created_by_user_id TEXT REFERENCES relay_users(id) ON DELETE SET NULL,
          created_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS relay_project_channels_org_idx ON relay_project_channels(org_id);
        ",
    )?;
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/relay/orgs/{org_id}/channels",
            get(list_channels).post(open_channel),
        )
        .route(
            "/relay/orgs/{org_id}/channels/{channel_id}",
            delete(revoke_channel),
        )
        .layer(DefaultBodyLimit::max(64 * 1024))
}

// ---------------------------------------------------------------------------
// Channels

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChannelInput {
    channel: Value,
}

/// `live`, `revoked` (a channel revocation) or `closed` (one of its projects).
fn channel_status(conn: &Connection, org: &str, c: &ProjectChannel) -> &'static str {
    let revoked = |kind: &str, subject: &str| -> bool {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_org_revocations WHERE org_id=?1 AND kind=?2 AND subject_id=?3)",
            params![org, kind, subject],
            |row| row.get(0),
        )
        .unwrap_or(true)
    };
    let closed = |project: &str| {
        orgs::load_project(conn, project).is_none_or(|p| p.closed) || revoked("project", project)
    };
    if revoked("channel", &c.channel_id) {
        "revoked"
    } else if closed(&c.project_a) || closed(&c.project_b) {
        "closed"
    } else {
        "live"
    }
}

fn stored_channels(conn: &Connection, org: &str) -> std::result::Result<Vec<ProjectChannel>, Fail> {
    let rows: Vec<String> = conn
        .prepare("SELECT record_json FROM relay_project_channels WHERE org_id=?1 ORDER BY created_at, id")
        .and_then(|mut stmt| stmt.query_map([org], |row| row.get(0))?.collect())
        .map_err(sql)?;
    Ok(rows
        .iter()
        .filter_map(|json| records::parse::<ProjectChannel>(json).ok())
        .collect())
}

/// Channels that open something now: live, and signed by an admin who still
/// counts.
fn live_channels(conn: &Connection, org: &str) -> Vec<ProjectChannel> {
    let mut signers = Signers::default();
    stored_channels(conn, org)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| channel_status(conn, org, c) == "live" && signers.channel_counts(conn, c))
        .collect()
}

/// The projects a stored, unrevoked channel links to any of `projects`, for
/// the membership revocations a device must hold to check senders there.
pub(crate) fn linked_projects(conn: &Connection, org: &str, projects: &[String]) -> Vec<String> {
    let mut linked: Vec<String> = stored_channels(conn, org)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| channel_status(conn, org, c) != "revoked")
        .filter_map(|c| {
            if projects.contains(&c.project_a) {
                Some(c.project_b)
            } else if projects.contains(&c.project_b) {
                Some(c.project_a)
            } else {
                None
            }
        })
        .filter(|p| !projects.contains(p))
        .collect();
    linked.sort();
    linked.dedup();
    linked
}

fn project_name(conn: &Connection, id: &str) -> Option<String> {
    conn.query_row("SELECT name FROM relay_projects WHERE id=?1", [id], |row| {
        row.get(0)
    })
    .optional()
    .ok()
    .flatten()
}

/// An admin opens a channel with the record they signed. It must verify as a
/// new grant against the stored chain (the caller's own key, an admin of the
/// head and of the revision it names, org not frozen or closed), join two open
/// projects of this org, and be new.
async fn open_channel(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: ChannelInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    org.writable()?;
    let (channel, json) = record::<ProjectChannel>(&input.channel)?;
    if channel.signer_account_key_id != caller.key_id {
        return Err(fail(
            StatusCode::FORBIDDEN,
            "signer_not_caller",
            "Sign the channel with your own account key",
        ));
    }
    if channel.org_id != org.id {
        return Err(org_error(OrgError::OrgMismatch));
    }
    let chain = orgs::chain(&conn, &org)?;
    records::verify_channel(&chain, &channel, Admission::New).map_err(org_error)?;
    if channel.created_at > orgs::now_ms() + orgs::CLOCK_SKEW_MS {
        return Err(org_error(OrgError::InvalidField("createdAt")));
    }
    for project in [&channel.project_a, &channel.project_b] {
        let found = orgs::load_project(&conn, project)
            .filter(|p| p.org.id == org.id)
            .ok_or_else(|| not_found("Project"))?;
        if found.closed {
            return Err(fail(
                StatusCode::CONFLICT,
                "project_closed",
                "This project is closed",
            ));
        }
    }
    let existing = stored_channels(&conn, &org.id)?;
    if existing.iter().any(|c| {
        c.channel_id == channel.channel_id
            || (c.project_a == channel.project_a
                && c.project_b == channel.project_b
                && c.direction == channel.direction
                && channel_status(&conn, &org.id, c) == "live")
    }) {
        return Err(fail(
            StatusCode::CONFLICT,
            "channel_exists",
            "This channel is already open",
        ));
    }
    if existing.len() as i64 >= MAX_CHANNELS {
        return Err(fail(
            StatusCode::CONFLICT,
            "channel_limit",
            "This organization has the most channels a device holds",
        ));
    }
    conn.execute(
        "INSERT INTO relay_project_channels(id,org_id,project_a,project_b,direction,record_json,created_by_user_id,created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            channel.channel_id,
            org.id,
            channel.project_a,
            channel.project_b,
            channel.direction.as_str(),
            json,
            caller.user.id,
            orgs::now_ms()
        ],
    )
    .map_err(sql)?;
    orgs::audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "channel.opened",
        Some(&channel.channel_id),
        json!({"projectA": channel.project_a, "projectB": channel.project_b, "direction": channel.direction.as_str()}),
    );
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(channel_json(&conn, &org.id, &channel, true))
}

fn channel_json(conn: &Connection, org: &str, c: &ProjectChannel, with_record: bool) -> Value {
    let mut value = json!({
        "channelId": c.channel_id,
        "projectA": c.project_a,
        "projectAName": project_name(conn, &c.project_a),
        "projectB": c.project_b,
        "projectBName": project_name(conn, &c.project_b),
        "direction": c.direction.as_str(),
        "createdAt": c.created_at,
        "status": channel_status(conn, org, c),
    });
    if with_record {
        value["record"] = serde_json::to_value(c).unwrap_or(Value::Null);
    }
    value
}

/// Admins see every channel with its record and status; a member sees the
/// live channels of the projects they are in, without records.
async fn list_channels(
    Path(org_id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let (org, membership) = member_org(&conn, &caller, &org_id)?;
    let admin = membership.role == "admin";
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
    let channels: Vec<Value> = stored_channels(&conn, &org.id)?
        .iter()
        .filter(|c| {
            admin
                || ((mine.contains(&c.project_a) || mine.contains(&c.project_b))
                    && channel_status(&conn, &org.id, c) == "live")
        })
        .map(|c| channel_json(&conn, &org.id, c, admin))
        .collect();
    ok(json!({"channels": channels}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevokeInput {
    revocation: Value,
}

/// An admin closes a channel with their signed `channel` revocation, as
/// `POST /relay/orgs/{orgId}/revocations` does. Revocations only narrow, so a
/// frozen or closed org still takes it.
async fn revoke_channel(
    Path((org_id, channel_id)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: RevokeInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let caller = caller(&conn, &state, &headers)?;
    let org = admin_org(&conn, &caller, &org_id)?;
    if !stored_channels(&conn, &org.id)?
        .iter()
        .any(|c| c.channel_id == channel_id)
    {
        return Err(not_found("Channel"));
    }
    let chain = orgs::chain(&conn, &org)?;
    let (revocation, json) = orgs::verified_revocation(&chain, &caller, &input.revocation)?;
    if revocation.kind != RevocationKind::Channel || revocation.subject_id != channel_id {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "revocation_mismatch",
            "Sign a channel revocation for this channel",
        ));
    }
    orgs::store_revocation(&conn, &revocation, &json)?;
    orgs::audit(
        &conn,
        &org.id,
        Some(&caller.user.id),
        "revocation.stored",
        Some(&channel_id),
        json!({"kind": "channel"}),
    );
    crate::org_access::schedule_org_push(&state, &org.id);
    ok(json!({"revoked": true}))
}

// ---------------------------------------------------------------------------
// Who takes part

/// A live attachment whose owner is a live member of its project: what lets a
/// device send as, or receive as, that project.
#[derive(Clone, Debug)]
pub(crate) struct Endpoint {
    attachment_id: String,
    org_id: String,
    project_id: String,
    project_name: String,
    device_id: String,
    device_name: String,
    owner_user_id: String,
    owner_username: String,
    scope: String,
    workspace_id: Option<String>,
    /// "New members need my approval" on this attachment.
    require_approval: bool,
    /// The owner's membership certificate in the project, verbatim.
    certificate: String,
}

/// Live means as for project access (`org_access::project_rows`), for the
/// owner: the attachment neither detached, revoked nor expired, signed by the
/// owner's current key on a device they still own; the project open; the org
/// with a genesis, enabled, open and not frozen; the owner enabled, in the org
/// and a member of the project with a counting certificate naming their
/// current key that no revocation ends.
pub(crate) fn endpoints(
    conn: &Connection,
    device: Option<&str>,
    org: Option<&str>,
) -> Vec<Endpoint> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT a.id,a.org_id,a.project_id,p.name,a.device_id,d.name,a.owner_user_id,ou.username,
                a.scope,a.workspace_id,pm.certificate_json,a.require_approval
         FROM relay_project_attachments a
         JOIN relay_devices d ON d.id=a.device_id AND d.owner_user_id=a.owner_user_id
         JOIN relay_users ou ON ou.id=a.owner_user_id AND ou.enabled=1
         JOIN relay_account_vaults ov ON ov.user_id=a.owner_user_id AND ov.account_key_id=a.owner_account_key_id
         JOIN relay_projects p ON p.id=a.project_id AND p.closed_at IS NULL
         JOIN relay_orgs o ON o.id=a.org_id AND o.closed_at IS NULL AND o.disabled_at IS NULL
           AND o.roster_revision>0 AND o.forked_at_revision IS NULL
         JOIN relay_org_members om ON om.org_id=a.org_id AND om.user_id=a.owner_user_id AND om.removed_at IS NULL
         JOIN relay_project_members pm ON pm.project_id=a.project_id AND pm.user_id=a.owner_user_id
           AND pm.removed_at IS NULL AND pm.certificate_json IS NOT NULL
           AND pm.account_key_id=a.owner_account_key_id
         WHERE (?1 IS NULL OR a.device_id=?1) AND (?2 IS NULL OR a.org_id=?2)
           AND a.revoked_at IS NULL AND (a.expires_at IS NULL OR a.expires_at>?3)
           -- Org-managed attachments of sandboxes carry no owner signature a
           -- receiving device could check: no project messaging in v1.
           AND NOT EXISTS (SELECT 1 FROM relay_org_sandbox_attachments sa WHERE sa.attachment_id=a.id)
           AND NOT EXISTS (SELECT 1 FROM relay_org_revocations r WHERE r.org_id=a.org_id AND (
             (r.kind='attachment' AND r.subject_id=a.id)
             OR (r.kind='project' AND r.subject_id=a.project_id)
             OR (r.kind='membership' AND r.subject_id=a.project_id||'/'||pm.account_key_id
                 AND r.revoked_at>pm.certificate_issued_at)))
         ORDER BY a.device_id, a.project_id, a.created_at, a.id",
    ) else {
        return Vec::new();
    };
    let rows = stmt.query_map(params![device, org, orgs::now_ms()], |row| {
        Ok((
            Endpoint {
                attachment_id: row.get(0)?,
                org_id: row.get(1)?,
                project_id: row.get(2)?,
                project_name: row.get(3)?,
                device_id: row.get(4)?,
                device_name: row.get(5)?,
                owner_user_id: row.get(6)?,
                owner_username: row.get(7)?,
                scope: row.get(8)?,
                workspace_id: row.get(9)?,
                require_approval: row.get(11)?,
                certificate: row.get(10)?,
            },
            row.get::<_, String>(10)?,
        ))
    });
    let Ok(rows) = rows else {
        return Vec::new();
    };
    let mut signers = Signers::default();
    rows.flatten()
        .filter(|(_, certificate)| {
            records::parse::<MembershipCertificate>(certificate)
                .is_ok_and(|c| signers.certificate_counts(conn, &c))
        })
        .map(|(endpoint, _)| endpoint)
        .collect()
}

/// One way from the source device's project to another device's project.
#[derive(Clone, Debug)]
struct Route {
    from_project_id: String,
    from_project_name: String,
    to: Endpoint,
    channel_id: Option<String>,
    /// Every attachment of the target to `to.project_id` (workspaces).
    targets: Vec<Endpoint>,
}

/// The source's own endpoints and the routes from them: for each project P
/// it sends as, every other device's project Q with P = Q or a live channel
/// letting P reach Q, one route per (device, P, Q).
fn routes_from(conn: &Connection, source: &str) -> (Vec<Endpoint>, Vec<Route>) {
    let own = endpoints(conn, Some(source), None);
    let mut routes: Vec<Route> = Vec::new();
    let mut orgs: Vec<&str> = own.iter().map(|e| e.org_id.as_str()).collect();
    orgs.sort_unstable();
    orgs.dedup();
    for org in orgs {
        let channels = live_channels(conn, org);
        let others: Vec<Endpoint> = endpoints(conn, None, Some(org))
            .into_iter()
            .filter(|e| e.device_id != source)
            .collect();
        let mut from: Vec<(&str, &str)> = own
            .iter()
            .filter(|e| e.org_id == org)
            .map(|e| (e.project_id.as_str(), e.project_name.as_str()))
            .collect();
        from.sort_unstable();
        from.dedup();
        for (p, p_name) in from {
            let source_certificate = own
                .iter()
                .find(|e| e.project_id == p)
                .map(|e| e.certificate.as_str())
                .unwrap_or_default();
            for target in &others {
                // An attachment whose owner approves new members takes mail
                // only from a member of its own project they approved; over a
                // channel it takes none. The devices check the same.
                if target.require_approval
                    && !(target.project_id == p
                        && crate::org_access::approved(
                            conn,
                            &target.attachment_id,
                            source_certificate,
                        ))
                {
                    continue;
                }
                let channel = if target.project_id == p {
                    None
                } else if let Some(c) = channels
                    .iter()
                    .find(|c| records::channel_allows(c, p, &target.project_id))
                {
                    Some(c.channel_id.clone())
                } else {
                    continue;
                };
                match routes.iter_mut().find(|r| {
                    r.from_project_id == p
                        && r.to.device_id == target.device_id
                        && r.to.project_id == target.project_id
                }) {
                    Some(route) => route.targets.push(target.clone()),
                    None => routes.push(Route {
                        from_project_id: p.to_string(),
                        from_project_name: p_name.to_string(),
                        to: target.clone(),
                        channel_id: channel,
                        targets: vec![target.clone()],
                    }),
                }
            }
        }
    }
    (own, routes)
}

// ---------------------------------------------------------------------------
// Tunnel frames

fn failure(status: StatusCode, code: &str, message: &str) -> Value {
    json!({
        "statusCode": status.as_u16(),
        "headers": {"content-type": "application/json"},
        "body": json!({"code": code, "message": message}).to_string(),
    })
}

fn forbidden() -> Value {
    failure(
        StatusCode::FORBIDDEN,
        "project_peer_forbidden",
        "project messaging request is not allowed",
    )
}

/// Only the three project messaging routes, literal, encrypted except the key
/// handshake; the same header filter as same-owner peer requests.
fn request_payload(payload: &Value) -> std::result::Result<Value, Value> {
    let method = payload["method"].as_str().ok_or_else(forbidden)?;
    let path = payload["path"].as_str().ok_or_else(forbidden)?;
    let (pathname, query) = path.split_once('?').unwrap_or((path, ""));
    let key = method == "GET" && pathname == KEY_PATH;
    if !(key || (method == "POST" && ROUTES.contains(&pathname) && query.is_empty()))
        || path.contains(['%', '\\', '#'])
    {
        return Err(forbidden());
    }
    let mut headers = serde_json::Map::new();
    if let Some(values) = payload["headers"].as_object() {
        for (name, value) in values {
            let name = name.to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "content-type"
                    | "accept"
                    | "x-rcd-key"
                    | "x-rcd-request"
                    | "x-rcd-enc"
                    | "x-rcd-sealed"
                    | "x-rcd-peer-device"
                    | "x-rcd-peer-signature"
            ) && value.is_string()
            {
                headers.insert(name, value.clone());
            }
        }
    }
    if !key
        && !headers
            .get("x-rcd-key")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.is_empty())
    {
        return Err(forbidden());
    }
    let body = match payload.get("body") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(body)) if body.len() <= MAX_BODY => Value::String(body.clone()),
        Some(Value::String(_)) => {
            return Err(failure(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "project messaging request body exceeds 256 KiB",
            ))
        }
        _ => return Err(forbidden()),
    };
    let mut out = json!({"method": method, "path": path, "headers": headers, "body": body});
    match payload.get("bodyEncoding") {
        None | Some(Value::Null) => {}
        Some(Value::String(encoding)) => out["bodyEncoding"] = json!(encoding),
        _ => return Err(forbidden()),
    }
    Ok(out)
}

fn source_enabled(conn: &Connection, device: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_devices d JOIN relay_users u ON u.id=d.owner_user_id
           WHERE d.id=?1 AND u.enabled=1)",
        [device],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

/// The `projectPeer` object the target receives, built only here.
fn identity(source: &Endpoint, routes: &[&Route]) -> Value {
    let mut targets: Vec<Value> = routes
        .iter()
        .flat_map(|r| r.targets.iter())
        .map(|t| {
            json!({
                "projectId": t.project_id,
                "attachmentId": t.attachment_id,
                "scope": t.scope,
                "workspaceId": t.workspace_id,
            })
        })
        .collect();
    targets.dedup();
    json!({
        "deviceId": source.device_id,
        "deviceName": source.device_name,
        "userId": source.owner_user_id,
        "ownerUsername": source.owner_username,
        "orgId": source.org_id,
        "fromProjectId": routes.first().map(|r| r.from_project_id.clone()),
        "targets": targets,
    })
}

pub(super) fn request(state: Arc<AppState>, device_id: String, connection_id: Uuid, frame: Value) {
    tokio::spawn(request_with_timeout(
        state,
        device_id,
        connection_id,
        frame,
        Duration::from_secs(30),
    ));
}

async fn request_with_timeout(
    state: Arc<AppState>,
    device_id: String,
    connection_id: Uuid,
    frame: Value,
    response_timeout: Duration,
) {
    let Some(request_id) = frame["requestId"].as_str() else {
        return;
    };
    let result = async {
        if !state.admission.allow(
            format!("project-peer:{device_id}"),
            REQUESTS_PER_MINUTE,
            60,
        ) {
            return Err(failure(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many project messaging requests; retry in a minute",
            ));
        }
        let target = frame["targetDeviceId"].as_str().unwrap_or("");
        let from = frame["fromProjectId"].as_str().unwrap_or("");
        let identity = {
            let conn = state.store.conn.lock().await;
            if !source_enabled(&conn, &device_id) || target.is_empty() || target == device_id {
                return Err(forbidden());
            }
            if crate::peer::shared_outside_projects(&conn, &device_id) {
                return Err(failure(
                    StatusCode::FORBIDDEN,
                    "project_peer_source_shared",
                    "This device is shared with people outside its projects who can control its agents, so it cannot send project messages.",
                ));
            }
            let (own, routes) = routes_from(&conn, &device_id);
            let matching: Vec<&Route> = routes
                .iter()
                .filter(|r| r.from_project_id == from && r.to.device_id == target)
                .collect();
            let source = own.iter().find(|e| e.project_id == from);
            match (source, matching.is_empty()) {
                (Some(source), false) => identity(source, &matching),
                _ => {
                    return Err(failure(
                        StatusCode::NOT_FOUND,
                        "project_peer_unreachable",
                        "No project or channel lets this device reach that device",
                    ))
                }
            }
        };
        let payload = request_payload(&frame["payload"])?;
        forward_device_payload_with_timeout(
            state.clone(),
            target.to_string(),
            payload,
            Some(peer::Caller::project(
                device_id.clone(),
                connection_id,
                identity,
            )),
            response_timeout,
        )
        .await
        .map_err(|error| match error {
            DeviceForwardError::Offline => failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "device_offline",
                "device is offline",
            ),
            DeviceForwardError::Timeout => failure(
                StatusCode::GATEWAY_TIMEOUT,
                "timeout",
                "device did not respond",
            ),
            DeviceForwardError::Busy => failure(
                StatusCode::TOO_MANY_REQUESTS,
                "busy",
                "too many requests in flight",
            ),
        })
    }
    .await;
    let payload = result.unwrap_or_else(|error| error);
    send(
        &state,
        &device_id,
        connection_id,
        json!({"type": "project-peer.response", "requestId": request_id, "payload": payload}),
    )
    .await;
}

/// `project-peer.directory`: the projects this device sends as and the
/// devices it reaches, with names the members may see. Thread lists come from
/// each target, encrypted.
pub(super) async fn directory(
    state: &AppState,
    device_id: &str,
    connection_id: Uuid,
    frame: Value,
) {
    let Some(request_id) = frame["requestId"].as_str() else {
        return;
    };
    let response = if !state.admission.allow(
        format!("project-peer-directory:{device_id}"),
        DIRECTORY_PER_MINUTE,
        60,
    ) {
        json!({"type": "project-peer.response", "requestId": request_id,
               "payload": failure(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "Too many directory requests; retry in a minute")})
    } else {
        let listed = {
            let conn = state.store.conn.lock().await;
            source_enabled(&conn, device_id).then(|| {
                let shared = crate::peer::shared_outside_projects(&conn, device_id);
                (routes_from(&conn, device_id), shared)
            })
        };
        match listed {
            None => {
                json!({"type": "project-peer.response", "requestId": request_id, "payload": forbidden()})
            }
            Some(((own, routes), shared)) => {
                let sockets = state.sockets.read().await;
                let projects: Vec<Value> = own
                    .iter()
                    .map(|e| {
                        json!({
                            "projectId": e.project_id,
                            "projectName": e.project_name,
                            "orgId": e.org_id,
                            "attachmentId": e.attachment_id,
                            "scope": e.scope,
                            "workspaceId": e.workspace_id,
                        })
                    })
                    .collect();
                let routes: Vec<Value> = routes
                    .iter()
                    .map(|r| {
                        // Across a channel the sender learns the project and
                        // device names only; within one project, what its
                        // members already see.
                        if r.channel_id.is_some() {
                            return json!({
                                "deviceId": r.to.device_id,
                                "deviceName": r.to.device_name,
                                "projectId": r.to.project_id,
                                "projectName": r.to.project_name,
                                "fromProjectId": r.from_project_id,
                                "fromProjectName": r.from_project_name,
                                "channelId": r.channel_id,
                            });
                        }
                        json!({
                            "deviceId": r.to.device_id,
                            "deviceName": r.to.device_name,
                            "ownerUsername": r.to.owner_username,
                            "online": sockets.contains_key(&r.to.device_id),
                            "projectId": r.to.project_id,
                            "projectName": r.to.project_name,
                            "fromProjectId": r.from_project_id,
                            "fromProjectName": r.from_project_name,
                            "channelId": r.channel_id,
                        })
                    })
                    .collect();
                json!({"type": "project-peer.directory.result", "requestId": request_id,
                       "projects": projects, "routes": routes, "sourceShared": shared})
            }
        }
    };
    send(state, device_id, connection_id, response).await;
}

async fn send(state: &AppState, device_id: &str, connection_id: Uuid, frame: Value) {
    let sockets = state.sockets.read().await;
    if let Some(socket) = sockets
        .get(device_id)
        .filter(|socket| socket.connection_id == connection_id)
    {
        let _ = socket.tx.try_send(frame.to_string());
    }
}

#[cfg(test)]
#[path = "project_peer_tests.rs"]
mod tests;
