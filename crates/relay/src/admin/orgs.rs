//! Organizations for the relay operator: create one and name its first admin,
//! list them with counts and states, disable and enable. Metadata only: no
//! member names beyond the first admin, no project names, no records. The
//! operator signs nothing; the named admin signs the genesis roster.
use super::common::*;
use super::*;
use crate::orgs;

fn org_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let org = orgs::Org {
        id: row.get(0)?,
        name: row.get(1)?,
        first_admin: row.get(2)?,
        first_admin_declined_at: None,
        created_at: row.get(4)?,
        disabled_at: row.get(5)?,
        closed_at: row.get(6)?,
        revision: row.get(7)?,
        forked_at: row.get(8)?,
        require_code: true,
    };
    Ok(json!({
        "id": org.id,
        "name": org.name,
        "state": org.state(),
        "firstAdminUserId": org.first_admin,
        "firstAdminUsername": row.get::<_, Option<String>>(3)?,
        "rosterRevision": org.revision,
        "frozenAtRevision": org.forked_at,
        "adminCount": row.get::<_, i64>(9)?,
        "memberCount": row.get::<_, i64>(10)?,
        "projectCount": row.get::<_, i64>(11)?,
        "pendingInvitations": row.get::<_, i64>(12)?,
        "createdAt": org.created_at,
        "lastActiveAt": row.get::<_, Option<i64>>(13)?.map(rfc3339_from_ms),
        "sandboxCount": row.get::<_, i64>(14)?,
        "provisionerDesignated": row.get::<_, bool>(15)?,
        "disabledAt": org.disabled_at,
        "closedAt": org.closed_at,
    }))
}

const ORG_COLUMNS: &str = "o.id,o.name,o.first_admin_user_id,u.username,o.created_at,o.disabled_at,o.closed_at,
    o.roster_revision,o.forked_at_revision,
    (SELECT COUNT(*) FROM relay_org_members m WHERE m.org_id=o.id AND m.removed_at IS NULL AND m.role='admin'),
    (SELECT COUNT(*) FROM relay_org_members m WHERE m.org_id=o.id AND m.removed_at IS NULL) AS member_count,
    (SELECT COUNT(*) FROM relay_projects p WHERE p.org_id=o.id AND p.closed_at IS NULL),
    (SELECT COUNT(*) FROM relay_org_invitations i WHERE i.org_id=o.id AND i.status IN ('sent','accepted') AND i.expires_at>?1),
    (SELECT MAX(a.created_at) FROM relay_org_audit a WHERE a.org_id=o.id) AS last_active,
    (SELECT COUNT(*) FROM relay_org_sandboxes s WHERE s.org_id=o.id AND s.deleted_at IS NULL),
    EXISTS(SELECT 1 FROM relay_org_provisioners p WHERE p.org_id=o.id)";

/// `GET /relay/admin/orgs`: paged, searchable by name or ID, newest first
/// (`sort`: `name`, `created`, `members`, `lastActive`).
pub(super) async fn list(
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let (conn, _) = match admin_read(&state, &headers).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    blocking(|| {
        let paging = query.paging();
        let search = query.search().map(|q| like_pattern(&q));
        let raw = query.q.clone().unwrap_or_default().trim().to_string();
        let newest = "o.created_at DESC, o.id";
        let order = match query.sort_by(Dir::Asc) {
            Some(("name", dir)) => format!("o.name COLLATE NOCASE {}, {newest}", dir.sql()),
            Some(("created", dir)) => format!("o.created_at {}, o.id", dir.sql()),
            Some(("members", dir)) => format!("member_count {}, {newest}", dir.sql()),
            Some(("lastActive", dir)) => {
                format!("last_active IS NULL, last_active {}, {newest}", dir.sql())
            }
            _ => newest.to_string(),
        };
        let filter = "(?2 IS NULL OR lower(o.name) LIKE ?2 ESCAPE '\\' OR o.id=?3)";
        let total: i64 = conn
            .query_row(
                &format!("SELECT COUNT(*) FROM relay_orgs o WHERE {filter}"),
                params![now_rfc3339(), search, raw],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let items: Vec<Value> = conn
            .prepare(&format!(
                "SELECT {ORG_COLUMNS} FROM relay_orgs o LEFT JOIN relay_users u ON u.id=o.first_admin_user_id
                 WHERE {filter} ORDER BY {order} LIMIT ?4 OFFSET ?5"
            ))
            .and_then(|mut stmt| {
                stmt.query_map(
                    params![
                        now_rfc3339(),
                        search,
                        raw,
                        paging.size as i64,
                        paging.offset() as i64
                    ],
                    org_row,
                )?
                .collect()
            })
            .unwrap_or_else(|error| {
                tracing::warn!(%error, "admin org list failed");
                Vec::new()
            });
        Json(Value::Object(paging.wrap(items, total as usize))).into_response()
    })
}

fn one(conn: &Connection, id: &str) -> Option<Value> {
    conn.query_row(
        &format!(
            "SELECT {ORG_COLUMNS} FROM relay_orgs o LEFT JOIN relay_users u ON u.id=o.first_admin_user_id WHERE o.id=?2"
        ),
        params![now_rfc3339(), id],
        org_row,
    )
    .optional()
    .ok()
    .flatten()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CreateInput {
    name: String,
    /// The first admin's user ID, username or email.
    first_admin: String,
}

/// `POST /relay/admin/orgs`: create an org awaiting its genesis. The named
/// first admin must hold an account key, since they sign the genesis roster.
pub(super) async fn create(
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    Json(input): Json<CreateInput>,
) -> Response {
    let (conn, admin) = match admin_conn(&state, &headers).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return bad_request("Enter a name of 1 to 80 characters");
    }
    let login = input.first_admin.trim().to_ascii_lowercase();
    let first: Option<(String, String)> = conn
        .query_row(
            "SELECT id,username FROM relay_users WHERE enabled=1 AND role='user' AND (id=?1 OR username=?2 OR email=?2)",
            params![input.first_admin.trim(), login],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((first_id, first_name)) = first else {
        return not_found("User not found");
    };
    if orgs::account_key(&conn, &first_id).is_none() {
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "account_key_required",
                "The first admin needs an account key: they sign the organization's first roster",
            )),
        )
            .into_response();
    }
    let id = Uuid::new_v4().to_string();
    if conn
        .execute(
            "INSERT INTO relay_orgs(id,name,created_by_user_id,first_admin_user_id,created_at) VALUES (?1,?2,?3,?4,?5)",
            params![id, name, admin.id, first_id, now_rfc3339()],
        )
        .is_err()
    {
        return internal_error();
    }
    orgs::audit(
        &conn,
        &id,
        Some(&admin.id),
        "org.created",
        Some(&first_id),
        json!({"firstAdminUserId": first_id}),
    );
    log_action(
        &conn,
        &admin,
        "org.created",
        Some(("org", &id, name)),
        json!({"firstAdmin": first_name}),
    );
    match one(&conn, &id) {
        Some(value) => Json(value).into_response(),
        None => internal_error(),
    }
}

/// `POST /relay/admin/orgs/{id}/disable` and `/enable`. Disabling refuses the
/// org's writes on the relay (revocations excepted). It cannot remove signed
/// records from devices.
pub(super) async fn set_disabled(
    Path((id, action)): Path<(String, String)>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    let disable = match action.as_str() {
        "disable" => true,
        "enable" => false,
        _ => return not_found("Not found"),
    };
    let (conn, admin) = match admin_conn(&state, &headers).await {
        Ok(value) => value,
        Err(response) => return response,
    };
    let Some(org) = orgs::load_org(&conn, &id) else {
        return not_found("Organization not found");
    };
    if conn
        .execute(
            "UPDATE relay_orgs SET disabled_at=CASE WHEN ?2 THEN COALESCE(disabled_at,?3) END WHERE id=?1",
            params![id, disable, now_rfc3339()],
        )
        .is_err()
    {
        return internal_error();
    }
    let event = if disable {
        "org.disabled"
    } else {
        "org.enabled"
    };
    orgs::audit(&conn, &id, Some(&admin.id), event, None, Value::Null);
    log_action(
        &conn,
        &admin,
        event,
        Some(("org", &id, &org.name)),
        Value::Null,
    );
    match one(&conn, &id) {
        Some(value) => Json(value).into_response(),
        None => internal_error(),
    }
}
