//! Registration links (docs/relay-admin.md#registration-links): an admin
//! creates a one-time link that registers one regular account within 24 hours.
//!
//! The link's token is checked by its hash. So that an admin can copy an
//! active link again, the token is also kept encrypted at rest with a key
//! derived from the relay's server secret, and only an admin request reveals
//! it. The encrypted token is wiped as soon as the link is used, revoked or
//! expires. Links created before tokens were stored have none and cannot be
//! copied again.
use super::*;
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

pub(super) fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS relay_registration_links (
            id TEXT PRIMARY KEY,
            token_hash TEXT NOT NULL UNIQUE,
            created_at INTEGER NOT NULL,
            expires_at INTEGER NOT NULL,
            revoked_at INTEGER,
            used_by TEXT
        );",
    )?;
    // Additive: rows from before this column keep NULL (cannot be copied again).
    if conn
        .prepare("SELECT encrypted_token FROM relay_registration_links LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_registration_links ADD COLUMN encrypted_token TEXT",
            [],
        )?;
    }
    wipe_stale(conn).map(|_| ())
}

/// Drops the stored token of every link that can no longer be used. Runs on
/// every admin read of the links and with the hourly statistics maintenance.
pub(crate) fn wipe_stale(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE relay_registration_links SET encrypted_token=NULL
         WHERE encrypted_token IS NOT NULL
           AND (used_by IS NOT NULL OR revoked_at IS NOT NULL OR expires_at <= unixepoch())",
        [],
    )
}

fn cipher(master: &str) -> Option<Aes256Gcm> {
    let mut key = [0u8; 32];
    hkdf::Hkdf::<Sha256>::new(None, master.as_bytes())
        .expand(b"pockymoe/registration-link-storage/v1", &mut key)
        .ok()?;
    Aes256Gcm::new_from_slice(&key).ok()
}

/// `nonce.ciphertext` (base64url), bound to the link id.
fn seal(master: &str, id: &str, token: &str) -> Option<String> {
    let mut nonce = [0u8; 12];
    OsRng.fill_bytes(&mut nonce);
    let sealed = cipher(master)?
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: token.as_bytes(),
                aad: id.as_bytes(),
            },
        )
        .ok()?;
    Some(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(nonce),
        URL_SAFE_NO_PAD.encode(sealed)
    ))
}

fn open(master: &str, id: &str, stored: &str) -> Option<String> {
    let (nonce, data) = stored.split_once('.')?;
    let nonce = URL_SAFE_NO_PAD.decode(nonce).ok()?;
    if nonce.len() != 12 {
        return None;
    }
    let plain = cipher(master)?
        .decrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: &URL_SAFE_NO_PAD.decode(data).ok()?,
                aad: id.as_bytes(),
            },
        )
        .ok()?;
    String::from_utf8(plain).ok()
}

pub(super) async fn create(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(admin) =
        authenticated_admin_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let token = security::random_token();
    let id = Uuid::new_v4().to_string();
    let Some(sealed) = seal(&state.store.session_secret, &id, &token) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let created = conn.query_row(
        "INSERT INTO relay_registration_links (id, token_hash, encrypted_token, created_at, expires_at)
         VALUES (?1, ?2, ?3, unixepoch(), unixepoch() + 86400)
         RETURNING expires_at",
        params![id, security::token_hash(&token), sealed],
        |row| row.get::<_, i64>(0),
    );
    let Ok(expires_at) = created else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    admin::log_action(
        &conn,
        &admin,
        "registration.link_created",
        Some(("registration_link", &id, "")),
        Value::Null,
    );
    (
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "token": token, "id": id, "expiresAt": expires_at * 1000 })),
    )
        .into_response()
}

/// The token of an active link, for the admin to copy it again. Audited.
pub(super) async fn reveal(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(admin) =
        authenticated_admin_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    if wipe_stale(&conn).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let row = conn
        .query_row(
            &format!("SELECT {STATUS}, encrypted_token FROM relay_registration_links WHERE id=?1"),
            [&id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional();
    let stored = match row {
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(ApiError::new(
                    "not_found",
                    "This registration link does not exist.",
                )),
            )
                .into_response()
        }
        Ok(Some((status, _))) if status != "available" => return invalid(),
        Ok(Some((_, None))) => return not_stored(),
        Ok(Some((_, Some(stored)))) => stored,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    // A token sealed under another server secret cannot be opened: the link
    // still works, but only as a legacy link that cannot be copied again.
    let Some(token) = open(&state.store.session_secret, &id, &stored) else {
        return not_stored();
    };
    admin::log_action(
        &conn,
        &admin,
        "registration.link_revealed",
        Some(("registration_link", &id, "")),
        Value::Null,
    );
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "token": token, "id": id })),
    )
        .into_response()
}

fn not_stored() -> Response {
    (
        StatusCode::CONFLICT,
        Json(ApiError::new(
            "registration_link_not_stored",
            "This registration link was created before links could be copied again.",
        )),
    )
        .into_response()
}

pub(super) fn available(conn: &Connection, hash: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_registration_links WHERE token_hash=?1 AND expires_at > unixepoch() AND revoked_at IS NULL AND used_by IS NULL)",
        [hash],
        |row| row.get(0),
    )
}

pub(super) fn consume(
    tx: &rusqlite::Transaction<'_>,
    hash: &str,
    username: &str,
) -> rusqlite::Result<bool> {
    tx.execute(
        "UPDATE relay_registration_links SET used_by=?2, encrypted_token=NULL WHERE token_hash=?1 AND expires_at > unixepoch() AND revoked_at IS NULL AND used_by IS NULL",
        params![hash, username],
    )
    .map(|count| count == 1)
}

pub(super) fn invalid() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(ApiError::new(
            "invalid_registration_link",
            "This registration link has expired or already been used.",
        )),
    )
        .into_response()
}

/// A link's state, in the order the status column sorts by.
const STATUS: &str = "CASE WHEN used_by IS NOT NULL THEN 'used'
     WHEN revoked_at IS NOT NULL THEN 'revoked'
     WHEN expires_at <= unixepoch() THEN 'expired'
     ELSE 'available' END";
const STATUS_RANK: &str = "CASE WHEN used_by IS NOT NULL THEN 1
     WHEN revoked_at IS NOT NULL THEN 2
     WHEN expires_at <= unixepoch() THEN 3
     ELSE 0 END";

/// The list's query, with the paging and sort parameters of the other admin
/// lists (`page`, `pageSize`, `sort`, `dir`).
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListQuery {
    page: Option<usize>,
    page_size: Option<usize>,
    /// Link id prefix or the username that used the link.
    q: Option<String>,
    /// `available`, `used`, `revoked`, `expired` (`all` or absent: every link).
    status: Option<String>,
    /// `status`, `created`, `expires`, `usedBy` (default: newest first).
    sort: Option<String>,
    dir: Option<String>,
}

fn escape_like(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub(super) async fn list(
    headers: HeaderMap,
    Query(auth): Query<TokenQuery>,
    Query(query): Query<ListQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    if authenticated_admin_user(&conn, &state.store.session_secret, &headers, &auth).is_none() {
        return unauthorized();
    }
    let page = query.page.unwrap_or(1).max(1);
    let size = query.page_size.unwrap_or(25).clamp(1, 100);
    let mut binds: Vec<rusqlite::types::Value> = Vec::new();
    let mut conditions = vec!["1".to_string()];
    if let Some(status) = query
        .status
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && *value != "all")
    {
        if !matches!(status, "available" | "used" | "revoked" | "expired") {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new("bad_request", "Unknown link status")),
            )
                .into_response();
        }
        binds.push(status.to_string().into());
        conditions.push(format!("({STATUS})=?{}", binds.len()));
    }
    if let Some(search) = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(|q| escape_like(&q.chars().take(120).collect::<String>().to_lowercase()))
    {
        binds.push(format!("{search}%").into());
        let prefix = binds.len();
        binds.push(format!("%{search}%").into());
        conditions.push(format!(
            "(lower(id) LIKE ?{prefix} ESCAPE '\\' OR lower(COALESCE(used_by,'')) LIKE ?{} ESCAPE '\\')",
            binds.len()
        ));
    }
    let condition = conditions.join(" AND ");
    let desc = |default_desc: bool| match query.dir.as_deref() {
        Some("asc") => "ASC",
        Some("desc") => "DESC",
        _ if default_desc => "DESC",
        _ => "ASC",
    };
    let order = match query.sort.as_deref() {
        Some("status") => format!("{STATUS_RANK} {}, created_at DESC", desc(false)),
        Some("expires") => format!("expires_at {}, created_at DESC", desc(true)),
        Some("usedBy") => format!(
            "used_by IS NULL, lower(used_by) {}, created_at DESC",
            desc(false)
        ),
        Some("created") => format!("created_at {}", desc(true)),
        _ => "created_at DESC".to_string(),
    };
    let result = (|| -> rusqlite::Result<Value> {
        wipe_stale(&conn)?;
        let total: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM relay_registration_links WHERE {condition}"),
            rusqlite::params_from_iter(binds.iter()),
            |row| row.get(0),
        )?;
        let mut page_binds = binds.clone();
        page_binds.push((size as i64).into());
        page_binds.push((((page - 1) * size) as i64).into());
        let mut stmt = conn.prepare(&format!(
            "SELECT id, created_at, expires_at, revoked_at, used_by, {STATUS}, encrypted_token IS NOT NULL
             FROM relay_registration_links WHERE {condition}
             ORDER BY {order}, rowid DESC LIMIT ?{} OFFSET ?{}",
            page_binds.len() - 1,
            page_binds.len()
        ))?;
        let items = stmt
            .query_map(rusqlite::params_from_iter(page_binds.iter()), |row| {
                let status: String = row.get(5)?;
                let stored: bool = row.get(6)?;
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "createdAt": row.get::<_, i64>(1)? * 1000,
                    "expiresAt": row.get::<_, i64>(2)? * 1000,
                    "revokedAt": row.get::<_, Option<i64>>(3)?.map(|value| value * 1000),
                    "username": row.get::<_, Option<String>>(4)?,
                    // An active link without a stored token predates copying again.
                    "copyable": status == "available" && stored,
                    "status": status,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let counts = conn.query_row(
            &format!(
                "SELECT COUNT(*),
                   COALESCE(SUM(s='available'),0), COALESCE(SUM(s='used'),0),
                   COALESCE(SUM(s='revoked'),0), COALESCE(SUM(s='expired'),0)
                 FROM (SELECT {STATUS} AS s FROM relay_registration_links)"
            ),
            [],
            |row| {
                Ok(json!({
                    "all": row.get::<_, i64>(0)?,
                    "available": row.get::<_, i64>(1)?,
                    "used": row.get::<_, i64>(2)?,
                    "revoked": row.get::<_, i64>(3)?,
                    "expired": row.get::<_, i64>(4)?,
                }))
            },
        )?;
        Ok(json!({
            "items": items,
            "total": total,
            "page": page,
            "pageSize": size,
            "counts": counts,
        }))
    })();
    match result {
        Ok(body) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(body),
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(super) async fn revoke(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(admin) =
        authenticated_admin_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    match conn.execute(
        "UPDATE relay_registration_links SET revoked_at=unixepoch(), encrypted_token=NULL
         WHERE id=?1 AND revoked_at IS NULL AND used_by IS NULL AND expires_at > unixepoch()",
        [&id],
    ) {
        Ok(1) => {
            admin::log_action(
                &conn,
                &admin,
                "registration.link_revoked",
                Some(("registration_link", &id, "")),
                Value::Null,
            );
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(_) => registration_link::invalid(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_tokens_open_only_under_the_same_secret_and_id() {
        let sealed = seal("secret", "link-1", "tok").unwrap();
        assert!(!sealed.contains("tok"));
        assert_eq!(open("secret", "link-1", &sealed).as_deref(), Some("tok"));
        assert_eq!(open("other", "link-1", &sealed), None);
        assert_eq!(open("secret", "link-2", &sealed), None);
        assert_eq!(open("secret", "link-1", "garbage"), None);
    }
}
