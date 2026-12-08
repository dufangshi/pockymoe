use super::*;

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
    )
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
    let result = conn.execute(
        "INSERT INTO relay_registration_links (id, token_hash, created_at, expires_at)
         VALUES (?1, ?2, unixepoch(), unixepoch() + 86400)",
        params![id, security::token_hash(&token)],
    );
    if result.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    admin::log_action(
        &conn,
        &admin,
        "registration.link_created",
        None,
        Value::Null,
    );
    (
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "token": token, "id": id })),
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
        "UPDATE relay_registration_links SET used_by=?2 WHERE token_hash=?1 AND expires_at > unixepoch() AND revoked_at IS NULL AND used_by IS NULL",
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

pub(super) async fn list(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    if authenticated_admin_user(&conn, &state.store.session_secret, &headers, &query).is_none() {
        return unauthorized();
    }
    let result = (|| -> rusqlite::Result<Vec<Value>> {
        let mut stmt = conn.prepare(
            "SELECT id, created_at, expires_at, used_by,
             CASE WHEN used_by IS NOT NULL THEN 'used'
                  WHEN revoked_at IS NOT NULL THEN 'revoked'
                  WHEN expires_at <= unixepoch() THEN 'expired'
                  ELSE 'available' END
             FROM relay_registration_links ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "createdAt": row.get::<_, i64>(1)? * 1000,
                "expiresAt": row.get::<_, i64>(2)? * 1000,
                "username": row.get::<_, Option<String>>(3)?,
                "status": row.get::<_, String>(4)?
            }))
        })?;
        rows.collect()
    })();
    match result {
        Ok(items) => Json(json!({ "items": items })).into_response(),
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
        "UPDATE relay_registration_links SET revoked_at=unixepoch()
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
