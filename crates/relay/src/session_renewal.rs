use super::*;

const DAY: i64 = 86_400_000;
const WINDOW: i64 = 7 * DAY;
pub(super) const MAX_LIFETIME: i64 = 90 * DAY;

pub(super) fn lifetime(remembered: bool) -> i64 {
    if remembered {
        30 * DAY
    } else {
        14 * DAY
    }
}

pub(super) fn trust_cookie(response: &mut Response, trust: &str, seconds: i64) {
    if let Ok(cookie) = format!("remote_codex_trusted_browser={trust}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={seconds}").parse() {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
}

struct Deadlines {
    expires: i64,
    limit: i64,
    trust: Option<i64>,
}

impl Deadlines {
    fn renew_after(&self) -> Option<i64> {
        let first = self.expires.min(self.trust?);
        (first < self.limit && self.expires <= self.limit).then_some(first - WINDOW)
    }
}

fn deadlines(
    conn: &Connection,
    hash: &str,
    payload: &SessionPayload,
) -> rusqlite::Result<Deadlines> {
    let signed_limit = payload.expires_at as i64;
    conn.query_row(
        "SELECT s.expires_at,b.expires_at,b.created_at FROM relay_auth_sessions s
         LEFT JOIN relay_trusted_browsers b ON b.id=s.trusted_browser_id AND b.user_id=s.user_id
           AND ?2 > s.created_at + ?3
         WHERE s.token_hash=?1 AND s.user_id=?4 AND s.expires_at>?5",
        params![
            hash,
            signed_limit,
            lifetime(false),
            payload.user_id,
            auth_factors::now()
        ],
        |row| {
            let created: Option<i64> = row.get(2)?;
            Ok(Deadlines {
                expires: row.get(0)?,
                limit: created.map_or(signed_limit, |at| signed_limit.min(at + MAX_LIFETIME)),
                trust: row.get(1)?,
            })
        },
    )
}

pub(super) fn describe(conn: &Connection, token: &str, state: &AppState) -> Result<Option<Value>> {
    let Some(payload) = verify_session(&state.store.session_secret, token) else {
        return Ok(None);
    };
    let Some(times) = deadlines(conn, &security::token_hash(token), &payload).optional()? else {
        return Ok(None);
    };
    let Some(user) = query_user_by_id(conn, &payload.user_id)?.filter(|user| user.enabled == 1)
    else {
        return Ok(None);
    };
    let mut value = account::session_json(conn, &user, &state.oauth, token);
    value["sessionExpiresAt"] = json!(times.expires);
    if let Some(at) = times.renew_after() {
        value["renewAfter"] = json!(at);
    }
    Ok(Some(value))
}

pub(super) async fn renew(headers: HeaderMap, State(state): State<Arc<AppState>>) -> Response {
    let Some(token) = relay_cookie(&headers) else {
        return unauthorized();
    };
    if extract_session_token(&headers, &TokenQuery::default()).as_ref() != Some(&token)
        || headers.contains_key(header::AUTHORIZATION)
        || !security::origin_allowed(&headers, state.oauth.browser_origin().as_deref())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(trust) = security::cookie(&headers, "remote_codex_trusted_browser") else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let conn = state.store.conn.lock().await;
    let Some(payload) = verify_session(&state.store.session_secret, &token) else {
        return unauthorized();
    };
    let now = auth_factors::now();
    let hash = security::token_hash(&token);
    let updated = (|| -> Result<Option<i64>> {
        let tx = conn.unchecked_transaction()?;
        let matched: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM relay_auth_sessions s
             JOIN relay_users u ON u.id=s.user_id
             JOIN relay_trusted_browsers b ON b.id=s.trusted_browser_id AND b.user_id=s.user_id
             WHERE s.token_hash=?1 AND s.user_id=?2 AND s.expires_at>?3 AND u.enabled=1 AND u.role<>'admin'
               AND b.expires_at>?3 AND b.token_hash=?4 AND b.environment=?5)",
            params![hash,payload.user_id,now,security::token_hash(&trust),auth_factors::environment(&headers)], |row| row.get(0))?;
        if !matched || account::session_mode(&tx, &token) != account::FULL {
            return Ok(None);
        }
        let times = deadlines(&tx, &hash, &payload)?;
        if !times.renew_after().is_some_and(|at| at <= now) {
            return Ok(None);
        }
        let next = (now + lifetime(true)).min(times.limit);
        tx.execute(
            "UPDATE relay_auth_sessions SET expires_at=?2,renewed_at=?3 WHERE token_hash=?1",
            params![hash, next, now],
        )?;
        tx.execute(
            "UPDATE relay_trusted_browsers SET expires_at=?2,last_used_at=?3 WHERE token_hash=?1",
            params![security::token_hash(&trust), next, now],
        )?;
        tx.commit()?;
        Ok(Some(next))
    })();
    match updated {
        Ok(Some(next)) => {
            let seconds = (next - now) / 1000;
            let mut response = session_cookie(
                Json(json!({"sessionExpiresAt": next})).into_response(),
                &token,
                seconds,
            );
            trust_cookie(&mut response, &trust, seconds);
            response
        }
        Ok(None) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}
