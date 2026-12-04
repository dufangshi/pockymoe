//! The safety-code check before shared access starts
//! (docs/account-key-trust.md#safety-code-check).
//!
//! With the owner's `requireSafetyCode` preference on (the default), a new share
//! or grant is created pending. A pending row gives no access: the relay refuses
//! the recipient with `share_pending` and the details the Web needs to show them
//! their safety code. The owner approves it with the code the recipient sent;
//! a protected device additionally needs the owner's signed grant, which the
//! owner's browser signs only at that approval.
use super::*;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    // Rows from before the check keep `pending = 0` and `acceptance_state = 'accepted'`:
    // existing legacy access stays active, while newly created shares and grants
    // explicitly insert `acceptance_state = 'pending'` and require recipient acceptance.
    for table in ["relay_shares", "relay_access_grants"] {
        for (column, definition) in [
            ("pending", "INTEGER NOT NULL DEFAULT 0"),
            ("verified_at", "TEXT"),
            ("acceptance_state", "TEXT NOT NULL DEFAULT 'accepted'"),
            ("accepted_at", "TEXT"),
            ("declined_at", "TEXT"),
        ] {
            if conn
                .prepare(&format!("SELECT {column} FROM {table} LIMIT 0"))
                .is_err()
            {
                conn.execute(
                    &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                    [],
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/relay/shares/{id}/approve", post(approve_share))
        .route("/relay/grants/{id}/approve", post(approve_grant))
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

/// Creates a share or grant in its final state. `insert` writes the row with
/// the `pending` value the owner's preference asks for; reading the preference
/// and writing the row commit together, so no row is ever active before its
/// check, and a failed write is an error rather than an active row. A
/// preference that cannot be read counts as on.
pub(super) fn insert_new(
    conn: &Connection,
    grant: bool,
    owner: &str,
    insert: impl FnOnce(&Connection, bool) -> rusqlite::Result<usize>,
) -> std::result::Result<bool, Box<Response>> {
    let created = (|| {
        let tx = conn.unchecked_transaction()?;
        let pending = preferences::require_safety_code(&tx, owner);
        insert(&tx, pending)?;
        tx.commit()?;
        Ok(pending)
    })();
    created.map_err(|error: rusqlite::Error| Box::new(creation_failure(grant, &error)))
}

fn creation_failure(grant: bool, error: &rusqlite::Error) -> Response {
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

/// The safety code of an account key: the first 12 characters of the Crockford
/// base32 encoding of `SHA256("pockymoe-acct-safety-v1\n" + accountKeyId)`,
/// in groups of four (the Web computes the same).
pub(super) fn safety_code(account_key_id: &str) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let digest = Sha256::digest(format!("pockymoe-acct-safety-v1\n{account_key_id}").as_bytes());
    let (mut bits, mut value, mut out) = (0_u32, 0_u32, String::new());
    for byte in digest {
        value = ((value << 8) | u32::from(byte)) & 0xffff;
        bits += 8;
        while bits >= 5 && out.len() < 12 {
            bits -= 5;
            out.push(char::from(ALPHABET[((value >> bits) & 31) as usize]));
        }
        if out.len() == 12 {
            break;
        }
    }
    out.as_bytes()
        .chunks(4)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// What people type: case, spaces and dashes do not matter; `O` reads as `0`
/// and `I`/`L` as `1`, as for recovery codes.
pub(super) fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// A `share_pending` refusal for a device API path, when the user has no live
/// access to it but a share or grant there waits for the check.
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
    // own lists) points at the newest waiting row on the device, if the user
    // has nothing live there. A row past acceptance that waits for the
    // safety-code check comes before one the recipient has not accepted yet.
    let unnamed = thread_id.is_none() && workspace_id.is_none();
    let checking =
        crate::pending_access(conn, lineage, user_id, device_id, thread_id, workspace_id)
            .and_then(row_of)
            .or_else(|| {
                unnamed
                    .then(|| newest_waiting(conn, user_id, device_id, false))
                    .flatten()
            });
    let (invitation, (grant, id)) = match checking {
        Some(found) => (false, found),
        None => (
            true,
            crate::invitation_access(conn, lineage, user_id, device_id, thread_id, workspace_id)
                .and_then(row_of)
                .or_else(|| {
                    unnamed
                        .then(|| newest_waiting(conn, user_id, device_id, true))
                        .flatten()
                })?,
        ),
    };
    let share = pending_summary(conn, grant, &id)?;
    let owner = share["ownerUsername"]
        .as_str()
        .unwrap_or("The owner")
        .to_owned();
    let (code, message) = if invitation {
        (
            "share_invitation_pending",
            format!("Accept {owner}'s invitation in your inbox first; this shared access has not started."),
        )
    } else {
        (
            "share_pending",
            format!("{owner} has not confirmed your safety code yet, so this shared access has not started."),
        )
    };
    Some(
        (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code": code,
                "message": message,
                "share": share,
            })),
        )
            .into_response(),
    )
}

/// The newest row on the device that waits for the safety-code check
/// (`invitation = false`) or for the recipient to accept it (`true`).
fn newest_waiting(
    conn: &Connection,
    user_id: &str,
    device_id: &str,
    invitation: bool,
) -> Option<(bool, String)> {
    let waiting = if invitation {
        "acceptance_state='pending'"
    } else {
        "pending=1 AND acceptance_state='accepted'"
    };
    conn.query_row(
        &format!(
            "SELECT kind,id FROM (
           SELECT 0 AS kind,id,created_at FROM relay_shares
           WHERE target_user_id=?1 AND device_id=?2 AND {waiting}
             AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)
           UNION ALL
           SELECT 1,id,created_at FROM relay_access_grants
           WHERE target_user_id=?1 AND device_id=?2 AND {waiting}
             AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)
         ) ORDER BY created_at DESC LIMIT 1"
        ),
        params![user_id, device_id, now_rfc3339()],
        |row| Ok((row.get::<_, i64>(0)? == 1, row.get::<_, String>(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

/// What the recipient's waiting page names: who shared what, on which device.
fn pending_summary(conn: &Connection, grant: bool, id: &str) -> Option<Value> {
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

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApproveInput {
    safety_code: Option<String>,
}

async fn approve_share(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(input): Json<ApproveInput>,
) -> Response {
    approve(&state, &headers, &query, false, &id, input).await
}

async fn approve_grant(
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(input): Json<ApproveInput>,
) -> Response {
    approve(&state, &headers, &query, true, &id, input).await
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

/// The recipient accepts an incoming share or grant invitation.
/// - If the owner has `requireSafetyCode` disabled (`pending = 0`), the share
///   or grant immediately becomes `acceptance_state = 'accepted'` and live.
/// - If the owner has `requireSafetyCode` enabled (`pending = 1`), it becomes
///   `acceptance_state = 'accepted'` while keeping `pending = 1` waiting for
///   owner safety-code confirmation (surfacing in the owner's Site Inbox).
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
    let row: Option<(String, Option<String>, i64)> = conn
        .query_row(
            &format!(
                "SELECT acceptance_state,accepted_at,pending FROM {table}
                 WHERE id=?1 AND target_user_id=?2 AND revoked_at IS NULL
                   AND (expires_at IS NULL OR expires_at>?3)"
            ),
            params![id, recipient.id, now_rfc3339()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((state_str, existing_accepted_at, pending_int)) = row else {
        return failure(
            StatusCode::NOT_FOUND,
            "not_found",
            "Shared access not found",
        );
    };
    let pending = pending_int != 0;
    if state_str == "accepted" {
        return Json(json!({
            "id": id,
            "acceptanceState": "accepted",
            "acceptedAt": existing_accepted_at,
            "pending": pending,
            "live": !pending,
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
        "pending": pending,
        "live": !pending,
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
                 WHERE id=?2 AND target_user_id=?3 AND revoked_at IS NULL
                   AND (acceptance_state='pending' OR pending=1)"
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

/// The owner confirms the code the recipient sent. A recipient with an account
/// key must be confirmed by its code; one without (no safety code exists yet)
/// can be activated without a code, which records no verification. An active
/// row accepts the same call to record that its code was checked.
async fn approve(
    state: &AppState,
    headers: &HeaderMap,
    query: &TokenQuery,
    grant: bool,
    id: &str,
    input: ApproveInput,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, headers, query) else {
        return unauthorized();
    };
    let table = table(grant);
    let row: Option<(String, String)> = conn
        .query_row(
            &format!(
                "SELECT target_user_id,acceptance_state FROM {table} WHERE id=?1 AND owner_user_id=?2
                   AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)"
            ),
            params![id, owner.id, now_rfc3339()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((recipient, acceptance_state)) = row else {
        return failure(
            StatusCode::NOT_FOUND,
            "not_found",
            "Shared access not found",
        );
    };
    if acceptance_state != "accepted" {
        return failure(
            StatusCode::CONFLICT,
            "share_not_accepted",
            "The recipient has not accepted this shared access invitation yet.",
        );
    }
    let key = match crate::account::vault(&conn, &recipient) {
        Ok(vault) => vault.and_then(|vault| vault["accountKeyId"].as_str().map(str::to_owned)),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let verified = match (&key, input.safety_code.as_deref()) {
        (Some(key), Some(code)) => {
            if normalize_code(code) != normalize_code(&safety_code(key)) {
                return failure(
                    StatusCode::CONFLICT,
                    "safety_code_mismatch",
                    "This code does not match the recipient's account key.",
                );
            }
            true
        }
        (Some(_), None) => {
            return failure(
                StatusCode::BAD_REQUEST,
                "safety_code_required",
                "Enter the safety code the recipient sent you.",
            )
        }
        (None, Some(_)) => {
            return failure(
                StatusCode::CONFLICT,
                "recipient_account_missing",
                "The recipient has no account key, so they have no safety code yet.",
            )
        }
        (None, None) => false,
    };
    let now = now_rfc3339();
    if conn
        .execute(
            &format!(
                "UPDATE {table} SET pending=0,
                   verified_at=CASE WHEN ?2 THEN ?3 ELSE verified_at END
                 WHERE id=?1"
            ),
            params![id, verified, now],
        )
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    security::audit(
        &conn,
        Some(&owner.id),
        if grant {
            "grant.approved"
        } else {
            "share.approved"
        },
        Some(id),
    );
    let verified_at: Option<String> = conn
        .query_row(
            &format!("SELECT verified_at FROM {table} WHERE id=?1"),
            [id],
            |row| row.get(0),
        )
        .ok()
        .flatten();
    Json(json!({ "id": id, "pending": false, "verifiedAt": verified_at })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safety_codes_match_the_shared_vector_and_read_like_people_type_them() {
        let vectors: Value =
            serde_json::from_str(include_str!("../test-fixtures/account-key-v2.json")).unwrap();
        let vector = &vectors["safetyCode"];
        assert_eq!(
            safety_code(vector["accountKeyId"].as_str().unwrap()),
            vector["display"].as_str().unwrap()
        );
        assert_eq!(
            normalize_code("vdnz-db8z 3hkc"),
            vector["code"].as_str().unwrap()
        );
        assert_eq!(normalize_code("O1 il"), "0111");
    }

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
                .merge(preferences::routes())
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
    async fn a_new_share_waits_for_the_recipients_safety_code_before_it_gives_access() {
        let (f, [owner, alice, bob]) = Fixture::new("share-verification-flow").await;
        let (status, share) = f
            .call(
                Method::POST,
                "/relay/shares",
                &owner,
                Some(json!({
                    "targetIdentifier": "alice", "deviceId": "dev", "threadId": "t1",
                    "threadTitle": "Fix login", "workspaceId": "web", "workspaceLabel": "Web app",
                    "threadAccess": "control"
                })),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(share["pending"], true);
        assert_eq!(share["acceptanceState"], "pending");
        let id = share["id"].as_str().unwrap().to_owned();
        // Before the recipient accepts, the share does not appear in portal incoming lists or grant access.
        let (_, portal) = f.call(Method::GET, "/relay/portal", &alice, None).await;
        assert_eq!(portal["sharedWithMe"].as_array().unwrap().len(), 0);
        assert_eq!(portal["sharedThreadsWithMe"].as_array().unwrap().len(), 0);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        // Recipient accepts the share invitation; because requireSafetyCode is on, it waits for safety code confirmation.
        let (status, accepted) = f
            .call(
                Method::POST,
                &format!("/relay/shares/{id}/accept"),
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(accepted["acceptanceState"], "accepted");
        assert_eq!(accepted["pending"], true);
        // Both sides now see it as accepted and pending safety code confirmation.
        let (_, portal) = f.call(Method::GET, "/relay/portal", &alice, None).await;
        assert_eq!(portal["sharedWithMe"][0]["pending"], true);
        assert_eq!(portal["sharedThreadsWithMe"][0]["pending"], true);
        let (_, portal) = f.call(Method::GET, "/relay/portal", &owner, None).await;
        assert_eq!(portal["sharedByMe"][0]["pending"], true);
        assert_eq!(portal["sharedByMe"][0]["verifiedAt"], Value::Null);
        // The recipient is refused with what the waiting page names.
        for path in [
            "/relay/devices/dev/api/threads/t1",
            "/relay/devices/dev/api/threads/t1/transport/key?challenge=abcdefgh",
            "/relay/devices/dev/api/transport/browser",
            "/relay/access?deviceId=dev&threadId=t1",
        ] {
            let (status, body) = f.call(Method::GET, path, &alice, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            assert_eq!(body["code"], "share_pending", "{path}");
            assert_eq!(body["share"]["id"], id.as_str());
            assert_eq!(body["share"]["kind"], "share");
            assert_eq!(body["share"]["scope"], "thread");
            assert_eq!(body["share"]["ownerUsername"], "owner");
            assert_eq!(body["share"]["threadTitle"], "Fix login");
            assert_eq!(body["share"]["deviceName"], "Laptop");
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
        // Someone else learns nothing about it.
        let (status, body) = f
            .call(Method::GET, "/relay/devices/dev/api/threads/t1", &bob, None)
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_ne!(body["code"], "share_pending");
        // Presence still answers, so the recipient's list shows the device.
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/devices/dev/presence?threadId=t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);

        // Only the owner approves, and only with the matching code.
        let approve = format!("/relay/shares/{id}/approve");
        let (status, _) = f
            .call(
                Method::POST,
                &approve,
                &alice,
                Some(json!({"safetyCode": "VDNZ DB8Z 3HKC"})),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, body) = f
            .call(Method::POST, &approve, &owner, Some(json!({})))
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::BAD_REQUEST, Some("safety_code_required"))
        );
        let (status, body) = f
            .call(
                Method::POST,
                &approve,
                &owner,
                Some(json!({"safetyCode": "VDNZ DB8Z 3HKD"})),
            )
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some("safety_code_mismatch"))
        );
        let (_, body) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(body["code"], "share_pending");
        let (status, body) = f
            .call(
                Method::POST,
                &approve,
                &owner,
                Some(json!({"safetyCode": "vdnz-db8z-3hkc"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["pending"], false);
        assert!(body["verifiedAt"].is_string());
        let (status, body) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["shareId"], id.as_str());
        // The device is offline here: the relay now forwards instead of refusing.
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/devices/dev/api/threads/t1",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        let (_, portal) = f.call(Method::GET, "/relay/portal", &owner, None).await;
        assert_eq!(portal["sharedByMe"][0]["pending"], false);
        assert!(portal["sharedByMe"][0]["verifiedAt"].is_string());
    }

    #[tokio::test]
    async fn the_check_follows_the_owners_preference_and_recipients_without_a_key() {
        let (f, [owner, alice, bob]) = Fixture::new("share-verification-preference").await;
        let (_, preferences) = f
            .call(Method::GET, "/relay/account/preferences", &owner, None)
            .await;
        assert_eq!(preferences["requireSafetyCode"], true);
        // A recipient without an account key has no code: approval needs none
        // and records no verification.
        let (_, grant) = f
            .call(
                Method::POST,
                "/relay/grants",
                &owner,
                Some(json!({
                    "targetIdentifier": "bob", "deviceId": "dev", "scope": "workspace",
                    "workspaceId": "web", "workspaceLabel": "Web app", "threadAccess": "read"
                })),
            )
            .await;
        assert_eq!(grant["pending"], true);
        assert_eq!(grant["acceptanceState"], "pending");
        let id = grant["id"].as_str().unwrap();
        let (status, _) = f
            .call(
                Method::POST,
                &format!("/relay/grants/{id}/accept"),
                &bob,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = f
            .call(
                Method::GET,
                "/relay/devices/dev/api/workspaces/web/threads",
                &bob,
                None,
            )
            .await;
        assert_eq!(
            (body["code"].as_str(), body["share"]["scope"].as_str()),
            (Some("share_pending"), Some("workspace"))
        );
        assert_eq!(body["share"]["kind"], "grant");
        let approve = format!("/relay/grants/{id}/approve");
        let (status, body) = f
            .call(
                Method::POST,
                &approve,
                &owner,
                Some(json!({"safetyCode": "VDNZ DB8Z 3HKC"})),
            )
            .await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::CONFLICT, Some("recipient_account_missing"))
        );
        let (status, body) = f
            .call(Method::POST, &approve, &owner, Some(json!({})))
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["verifiedAt"], Value::Null);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&workspaceId=web",
                &bob,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);

        // Turned off, new shares start at once; the other preference stays.
        let (status, preferences) = f
            .call(
                Method::PATCH,
                "/relay/account/preferences",
                &owner,
                Some(json!({"requireSafetyCode": false})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            preferences,
            json!({"sendShortcut":"ctrlEnter","requireSafetyCode":false,"showReasoningSummaries":null,"pinnedSchedules":[]})
        );
        let (_, share) = f
            .call(Method::POST, "/relay/shares", &owner, Some(json!({
                "targetIdentifier": "alice", "deviceId": "dev", "threadId": "t2", "threadAccess": "read"
            })))
            .await;
        assert_eq!(share["pending"], false);
        assert_eq!(share["acceptanceState"], "pending");
        let share_id = share["id"].as_str().unwrap();
        let (status, _) = f
            .call(
                Method::POST,
                &format!("/relay/shares/{share_id}/accept"),
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t2",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        // Rows from before the check (pending defaults to 0) stay active.
        f.state.store.conn.lock().await.execute(
            "INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at)
             VALUES ('old','owner','alice','dev','t3','read','now')",
            [],
        ).unwrap();
        let (status, _) = f
            .call(
                Method::GET,
                "/relay/access?deviceId=dev&threadId=t3",
                &alice,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        // An active row records a later check without changing access.
        let (status, body) = f
            .call(
                Method::POST,
                "/relay/shares/old/approve",
                &owner,
                Some(json!({"safetyCode": "VDNZDB8Z3HKC"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["verifiedAt"].is_string());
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
    async fn new_rows_are_written_pending_and_a_failed_write_is_an_error() {
        let (f, [owner, alice, _]) = Fixture::new("share-verification-atomic").await;
        // The trigger sees the row as it is first written.
        f.exec(
            "CREATE TABLE seen(kind TEXT, pending INTEGER);
             CREATE TRIGGER seen_share AFTER INSERT ON relay_shares
               BEGIN INSERT INTO seen VALUES ('share', NEW.pending); END;
             CREATE TRIGGER seen_grant AFTER INSERT ON relay_access_grants
               BEGIN INSERT INTO seen VALUES ('grant', NEW.pending); END;",
        )
        .await;
        let (status, share) = f
            .call(Method::POST, "/relay/shares", &owner, Some(json!({
                "targetIdentifier": "alice", "deviceId": "dev", "threadId": "t1", "threadAccess": "control"
            })))
            .await;
        assert_eq!(
            (status, share["pending"].as_bool()),
            (StatusCode::OK, Some(true))
        );
        let (status, grant) = f
            .call(Method::POST, "/relay/grants", &owner, Some(json!({
                "targetIdentifier": "alice", "deviceId": "dev", "scope": "device", "threadAccess": "read"
            })))
            .await;
        assert_eq!(
            (status, grant["pending"].as_bool()),
            (StatusCode::OK, Some(true))
        );
        let never_active: i64 = f.sql("SELECT COUNT(*) FROM seen WHERE pending<>1").await;
        assert_eq!(never_active, 0);
        assert_eq!(f.sql::<i64>("SELECT COUNT(*) FROM seen").await, 2);

        // A preference that cannot be read counts as on.
        f.exec("ALTER TABLE relay_account_preferences RENAME TO gone")
            .await;
        let (_, share) = f
            .call(
                Method::POST,
                "/relay/shares",
                &owner,
                Some(json!({
                    "targetIdentifier": "alice", "deviceId": "dev", "threadId": "t2"
                })),
            )
            .await;
        assert_eq!(share["pending"], true);
        f.exec("ALTER TABLE gone RENAME TO relay_account_preferences")
            .await;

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
        let (f, [owner, alice, _]) = Fixture::new("share-verification-edits").await;
        f.call(
            Method::PATCH,
            "/relay/account/preferences",
            &owner,
            Some(json!({"requireSafetyCode": false})),
        )
        .await;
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
        let (f, [owner, alice, _]) = Fixture::new("share-verification-expiry").await;
        f.call(
            Method::PATCH,
            "/relay/account/preferences",
            &owner,
            Some(json!({"requireSafetyCode": false})),
        )
        .await;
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
    async fn portal_rows_carry_the_current_device_name_and_check_state() {
        let (f, [owner, alice, _]) = Fixture::new("share-verification-portal").await;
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
            assert_eq!(row["pending"], true, "{list}");
            assert_eq!(row["verifiedAt"], Value::Null, "{list}");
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
        f.call(
            Method::PATCH,
            "/relay/account/preferences",
            &owner,
            Some(json!({"requireSafetyCode": false})),
        )
        .await;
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
