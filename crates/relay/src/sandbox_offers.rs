//! Standalone sandboxes offered to a friend's account (docs/environments.md,
//! "Joining an account"). The relay keeps only who offered which sandbox of
//! which device to whom and the answer; it never sees the friend's device
//! token or enrolment secret. While an offer waits, the relay forwards the
//! friend's encrypted requests to the host device for the offer routes only
//! (and the key and browser registration those need), and lets the friend
//! read the host device's certificate and owner key to verify it first.
use super::*;
use crate::orgs::{bad_request, body, caller, fail, internal, ok, sql, Api, Fail};

/// Waiting offers one owner may have at once.
const MAX_WAITING: i64 = 64;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_sandbox_offers (
          id TEXT PRIMARY KEY,
          host_device_id TEXT NOT NULL REFERENCES relay_devices(id) ON DELETE CASCADE,
          creator_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          friend_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          sandbox_id TEXT NOT NULL,
          name TEXT NOT NULL,
          cpu REAL NOT NULL,
          memory_bytes INTEGER NOT NULL,
          profile TEXT NOT NULL,
          host_mounts INTEGER NOT NULL DEFAULT 0,
          status TEXT NOT NULL CHECK (status IN ('pending','accepted','declined','cancelled')),
          device_id TEXT,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS relay_sandbox_offers_friend_idx
          ON relay_sandbox_offers(friend_user_id, status);
        CREATE INDEX IF NOT EXISTS relay_sandbox_offers_host_idx
          ON relay_sandbox_offers(host_device_id, sandbox_id);
        ",
    )?;
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/relay/accounts/lookup", get(lookup))
        .route("/relay/sandbox-offers", get(list).post(create))
        .route("/relay/sandbox-offers/{id}/accept", post(accept))
        .route("/relay/sandbox-offers/{id}/decline", post(decline))
        .route("/relay/sandbox-offers/{id}/cancel", post(cancel))
}

#[derive(Clone, Debug)]
pub(crate) struct Offer {
    pub id: String,
    pub host_device_id: String,
    pub host_device_name: String,
    pub creator_user_id: String,
    pub creator_username: String,
    pub friend_user_id: String,
    pub friend_username: String,
    pub sandbox_id: String,
    pub name: String,
    pub cpu: f64,
    pub memory_bytes: i64,
    pub profile: String,
    pub host_mounts: bool,
    pub status: String,
    pub device_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

const SELECT: &str = "SELECT o.id,o.host_device_id,d.name,o.creator_user_id,c.username,o.friend_user_id,f.username,
    o.sandbox_id,o.name,o.cpu,o.memory_bytes,o.profile,o.host_mounts,o.status,o.device_id,o.created_at,o.updated_at
    FROM relay_sandbox_offers o
    JOIN relay_devices d ON d.id=o.host_device_id
    JOIN relay_users c ON c.id=o.creator_user_id
    JOIN relay_users f ON f.id=o.friend_user_id";

fn map(r: &rusqlite::Row<'_>) -> rusqlite::Result<Offer> {
    Ok(Offer {
        id: r.get(0)?,
        host_device_id: r.get(1)?,
        host_device_name: r.get(2)?,
        creator_user_id: r.get(3)?,
        creator_username: r.get(4)?,
        friend_user_id: r.get(5)?,
        friend_username: r.get(6)?,
        sandbox_id: r.get(7)?,
        name: r.get(8)?,
        cpu: r.get(9)?,
        memory_bytes: r.get(10)?,
        profile: r.get(11)?,
        host_mounts: r.get::<_, i64>(12)? != 0,
        status: r.get(13)?,
        device_id: r.get(14)?,
        created_at: r.get(15)?,
        updated_at: r.get(16)?,
    })
}

fn query(conn: &Connection, filter: &str, args: impl rusqlite::Params) -> Vec<Offer> {
    conn.prepare(&format!(
        "{SELECT} WHERE {filter} ORDER BY o.created_at DESC LIMIT 500"
    ))
    .and_then(|mut stmt| stmt.query_map(args, map)?.collect())
    .unwrap_or_default()
}

fn load(conn: &Connection, id: &str) -> Option<Offer> {
    query(conn, "o.id=?1", [id]).into_iter().next()
}

fn dto(o: &Offer) -> Value {
    json!({
        "id": o.id,
        "hostDeviceId": o.host_device_id,
        "hostDeviceName": o.host_device_name,
        "creatorUserId": o.creator_user_id,
        "creatorUsername": o.creator_username,
        "friendUserId": o.friend_user_id,
        "friendUsername": o.friend_username,
        "sandboxId": o.sandbox_id,
        "name": o.name,
        "cpu": o.cpu,
        "memoryBytes": o.memory_bytes,
        "profile": o.profile,
        "hostMounts": o.host_mounts,
        "status": o.status,
        "deviceId": o.device_id,
        "createdAt": o.created_at,
        "updatedAt": o.updated_at,
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn offer_not_found() -> Fail {
    fail(
        StatusCode::NOT_FOUND,
        "sandbox_offer_not_found",
        "Sandbox offer not found",
    )
}

fn closed() -> Fail {
    fail(
        StatusCode::CONFLICT,
        "sandbox_offer_closed",
        "This sandbox offer was already answered or withdrawn",
    )
}

// ---------------------------------------------------------------------------
// Accounts

#[derive(Deserialize)]
struct LookupQuery {
    username: Option<String>,
}

/// `GET /relay/accounts/lookup?username=`: who a username is, with the account
/// key a sandbox will bind to. Only enabled accounts with an account key.
async fn lookup(
    headers: HeaderMap,
    Query(q): Query<LookupQuery>,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let me = caller(&conn, &state, &headers)?;
    let name = q.username.unwrap_or_default();
    let name = name.trim().trim_start_matches('@');
    if name.is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
        return Err(bad_request("username is required"));
    }
    let found: Option<(String, String, Option<String>)> = conn
        .query_row(
            "SELECT u.id,u.username,p.avatar_data_url FROM relay_users u
             LEFT JOIN relay_user_profiles p ON p.user_id=u.id
             WHERE u.enabled=1 AND u.role='user' AND u.username=?1 COLLATE NOCASE",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((user_id, username, avatar)) = found else {
        return Err(fail(
            StatusCode::NOT_FOUND,
            "account_not_found",
            "No account has this username",
        ));
    };
    if user_id == me.user.id {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "account_is_self",
            "Choose My account to add a sandbox to your own account",
        ));
    }
    let vault = account::vault(&conn, &user_id)
        .map_err(|_| internal("vault"))?
        .ok_or_else(|| {
            fail(
                StatusCode::CONFLICT,
                "account_key_missing",
                "This account has not set up its account key yet",
            )
        })?;
    ok(json!({
        "userId": user_id,
        "username": username,
        "avatarUrl": avatar,
        "accountKeyId": vault["accountKeyId"],
        "accountPublicKey": vault["accountPublicKey"],
    }))
}

// ---------------------------------------------------------------------------
// Offers

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateInput {
    host_device_id: String,
    sandbox_id: String,
    name: String,
    friend_user_id: String,
    #[serde(default)]
    cpu: f64,
    #[serde(default)]
    memory_bytes: i64,
    #[serde(default)]
    profile: String,
    #[serde(default)]
    host_mounts: bool,
}

/// `POST /relay/sandbox-offers`: the owner of the host device offers one of
/// its sandboxes to another account. Offering the same sandbox to the same
/// friend again answers the waiting offer.
async fn create(headers: HeaderMap, State(state): State<Arc<AppState>>, bytes: Bytes) -> Api {
    let input: CreateInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let me = caller(&conn, &state, &headers)?;
    if !valid_id(&input.host_device_id) || !valid_id(&input.sandbox_id) {
        return Err(bad_request("Invalid device or sandbox ID"));
    }
    let name = crate::orgs::valid_name(&input.name)
        .ok_or_else(|| bad_request("A sandbox name has 1 to 80 characters"))?;
    let owns: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_devices WHERE id=?1 AND owner_user_id=?2)",
            params![input.host_device_id, me.user.id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if !owns || crate::sandboxes::is_sandbox_device(&conn, &input.host_device_id) {
        return Err(fail(StatusCode::NOT_FOUND, "not_found", "Device not found"));
    }
    if input.friend_user_id == me.user.id {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "account_is_self",
            "Choose My account to add a sandbox to your own account",
        ));
    }
    let friend_ok = load_user_by_id(&conn, &input.friend_user_id)
        .is_some_and(|u| u.enabled == 1 && u.role == "user")
        && account::vault(&conn, &input.friend_user_id)
            .ok()
            .flatten()
            .is_some();
    if !friend_ok {
        return Err(fail(
            StatusCode::NOT_FOUND,
            "account_not_found",
            "No account has this username",
        ));
    }
    if let Some(existing) = query(
        &conn,
        "o.host_device_id=?1 AND o.sandbox_id=?2 AND o.status IN ('pending','accepted')",
        params![input.host_device_id, input.sandbox_id],
    )
    .into_iter()
    .next()
    {
        if existing.friend_user_id == input.friend_user_id && existing.status == "pending" {
            return ok(json!({ "offer": dto(&existing) }));
        }
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_offer_exists",
            "This sandbox was already offered",
        ));
    }
    let waiting: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM relay_sandbox_offers WHERE creator_user_id=?1 AND status='pending'",
            [&me.user.id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if waiting >= MAX_WAITING {
        return Err(fail(
            StatusCode::CONFLICT,
            "sandbox_offer_limit",
            "Too many sandbox offers are waiting",
        ));
    }
    let id = format!("sbo_{}", security::random_token());
    let now = now_rfc3339();
    let profile = if input.profile == "locked" {
        "locked"
    } else {
        "standard"
    };
    conn.execute(
        "INSERT INTO relay_sandbox_offers(id,host_device_id,creator_user_id,friend_user_id,sandbox_id,name,cpu,memory_bytes,profile,host_mounts,status,created_at,updated_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'pending',?11,?11)",
        params![
            id,
            input.host_device_id,
            me.user.id,
            input.friend_user_id,
            input.sandbox_id,
            name,
            input.cpu.clamp(0.0, 1024.0),
            input.memory_bytes.max(0),
            profile,
            input.host_mounts as i64,
            now
        ],
    )
    .map_err(sql)?;
    security::audit(&conn, Some(&me.user.id), "sandbox_offer.created", Some(&id));
    let offer = load(&conn, &id).ok_or_else(|| internal("offer vanished"))?;
    ok(json!({ "offer": dto(&offer) }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListQuery {
    device_id: Option<String>,
}

/// `GET /relay/sandbox-offers?deviceId=`: the offers the caller made (of one
/// host device) and the ones made to them.
async fn list(
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let me = caller(&conn, &state, &headers)?;
    let offers = match q.device_id.filter(|d| !d.is_empty()) {
        Some(device) => query(
            &conn,
            "o.creator_user_id=?1 AND o.host_device_id=?2",
            params![me.user.id, device],
        ),
        None => query(
            &conn,
            "o.creator_user_id=?1 OR o.friend_user_id=?1",
            [&me.user.id],
        ),
    };
    ok(json!({ "offers": offers.iter().map(dto).collect::<Vec<_>>() }))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AcceptInput {
    device_id: String,
}

/// `POST /relay/sandbox-offers/{id}/accept`: the friend records the device
/// their browser created for the sandbox, after the host device took its
/// registration. The device must be the friend's own.
async fn accept(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Api {
    let input: AcceptInput = body(&bytes)?;
    let conn = state.store.conn.lock().await;
    let me = caller(&conn, &state, &headers)?;
    let offer = load(&conn, &id)
        .filter(|o| o.friend_user_id == me.user.id)
        .ok_or_else(offer_not_found)?;
    if offer.status == "accepted" && offer.device_id.as_deref() == Some(input.device_id.as_str()) {
        return ok(json!({ "offer": dto(&offer) }));
    }
    if offer.status != "pending" {
        return Err(closed());
    }
    let mine: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_devices WHERE id=?1 AND owner_user_id=?2)",
            params![input.device_id, me.user.id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if !mine {
        return Err(bad_request("The device is not one of yours"));
    }
    answer(
        &conn,
        &me.user.id,
        &offer,
        "accepted",
        Some(&input.device_id),
    )
}

/// `POST /relay/sandbox-offers/{id}/decline` (the friend).
async fn decline(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let me = caller(&conn, &state, &headers)?;
    let offer = load(&conn, &id)
        .filter(|o| o.friend_user_id == me.user.id)
        .ok_or_else(offer_not_found)?;
    if offer.status != "pending" {
        return Err(closed());
    }
    answer(&conn, &me.user.id, &offer, "declined", None)
}

/// `POST /relay/sandbox-offers/{id}/cancel` (the owner who offered it).
async fn cancel(
    Path(id): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Api {
    let conn = state.store.conn.lock().await;
    let me = caller(&conn, &state, &headers)?;
    let offer = load(&conn, &id)
        .filter(|o| o.creator_user_id == me.user.id)
        .ok_or_else(offer_not_found)?;
    if offer.status == "cancelled" {
        return ok(json!({ "offer": dto(&offer) }));
    }
    if offer.status != "pending" {
        return Err(closed());
    }
    answer(&conn, &me.user.id, &offer, "cancelled", None)
}

fn answer(conn: &Connection, user: &str, offer: &Offer, status: &str, device: Option<&str>) -> Api {
    conn.execute(
        "UPDATE relay_sandbox_offers SET status=?2,device_id=?3,updated_at=?4 WHERE id=?1 AND status='pending'",
        params![offer.id, status, device, now_rfc3339()],
    )
    .map_err(sql)?;
    security::audit(
        conn,
        Some(user),
        &format!("sandbox_offer.{status}"),
        Some(&offer.id),
    );
    let offer = load(conn, &offer.id).ok_or_else(|| internal("offer vanished"))?;
    ok(json!({ "offer": dto(&offer) }))
}

// ---------------------------------------------------------------------------
// Site Inbox

/// The friend's actionable offer and its answered history; the owner's
/// notices of an answer (accepted or declined).
pub(crate) fn inbox_items(conn: &Connection, user_id: &str) -> Vec<site_inbox::SiteInboxItemDto> {
    let mut items = Vec::new();
    for o in query(
        conn,
        "o.friend_user_id=?1 OR (o.creator_user_id=?1 AND o.status IN ('accepted','declined'))",
        [user_id],
    ) {
        let incoming = o.friend_user_id == user_id;
        let actionable = incoming && o.status == "pending";
        let summary = if incoming {
            format!(
                "{} runs it on {}; accept to add it as your device",
                o.creator_username, o.host_device_name
            )
        } else {
            format!("{} {} the sandbox", o.friend_username, o.status)
        };
        items.push(site_inbox::SiteInboxItemDto {
            id: format!("sandbox_offer:{}", o.id),
            kind: "sandbox_offer".to_string(),
            status: o.status.clone(),
            actionable,
            unread: actionable,
            created_at: o.created_at.clone(),
            updated_at: o.updated_at.clone(),
            title: format!("Sandbox \"{}\"", o.name),
            summary,
            actor_username: Some(if incoming {
                o.creator_username.clone()
            } else {
                o.friend_username.clone()
            }),
            org_id: None,
            org_name: None,
            device_id: Some(o.device_id.clone().unwrap_or_else(|| o.host_device_id.clone())),
            device_name: Some(o.host_device_name.clone()),
            resource_label: Some(o.name.clone()),
            scope: Some("sandbox".to_string()),
            access_summary: None,
            payload: json!({
                "offerId": o.id,
                "direction": if incoming { "incoming" } else { "outgoing" },
                "sandboxId": o.sandbox_id,
                "name": o.name,
                "hostDeviceId": o.host_device_id,
                "hostDeviceName": o.host_device_name,
                "creatorUserId": o.creator_user_id,
                "creatorUsername": o.creator_username,
                // The key the host device's certificate must verify under.
                "creatorAccountKeyId": crate::orgs::account_key(conn, &o.creator_user_id).map(|(id, _)| id),
                "friendUsername": o.friend_username,
                "cpu": o.cpu,
                "memoryBytes": o.memory_bytes,
                "profile": o.profile,
                "hostMounts": o.host_mounts,
                "deviceId": o.device_id,
                "hostOnline": false,
            }),
        });
    }
    items
}

// ---------------------------------------------------------------------------
// Forwarding to the host device

fn pending_sandbox(conn: &Connection, user: &str, device: &str) -> Vec<String> {
    if !load_user_by_id(conn, user).is_some_and(|u| u.enabled == 1) {
        return Vec::new();
    }
    conn.prepare(
        "SELECT sandbox_id FROM relay_sandbox_offers WHERE friend_user_id=?1 AND host_device_id=?2 AND status='pending'",
    )
    .and_then(|mut stmt| stmt.query_map(params![user, device], |r| r.get(0))?.collect())
    .unwrap_or_default()
}

enum Target<'a> {
    Key,
    Register,
    Revocations,
    Offer(&'a str),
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
        ("GET", ["api", "transport", "sandbox-offers", id])
        | ("POST", ["api", "transport", "sandbox-offers", id, "accept"]) => Some(Target::Offer(id)),
        _ => None,
    }
}

/// Whether a request names an offer route (`device_request_access`).
pub(crate) fn offer_route(method: &str, path: &str) -> bool {
    target(method, path).is_some_and(|t| matches!(t, Target::Offer(_)))
}

/// The `sandbox_offer` access of the friend of a waiting offer on the host
/// device: its key, browser registration, revocation pushes, and the routes
/// of that one sandbox's offer. The device checks the friend's signature.
pub(crate) fn offer_access(
    conn: &Connection,
    user: &str,
    device: &str,
    method: &str,
    path: &str,
) -> Option<EffectiveAccess> {
    let target = target(method, path)?;
    let waiting = pending_sandbox(conn, user, device);
    let allowed = match target {
        Target::Offer(id) => waiting.iter().any(|s| s == id),
        _ => !waiting.is_empty(),
    };
    allowed.then(|| {
        let mut access = owner_access();
        access.kind = "sandbox_offer";
        access.scope = "sandbox".to_string();
        access.thread_access = "none".to_string();
        access.workspace_access = "none".to_string();
        access.workspace_scope = None;
        access.can_create_threads = false;
        access
    })
}

/// The route rule for an access of kind `sandbox_offer`; registration and
/// revocation pushes pass only encrypted (`grantee_registration_request`).
pub(crate) fn path_allowed(method: &str, path: &str) -> bool {
    target(method, path).is_some_and(|t| matches!(t, Target::Key | Target::Offer(_)))
}

/// The friend of a waiting offer may read the host device's certificate and
/// its owner's public key, to verify the device before sending it anything.
pub(crate) fn reader(conn: &Connection, user: &str, device: &str) -> bool {
    !pending_sandbox(conn, user, device).is_empty()
}

/// Presence of the host device on the friend's actionable item.
pub(crate) fn mark_presence(
    sockets: &std::collections::HashMap<String, impl Sized>,
    item: &mut site_inbox::SiteInboxItemDto,
) {
    let online = item
        .payload
        .get("hostDeviceId")
        .and_then(Value::as_str)
        .is_some_and(|id| sockets.contains_key(id));
    if let Some(obj) = item.payload.as_object_mut() {
        obj.insert("hostOnline".to_string(), json!(online));
    }
}

#[cfg(test)]
#[path = "sandbox_offers_tests.rs"]
mod tests;
