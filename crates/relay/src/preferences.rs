//! UI and sharing preferences belong to the authenticated account, independently of devices.
use super::*;

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS relay_account_preferences (
            user_id TEXT PRIMARY KEY REFERENCES relay_users(id) ON DELETE CASCADE,
            send_shortcut TEXT NOT NULL CHECK (send_shortcut IN ('ctrlEnter','enter'))
        );",
    )?;
    // NULL keeps the default (on) for accounts that never changed it.
    if conn
        .prepare("SELECT require_safety_code FROM relay_account_preferences LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_account_preferences ADD COLUMN require_safety_code INTEGER",
            [],
        )?;
    }
    // NULL means the account never chose: browsers keep their own setting until one does.
    if conn
        .prepare("SELECT show_reasoning_summaries FROM relay_account_preferences LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_account_preferences ADD COLUMN show_reasoning_summaries INTEGER",
            [],
        )?;
    }
    // JSON list of pinned automations; NULL is none.
    if conn
        .prepare("SELECT pinned_schedules FROM relay_account_preferences LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_account_preferences ADD COLUMN pinned_schedules TEXT",
            [],
        )?;
    }
    Ok(())
}

/// At most this many pinned automations per account.
const MAX_PINNED_SCHEDULES: usize = 200;

/// One pinned automation in the account Schedules view. An automation id is
/// unique only on its device.
#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PinnedSchedule {
    device_id: String,
    automation_id: String,
}

/// Trim, check and de-duplicate a full replacement list, keeping its order.
fn pinned_list(list: Vec<PinnedSchedule>) -> Option<Vec<PinnedSchedule>> {
    let valid = |s: &str| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control);
    let mut out: Vec<PinnedSchedule> = Vec::new();
    for pin in list {
        if !valid(&pin.device_id) || !valid(&pin.automation_id) {
            return None;
        }
        if !out.contains(&pin) {
            out.push(pin);
        }
    }
    (out.len() <= MAX_PINNED_SCHEDULES).then_some(out)
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new().route("/relay/account/preferences", get(load).patch(save))
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum SendShortcut {
    #[default]
    CtrlEnter,
    Enter,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Preferences {
    send_shortcut: SendShortcut,
    /// New shares wait until the owner confirms the recipient's safety code
    /// (docs/account-key-trust.md#safety-code-check).
    require_safety_code: bool,
    /// Whether conversations show the agents' thinking summaries; null until
    /// the account chooses, so a browser's earlier local choice can be adopted.
    show_reasoning_summaries: Option<bool>,
    /// Automations pinned to the top of the Schedules view, in pin order
    /// (docs/unified-hooks.md#schedules-view).
    pinned_schedules: Vec<PinnedSchedule>,
}

/// A change names only the preferences it sets; the others stay.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PreferencesChange {
    send_shortcut: Option<SendShortcut>,
    require_safety_code: Option<bool>,
    show_reasoning_summaries: Option<bool>,
    /// Replaces the whole list.
    pinned_schedules: Option<Vec<PinnedSchedule>>,
}

/// Whether the owner's new shares wait for the safety-code check (default on).
pub(super) fn require_safety_code(conn: &Connection, user_id: &str) -> bool {
    conn.query_row(
        "SELECT require_safety_code FROM relay_account_preferences WHERE user_id=?1",
        [user_id],
        |row| row.get::<_, Option<i64>>(0),
    )
    .optional()
    .ok()
    .flatten()
    .flatten()
    .is_none_or(|value| value != 0)
}

fn snapshot(conn: &Connection, user_id: &str) -> Result<Preferences> {
    let shortcut: Option<String> = conn
        .query_row(
            "SELECT send_shortcut FROM relay_account_preferences WHERE user_id=?1",
            [user_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(Preferences {
        send_shortcut: if shortcut.as_deref() == Some("enter") {
            SendShortcut::Enter
        } else {
            SendShortcut::CtrlEnter
        },
        require_safety_code: require_safety_code(conn, user_id),
        show_reasoning_summaries: conn
            .query_row(
                "SELECT show_reasoning_summaries FROM relay_account_preferences WHERE user_id=?1",
                [user_id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten()
            .map(|value| value != 0),
        pinned_schedules: conn
            .query_row(
                "SELECT pinned_schedules FROM relay_account_preferences WHERE user_id=?1",
                [user_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default(),
    })
}

fn response(preferences: Preferences) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(preferences)).into_response()
}

async fn load(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    match snapshot(&conn, &user.id) {
        Ok(preferences) => response(preferences),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn save(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(change): Json<PreferencesChange>,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let shortcut = change.send_shortcut.map(|shortcut| match shortcut {
        SendShortcut::CtrlEnter => "ctrlEnter",
        SendShortcut::Enter => "enter",
    });
    let pinned = match change.pinned_schedules.map(pinned_list) {
        Some(None) => return StatusCode::UNPROCESSABLE_ENTITY.into_response(),
        Some(Some(list)) => Some(serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())),
        None => None,
    };
    let saved = conn.execute(
        "INSERT INTO relay_account_preferences(user_id,send_shortcut,require_safety_code,show_reasoning_summaries,pinned_schedules)
         VALUES (?1,COALESCE(?2,'ctrlEnter'),?3,?4,?5)
         ON CONFLICT(user_id) DO UPDATE SET
           send_shortcut=COALESCE(?2,send_shortcut),
           require_safety_code=COALESCE(?3,require_safety_code),
           show_reasoning_summaries=COALESCE(?4,show_reasoning_summaries),
           pinned_schedules=COALESCE(?5,pinned_schedules)",
        params![
            user.id,
            shortcut,
            change.require_safety_code,
            change.show_reasoning_summaries,
            pinned
        ],
    );
    if saved.is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    match snapshot(&conn, &user.id) {
        Ok(preferences) => response(preferences),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shortcuts_follow_the_account_across_sessions_and_persist() {
        let (state, data_dir) = crate::tests::test_app_state("account-preferences");
        let (owner, owner_other_browser, stranger) = {
            let conn = state.store.conn.lock().await;
            conn.execute_batch(
                "INSERT INTO relay_users VALUES
                ('owner','o@test','owner','user',1,NULL,'now','salt','hash'),
                ('stranger','s@test','stranger','user',1,NULL,'now','salt','hash');",
            )
            .unwrap();
            (
                create_session(&conn, &state.store.session_secret, "owner").unwrap(),
                create_session(&conn, &state.store.session_secret, "owner").unwrap(),
                create_session(&conn, &state.store.session_secret, "stranger").unwrap(),
            )
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/relay/account/preferences",
            listener.local_addr().unwrap()
        );
        let app = routes().with_state(state.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            client
                .patch(&url)
                .json(&json!({"sendShortcut":"enter","requireSafetyCode":true}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        for body in [
            json!({"sendShortcut":"invalid"}),
            json!({"sendShortcut":"enter","userId":"stranger"}),
        ] {
            assert_eq!(
                client
                    .patch(&url)
                    .bearer_auth(&owner)
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNPROCESSABLE_ENTITY
            );
        }
        let saved = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"sendShortcut":"enter","requireSafetyCode":true}))
            .send()
            .await
            .unwrap();
        assert_eq!(saved.status(), StatusCode::OK);
        assert_eq!(
            saved.json::<Value>().await.unwrap(),
            json!({"sendShortcut":"enter","requireSafetyCode":true,"showReasoningSummaries":null,"pinnedSchedules":[]})
        );
        // A later change names one preference; the others stay.
        let shown = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"showReasoningSummaries":true,"pinnedSchedules":[]}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            shown.json::<Value>().await.unwrap(),
            json!({"sendShortcut":"enter","requireSafetyCode":true,"showReasoningSummaries":true,"pinnedSchedules":[]})
        );
        let other_session = client
            .get(&url)
            .bearer_auth(&owner_other_browser)
            .send()
            .await
            .unwrap();
        assert_eq!(other_session.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            other_session.json::<Value>().await.unwrap(),
            json!({"sendShortcut":"enter","requireSafetyCode":true,"showReasoningSummaries":true,"pinnedSchedules":[]})
        );
        assert_eq!(
            client
                .get(&url)
                .bearer_auth(&stranger)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap(),
            json!({"sendShortcut":"ctrlEnter","requireSafetyCode":true,"showReasoningSummaries":null,"pinnedSchedules":[]})
        );
        // Pins follow the account; a change replaces the list, keeps order and drops repeats.
        let pins = json!([
            {"deviceId":"mac","automationId":"a2"},
            {"deviceId":"pc","automationId":"a1"},
            {"deviceId":"mac","automationId":"a2"}
        ]);
        let pinned = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"pinnedSchedules":pins}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(
            pinned["pinnedSchedules"],
            json!([{"deviceId":"mac","automationId":"a2"},{"deviceId":"pc","automationId":"a1"}])
        );
        assert_eq!(pinned["sendShortcut"], "enter");
        let seen = client
            .get(&url)
            .bearer_auth(&owner_other_browser)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(seen["pinnedSchedules"], pinned["pinnedSchedules"]);
        let too_many: Vec<Value> = (0..=MAX_PINNED_SCHEDULES)
            .map(|n| json!({"deviceId":"mac","automationId":format!("a{n}")}))
            .collect();
        for body in [
            json!({"pinnedSchedules":[{"deviceId":"","automationId":"a"}]}),
            json!({"pinnedSchedules":[{"deviceId":"mac"}]}),
            json!({"pinnedSchedules":[{"deviceId":"mac","automationId":"a","extra":1}]}),
            json!({"pinnedSchedules":too_many}),
        ] {
            assert_eq!(
                client
                    .patch(&url)
                    .bearer_auth(&owner)
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNPROCESSABLE_ENTITY,
                "{body}"
            );
        }
        let cleared = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"pinnedSchedules":[]}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(cleared["pinnedSchedules"], json!([]));
        server.abort();
        let _ = server.await;
        drop(state);
        let reopened =
            RelayStore::open(data_dir.join("relay-store.sqlite"), "test-secret".into()).unwrap();
        let conn = reopened.conn.lock().await;
        assert_eq!(
            serde_json::to_value(snapshot(&conn, "owner").unwrap()).unwrap(),
            json!({"sendShortcut":"enter","requireSafetyCode":true,"showReasoningSummaries":true,"pinnedSchedules":[]})
        );
        conn.execute("DELETE FROM relay_users WHERE id='owner'", [])
            .unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM relay_account_preferences",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        drop(conn);
        drop(reopened);
        std::fs::remove_dir_all(data_dir).unwrap();
    }
}
