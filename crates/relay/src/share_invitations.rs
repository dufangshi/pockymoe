//! Shared access starts when its recipient accepts it
//! (docs/account-key-trust.md#invitation-acceptance--site-inbox).
//!
//! A new share or grant is an invitation in the recipient's inbox and gives no
//! access. Accepting it starts the access at once; the owner has nothing more
//! to do. A protected device additionally needs the owner's signed grant, which
//! the owner's browser signs when it creates the share.
use super::*;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    // Rows from before invitations keep `acceptance_state = 'accepted'`: that
    // access stays active, while new rows insert `'pending'` explicitly.
    for table in ["relay_shares", "relay_access_grants"] {
        for (column, definition) in [
            ("acceptance_state", "TEXT NOT NULL DEFAULT 'accepted'"),
            ("accepted_at", "TEXT"),
            ("declined_at", "TEXT"),
        ] {
            if !has_column(conn, table, column) {
                conn.execute(
                    &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                    [],
                )?;
            }
        }
    }
    Ok(())
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    conn.prepare(&format!("SELECT {column} FROM {table} LIMIT 0"))
        .is_ok()
}

/// Relays up to 0.14.49 held accepted access back until the owner had compared
/// a code with the recipient. That step is gone: what still waited for it
/// starts, and its columns go. Runs once, when they exist; acceptances the
/// owner had already confirmed are not announced to them again.
pub(super) fn drop_owner_check(conn: &Connection) -> Result<()> {
    for (table, kind) in [("relay_shares", "share"), ("relay_access_grants", "grant")] {
        if has_column(conn, table, "verified_at") {
            conn.execute(
                &format!(
                    "INSERT OR IGNORE INTO relay_site_inbox_reads(user_id,item_id,read_at)
                     SELECT owner_user_id,'share_confirm:{kind}:'||id||':accepted',verified_at
                     FROM {table}
                     WHERE verified_at IS NOT NULL AND acceptance_state='accepted'
                       AND owner_user_id IN (SELECT id FROM relay_users)"
                ),
                [],
            )?;
        }
        for column in ["pending", "verified_at"] {
            if has_column(conn, table, column) {
                conn.execute(&format!("ALTER TABLE {table} DROP COLUMN {column}"), [])?;
            }
        }
    }
    if has_column(conn, "relay_account_preferences", "require_safety_code") {
        conn.execute(
            "ALTER TABLE relay_account_preferences DROP COLUMN require_safety_code",
            [],
        )?;
    }
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/relay/shares/{id}/accept", post(accept_share))
        .route("/relay/shares/{id}/decline", post(decline_share))
        .route("/relay/grants/{id}/accept", post(accept_grant))
        .route("/relay/grants/{id}/decline", post(decline_grant))
}

const fn table(grant: bool) -> &'static str {
    if grant {
        "relay_access_grants"
    } else {
        "relay_shares"
    }
}

/// The answer when a new share or grant could not be stored.
pub(super) fn creation_failure(grant: bool, error: &rusqlite::Error) -> Response {
    if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        let what = if grant { "Grant" } else { "Share" };
        return failure(
            StatusCode::CONFLICT,
            "conflict",
            &format!("{what} could not be created"),
        );
    }
    tracing::warn!(%error, grant, "Shared access could not be stored");
    failure(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Shared access could not be stored",
    )
}

/// The refusal for a device API path when the user has no live access to it but
/// a share or grant there waits for them to accept it.
pub(super) fn path_refusal(
    conn: &Connection,
    lineage: &crate::thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    path: &str,
) -> Option<Response> {
    refusal(
        conn,
        lineage,
        user_id,
        device_id,
        resource_id_from_path(path, "threads").as_deref(),
        resource_id_from_path(path, "workspaces").as_deref(),
    )
}

pub(super) fn refusal(
    conn: &Connection,
    lineage: &crate::thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
) -> Option<Response> {
    let row_of = |access: EffectiveAccess| match (access.share_id, access.grant_id) {
        (Some(id), _) => Some((false, id)),
        (_, Some(id)) => Some((true, id)),
        _ => None,
    };
    // A path that names no thread or workspace (registration, the device's
    // own lists) points at the newest invitation on the device, if the user
    // has nothing live there.
    let unnamed = thread_id.is_none() && workspace_id.is_none();
    let (grant, id) =
        crate::invitation_access(conn, lineage, user_id, device_id, thread_id, workspace_id)
            .and_then(row_of)
            .or_else(|| {
                unnamed
                    .then(|| newest_invitation(conn, user_id, device_id))
                    .flatten()
            })?;
    let share = invitation_summary(conn, grant, &id)?;
    let owner = share["ownerUsername"]
        .as_str()
        .unwrap_or("The owner")
        .to_owned();
    Some(
        (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code": "share_invitation_pending",
                "message": format!("Accept {owner}'s invitation in your inbox first; this shared access has not started."),
                "share": share,
            })),
        )
            .into_response(),
    )
}

/// The newest row on the device that waits for the recipient to accept it.
fn newest_invitation(conn: &Connection, user_id: &str, device_id: &str) -> Option<(bool, String)> {
    conn.query_row(
        "SELECT kind,id FROM (
           SELECT 0 AS kind,id,created_at FROM relay_shares
           WHERE target_user_id=?1 AND device_id=?2 AND acceptance_state='pending'
             AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)
           UNION ALL
           SELECT 1,id,created_at FROM relay_access_grants
           WHERE target_user_id=?1 AND device_id=?2 AND acceptance_state='pending'
             AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)
         ) ORDER BY created_at DESC LIMIT 1",
        params![user_id, device_id, now_rfc3339()],
        |row| Ok((row.get::<_, i64>(0)? == 1, row.get::<_, String>(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

/// What the recipient's invitation page names: who shared what, on which device.
fn invitation_summary(conn: &Connection, grant: bool, id: &str) -> Option<Value> {
    let scope = if grant { "scope" } else { "'thread'" };
    conn.query_row(
        &format!(
            "SELECT id,{scope},owner_username,device_id,device_name,thread_id,thread_title,
                    workspace_id,workspace_label,label,thread_access,workspace_access
             FROM {} WHERE id=?1",
            table(grant)
        ),
        [id],
        |row| {
            Ok(json!({
                "kind": if grant { "grant" } else { "share" },
                "id": row.get::<_, String>(0)?,
                "scope": row.get::<_, String>(1)?,
                "ownerUsername": row.get::<_, Option<String>>(2)?,
                "deviceId": row.get::<_, String>(3)?,
                "deviceName": row.get::<_, Option<String>>(4)?,
                "threadId": row.get::<_, Option<String>>(5)?,
                "threadTitle": row.get::<_, Option<String>>(6)?,
                "workspaceId": row.get::<_, Option<String>>(7)?,
                "workspaceLabel": row.get::<_, Option<String>>(8)?,
                "label": row.get::<_, Option<String>>(9)?,
                "threadAccess": row.get::<_, String>(10)?,
                "workspaceAccess": row.get::<_, String>(11)?,
            }))
        },
    )
    .optional()
    .ok()
    .flatten()
}

async fn accept_share(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    accept(&state, &headers, &query, false, &id).await
}

async fn decline_share(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    decline(&state, &headers, &query, false, &id).await
}

async fn accept_grant(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    accept(&state, &headers, &query, true, &id).await
}

async fn decline_grant(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    decline(&state, &headers, &query, true, &id).await
}

/// The recipient accepts an incoming share or grant invitation: it is live at
/// once. Accepting again answers the same.
async fn accept(
    state: &AppState,
    headers: &HeaderMap,
    query: &TokenQuery,
    grant: bool,
    id: &str,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(recipient) = authenticated_user(&conn, &state.store.session_secret, headers, query)
    else {
        return unauthorized();
    };
    let table = table(grant);
    let row: Option<(String, Option<String>)> = conn
        .query_row(
            &format!(
                "SELECT acceptance_state,accepted_at FROM {table}
                 WHERE id=?1 AND target_user_id=?2 AND revoked_at IS NULL
                   AND (expires_at IS NULL OR expires_at>?3)"
            ),
            params![id, recipient.id, now_rfc3339()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((state_str, existing_accepted_at)) = row else {
        return failure(
            StatusCode::NOT_FOUND,
            "not_found",
            "Shared access not found",
        );
    };
    if state_str == "accepted" {
        return Json(json!({
            "id": id,
            "acceptanceState": "accepted",
            "acceptedAt": existing_accepted_at,
        }))
        .into_response();
    }
    if state_str != "pending" {
        return failure(
            StatusCode::CONFLICT,
            "conflict",
            "This shared access invitation can no longer be accepted",
        );
    }
    let now = now_rfc3339();
    if conn
        .execute(
            &format!(
                "UPDATE {table} SET acceptance_state='accepted', accepted_at=?1
                 WHERE id=?2 AND target_user_id=?3 AND acceptance_state='pending' AND revoked_at IS NULL"
            ),
            params![now, id, recipient.id],
        )
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    security::audit(
        &conn,
        Some(&recipient.id),
        if grant {
            "grant.accepted"
        } else {
            "share.accepted"
        },
        Some(id),
    );
    Json(json!({
        "id": id,
        "acceptanceState": "accepted",
        "acceptedAt": now,
    }))
    .into_response()
}

/// The recipient declines a pending share or grant invitation.
/// Sets `acceptance_state = 'declined'`, `declined_at` and `revoked_at` so it
/// never grants access while staying preserved in Site Inbox history.
async fn decline(
    state: &AppState,
    headers: &HeaderMap,
    query: &TokenQuery,
    grant: bool,
    id: &str,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(recipient) = authenticated_user(&conn, &state.store.session_secret, headers, query)
    else {
        return unauthorized();
    };
    let table = table(grant);
    let now = now_rfc3339();
    let changed = conn
        .execute(
            &format!(
                "UPDATE {table} SET acceptance_state='declined', declined_at=?1, revoked_at=?1
                 WHERE id=?2 AND target_user_id=?3 AND revoked_at IS NULL AND acceptance_state='pending'"
            ),
            params![now, id, recipient.id],
        )
        .unwrap_or(0);
    if changed == 0 {
        return failure(
            StatusCode::NOT_FOUND,
            "not_found",
            "Shared access not found",
        );
    }
    security::audit(
        &conn,
        Some(&recipient.id),
        if grant {
            "grant.declined"
        } else {
            "share.declined"
        },
        Some(id),
    );
    Json(json!({
        "id": id,
        "acceptanceState": "declined",
        "declinedAt": now,
        "revokedAt": now,
    }))
    .into_response()
}

fn failure(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(ApiError::new(code, message))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        base: String,
        client: reqwest::Client,
        state: Arc<AppState>,
        task: tokio::task::JoinHandle<()>,
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.task.abort();
        }
    }
    impl Fixture {
        async fn new(name: &str) -> (Self, [String; 3]) {
            let (state, _dir) = crate::tests::test_app_state(name);
            let tokens = {
                let conn = state.store.conn.lock().await;
                conn.execute_batch(
                    "INSERT INTO relay_users VALUES
                       ('owner','o@test','owner','user',1,NULL,'now','salt','hash'),
                       ('alice','a@test','alice','user',1,NULL,'now','salt','hash'),
                       ('bob','b@test','bob','user',1,NULL,'now','salt','hash');
                     INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at)
                       VALUES ('dev','owner','Laptop','hash','test','now');
                     INSERT INTO relay_account_vaults VALUES
                       ('alice','{\"accountKeyId\":\"bbNZDxMlJqPBsWsFLvOi-pnS-vAKzGgs9HevaG1vOgY\"}',1,
                        'bbNZDxMlJqPBsWsFLvOi-pnS-vAKzGgs9HevaG1vOgY','key');",
                )
                .unwrap();
                ["owner", "alice", "bob"]
                    .map(|user| create_session(&conn, &state.store.session_secret, user).unwrap())
            };
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let app = Router::new()
                .merge(routes())
                .route("/relay/portal", get(crate::portal))
                .route("/relay/access", get(crate::relay_access))
                .route("/relay/shares", post(crate::create_share))
                .route("/relay/grants", post(crate::create_grant))
                .route("/relay/shares/{share_id}", patch(crate::update_share))
                .route("/relay/grants/{grant_id}", patch(crate::update_grant))
                .route(
                    "/relay/devices/{device_id}/api/{*rest}",
                    any(crate::device_api),
                )
                .route(
                    "/relay/devices/{device_id}/presence",
                    get(crate::device_presence),
                )
                .with_state(state.clone());
            let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let client = reqwest::Client::new();
            (
                Self {
                    base,
                    client,
                    state,
                    task,
                },
                tokens,
            )
        }
        async fn call(
            &self,
            method: Method,
            path: &str,
            token: &str,
            body: Option<Value>,
        ) -> (StatusCode, Value) {
            let mut request = self
                .client
                .request(method, format!("{}{path}", self.base))
                .bearer_auth(token);
            if let Some(body) = body {
                request = request.json(&body);
            }
            let response = request.send().await.unwrap();
            let status = response.status();
            (status, response.json().await.unwrap_or(Value::Null))
        }
    }

    #[tokio::test]
    async fn accepting_an_invitation_starts_the_access_at_once() {
        let (f, [owner, alice, bob]) = Fixture::new("share-invitation-flow").await;
        // Bob has no account key: that does not matter to an invitation.
        for (person, token, kind, input, target) in [
            (
                "alice",
                &alice,
                "share",
                json!({"threadId": "t1", "threadTitle": "Fix login", "workspaceId": "web",
                       "workspaceLabel": "Web app", "threadAccess": "control"}),
                "threads/t1",
            ),
            (
                "bob",
                &bob,
                "grant",
                json!({"scope": "workspace", "workspaceId": "web", "workspaceLabel": "Web app",
                       "threadAccess": "read"}),
                "workspaces/web/threads",
            ),
        ] {
            let mut body = json!({"targetIdentifier": person, "deviceId": "dev"});
            body.as_object_mut()
                .unwrap()
                .extend(input.as_object().unwrap().clone());
            let (status, row) = f
                .call(Method::POST, &format!("/relay/{kind}s"), &owner, Some(body))
                .await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(row["acceptanceState"], "pending");
            assert!(row.get("pending").is_none());
            let id = row["id"].as_str().unwrap().to_owned();
            // Before the recipient accepts, their portal does not list it and
            // every request it would allow names the invitation.
            let (_, portal) = f.call(Method::GET, "/relay/portal", token, None).await;
            assert_eq!(portal["sharedThreadsWithMe"], json!([]));
            for path in [
                format!("/relay/devices/dev/api/{target}"),
                "/relay/devices/dev/api/transport/browser".to_owned(),
                "/relay/access?deviceId=dev".to_owned(),
            ] {
                let (status, body) = f.call(Method::GET, &path, token, None).await;
                assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
                assert_eq!(body["code"], "share_invitation_pending", "{path}");
                assert_eq!(body["share"]["id"], id.as_str());
                assert_eq!(body["share"]["kind"], kind);
                assert_eq!(body["share"]["ownerUsername"], "owner");
                assert_eq!(body["share"]["deviceName"], "Laptop");
            }
            // Only the recipient answers it.
            let accept = format!("/relay/{kind}s/{id}/accept");
            let (status, _) = f.call(Method::POST, &accept, &owner, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            // Accepting is the last step: the relay forwards from then on
            // (the device is offline here, so a forwarded request answers 503).
            for _ in 0..2 {
                let (status, accepted) = f.call(Method::POST, &accept, token, None).await;
                assert_eq!(status, StatusCode::OK);
                assert_eq!(accepted["acceptanceState"], "accepted");
            }
            let (status, _) = f
                .call(
                    Method::GET,
                    &format!("/relay/devices/dev/api/{target}"),
                    token,
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
            let (_, portal) = f.call(Method::GET, "/relay/portal", token, None).await;
            assert_eq!(portal["sharedThreadsWithMe"][0]["id"], id.as_str());
            // The owner has no step of their own.
            let (status, _) = f
                .call(
                    Method::POST,
                    &format!("/relay/{kind}s/{id}/approve"),
                    &owner,
                    Some(json!({})),
                )
                .await;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        // Another thread on the device is not this share's business.
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/devices/dev/api/threads/other",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        // Rows from before invitations stay active.
        f.exec(
            "INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at)
             VALUES ('old','owner','alice','dev','t3','read','now')",
        )
        .await;
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t3",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn access_that_waited_for_the_owners_check_starts_on_upgrade() {
        let (f, [_, alice, _]) = Fixture::new("share-invitation-upgrade").await;
        // A relay from before kept these columns; `held` waited for the owner,
        // `checked` was confirmed, `asked` is not answered yet.
        f.exec(
            "ALTER TABLE relay_shares ADD COLUMN pending INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE relay_shares ADD COLUMN verified_at TEXT;
             ALTER TABLE relay_access_grants ADD COLUMN pending INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE relay_access_grants ADD COLUMN verified_at TEXT;
             ALTER TABLE relay_account_preferences ADD COLUMN require_safety_code INTEGER;
             INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,
                                      created_at,acceptance_state,accepted_at,pending,verified_at)
             VALUES ('held','owner','alice','dev','t1','read','now','accepted','now',1,NULL),
                    ('checked','owner','alice','dev','t2','read','now','accepted','now',0,'then'),
                    ('asked','owner','alice','dev','t3','read','now','pending',NULL,1,NULL);",
        )
        .await;
        for _ in 0..2 {
            let conn = f.state.store.conn.lock().await;
            ensure_schema(&conn).unwrap();
            drop_owner_check(&conn).unwrap();
            for (table, column) in [
                ("relay_shares", "pending"),
                ("relay_access_grants", "verified_at"),
                ("relay_account_preferences", "require_safety_code"),
            ] {
                assert!(!has_column(&conn, table, column), "{table}.{column}");
            }
        }
        for (thread, expected) in [
            ("t1", StatusCode::OK),
            ("t2", StatusCode::OK),
            ("t3", StatusCode::FORBIDDEN),
        ] {
            let (status, _) = f
                .call(
                    Method::GET,
                    &format!("/relay/access?deviceId=dev&threadId={thread}"),
                    &alice,
                    None,
                )
                .await;
            assert_eq!(status, expected, "{thread}");
        }
        assert_eq!(
            f.sql::<String>("SELECT group_concat(item_id) FROM relay_site_inbox_reads")
                .await,
            "share_confirm:share:checked:accepted"
        );
    }

    impl Fixture {
        async fn sql<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
            self.state
                .store
                .conn
                .lock()
                .await
                .query_row(sql, [], |row| row.get(0))
                .unwrap()
        }
        async fn exec(&self, sql: &str) {
            self.state
                .store
                .conn
                .lock()
                .await
                .execute_batch(sql)
                .unwrap();
        }
    }

    #[tokio::test]
    async fn new_rows_are_written_unaccepted_and_a_failed_write_is_an_error() {
        let (f, [owner, alice, _]) = Fixture::new("share-invitation-atomic").await;
        // The trigger sees the row as it is first written.
        f.exec(
            "CREATE TABLE seen(kind TEXT, state TEXT);
             CREATE TRIGGER seen_share AFTER INSERT ON relay_shares
               BEGIN INSERT INTO seen VALUES ('share', NEW.acceptance_state); END;
             CREATE TRIGGER seen_grant AFTER INSERT ON relay_access_grants
               BEGIN INSERT INTO seen VALUES ('grant', NEW.acceptance_state); END;",
        )
        .await;
        for (path, body) in [
            (
                "/relay/shares",
                json!({"threadId": "t1", "threadAccess": "control"}),
            ),
            (
                "/relay/grants",
                json!({"scope": "device", "threadAccess": "read"}),
            ),
        ] {
            let mut input = json!({"targetIdentifier": "alice", "deviceId": "dev"});
            input
                .as_object_mut()
                .unwrap()
                .extend(body.as_object().unwrap().clone());
            let (status, _) = f.call(Method::POST, path, &owner, Some(input)).await;
            assert_eq!(status, StatusCode::OK, "{path}");
        }
        assert_eq!(
            f.sql::<i64>("SELECT COUNT(*) FROM seen WHERE state='pending'")
                .await,
            2
        );

        // A write that fails is reported and leaves nothing behind.
        f.exec(
            "CREATE TRIGGER broken BEFORE INSERT ON relay_access_grants
               BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .await;
        let before: i64 = f.sql("SELECT COUNT(*) FROM relay_access_grants").await;
        let (status, _) = f
            .call(Method::POST, "/relay/grants", &owner, Some(json!({
                "targetIdentifier": "alice", "deviceId": "dev", "scope": "thread", "threadId": "t3"
            })))
            .await;
        assert!(!status.is_success(), "{status}");
        assert_eq!(
            f.sql::<i64>("SELECT COUNT(*) FROM relay_access_grants")
                .await,
            before
        );
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t3",
                &alice,
                None,
            )
            .await;
        assert_ne!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn edits_save_every_field_or_none_and_refuse_unknown_values() {
        let (f, [owner, alice, _]) = Fixture::new("share-invitation-edits").await;
        let (_, share) = f
            .call(Method::POST, "/relay/shares", &owner, Some(json!({
                "targetIdentifier": "alice", "deviceId": "dev", "threadId": "t1", "threadAccess": "control"
            })))
            .await;
        let id = share["id"].as_str().unwrap().to_owned();
        let (status, _) = f
            .call(
                Method::POST,
                &format!("/relay/shares/{id}/accept"),
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let path = format!("/relay/shares/{id}");
        let stored = format!("SELECT label||'/'||thread_access FROM relay_shares WHERE id='{id}'");
        f.exec(&format!(
            "UPDATE relay_shares SET label='old' WHERE id='{id}'"
        ))
        .await;

        // A typo is refused, not stored as control, and the label stays.
        let (status, body) = f
            .call(
                Method::PATCH,
                &path,
                &owner,
                Some(json!({"label": "new", "threadAccess": "Read"})),
            )
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::BAD_REQUEST, Some("bad_request"))
        );
        assert_eq!(f.sql::<String>(&stored).await, "old/control");

        // A failed write is an error, and the whole edit is rolled back.
        f.exec(
            "CREATE TRIGGER broken BEFORE UPDATE OF thread_access ON relay_shares
               BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .await;
        let (status, body) = f
            .call(
                Method::PATCH,
                &path,
                &owner,
                Some(json!({"label": "new", "threadAccess": "read"})),
            )
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_ne!(body["ok"], true);
        assert_eq!(f.sql::<String>(&stored).await, "old/control");
        let (_, access) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(access["threadAccess"], "control");
        f.exec("DROP TRIGGER broken").await;
        let (status, body) = f
            .call(
                Method::PATCH,
                &path,
                &owner,
                Some(json!({"label": "new", "threadAccess": "read"})),
            )
            .await;
        assert_eq!((status, body["ok"].as_bool()), (StatusCode::OK, Some(true)));
        assert_eq!(f.sql::<String>(&stored).await, "new/read");
        let (_, access) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(access["threadAccess"], "read");

        // Grants: unknown values and a device grant over selected workspaces.
        for body in [
            json!({"scope": "devices"}),
            json!({"scope": "device", "threadAccess": "ctrl"}),
            json!({"scope": "device", "workspaceAccess": "all"}),
            json!({"scope": "device", "workspaceScope": "some"}),
            json!({"scope": "device", "workspaceScope": "selected", "workspaceIds": ["web"]}),
            json!({"scope": "device", "expiresAt": "next week"}),
        ] {
            let mut input = json!({"targetIdentifier": "alice", "deviceId": "dev"});
            input
                .as_object_mut()
                .unwrap()
                .extend(body.as_object().unwrap().clone());
            let (status, _) = f
                .call(Method::POST, "/relay/grants", &owner, Some(input))
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        assert_eq!(
            f.sql::<i64>("SELECT COUNT(*) FROM relay_access_grants")
                .await,
            0
        );
        let (status, grant) = f
            .call(Method::POST, "/relay/grants", &owner, Some(json!({
                "targetIdentifier": "alice", "deviceId": "dev", "scope": "device", "threadAccess": "read"
            })))
            .await;
        assert_eq!(status, StatusCode::OK);
        let grant_id = grant["id"].as_str().unwrap();
        let (status, _) = f
            .call(
                Method::POST,
                &format!("/relay/grants/{grant_id}/accept"),
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let grant_path = format!("/relay/grants/{grant_id}");
        let (status, _) = f
            .call(
                Method::PATCH,
                &grant_path,
                &owner,
                Some(json!({
                    "workspaceScope": "selected", "workspaceIds": ["web"], "threadAccess": "control"
                })),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, access) = f
            .call(Method::GET, "/relay/access?deviceId=dev", &alice, None)
            .await;
        assert_eq!(
            (access["scope"].as_str(), access["threadAccess"].as_str()),
            (Some("device"), Some("read"))
        );
        // Such a row stored earlier gives no access instead of every workspace.
        f.exec(
            "UPDATE relay_access_grants SET workspace_scope='selected',workspace_ids='[\"web\"]'",
        )
        .await;
        for path in [
            "/relay/access?deviceId=dev",
            "/relay/access?deviceId=dev&workspaceId=other",
            "/relay/access?deviceId=dev&workspaceId=web",
        ] {
            let (status, _) = f.call(Method::GET, path, &alice, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        let (status, _) = f
            .call(
                Method::PATCH,
                &grant_path,
                &owner,
                Some(json!({"label": "x"})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = f
            .call(
                Method::PATCH,
                &grant_path,
                &owner,
                Some(json!({"workspaceScope": "all"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = f
            .call(Method::GET, "/relay/access?deviceId=dev", &alice, None)
            .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn expiry_times_with_offsets_end_access_at_the_right_instant() {
        use chrono::{Duration, FixedOffset, SecondsFormat, Utc};
        let (f, [owner, alice, _]) = Fixture::new("share-invitation-expiry").await;
        let at = |minutes: i64, hours_east: i32| {
            (Utc::now() + Duration::minutes(minutes))
                .with_timezone(&FixedOffset::east_opt(hours_east * 3600).unwrap())
                .to_rfc3339_opts(SecondsFormat::Secs, false)
        };
        // Past, written east of UTC (its text sorts after now); future, west.
        let past = at(-30, 5);
        let future = at(30, -5);
        assert!(past > crate::now_rfc3339() && future < crate::now_rfc3339());
        let share = |thread: &str, expires: &str| json!({"targetIdentifier": "alice", "deviceId": "dev", "threadId": thread, "expiresAt": expires});
        let (status, body) = f
            .call(
                Method::POST,
                "/relay/shares",
                &owner,
                Some(share("past", &past)),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["expiresAt"].as_str().unwrap().ends_with('Z'));
        let (_, future_share) = f
            .call(
                Method::POST,
                "/relay/shares",
                &owner,
                Some(share("future", &future)),
            )
            .await;
        let future_id = future_share["id"].as_str().unwrap();
        let (status, _) = f
            .call(
                Method::POST,
                &format!("/relay/shares/{future_id}/accept"),
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=past",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=future",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        // The same instant written two ways is stored once.
        let path = format!("/relay/shares/{}", future_share["id"].as_str().unwrap());
        let (status, _) = f
            .call(
                Method::PATCH,
                &path,
                &owner,
                Some(json!({"expiresAt": "2030-01-01T02:00:00+02:00"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let stored: String = f
            .sql("SELECT expires_at FROM relay_shares WHERE thread_id='future'")
            .await;
        assert_eq!(stored, "2030-01-01T00:00:00.000Z");
        // Unreadable values are refused; null clears the expiry.
        let (status, _) = f
            .call(
                Method::PATCH,
                &path,
                &owner,
                Some(json!({"expiresAt": "tomorrow"})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        f.exec("UPDATE relay_shares SET expires_at='2000-01-01T00:00:00.000Z' WHERE thread_id='future'").await;
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=future",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = f
            .call(
                Method::PATCH,
                &path,
                &owner,
                Some(json!({"expiresAt": null})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=future",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);

        // Rows stored before validation are rewritten at start; unreadable ones expire.
        f.exec(&format!(
            "INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at,expires_at)
             VALUES ('offset','owner','alice','dev','o','read','now','{future}'),
                    ('garbage','owner','alice','dev','g','read','now','never')"
        ))
        .await;
        crate::share_input::ensure_schema(&*f.state.store.conn.lock().await).unwrap();
        let offset: String = f
            .sql("SELECT expires_at FROM relay_shares WHERE id='offset'")
            .await;
        assert_eq!(Some(offset), crate::share_input::normalize_expiry(&future));
        let garbage: String = f
            .sql("SELECT expires_at FROM relay_shares WHERE id='garbage'")
            .await;
        assert_eq!(garbage, crate::share_input::UNREADABLE_EXPIRY);
        for (thread, expected) in [("o", StatusCode::OK), ("g", StatusCode::FORBIDDEN)] {
            let (status, _) = f
                .call(
                    Method::GET,
                    &format!("/relay/access?deviceId=dev&threadId={thread}"),
                    &alice,
                    None,
                )
                .await;
            assert_eq!(status, expected, "{thread}");
        }
    }

    #[tokio::test]
    async fn portal_rows_carry_the_current_device_name_and_acceptance() {
        let (f, [owner, alice, _]) = Fixture::new("share-invitation-portal").await;
        let (_, created_share) = f
            .call(
                Method::POST,
                "/relay/shares",
                &owner,
                Some(json!({
                    "targetIdentifier": "alice", "deviceId": "dev", "threadId": "t1"
                })),
            )
            .await;
        let (_, created_grant) = f
            .call(
                Method::POST,
                "/relay/grants",
                &owner,
                Some(json!({
                    "targetIdentifier": "alice", "deviceId": "dev", "scope": "device"
                })),
            )
            .await;
        let share_id = created_share["id"].as_str().unwrap();
        let grant_id = created_grant["id"].as_str().unwrap();
        f.call(
            Method::POST,
            &format!("/relay/shares/{share_id}/accept"),
            &alice,
            None,
        )
        .await;
        f.call(
            Method::POST,
            &format!("/relay/grants/{grant_id}/accept"),
            &alice,
            None,
        )
        .await;
        f.exec("UPDATE relay_devices SET name='Renamed' WHERE id='dev'")
            .await;
        let (_, portal) = f.call(Method::GET, "/relay/portal", &alice, None).await;
        for list in ["sharedWithMe", "sharedDevicesWithMe"] {
            let row = &portal[list][0];
            assert_eq!(row["deviceName"], "Renamed", "{list}");
            assert_eq!(row["deviceConnected"], false, "{list}");
            assert_eq!(row["acceptanceState"], "accepted", "{list}");
        }
        // A deleted device keeps the name the share recorded.
        f.exec("PRAGMA foreign_keys=OFF; DELETE FROM relay_devices WHERE id='dev';")
            .await;
        let (_, portal) = f.call(Method::GET, "/relay/portal", &owner, None).await;
        assert_eq!(portal["sharedByMe"][0]["deviceName"], "Laptop");
        assert_eq!(portal["grantsByMe"][0]["deviceName"], "Laptop");
    }

    #[tokio::test]
    async fn own_profile_grants_need_the_profile_shape_and_a_protected_device() {
        let (f, [owner, alice, bob]) = Fixture::new("share-own-profile").await;
        let profile = json!({
            "targetIdentifier": "alice", "deviceId": "dev", "scope": "device",
            "threadAccess": "control", "canCreateThreads": true, "ownProfile": true
        });
        // An unprotected device cannot verify who acts, so it gets no profiles.
        let (status, _) = f
            .call(Method::POST, "/relay/grants", &owner, Some(profile.clone()))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        f.exec(
            "INSERT INTO relay_device_certificates(device_id,certificate_json) VALUES ('dev','{}')",
        )
        .await;
        for change in [
            json!({"scope": "thread", "threadId": "t1"}),
            json!({"threadAccess": "read"}),
            json!({"canCreateThreads": false}),
            json!({"canCreateThreads": null}),
        ] {
            let mut input = profile.clone();
            input
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            let (status, _) = f
                .call(Method::POST, "/relay/grants", &owner, Some(input))
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{change}");
        }
        assert_eq!(
            f.sql::<i64>("SELECT COUNT(*) FROM relay_access_grants")
                .await,
            0
        );
        let (status, grant) = f
            .call(Method::POST, "/relay/grants", &owner, Some(profile.clone()))
            .await;
        assert_eq!(status, StatusCode::OK);
        let grant_path = format!("/relay/grants/{}", grant["id"].as_str().unwrap());
        let (_, plain) = f
            .call(
                Method::POST,
                "/relay/grants",
                &owner,
                Some(json!({
                    "targetIdentifier": "bob", "deviceId": "dev", "scope": "device",
                    "threadAccess": "control", "canCreateThreads": true
                })),
            )
            .await;
        assert!(plain["id"].is_string());
        // A grant gives nothing until its recipient accepts it
        // (docs/account-key-trust.md#invitation-acceptance): no profile either.
        let (_, access) = f
            .call(Method::GET, "/relay/access?deviceId=dev", &alice, None)
            .await;
        assert_ne!(access["ownProfile"], true);
        let (status, _) = f
            .call(Method::GET, "/relay/devices/dev/api/profile", &alice, None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for (user, id) in [(&alice, &grant["id"]), (&bob, &plain["id"])] {
            let (status, _) = f
                .call(
                    Method::POST,
                    &format!("/relay/grants/{}/accept", id.as_str().unwrap()),
                    user,
                    None,
                )
                .await;
            assert_eq!(status, StatusCode::OK);
        }
        let (_, portal) = f.call(Method::GET, "/relay/portal", &owner, None).await;
        let own = |user: &str| {
            portal["grantsByMe"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["targetUsername"] == user)
                .unwrap()["ownProfile"]
                .clone()
        };
        assert_eq!((own("alice"), own("bob")), (json!(true), json!(false)));
        let (_, access) = f
            .call(Method::GET, "/relay/access?deviceId=dev", &alice, None)
            .await;
        assert_eq!(access["ownProfile"], true);
        let (_, access) = f
            .call(Method::GET, "/relay/access?deviceId=dev", &bob, None)
            .await;
        assert_eq!(access["ownProfile"], false);
        // Profile routes are forwarded only for the profile's holder; the
        // device is offline here, so forwarding answers 503.
        for path in [
            "/relay/devices/dev/api/profile",
            "/relay/devices/dev/api/profile/git-state",
        ] {
            let (status, _) = f.call(Method::GET, path, &alice, None).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
            let (status, _) = f.call(Method::GET, path, &bob, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        // An edit that narrows the grant must also turn the profile off.
        for change in [
            json!({"threadAccess": "read"}),
            json!({"canCreateThreads": false}),
        ] {
            let (status, _) = f
                .call(Method::PATCH, &grant_path, &owner, Some(change.clone()))
                .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{change}");
        }
        let (status, _) = f
            .call(
                Method::PATCH,
                &grant_path,
                &owner,
                Some(json!({"threadAccess": "read", "ownProfile": false})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = f
            .call(
                Method::PATCH,
                &grant_path,
                &owner,
                Some(json!({"ownProfile": true})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _) = f
            .call(
                Method::PATCH,
                &grant_path,
                &owner,
                Some(json!({"threadAccess": "control", "ownProfile": true})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        // A row stored without the shape check gives no profile and no route.
        f.exec("UPDATE relay_access_grants SET thread_access='read' WHERE own_profile=1")
            .await;
        let (_, access) = f
            .call(Method::GET, "/relay/access?deviceId=dev", &alice, None)
            .await;
        assert_eq!(access["ownProfile"], false);
        let (status, _) = f
            .call(Method::GET, "/relay/devices/dev/api/profile", &alice, None)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
}
