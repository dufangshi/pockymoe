mod account;
#[cfg(test)]
mod account_tests;
mod admin;
mod apns;
mod auth_api;
mod auth_factors;
mod authz;
mod device_clock;
mod device_tokens;
mod heartbeat;
mod host;
mod metrics;
mod mobile_auth;
mod model_pricing;
mod notification_scope;
mod notifications;
mod oauth;
#[cfg(test)]
mod oauth_invite_tests;
mod org_access;
mod org_devices;
mod orgs;
mod peer;
mod preferences;
mod presence;
mod preview;
mod project_peer;
mod public_links;
mod registration_link;
mod route_acl;
mod sandbox_offers;
mod sandboxes;
mod security;
mod session_renewal;
mod share_activity;
mod share_input;
mod share_presence;
mod share_verification;
mod site_inbox;
mod socket_queue;
mod store;
mod thread_groups;
#[cfg(test)]
mod trust_tests;
mod upstream_catalog;
#[cfg(test)]
mod web_origin_tests;
mod workbench;
use admin::*;
use route_acl::*;
use store::*;
pub use store::{
    inspect_relay_migration, migrate_relay_data_dir, migrate_relay_data_dir_with_options,
    RelayMigrationOptions, RelayMigrationReport,
};

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use axum::body::{to_bytes, Body, Bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::http::{header, HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{any, delete, get, patch, post};
use axum::serve::ListenerExt;
use axum::{Json, Router};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use hmac::{Hmac, Mac};
use pockymoe_protocol::{now_rfc3339, ApiError};
use rand::{rngs::OsRng, RngCore};
use rusqlite::backup::Backup;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use scrypt::{scrypt, Params as ScryptParams};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use oauth::{ExternalIdentity, OAuthConfig, OAuthProvider};

struct DeviceSocket {
    tx: Arc<socket_queue::Sender>,
    connection_id: Uuid,
    connected_at: String,
    /// When the relay last received a frame of any kind on this connection
    /// (refreshed at most every few seconds; `heartbeat::LIVENESS_REFRESH`).
    last_seen_at: String,
    /// How far the device's clock is ahead of the relay's (negative: behind),
    /// when more than a minute (`device_clock`).
    clock_skew_ms: Option<i64>,
}

struct PendingDeviceRequest {
    device_id: String,
    connection_id: Uuid,
    peer_device_id: Option<String>,
    tx: tokio::sync::oneshot::Sender<Value>,
}

struct ClientSocket {
    tx: Arc<socket_queue::Sender>,
    device_id: String,
    supervisor_connection_id: Uuid,
    user_id: String,
    thread_id: Option<String>,
    attached_shell_id: Option<String>,
    session_token: String,
}

struct AppState {
    store: RelayStore,
    sockets: RwLock<HashMap<String, DeviceSocket>>,
    clients: RwLock<HashMap<String, ClientSocket>>,
    pending: StdMutex<HashMap<String, PendingDeviceRequest>>,
    web_dist: Option<PathBuf>,
    legacy_supervisor_token: Option<String>,
    oauth: OAuthConfig,
    oauth_client: reqwest::Client,
    admission: security::Admission,
    trusted_proxies: security::TrustedProxies,
    preview: preview::Hub,
    admin: admin::AdminState,
    metrics: metrics::Metrics,
    presence: presence::Presence,
}

pub async fn serve() -> Result<()> {
    let data_dir =
        std::env::var("POCKYMOE_RELAY_DATA_DIR").unwrap_or_else(|_| ".local/relay-server".into());
    let admin_username = std::env::var("POCKYMOE_ADMIN_USERNAME")
        .map_err(|_| anyhow::anyhow!("POCKYMOE_ADMIN_USERNAME is required"))?;
    let admin_username = normalize_username(&admin_username);
    let admin_password = std::env::var("POCKYMOE_ADMIN_PASSWORD")
        .map_err(|_| anyhow::anyhow!("POCKYMOE_ADMIN_PASSWORD is required"))?;
    let admin_email = std::env::var("POCKYMOE_ADMIN_EMAIL")
        .unwrap_or_else(|_| format!("{admin_username}@relay.local"))
        .trim()
        .to_ascii_lowercase();
    if admin_username.len() < 3 {
        bail!("POCKYMOE_ADMIN_USERNAME must contain at least 3 supported characters");
    }
    if admin_password.len() < 8 || (admin_username == "admin" && admin_password == "admin") {
        bail!("POCKYMOE_ADMIN_PASSWORD must be at least 8 characters and cannot use the default admin credential");
    }
    if !admin_email.contains('@') {
        bail!("POCKYMOE_ADMIN_EMAIL must be a valid email address");
    }
    let session_secret = security::session_secret(FsPath::new(&data_dir))?;
    let auto_migrate = std::env::var("POCKYMOE_RELAY_AUTO_MIGRATE")
        .ok()
        .is_some_and(|value| matches!(value.to_ascii_lowercase().as_str(), "1" | "true"));
    let store = RelayStore::open_data_dir(FsPath::new(&data_dir), session_secret, auto_migrate)?;
    {
        let conn = store.conn.lock().await;
        let exists: Option<String> = conn
            .query_row(
                "SELECT id FROM relay_users WHERE username=?1",
                params![admin_username],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            let (password_salt, password_hash) = hash_password(&admin_password)?;
            conn.execute(
                "INSERT INTO relay_users
                 (id,email,username,password_hash,password_salt,role,enabled,last_seen_at,created_at)
                 VALUES (?1,?2,?3,?4,?5,'admin',1,NULL,?6)",
                params![
                    Uuid::new_v4().to_string(),
                    admin_email,
                    admin_username,
                    password_hash,
                    password_salt,
                    now_rfc3339()
                ],
            )?;
        }
    }
    let web_dist = std::env::var("POCKYMOE_RELAY_WEB_DIST_DIR")
        .ok()
        .map(PathBuf::from);
    let legacy_supervisor_token = std::env::var("POCKYMOE_RELAY_SUPERVISOR_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let registration_password = std::env::var("POCKYMOE_RELAY_REGISTRATION_PASSWORD")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let registration_enabled = std::env::var("POCKYMOE_RELAY_REGISTRATION_ENABLED")
        .ok()
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(true);
    {
        let conn = store.conn.lock().await;
        conn.execute(
            "INSERT OR IGNORE INTO relay_settings(key,value) VALUES ('registrationEnabled',?1)",
            params![if registration_enabled {
                "true"
            } else {
                "false"
            }],
        )?;
        if let Some(password) = registration_password.as_ref() {
            seed_registration_password(&conn, password)?;
        }
    }
    let oauth = OAuthConfig::from_env()?;
    {
        let conn = store.conn.lock().await;
        for (key, available) in [
            (
                "googleAuthEnabled",
                oauth.initially_enabled(OAuthProvider::Google),
            ),
            (
                "githubAuthEnabled",
                oauth.initially_enabled(OAuthProvider::Github),
            ),
        ] {
            conn.execute(
                "INSERT OR IGNORE INTO relay_settings(key,value) VALUES (?1,?2)",
                params![key, if available { "true" } else { "false" }],
            )?;
        }
        conn.execute(
            "INSERT OR IGNORE INTO relay_settings(key,value) VALUES ('emailVerificationEnabled','false')",
            [],
        )?;
    }
    let state = Arc::new(AppState {
        store,
        sockets: RwLock::new(HashMap::new()),
        clients: RwLock::new(HashMap::new()),
        pending: StdMutex::new(HashMap::new()),
        web_dist,
        legacy_supervisor_token,
        oauth,
        oauth_client: reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()?,
        admission: security::Admission::default(),
        trusted_proxies: security::TrustedProxies::from_env()?,
        preview: preview::Hub::from_env()?,
        admin: admin::AdminState::default(),
        metrics: metrics::Metrics::default(),
        presence: presence::Presence::default(),
    });
    notifications::start(&state)?;
    metrics::start(&state)?;
    model_pricing::start(&state);
    let app = Router::new()
        .merge(mobile_auth::routes())
        .merge(auth_api::routes())
        .merge(notifications::routes())
        .merge(notification_scope::routes())
        .merge(workbench::routes())
        .merge(preferences::routes())
        .merge(model_pricing::routes())
        .merge(preview::routes())
        .merge(admin::routes())
        .route("/healthz", get(healthz))
        .route("/relay/auth/register", post(register))
        .route("/relay/auth/login", post(login))
        .route("/relay/auth/logout", post(logout))
        .route("/relay/auth/session", get(session))
        .route("/relay/auth/session/renew", post(session_renewal::renew))
        .route(
            "/relay/auth/oauth/{provider}/start",
            get(oauth_start).post(oauth_start_with_invite),
        )
        .route("/relay/auth/oauth/{provider}/callback", get(oauth_callback))
        .route("/relay/account", patch(update_account))
        .route("/relay/account/password", patch(update_account_password))
        .route("/relay/portal", get(portal))
        .route("/relay/access", get(relay_access))
        .route("/relay/devices", get(list_devices).post(create_device))
        .route(
            "/relay/devices/{device_id}",
            patch(rename_device).delete(delete_device),
        )
        .route(
            "/relay/thread-links",
            get(public_links::list).post(public_links::create),
        )
        .route(
            "/relay/public-links/{id}",
            get(public_links::read).delete(public_links::revoke),
        )
        .route(
            "/relay/public-links/{id}/images",
            axum::routing::put(public_links::replace_images),
        )
        .route(
            "/relay/public-links/{id}/images/{revision}",
            get(public_links::read_images),
        )
        .route("/relay/shares", get(list_shares).post(create_share))
        .route(
            "/relay/shares/{share_id}",
            patch(update_share).delete(revoke_share),
        )
        .route("/relay/shares/{share_id}/leave", post(leave_share))
        .route("/relay/grants", get(list_grants).post(create_grant))
        .route(
            "/relay/grants/{grant_id}",
            patch(update_grant).delete(revoke_grant),
        )
        .route("/relay/grants/{grant_id}/leave", post(leave_grant))
        .merge(share_verification::routes())
        .merge(site_inbox::routes())
        .merge(orgs::routes())
        .merge(org_access::routes())
        .merge(org_devices::routes())
        .merge(project_peer::routes())
        .merge(sandboxes::routes())
        .merge(sandbox_offers::routes())
        .route("/relay/devices/{device_id}/api/{*rest}", any(device_api))
        .route("/relay/api/{*rest}", any(relay_api_compat))
        .route("/relay/devices/{device_id}/healthz", get(device_healthz))
        .route("/relay/devices/{device_id}/presence", get(device_presence))
        .route("/supervisor/tunnel", get(supervisor_tunnel))
        .route("/relay/devices/{device_id}/ws", get(client_ws))
        .route("/relay/ws", get(client_ws_compat))
        .fallback(spa_fallback)
        .layer(DefaultBodyLimit::max(32 * 1024 * 1024))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            security::browser_security,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            preview::middleware,
        ))
        .with_state(state);
    let host = std::env::var("POCKYMOE_RELAY_HOST")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("HOST")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "0.0.0.0".into());
    let port: u16 = std::env::var("POCKYMOE_RELAY_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .or_else(|| std::env::var("PORT").ok().and_then(|v| v.parse().ok()))
        .unwrap_or(8788);
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    tracing::info!("relay listening on {addr}");
    // Preview HTTP keepalive and WebSocket traffic send small interactive
    // writes in both directions. Disable Nagle on the accepted side too.
    let listener = tokio::net::TcpListener::bind(addr).await?.tap_io(|socket| {
        if let Err(error) = socket.set_nodelay(true) {
            tracing::warn!(%error, "could not disable Nagle on relay connection");
        }
    });
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

fn legacy_sha256(password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(password.as_bytes());
    hex::encode(hasher.finalize())
}

fn normalize_username(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|value| value.is_ascii_alphanumeric() || matches!(value, '_' | '-'))
        .collect()
}

// Anonymous credential work must not serialize database access or grow the
// blocking pool without bound. Waiting requests hold no database connection.
static ANONYMOUS_PASSWORD_WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
static LOGIN_PASSWORD_WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
static DUMMY_PASSWORD_WORK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
fn credential_work_pool<'a>(
    known: bool,
    real: &'a tokio::sync::Semaphore,
) -> &'a tokio::sync::Semaphore {
    // Enumeration-resistant dummy work has independent capacity, so fabricated
    // identities cannot exhaust the slots needed by real account logins.
    if known {
        real
    } else {
        &DUMMY_PASSWORD_WORK
    }
}

fn hash_password(password: &str) -> Result<(String, String)> {
    let mut salt = [0_u8; 16];
    OsRng.fill_bytes(&mut salt);
    let salt = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(salt);
    Ok((salt.clone(), node_scrypt_hash(password, &salt)?))
}

#[cfg(test)]
struct PasswordLockProbe {
    secret: String,
    connection: std::sync::Weak<StoreLock>,
    result: tokio::sync::oneshot::Sender<bool>,
    resume: Option<std::sync::mpsc::Receiver<()>>,
}
#[cfg(test)]
static PASSWORD_LOCK_PROBES: std::sync::Mutex<Vec<PasswordLockProbe>> =
    std::sync::Mutex::new(Vec::new());

fn node_scrypt_hash(password: &str, salt: &str) -> Result<String> {
    #[cfg(test)]
    {
        let probe = {
            let mut probes = PASSWORD_LOCK_PROBES.lock().unwrap();
            probes
                .iter()
                .position(|p| p.secret == password)
                .map(|i| probes.remove(i))
        };
        if let Some(probe) = probe {
            let unlocked = probe
                .connection
                .upgrade()
                .is_some_and(|conn| conn.try_lock().is_ok());
            let _ = probe.result.send(unlocked);
            if let Some(resume) = probe.resume {
                let _ = resume.recv();
            }
        }
    }
    let params = ScryptParams::new(14, 8, 1, 32)?;
    let mut output = [0_u8; 32];
    scrypt(password.as_bytes(), salt.as_bytes(), &params, &mut output)?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(output))
}

fn verify_password(password: &str, salt: &str, expected: &str) -> bool {
    let actual = if salt == LEGACY_SHA256_SALT {
        legacy_sha256(password)
    } else {
        match node_scrypt_hash(password, salt) {
            Ok(hash) => hash,
            Err(_) => return false,
        }
    };
    actual.as_bytes().ct_eq(expected.as_bytes()).into()
}

fn hash_device_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionPayload {
    user_id: String,
    expires_at: u64,
    nonce: String,
}

fn create_session(conn: &Connection, session_secret: &str, user_id: &str) -> Result<String> {
    issue_session(conn, session_secret, user_id, None).map(|(token, _)| token)
}

fn issue_session(
    conn: &Connection,
    session_secret: &str,
    user_id: &str,
    trusted_since: Option<i64>,
) -> Result<(String, i64)> {
    let mut nonce = [0_u8; 16];
    OsRng.fill_bytes(&mut nonce);
    let now = auth_factors::now();
    let limit = trusted_since.map_or(now + session_renewal::lifetime(false), |start| {
        start + session_renewal::MAX_LIFETIME
    });
    let lifetime = session_renewal::lifetime(trusted_since.is_some()).min(limit - now);
    let payload = SessionPayload {
        user_id: user_id.to_string(),
        expires_at: limit as u64,
        nonce: base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nonce),
    };
    let payload =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload)?);
    let mut mac = Hmac::<Sha256>::new_from_slice(session_secret.as_bytes())?;
    mac.update(payload.as_bytes());
    let signature =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    let token = format!("{payload}.{signature}");
    conn.execute(
        "DELETE FROM relay_auth_sessions WHERE expires_at<=?1",
        params![now],
    )?;
    conn.execute("INSERT INTO relay_auth_sessions(token_hash,user_id,created_at,expires_at) VALUES (?1,?2,?3,?4)",
        params![security::token_hash(&token), user_id, now, now + lifetime])?;
    Ok((token, lifetime))
}

fn verify_session(session_secret: &str, token: &str) -> Option<SessionPayload> {
    let mut parts = token.split('.');
    let payload = parts.next()?;
    let signature = parts.next()?;
    if parts.next().is_some() || payload.is_empty() || signature.is_empty() {
        return None;
    }
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(signature)
        .ok()?;
    let mut mac = Hmac::<Sha256>::new_from_slice(session_secret.as_bytes()).ok()?;
    mac.update(payload.as_bytes());
    mac.verify_slice(&signature).ok()?;
    let payload_bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let payload: SessionPayload = serde_json::from_slice(&payload_bytes).ok()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    (payload.expires_at > now && !payload.user_id.is_empty() && !payload.nonce.is_empty())
        .then_some(payload)
}

#[derive(Deserialize, Default)]
struct TokenQuery {
    token: Option<String>,
    #[serde(rename = "deviceToken")]
    device_token: Option<String>,
    #[serde(rename = "relaySession")]
    relay_session: Option<String>,
}

impl TokenQuery {
    fn session_token(&self) -> Option<String> {
        self.relay_session
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| self.token.clone().filter(|value| !value.is_empty()))
    }

    fn device_token(&self) -> Option<String> {
        self.device_token
            .clone()
            .filter(|value| !value.is_empty())
            .or_else(|| self.token.clone().filter(|value| !value.is_empty()))
    }
}

#[derive(Clone)]
struct UserRow {
    id: String,
    email: String,
    username: String,
    role: String,
    enabled: i64,
    created_at: String,
    avatar_url: Option<String>,
}

fn user_json(user: &UserRow) -> Value {
    json!({
        "id": user.id,
        "email": user.email,
        "username": user.username,
        "role": user.role,
        "enabled": user.enabled == 1,
        "createdAt": user.created_at,
        "avatarUrl": user.avatar_url
    })
}

fn relay_setting(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM relay_settings WHERE key=?1",
        params![key],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|value: &String| key != "registrationPassword" || !value.is_empty())
}

fn seed_registration_password(conn: &Connection, password: &str) -> rusqlite::Result<()> {
    // An empty stored value is an explicit opt-out which persists across restarts.
    conn.execute(
        "INSERT OR IGNORE INTO relay_settings(key,value) VALUES ('registrationPassword',?1)",
        [password],
    )?;
    Ok(())
}

#[test]
fn registration_password_remains_disabled_after_environment_seed() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE relay_settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);")
        .unwrap();
    seed_registration_password(&conn, "invite-from-env").unwrap();
    assert!(relay_setting(&conn, "registrationPassword").is_some());
    set_relay_setting(&conn, "registrationPassword", "").unwrap();
    seed_registration_password(&conn, "updated-env").unwrap();
    assert_eq!(relay_setting(&conn, "registrationPassword"), None);
}

fn registration_settings(conn: &Connection, oauth: &OAuthConfig) -> Value {
    let enabled = relay_setting(conn, "registrationEnabled").as_deref() != Some("false");
    let registration_password_configured = relay_setting(conn, "registrationPassword").is_some();
    json!({
        "enabled": enabled,
        "registrationPassword": Value::Null,
        "registrationPasswordConfigured": registration_password_configured,
        "approvalRequired": relay_setting(conn, "registrationApprovalRequired").as_deref() == Some("true"),
        "googleAuthEnabled": relay_setting(conn, "googleAuthEnabled").as_deref() == Some("true"),
        "githubAuthEnabled": relay_setting(conn, "githubAuthEnabled").as_deref() == Some("true"),
        "emailVerificationEnabled": relay_setting(conn, "emailVerificationEnabled").as_deref() == Some("true"),
        "googleAuthAvailable": oauth.available(OAuthProvider::Google),
        "githubAuthAvailable": oauth.available(OAuthProvider::Github),
        "emailVerificationAvailable": false
    })
}

fn session_json(conn: &Connection, user: Option<&UserRow>, oauth: &OAuthConfig) -> Value {
    let settings = registration_settings(conn, oauth);
    json!({
        "authenticated": user.is_some(),
        "account": {"mode":"legacy","setupRequired":false,"recovery":false,"hasVault":false,"accountKeyId":null},
        "user": user.map(user_json),
        "registrationEnabled": settings.get("enabled").cloned().unwrap_or(Value::Bool(true)),
        "registrationSettings": settings
    })
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        let value = value.trim();
        if let Some(token) = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
        {
            let token = token.trim();
            if !token.is_empty() {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn relay_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .and_then(|cookies| {
            cookies.split(';').find_map(|cookie| {
                let (name, value) = cookie.trim().split_once('=')?;
                (name == "remote_codex_relay_session" && !value.is_empty())
                    .then(|| value.to_string())
            })
        })
}

fn extract_session_token(headers: &HeaderMap, query: &TokenQuery) -> Option<String> {
    if let Some(token) = headers.get("x-pockymoe-resolved-session") {
        return token
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    bearer_token(headers)
        .or_else(|| query.session_token())
        .or_else(|| {
            if headers
                .get("x-remote-codex-auth-realm")
                .is_some_and(|v| v == "admin")
            {
                security::cookie(headers, "remote_codex_relay_admin_session")
            } else {
                relay_cookie(headers)
            }
        })
}

fn load_user_by_id(conn: &Connection, user_id: &str) -> Option<UserRow> {
    query_user_by_id(conn, user_id).ok().flatten()
}

fn query_user_by_id(conn: &Connection, user_id: &str) -> rusqlite::Result<Option<UserRow>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, email, username, role, enabled, created_at, (SELECT avatar_data_url FROM relay_user_profiles WHERE user_id=relay_users.id) FROM relay_users WHERE id=?1",
    )?;
    stmt.query_row(params![user_id], |row| {
        Ok(UserRow {
            id: row.get(0)?,
            email: row.get(1)?,
            username: row.get(2)?,
            role: row.get(3)?,
            enabled: row.get(4)?,
            created_at: row.get(5)?,
            avatar_url: row.get(6)?,
        })
    })
    .optional()
}

fn load_user_by_session(conn: &Connection, session_secret: &str, token: &str) -> Option<UserRow> {
    let payload = verify_session(session_secret, token)?;
    authz::note_change_at(i64::try_from(payload.expires_at).unwrap_or(i64::MAX));
    let expires: Option<i64> = conn
        .prepare_cached(
            "SELECT expires_at FROM relay_auth_sessions WHERE token_hash=?1 AND user_id=?2 AND expires_at>?3",
        )
        .and_then(|mut stmt| {
            stmt.query_row(
                params![
                    security::token_hash(token),
                    payload.user_id,
                    chrono::Utc::now().timestamp_millis()
                ],
                |row| row.get(0),
            )
            .optional()
        })
        .ok()?;
    authz::note_change_at(expires?);
    load_user_by_id(conn, &payload.user_id).filter(|user| user.enabled == 1)
}

fn authenticated_user(
    conn: &Connection,
    session_secret: &str,
    headers: &HeaderMap,
    query: &TokenQuery,
) -> Option<UserRow> {
    let user = extract_session_token(headers, query)
        .and_then(|token| load_user_by_session(conn, session_secret, &token))
        .filter(|user| user.role != "admin");
    if let Some(user) = user.as_ref() {
        metrics::note_user_activity(conn, &user.id);
    }
    user
}

/// [`authenticated_user`] without the store lock: the session comes from the
/// access cache (or the read pool), and the writer is taken only when the
/// account's activity note is due. Never call it while holding the writer.
async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    query: &TokenQuery,
) -> Option<UserRow> {
    let token = extract_session_token(headers, query)?;
    let user = state
        .store
        .session(&token)
        .await
        .map(|session| session.user)
        .filter(|user| user.role != "admin")?;
    metrics::note_activity(&state.store, &user.id).await;
    Some(user)
}

fn authenticated_admin_user(
    conn: &Connection,
    session_secret: &str,
    headers: &HeaderMap,
    _query: &TokenQuery,
) -> Option<UserRow> {
    let credential = if headers.contains_key("x-pockymoe-resolved-session") {
        extract_session_token(headers, &TokenQuery::default())
    } else {
        bearer_token(headers)
            .or_else(|| security::cookie(headers, "remote_codex_relay_admin_session"))
    };
    let user = credential
        .and_then(|token| load_user_by_session(conn, session_secret, &token))
        .filter(|user| user.role == "admin");
    if let Some(user) = user.as_ref() {
        metrics::note_user_activity(conn, &user.id);
    }
    user
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "code": "unauthorized", "message": "login required" })),
    )
        .into_response()
}

fn with_session_cookie(response: Response, token: &str) -> Response {
    session_cookie(response, token, session_renewal::lifetime(false) / 1000)
}

fn session_cookie(mut response: Response, token: &str, seconds: i64) -> Response {
    let value = format!(
        "remote_codex_relay_session={token}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={}",
        seconds
    );
    if let Ok(value) = value.parse() {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

fn with_cleared_session_cookie(mut response: Response) -> Response {
    if let Ok(value) =
        "remote_codex_relay_session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0".parse()
    {
        response.headers_mut().insert(header::SET_COOKIE, value);
    }
    response
}

fn preview_token(token: &str) -> String {
    if token.len() <= 11 {
        return token.to_string();
    }
    format!(
        "{}...{}",
        &token[..7.min(token.len())],
        &token[token.len().saturating_sub(4)..]
    )
}

struct DeviceJsonInput<'a> {
    id: &'a str,
    owner_user_id: &'a str,
    name: &'a str,
    created_at: &'a str,
    token: Option<&'a str>,
    token_preview: Option<&'a str>,
    shared_control: bool,
}

fn device_json(input: DeviceJsonInput<'_>) -> Value {
    json!({
        "id": input.id,
        "ownerUserId": input.owner_user_id,
        "name": input.name,
        "token": input.token,
        "tokenPreview": input.token_preview
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| input.token.map(preview_token))
            .unwrap_or_else(|| "••••".into()),
        "connected": false,
        "connectedAt": null,
        "lastSeenAt": null,
        "clockSkewMs": null,
        "createdAt": input.created_at,
        "sharedControl": input.shared_control
    })
}

async fn healthz(State(state): State<Arc<AppState>>) -> Json<Value> {
    let sockets = state.sockets.read().await;
    let connected = sockets.len();
    let primary = sockets.values().next();
    Json(json!({
        "status": "ok",
        "timestamp": now_rfc3339(),
        "connectedSupervisors": connected,
        "supervisorConnected": connected > 0,
        "supervisorConnectedAt": primary.map(|socket| socket.connected_at.as_str()),
        "lastSupervisorSeenAt": primary.map(|socket| socket.last_seen_at.as_str()),
        "supervisorCount": connected
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterInput {
    user_id: String,
    email: String,
    username: String,
    auth_key: String,
    recovery_auth_key: String,
    vault: Value,
    registration_password: Option<String>,
    registration_link: Option<String>,
}

async fn register(State(state): State<Arc<AppState>>, Json(body): Json<RegisterInput>) -> Response {
    let username = normalize_username(&body.username);
    let email = body.email.trim().to_ascii_lowercase();
    let id = body.user_id.clone();
    if !account::canonical_user_id(&id)
        || body.vault["userId"].as_str() != Some(&id)
        || username.len() < 3
        || username.len() > 80
        || email.len() > 320
        || !email.contains('@')
        || !account::valid_key(&body.auth_key)
        || !account::valid_key(&body.recovery_auth_key)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new("bad_request", "Invalid registration fields")),
        )
            .into_response();
    }
    if let Err(error) = account::validate_vault(&body.vault, &id) {
        return error.into_response();
    }
    if body.vault["revision"] != 1 {
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "vault_conflict",
                "First vault revision must be 1",
            )),
        )
            .into_response();
    }
    let link_hash = body.registration_link.as_deref().map(security::token_hash);
    if let Some(hash) = &link_hash {
        let conn = state.store.conn.lock().await;
        match registration_link::available(&conn, hash) {
            Ok(true) => {}
            Ok(false) => return registration_link::invalid(),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
    let Ok(password_work) = ANONYMOUS_PASSWORD_WORK.acquire().await else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let auth_key = body.auth_key.clone();
    let recovery_key = body.recovery_auth_key.clone();
    let hashes = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok((hash_password(&auth_key)?, hash_password(&recovery_key)?))
    })
    .await;
    drop(password_work);
    let Ok(Ok(((salt, hash), (recovery_salt, recovery_hash)))) = hashes else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let conn = state.store.conn.lock().await;
    if link_hash.is_none()
        && relay_setting(&conn, "registrationEnabled").as_deref() == Some("false")
    {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                "forbidden",
                "Registration is currently disabled",
            )),
        )
            .into_response();
    }
    if let Some(expected) =
        relay_setting(&conn, "registrationPassword").filter(|_| link_hash.is_none())
    {
        if body.registration_password.as_deref().unwrap_or_default() != expected {
            return (
                StatusCode::FORBIDDEN,
                Json(ApiError::new("forbidden", "Invalid registration password")),
            )
                .into_response();
        }
    }
    let id_taken = conn.query_row("SELECT EXISTS(SELECT 1 FROM relay_users WHERE id=?1 UNION ALL SELECT 1 FROM relay_pending_registrations WHERE id=?1 UNION ALL SELECT 1 FROM relay_pending_account_vaults WHERE user_id=?1)",[&id],|r|r.get::<_,bool>(0));
    match id_taken {
        Ok(true) => {
            return (
                StatusCode::CONFLICT,
                Json(ApiError::new("user_id_taken", "User id already exists")),
            )
                .into_response()
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Ok(false) => {}
    }
    let Ok(tx) = conn.unchecked_transaction() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Some(hash) = &link_hash {
        match registration_link::consume(&tx, hash, &username) {
            Ok(true) => {}
            Ok(false) => return registration_link::invalid(),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    }
    if link_hash.is_none()
        && relay_setting(&tx, "registrationApprovalRequired").as_deref() == Some("true")
    {
        let result = (|| -> Result<Value> {
            let request = insert_pending_registration(
                &tx,
                &email,
                &username,
                &salt,
                &hash,
                "password",
                None,
                Some(&id),
            )?;
            let request_id = request["id"]
                .as_str()
                .context("Pending request missing id")?;
            if request_id != id {
                anyhow::bail!("Pending request identity mismatch");
            }
            // Only a request created by this registration may receive its vault.
            tx.execute("INSERT INTO relay_pending_account_vaults(request_id,user_id,vault_json,recovery_salt,recovery_hash) VALUES (?1,?2,?3,?4,?5)",params![request_id,id,serde_json::to_string(&body.vault)?,recovery_salt,recovery_hash])?;
            tx.execute(
                "UPDATE relay_pending_registrations SET kdf_json=?2 WHERE id=?1",
                params![request_id, serde_json::to_string(&body.vault["kdf"])?],
            )?;
            Ok(request)
        })();
        return match result {
            Ok(request) if tx.commit().is_ok() => {
                security::audit(
                    &conn,
                    None,
                    "registration.submitted",
                    request["id"].as_str(),
                );
                (
                    StatusCode::ACCEPTED,
                    Json(json!({"pendingApproval":true,"request":request})),
                )
                    .into_response()
            }
            _ => (
                StatusCode::CONFLICT,
                Json(ApiError::new("conflict", "Registration already exists")),
            )
                .into_response(),
        };
    }
    let result = (|| -> Result<()> {
        tx.execute("INSERT INTO relay_users(id,email,username,password_salt,password_hash,role,enabled,created_at) VALUES (?1,?2,?3,'','','user',1,?4)",params![id,email,username,now_rfc3339()])?;
        account::store_vault(&tx, &id, &body.vault)
            .map_err(|_| anyhow::anyhow!("Invalid vault"))?;
        tx.execute("INSERT INTO relay_account_auth(user_id,auth_salt,auth_hash,recovery_salt,recovery_hash) VALUES (?1,?2,?3,?4,?5)",params![id,salt,hash,recovery_salt,recovery_hash])?;
        Ok(())
    })();
    if result.is_err() || tx.commit().is_err() {
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new("conflict", "User already exists")),
        )
            .into_response();
    }
    let Some(user) = load_user_by_id(&conn, &id) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    auth_api::login_response(&conn, &state, &user, &HeaderMap::new(), true, false)
        .unwrap_or_else(IntoResponse::into_response)
}

fn insert_pending_registration(
    conn: &Connection,
    email: &str,
    username: &str,
    password_salt: &str,
    password_hash: &str,
    provider: &str,
    provider_subject: Option<&str>,
    requested_user_id: Option<&str>,
) -> Result<Value> {
    let user_exists = conn
        .query_row(
            "SELECT 1 FROM relay_users WHERE email=?1 OR username=?2 LIMIT 1",
            params![email, username],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if user_exists {
        bail!("A user with that email or username already exists.");
    }
    let existing = conn
        .query_row(
            "SELECT id,email,username,created_at,provider
             FROM relay_pending_registrations
             WHERE status='pending' AND (email=?1 OR username=?2)
             ORDER BY created_at DESC LIMIT 1",
            params![email, username],
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "email": row.get::<_, String>(1)?,
                    "username": row.get::<_, String>(2)?,
                    "createdAt": row.get::<_, String>(3)?,
                    "provider": row.get::<_, String>(4)?
                }))
            },
        )
        .optional()?;
    if existing.is_some() {
        bail!("Registration already exists");
    }
    let id = requested_user_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let created_at = now_rfc3339();
    conn.execute(
        "INSERT INTO relay_pending_registrations(
           id,email,username,password_salt,password_hash,created_at,status,
           reviewed_at,reviewed_by_user_id,provider,provider_subject
         ) VALUES (?1,?2,?3,?4,?5,?6,'pending',NULL,NULL,?7,?8)",
        params![
            id,
            email,
            username,
            password_salt,
            password_hash,
            created_at,
            provider,
            provider_subject
        ],
    )?;
    Ok(json!({
        "id": id,
        "email": email,
        "username": username,
        "createdAt": created_at,
        "provider": provider
    }))
}

/// The newest password registration for `login` that has no account (yet):
/// its status, password-key hash and KDF. Sign-in uses it to tell the owner
/// that the request waits for approval or was rejected.
fn registration_for_login(
    conn: &Connection,
    login: &str,
) -> Option<(String, String, String, Option<Value>)> {
    let (id, status, salt, hash, kdf): (String, String, String, String, Option<String>) = conn
        .query_row(
            "SELECT id,status,password_salt,password_hash,kdf_json
             FROM relay_pending_registrations
             WHERE provider='password' AND status IN ('pending','rejected')
               AND (username=?1 OR email=?1)
             ORDER BY created_at DESC LIMIT 1",
            [login],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .ok()
        .flatten()?;
    // Requests from before `kdf_json` still carry it in their waiting vault.
    let kdf = kdf
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .or_else(|| {
            conn.query_row(
                "SELECT vault_json FROM relay_pending_account_vaults WHERE request_id=?1",
                [&id],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .map(|vault| vault["kdf"].clone())
        })
        .filter(Value::is_object);
    Some((status, salt, hash, kdf))
}

/// The KDF `GET /relay/auth/kdf` gives a login with no account: the one of its
/// waiting or rejected registration, so its owner derives the key that proves
/// the request is theirs.
pub(crate) fn registration_kdf(conn: &Connection, login: &str) -> Option<Value> {
    registration_for_login(conn, login).and_then(|(_, _, _, kdf)| kdf)
}

/// A sign-in that cannot succeed but has a reason worth telling the owner.
struct LoginRefusal {
    user_id: Option<String>,
    salt: String,
    hash: String,
    code: &'static str,
}

fn login_key_verifier(conn: &Connection, user: &str, reset: bool) -> Option<(String, String)> {
    let sql = if reset {
        "SELECT reset_auth_salt,reset_auth_hash FROM relay_account_auth
         WHERE user_id=?1 AND reset_pending=1 AND reset_consumed=0 AND reset_auth_hash IS NOT NULL"
    } else {
        "SELECT auth_salt,auth_hash FROM relay_account_auth WHERE user_id=?1 AND auth_hash IS NOT NULL"
    };
    conn.query_row(sql, [user], |row| Ok((row.get(0)?, row.get(1)?)))
        .ok()
}

/// Finds why `login` cannot sign in (disabled, waiting for approval, not
/// approved). The reason is told only after the secret matches this hash, so
/// a caller without the password learns nothing beyond the generic 401.
fn login_refusal(conn: &Connection, login: &str, key_login: bool) -> Option<LoginRefusal> {
    let user: Option<(String, i64, String, String)> = conn
        .query_row(
            "SELECT id,enabled,password_salt,password_hash FROM relay_users
             WHERE username=?1 OR email=?1 ORDER BY enabled DESC LIMIT 1",
            [login],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .ok()
        .flatten();
    if let Some((id, enabled, salt, hash)) = user {
        if enabled == 1 {
            return None;
        }
        let (salt, hash) = if key_login {
            login_key_verifier(conn, &id, account::reset_available(conn, &id))?
        } else {
            (salt, hash)
        };
        return (!salt.is_empty() && !hash.is_empty()).then_some(LoginRefusal {
            user_id: Some(id),
            salt,
            hash,
            code: "account_disabled",
        });
    }
    // Registrations store the hash of the password-derived key.
    if !key_login {
        return None;
    }
    let (status, salt, hash, _) = registration_for_login(conn, login)?;
    (!salt.is_empty() && !hash.is_empty()).then_some(LoginRefusal {
        user_id: None,
        salt,
        hash,
        code: if status == "pending" {
            "registration_pending"
        } else {
            "registration_rejected"
        },
    })
}

fn login_refused(code: &str) -> Response {
    let message = match code {
        "registration_pending" => "This account is waiting for an administrator's approval.",
        "registration_rejected" => "This registration was not approved.",
        _ => "This account is disabled.",
    };
    (StatusCode::FORBIDDEN, Json(ApiError::new(code, message))).into_response()
}

enum LoginCheck {
    Verified((String, String, String), Option<(String, String)>),
    Refused(LoginRefusal),
    Failed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginInput {
    identifier: Option<String>,
    username: Option<String>,
    login: Option<String>,
    password: Option<String>,
    auth_key: Option<String>,
    #[serde(default)]
    upgrade: bool,
}

async fn login(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<LoginInput>,
) -> Response {
    let ident = body
        .identifier
        .or(body.username)
        .or(body.login)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let key_login = body.auth_key.is_some();
    let secret = body.auth_key.or(body.password).unwrap_or_default();
    if secret.len() > 1024
        || ident.len() > 320
        || !state.admission.allow(format!("login:{ident}"), 30, 300)
    {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    if key_login && !account::valid_key(&secret) {
        return unauthorized();
    }
    let conn = state.store.conn.lock().await;
    let row: Option<(String,String,String)> = conn.query_row(
        "SELECT id,password_salt,password_hash FROM relay_users WHERE (username=?1 OR email=?1) AND enabled=1",[&ident],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().ok().flatten();
    // Only an existing account's ID is audited on failure, never the name tried.
    let attempted = row.as_ref().map(|(id, _, _)| id.clone());
    let reset = attempted
        .as_deref()
        .is_some_and(|user| account::reset_available(&conn, user));
    let row = row.and_then(|(id, salt, hash)| {
        let user = load_user_by_id(&conn, &id)?;
        if !key_login && body.upgrade && account::has_vault(&conn, &id) {
            return None;
        }
        if user.role == "admin" {
            return (!key_login).then_some((id, salt, hash));
        }
        if !reset && account::oauth_only(&conn, &id) {
            return None;
        }
        if key_login {
            let (salt, hash) = login_key_verifier(&conn, &id, reset)?;
            return Some((id, salt, hash));
        }
        (reset || (body.upgrade && account::legacy_password_allowed(&conn, &id)))
            .then_some((id, salt, hash))
    });
    let refusal = if row.is_none() {
        login_refusal(&conn, &ident, key_login)
    } else {
        None
    };
    drop(conn);
    let Ok(_permit) =
        credential_work_pool(row.is_some() || refusal.is_some(), &LOGIN_PASSWORD_WORK)
            .try_acquire()
    else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let checked = tokio::task::spawn_blocking(move || {
        let _permit = _permit;
        if let Some(row) = row {
            if !verify_password(&secret, &row.1, &row.2) {
                return LoginCheck::Failed;
            }
            let upgrade_hash = if row.1 == LEGACY_SHA256_SALT {
                hash_password(&secret).ok()
            } else {
                None
            };
            return LoginCheck::Verified(row, upgrade_hash);
        }
        if let Some(refusal) = refusal {
            return if verify_password(&secret, &refusal.salt, &refusal.hash) {
                LoginCheck::Refused(refusal)
            } else {
                LoginCheck::Failed
            };
        }
        // Spend the same slow work for unknown or unavailable credentials.
        let _ = node_scrypt_hash(&secret, "pockymoe-invalid-login");
        LoginCheck::Failed
    })
    .await
    .unwrap_or(LoginCheck::Failed);
    let conn = state.store.conn.lock().await;
    let ((id, salt, hash), upgrade_hash) = match checked {
        LoginCheck::Verified(row, upgrade_hash) => (row, upgrade_hash),
        LoginCheck::Refused(refusal) => {
            state.metrics.login_failed();
            if let Some(id) = refusal.user_id.as_deref() {
                security::audit(&conn, Some(id), "login.failed", None);
            }
            return login_refused(refusal.code);
        }
        LoginCheck::Failed => {
            state.metrics.login_failed();
            if let Some(id) = attempted.as_deref() {
                security::audit(&conn, Some(id), "login.failed", None);
            }
            return unauthorized();
        }
    };
    // Recheck the exact credential after the slow hash; reset/disable may have raced it.
    let table_check = if key_login && reset {
        "SELECT EXISTS(SELECT 1 FROM relay_account_auth a JOIN relay_users u ON u.id=a.user_id WHERE a.user_id=?1 AND a.reset_auth_salt=?2 AND a.reset_auth_hash=?3 AND a.reset_pending=1 AND a.reset_consumed=0 AND u.enabled=1 AND u.role<>'admin')"
    } else if key_login {
        "SELECT EXISTS(SELECT 1 FROM relay_account_auth a JOIN relay_users u ON u.id=a.user_id WHERE a.user_id=?1 AND a.auth_salt=?2 AND a.auth_hash=?3 AND u.enabled=1 AND a.oauth_only=0)"
    } else {
        "SELECT EXISTS(SELECT 1 FROM relay_users WHERE id=?1 AND password_salt=?2 AND password_hash=?3 AND enabled=1)"
    };
    if !conn
        .query_row(table_check, params![id, salt, hash], |r| {
            r.get::<_, bool>(0)
        })
        .unwrap_or(false)
    {
        return unauthorized();
    }
    let Some(user) = load_user_by_id(&conn, &id) else {
        return unauthorized();
    };
    if reset != account::reset_available(&conn, &id) {
        return unauthorized();
    }
    if !key_login && !reset && user.role != "admin" && !account::legacy_password_allowed(&conn, &id)
    {
        return unauthorized();
    }
    if let Some((new_salt, new_hash)) = upgrade_hash {
        if conn
            .execute(
                "UPDATE relay_users SET password_salt=?2,password_hash=?3 WHERE id=?1",
                params![id, new_salt, new_hash],
            )
            .is_err()
        {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let mode = if reset {
        account::RESET
    } else {
        account::login_mode(&conn, &user)
    };
    let has_factors = auth_factors::has_factors(&conn, &id);
    if has_factors && (reset || !auth_factors::trusted(&conn, &id, &headers)) {
        auth_api::challenge_response_mode(&conn, &user, &headers, mode)
            .unwrap_or_else(IntoResponse::into_response)
    } else {
        auth_api::login_response_mode(
            &conn,
            &state,
            &user,
            &headers,
            !has_factors || mode == account::SETUP,
            false,
            mode,
        )
        .unwrap_or_else(IntoResponse::into_response)
    }
}

async fn logout(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    if let Some(token) = extract_session_token(&headers, &query) {
        if security::revoke_session(&conn, &token).is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    let mut response =
        with_cleared_session_cookie(Json(session_json(&conn, None, &state.oauth)).into_response());
    if headers
        .get("x-remote-codex-auth-realm")
        .is_some_and(|v| v == "admin")
    {
        response.headers_mut().insert(
            header::SET_COOKIE,
            "remote_codex_relay_admin_session=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0"
                .parse()
                .unwrap(),
        );
    }
    response
}

async fn session(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let token = extract_session_token(&headers, &query);
    // Read-only: on the read pool.
    let conn = state.store.read().await;
    let value = match token
        .as_deref()
        .map(|token| session_renewal::describe(&conn, token, &state))
    {
        Some(Ok(Some(value))) => value,
        Some(Err(_)) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        _ => session_json(&conn, None, &state.oauth),
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct OAuthStartQuery {
    mobile_id: Option<String>,
}

async fn oauth_start(
    Query(query): Query<OAuthStartQuery>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
) -> Response {
    if let Some(id) = &query.mobile_id {
        return mobile_auth::consent_page(&state, id, &provider).await;
    }
    match begin_oauth(&state, &headers, &provider, None).await {
        Ok((target, cookie)) => {
            let mut response = Redirect::temporary(&target).into_response();
            response.headers_mut().append(header::SET_COOKIE, cookie);
            response
        }
        Err(response) => response,
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct OAuthStartInput {
    invite_code: Option<String>,
    registration_link: Option<String>,
}

/// The Web's "Create account with Google/GitHub": the invite code stays on the
/// relay with the pending OAuth login (as a hash) and the callback checks it
/// before creating an account. Returns the provider URL instead of redirecting.
async fn oauth_start_with_invite(
    Path(provider): Path<String>,
    headers: HeaderMap,
    State(state): State<Arc<AppState>>,
    body: Bytes,
) -> Response {
    let input = if body.iter().all(u8::is_ascii_whitespace) {
        OAuthStartInput::default()
    } else {
        match serde_json::from_slice::<OAuthStartInput>(&body) {
            Ok(input) => input,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiError::new("bad_request", "Invalid OAuth start request")),
                )
                    .into_response()
            }
        }
    };
    if let Some(token) = input.registration_link {
        let hash = security::token_hash(&token);
        {
            let conn = state.store.conn.lock().await;
            match registration_link::available(&conn, &hash) {
                Ok(true) => {}
                Ok(false) => return registration_link::invalid(),
                Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
            }
        }
        // Shared codes are hex digests. The prefix scopes this challenge to a
        // single-use registration link without changing the OAuth state table.
        let registered_link = format!("link:{hash}");
        return oauth_start_json(&state, &headers, &provider, Some(&registered_link)).await;
    }
    let code = input
        .invite_code
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty());
    if let Some(code) = code {
        let expected = {
            let conn = state.store.conn.lock().await;
            relay_setting(&conn, "registrationPassword")
        };
        // Quick feedback for a mistyped code; a missing code is decided by the
        // callback, because an existing linked account needs none.
        if expected
            .is_some_and(|expected| !invite_code_matches(Some(&invite_hash(code)), &expected))
        {
            return invalid_invite_code();
        }
    }
    let invite = code.map(invite_hash);
    oauth_start_json(&state, &headers, &provider, invite.as_deref()).await
}

async fn oauth_start_json(
    state: &AppState,
    headers: &HeaderMap,
    provider: &str,
    invite: Option<&str>,
) -> Response {
    match begin_oauth(state, headers, provider, invite).await {
        Ok((url, cookie)) => {
            let mut response = Json(json!({ "url": url })).into_response();
            response.headers_mut().append(header::SET_COOKIE, cookie);
            response
        }
        Err(response) => response,
    }
}

fn invalid_invite_code() -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(ApiError::new("invalid_invite_code", INVITE_CODE_INVALID)),
    )
        .into_response()
}

fn invite_hash(code: &str) -> String {
    security::token_hash(code.trim())
}

fn invite_code_matches(supplied_hash: Option<&str>, expected: &str) -> bool {
    supplied_hash.is_some_and(|supplied| {
        supplied
            .as_bytes()
            .ct_eq(invite_hash(expected).as_bytes())
            .into()
    })
}

/// Checks the provider, stores the pending login and returns the provider's
/// authorization URL with the browser-binding cookie.
async fn begin_oauth(
    state: &AppState,
    headers: &HeaderMap,
    provider: &str,
    invite_hash: Option<&str>,
) -> std::result::Result<(String, header::HeaderValue), Response> {
    let Some(provider) = OAuthProvider::parse(provider) else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "OAuth provider was not found")),
        )
            .into_response());
    };
    let enabled = {
        let conn = state.store.conn.lock().await;
        relay_setting(
            &conn,
            if provider == OAuthProvider::Google {
                "googleAuthEnabled"
            } else {
                "githubAuthEnabled"
            },
        )
        .as_deref()
            == Some("true")
    };
    if !enabled || !state.oauth.available(provider) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                "forbidden",
                format!("{} authentication is disabled.", provider.display_name()),
            )),
        )
            .into_response());
    }
    let callback = state.oauth.callback_url(headers, provider);
    let result = {
        let conn = state.store.conn.lock().await;
        oauth::sign_state(provider, &state.store.session_secret).and_then(|signed| {
            let (browser, verifier) =
                security::start_oauth(&conn, &signed, &callback, invite_hash)?;
            let target = state
                .oauth
                .authorization_url(provider, &callback, &signed, &verifier)?;
            Ok((target, browser))
        })
    };
    match result {
        Ok((target, browser)) => Ok((target, format!("remote_codex_oauth={browser}; HttpOnly; Secure; SameSite=Lax; Path=/relay/auth/oauth; Max-Age=600").parse().unwrap())),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR.into_response()),
    }
}

#[derive(Deserialize)]
struct OAuthCallbackQuery {
    code: Option<String>,
    state: Option<String>,
    /// Set by the provider instead of `code` when the person cancelled or
    /// the provider refused (`access_denied`).
    error: Option<String>,
}

async fn oauth_callback(
    Path(provider): Path<String>,
    headers: HeaderMap,
    Query(query): Query<OAuthCallbackQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let signed = query.state.clone();
    let response =
        oauth_callback_inner(Path(provider), headers, Query(query), State(state.clone())).await;
    if let Some(signed) = signed {
        mobile_auth::redirect(&*state.store.conn.lock().await, &signed, response)
    } else {
        response
    }
}

async fn oauth_callback_inner(
    Path(provider): Path<String>,
    headers: HeaderMap,
    Query(query): Query<OAuthCallbackQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let Some(provider) = OAuthProvider::parse(&provider) else {
        return oauth_error_redirect(
            &state.oauth,
            None,
            OAuthRefusal::new("oauth_failed", "OAuth provider is invalid."),
        );
    };
    let name = provider.display_name();
    if query.error.is_some() {
        return oauth_error_redirect(
            &state.oauth,
            Some(provider),
            OAuthRefusal::new("oauth_cancelled", format!("{name} sign-in was cancelled.")),
        );
    }
    let expired = || {
        oauth_error_redirect(
            &state.oauth,
            Some(provider),
            OAuthRefusal::new(
                "oauth_expired",
                "OAuth request expired or belongs to another browser.",
            ),
        )
    };
    let (Some(code), Some(signed)) = (query.code.as_deref(), query.state.as_deref()) else {
        return expired();
    };
    if !oauth::verify_state(signed, provider, &state.store.session_secret) {
        return expired();
    }
    let pending = {
        let conn = state.store.conn.lock().await;
        security::cookie(&headers, "remote_codex_oauth")
            .and_then(|browser| security::consume_oauth(&conn, signed, &browser))
    };
    let Some(security::OAuthChallenge {
        verifier,
        callback,
        invite_hash,
    }) = pending
    else {
        return expired();
    };
    let failed = || {
        oauth_error_redirect(
            &state.oauth,
            Some(provider),
            OAuthRefusal::new("oauth_failed", "OAuth authentication failed."),
        )
    };
    let identity = match state
        .oauth
        .fetch_identity(&state.oauth_client, provider, code, &callback, &verifier)
        .await
    {
        Ok(identity) => identity,
        Err(error) => {
            tracing::warn!(error = %error, provider = provider.as_str(), "OAuth identity lookup failed");
            return failed();
        }
    };
    let outcome = {
        let conn = state.store.conn.lock().await;
        authenticate_external_identity(
            &conn,
            &state.store.session_secret,
            &identity,
            invite_hash.as_deref(),
        )
    };
    match outcome {
        Ok(OAuthOutcome::Pending) => {
            Redirect::temporary(&state.oauth.browser_url("/relay-portal?oauthPending=1"))
                .into_response()
        }
        Ok(OAuthOutcome::Login(token)) => {
            let conn = state.store.conn.lock().await;
            let Some(user) = load_user_by_session(&conn, &state.store.session_secret, &token)
            else {
                return failed();
            };
            if security::revoke_session(&conn, &token).is_err() {
                return failed();
            }
            match mobile_auth::complete(&conn, signed, &user.id) {
                Ok(Some(response)) => return response,
                Ok(None) => {}
                Err(_) => return failed(),
            }
            let has_factors = auth_factors::has_factors(&conn, &user.id);
            let result = if has_factors && !auth_factors::trusted(&conn, &user.id, &headers) {
                auth_api::challenge_response(&conn, &user, &headers)
            } else {
                auth_api::login_response(&conn, &state, &user, &headers, true, false)
            };
            let Ok(mut response) = result else {
                return failed();
            };
            *response.status_mut() = StatusCode::SEE_OTHER;
            response.headers_mut().insert(
                header::LOCATION,
                state.oauth.browser_url("/relay-portal").parse().unwrap(),
            );
            *response.body_mut() = Body::empty();
            response
        }
        Err(refusal) => oauth_error_redirect(&state.oauth, Some(provider), refusal),
    }
}

const INVITE_CODE_INVALID: &str = "The invite code is not valid.";
const OAUTH_INVITE_REQUIRED: &str =
    "An invite code is required to create an account. Choose Create account and enter the code.";

enum OAuthOutcome {
    Login(String),
    Pending,
}

/// Why a Google/GitHub sign-in came back without a session. The Web words
/// `code` for the reader (`relay-portal?oauthCode=`); `message` is the English
/// reason older Webs show (`oauthError`). The provider has proved the
/// identity, so these may say that no account exists for it.
#[derive(Debug)]
struct OAuthRefusal {
    code: &'static str,
    message: String,
}

impl OAuthRefusal {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn failed(message: &str) -> Self {
        Self::new("oauth_failed", message)
    }
}

/// `invite_hash` is the hash of the invite code given at the OAuth start, if
/// any. A linked identity signs in without one; a new identity needs the
/// relay's current code (when one is set) for both direct and approved sign-up.
fn authenticate_external_identity(
    conn: &Connection,
    session_secret: &str,
    identity: &ExternalIdentity,
    invite_hash: Option<&str>,
) -> std::result::Result<OAuthOutcome, OAuthRefusal> {
    let linked: Option<String> = conn
        .query_row(
            "SELECT user_id FROM relay_user_identities
             WHERE provider=?1 AND provider_subject=?2",
            params![identity.provider.as_str(), identity.subject],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| OAuthRefusal::failed("OAuth identity lookup failed."))?;
    if let Some(user_id) = linked {
        let enabled: Option<i64> = conn
            .query_row(
                "SELECT enabled FROM relay_users WHERE id=?1",
                params![user_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| OAuthRefusal::failed("OAuth account lookup failed."))?;
        if enabled != Some(1) {
            return Err(OAuthRefusal::new(
                "account_disabled",
                "This relay account is disabled.",
            ));
        }
        let token = create_session(conn, session_secret, &user_id)
            .map_err(|_| OAuthRefusal::failed("OAuth session creation failed."))?;
        let _ = conn.execute(
            "UPDATE relay_users SET last_seen_at=?1 WHERE id=?2",
            params![now_rfc3339(), user_id],
        );
        return Ok(OAuthOutcome::Login(token));
    }
    let link_hash = invite_hash.and_then(|hash| hash.strip_prefix("link:"));
    let approval = link_hash.is_none()
        && relay_setting(conn, "registrationApprovalRequired").as_deref() == Some("true");
    // The newest request of this identity: a waiting one is told so whatever
    // the settings are now; a rejected one stands while approval is required.
    let requested: Option<String> = conn
        .query_row(
            "SELECT status FROM relay_pending_registrations
             WHERE provider=?1 AND provider_subject=?2
             ORDER BY created_at DESC LIMIT 1",
            params![identity.provider.as_str(), identity.subject],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| OAuthRefusal::failed("OAuth account lookup failed."))?;
    match requested.as_deref() {
        Some("pending") => {
            return Err(OAuthRefusal::new(
                "registration_pending",
                "This account is waiting for an administrator's approval.",
            ))
        }
        Some("rejected") if approval => {
            return Err(OAuthRefusal::new(
                "registration_rejected",
                "This registration was not approved.",
            ))
        }
        _ => {}
    }
    if link_hash.is_none() && relay_setting(conn, "registrationEnabled").as_deref() == Some("false")
    {
        return Err(OAuthRefusal::new(
            "registration_closed",
            "Registration is currently disabled.",
        ));
    }
    if let Some(expected) =
        relay_setting(conn, "registrationPassword").filter(|_| link_hash.is_none())
    {
        if invite_hash.is_none() {
            return Err(OAuthRefusal::new("invite_required", OAUTH_INVITE_REQUIRED));
        }
        if !invite_code_matches(invite_hash, &expected) {
            return Err(OAuthRefusal::new(
                "invalid_invite_code",
                INVITE_CODE_INVALID,
            ));
        }
    }
    let email_exists = conn
        .query_row(
            "SELECT 1 FROM relay_users WHERE email=?1",
            params![identity.email],
            |_| Ok(()),
        )
        .optional()
        .map_err(|_| OAuthRefusal::failed("OAuth account lookup failed."))?
        .is_some();
    if email_exists {
        return Err(OAuthRefusal::new(
            "email_in_use",
            "An account with this email already exists. Sign in with its current method before linking OAuth.",
        ));
    }
    let username = available_username(conn, &identity.username)
        .map_err(|_| OAuthRefusal::failed("OAuth username allocation failed."))?;
    let (password_salt, password_hash) = (String::new(), String::new());
    if approval {
        // A request for this email made another way is already waiting.
        let waiting = conn
            .query_row(
                "SELECT 1 FROM relay_pending_registrations WHERE status='pending' AND email=?1",
                params![identity.email],
                |_| Ok(()),
            )
            .optional()
            .map_err(|_| OAuthRefusal::failed("OAuth account lookup failed."))?
            .is_some();
        if waiting {
            return Err(OAuthRefusal::new(
                "registration_pending",
                "This account is waiting for an administrator's approval.",
            ));
        }
        insert_pending_registration(
            conn,
            &identity.email,
            &username,
            &password_salt,
            &password_hash,
            identity.provider.as_str(),
            Some(&identity.subject),
            None,
        )
        .map_err(|error| OAuthRefusal::failed(&error.to_string()))?;
        return Ok(OAuthOutcome::Pending);
    }
    let user_id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let creation = || OAuthRefusal::failed("OAuth account creation failed.");
    let tx = conn.unchecked_transaction().map_err(|_| creation())?;
    if let Some(hash) = link_hash {
        if !registration_link::consume(&tx, hash, &username).map_err(|_| creation())? {
            return Err(OAuthRefusal::new(
                "invalid_registration_link",
                "This registration link has expired or already been used.",
            ));
        }
    }
    tx.execute(
        "INSERT INTO relay_users
         (id,email,username,password_hash,password_salt,role,enabled,last_seen_at,created_at)
         VALUES (?1,?2,?3,?4,?5,'user',1,?6,?6)",
        params![
            user_id,
            identity.email,
            username,
            password_hash,
            password_salt,
            now
        ],
    )
    .map_err(|_| creation())?;
    tx.execute(
        "INSERT INTO relay_user_identities
         (id,user_id,provider,provider_subject,provider_email,created_at)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            Uuid::new_v4().to_string(),
            user_id,
            identity.provider.as_str(),
            identity.subject,
            identity.email,
            now
        ],
    )
    .map_err(|_| OAuthRefusal::failed("OAuth identity creation failed."))?;
    tx.execute(
        "INSERT INTO relay_account_auth(user_id,oauth_only) VALUES (?1,1)",
        [&user_id],
    )
    .map_err(|_| creation())?;
    tx.commit().map_err(|_| creation())?;
    let token = create_session(conn, session_secret, &user_id)
        .map_err(|_| OAuthRefusal::failed("OAuth session creation failed."))?;
    Ok(OAuthOutcome::Login(token))
}

fn available_username(conn: &Connection, value: &str) -> rusqlite::Result<String> {
    let mut base = normalize_username(value);
    base.truncate(48);
    if base.is_empty() {
        base = "user".into();
    }
    if base.len() < 3 {
        base.push_str("user");
    }
    let mut candidate = base.clone();
    let mut suffix = 1_u32;
    loop {
        let taken = conn
            .query_row(
                "SELECT 1 FROM relay_users WHERE username=?1
                 UNION ALL
                 SELECT 1 FROM relay_pending_registrations
                 WHERE username=?1 AND status='pending' LIMIT 1",
                params![candidate],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !taken {
            return Ok(candidate);
        }
        let prefix: String = base.chars().take(42).collect();
        candidate = format!("{prefix}-{suffix}");
        suffix += 1;
    }
}

/// Back to the sign-in page with the reason: `oauthCode` and `oauthProvider`
/// for the Web, `oauthError` with the English message for older Webs.
fn oauth_error_redirect(
    oauth: &OAuthConfig,
    provider: Option<OAuthProvider>,
    refusal: OAuthRefusal,
) -> Response {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("oauthCode", refusal.code);
    if let Some(provider) = provider {
        query.append_pair("oauthProvider", provider.as_str());
    }
    query.append_pair("oauthError", &refusal.message);
    Redirect::temporary(&oauth.browser_url(&format!("/relay-portal?{}", query.finish())))
        .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateAccountInput {
    username: Option<String>,
    // Missing preserves the image; null explicitly restores the default avatar.
    #[serde(default)]
    avatar_url: Value,
}

fn avatar_data(input: &Value) -> Result<Option<&str>> {
    if input.is_null() {
        return Ok(None);
    }
    let value = input
        .as_str()
        .context("Avatar must be an uploaded raster image")?;
    if value.len() > 131072 {
        bail!("Avatar must be no larger than 128 KiB after resizing");
    }
    let (mime, encoded) = value.split_once(",").context("Invalid avatar data")?;
    use base64::{engine::general_purpose::STANDARD, Engine};
    let bytes = STANDARD
        .decode(encoded)
        .context("Invalid avatar encoding")?;
    let valid = match mime {
        "data:image/png;base64" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "data:image/jpeg;base64" => bytes.starts_with(&[0xff, 0xd8, 0xff]),
        "data:image/webp;base64" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    };
    if !valid {
        bail!("Upload a PNG, JPEG or WebP avatar; remote URLs and SVG are not supported");
    }
    Ok(Some(value))
}

async fn update_account(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(input): Json<Value>,
) -> impl IntoResponse {
    let mut conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let Ok(body) = serde_json::from_value::<UpdateAccountInput>(input.clone()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new("bad_request", "Invalid profile fields")),
        )
            .into_response();
    };
    let username = body
        .username
        .as_deref()
        .map(normalize_username)
        .unwrap_or_else(|| user.username.clone());
    if username.len() < 3 {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "Username must be at least 3 characters",
            )),
        )
            .into_response();
    }
    let avatar = match avatar_data(&body.avatar_url) {
        Ok(avatar) => avatar,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new("bad_request", error.to_string())),
            )
                .into_response()
        }
    };
    let result = (|| -> Result<()> {
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE relay_users SET username=?1 WHERE id=?2",
            params![username, user.id],
        )?;
        if input.get("avatarUrl").is_some() {
            tx.execute("INSERT INTO relay_user_profiles(user_id,avatar_data_url) VALUES(?1,?2) ON CONFLICT(user_id) DO UPDATE SET avatar_data_url=excluded.avatar_data_url", params![user.id,avatar])?;
        }
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = result {
        tracing::warn!(%error, "profile update failed");
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "conflict",
                "Profile could not be saved; username may already be in use",
            )),
        )
            .into_response();
    }
    let updated = load_user_by_id(&conn, &user.id).unwrap_or(user);
    Json(user_json(&updated)).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdatePasswordInput {
    current_password: String,
    new_password: String,
    verification_token: Option<String>,
}

async fn update_account_password(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdatePasswordInput>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    if account::has_vault(&conn, &user.id) || account::oauth_only(&conn, &user.id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "Change the password through the account vault",
            )),
        )
            .into_response();
    }
    let current_token = extract_session_token(&headers, &query).unwrap_or_default();
    if body.new_password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "Password must be at least 8 characters",
            )),
        )
            .into_response();
    }
    let password: Option<(String, String)> = conn
        .query_row(
            "SELECT password_salt,password_hash FROM relay_users WHERE id=?1",
            params![user.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((salt, hash)) = password else {
        return unauthorized();
    };
    if !verify_password(&body.current_password, &salt, &hash) {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiError::new("forbidden", "Current password is incorrect")),
        )
            .into_response();
    }
    if auth_factors::has_factors(&conn, &user.id)
        && !auth_factors::consume_password_grant(
            &conn,
            &user.id,
            &current_token,
            body.verification_token.as_deref().unwrap_or_default(),
        )
    {
        return (StatusCode::FORBIDDEN,Json(json!({"code":"reauthentication_required","message":"Verify your identity before changing your password"}))).into_response();
    }
    let Ok((salt, hash)) = hash_password(&body.new_password) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if conn
        .execute(
            "UPDATE relay_users SET password_salt=?1,password_hash=?2 WHERE id=?3",
            params![salt, hash, user.id],
        )
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let Ok(token) = create_session(&conn, &state.store.session_secret, &user.id) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if auth_factors::mark_strong(&conn, &token).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    with_session_cookie(Json(user_json(&user)).into_response(), &token)
}

async fn list_user_devices(state: &AppState, user_id: &str) -> Vec<Value> {
    let mut devices = owned_devices(&*state.store.read().await, user_id);
    // Neither waiting for a reader nor evaluating ACLs should block socket
    // registration, heartbeats or disconnects.
    let sockets = state.sockets.read().await;
    for device in &mut devices {
        let id = device["id"].as_str().expect("device id");
        if let Some(socket) = sockets.get(id) {
            device["connected"] = json!(state.presence.online(&sockets, id));
            device["connectedAt"] = json!(socket.connected_at);
            device["lastSeenAt"] = json!(socket.last_seen_at);
            device["clockSkewMs"] = json!(socket.clock_skew_ms);
        }
    }
    devices
}

fn owned_devices(conn: &Connection, user_id: &str) -> Vec<Value> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id,name,created_at,token_preview
             FROM relay_devices
             WHERE owner_user_id=?1
             ORDER BY created_at ASC",
        )
        .expect("stmt");
    stmt.query_map([user_id], |row| {
        let id: String = row.get(0)?;
        let mut value = device_json(DeviceJsonInput {
            id: &id,
            owner_user_id: user_id,
            name: &row.get::<_, String>(1)?,
            created_at: &row.get::<_, String>(2)?,
            token: None,
            token_preview: row.get::<_, Option<String>>(3)?.as_deref(),
            shared_control: peer::device_shared_for_control(conn, &id),
        });
        if let Some(sandbox) = sandboxes::device_label(conn, &id) {
            value["sandbox"] = sandbox;
        }
        Ok(value)
    })
    .ok()
    .map(|rows| rows.filter_map(|row| row.ok()).collect())
    .unwrap_or_default()
}

/// Devices the user reaches through projects, with whether each is online.
async fn project_devices(state: &AppState, user_id: &str) -> Vec<Value> {
    let mut rows = org_access::project_devices(&*state.store.read().await, user_id);
    let sockets = state.sockets.read().await;
    share_presence::mark_connected(|device| state.presence.online(&sockets, device), &mut rows);
    rows
}

/// Devices the user reaches directly through an organization, with whether each is online.
async fn accessible_org_devices(state: &AppState, user_id: &str) -> Vec<Value> {
    let mut rows = org_devices::accessible_devices_json(&*state.store.read().await, user_id);
    let sockets = state.sockets.read().await;
    share_presence::mark_connected(|device| state.presence.online(&sockets, device), &mut rows);
    rows
}

async fn list_devices(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let Some(user) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let devices = list_user_devices(&state, &user.id).await;
    let project_devices = project_devices(&state, &user.id).await;
    let org_devices = accessible_org_devices(&state, &user.id).await;
    Json(
        json!({ "devices": devices, "projectDevices": project_devices, "orgDevices": org_devices }),
    )
    .into_response()
}

#[derive(Deserialize, Default)]
#[allow(dead_code)]
struct AccessQuery {
    token: Option<String>,
    #[serde(rename = "deviceToken")]
    device_token: Option<String>,
    #[serde(rename = "deviceId")]
    device_id: Option<String>,
    #[serde(rename = "threadId")]
    thread_id: Option<String>,
    #[serde(rename = "workspaceId")]
    workspace_id: Option<String>,
}

impl AccessQuery {
    fn token_query(&self) -> TokenQuery {
        TokenQuery {
            token: self.token.clone(),
            device_token: None,
            relay_session: None,
        }
    }
}

use pockymoe_protocol::access::{owner_access, EffectiveAccess};

fn access_json(access: &EffectiveAccess) -> Value {
    json!({
        "kind": access.kind,
        "grantId": access.grant_id,
        "shareId": access.share_id,
        "scope": access.scope,
        "threadAccess": access.thread_access,
        "workspaceAccess": access.workspace_access,
        "workspaceId": access.workspace_id,
        "workspaceScope": access.workspace_scope,
        "canCreateThreads": access.can_create_threads,
        "allowTerminal": access.kind == "owner" || access.allow_terminal,
        "ownProfile": access.own_profile
    })
}

fn effective_access(
    conn: &Connection,
    lineage: &thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
) -> Option<EffectiveAccess> {
    access_rows(
        conn,
        lineage,
        user_id,
        device_id,
        thread_id,
        workspace_id,
        RowState::Live,
    )
}

/// Which share and grant rows an access lookup reads. Only `Live` rows give
/// access; the others only explain a refusal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowState {
    /// Accepted by the recipient and past the safety-code check.
    Live = 0,
    /// Accepted by the recipient, waiting for the owner's safety-code check.
    Check = 1,
    /// Not accepted (or declined) by the recipient yet.
    Invitation = 2,
}

/// The same rules over shares and grants that wait for the owner's safety-code
/// check; they give no access, only the reason for a refusal.
fn pending_access(
    conn: &Connection,
    lineage: &thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
) -> Option<EffectiveAccess> {
    access_rows(
        conn,
        lineage,
        user_id,
        device_id,
        thread_id,
        workspace_id,
        RowState::Check,
    )
}

/// The same rules over shares and grants the recipient has not accepted yet
/// (docs/account-key-trust.md#invitation-acceptance); only for a refusal.
fn invitation_access(
    conn: &Connection,
    lineage: &thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
) -> Option<EffectiveAccess> {
    access_rows(
        conn,
        lineage,
        user_id,
        device_id,
        thread_id,
        workspace_id,
        RowState::Invitation,
    )
}

fn access_rows(
    conn: &Connection,
    lineage: &thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
    state: RowState,
) -> Option<EffectiveAccess> {
    access_detail(
        conn,
        lineage,
        user_id,
        device_id,
        thread_id,
        workspace_id,
        state,
    )
    .map(|(access, _)| access)
}

#[derive(Clone, Debug)]
enum AccessVia {
    Project(org_access::ProjectRow),
    OrgDevice(org_devices::OrgDeviceRow),
}

impl AccessVia {
    fn via(&self) -> Value {
        match self {
            Self::Project(row) => row.via(),
            Self::OrgDevice(row) => row.via(),
        }
    }
    fn project_id(&self) -> Option<String> {
        match self {
            Self::Project(row) => Some(row.project_id.clone()),
            Self::OrgDevice(_) => None,
        }
    }
}

/// Owner, then a thread share, then grants, project rows and org-device rows
/// merged by highest scope and access (`merge_access`): access from shares,
/// grants, projects and org devices is a union, and neither narrows another.
/// Project rows are the member's role clamped to each live attachment's ceiling
/// (`org_access::project_rows`); project and org-device rows never wait for a
/// safety code or an acceptance, so only `Live` lookups read them. The second
/// value is the project or org-device row the answer's representative came
/// from, if any, else the first such row that matched. Thread ancestry and
/// workspaces come from the in-memory `lineage`; each live row's expiry is
/// noted for a cached answer (`authz`).
fn access_detail(
    conn: &Connection,
    lineage: &thread_groups::Lineage,
    user_id: &str,
    device_id: &str,
    thread_id: Option<&str>,
    workspace_id: Option<&str>,
    state: RowState,
) -> Option<(EffectiveAccess, Option<AccessVia>)> {
    if !load_user_by_id(conn, user_id).is_some_and(|user| user.enabled == 1) {
        return None;
    }
    let owned = state == RowState::Live && owns_device(conn, device_id, user_id);
    if owned {
        return Some((owner_access(), None));
    }
    // Shares and access grants do not apply to a sandbox (docs/sandboxes.md):
    // project membership is how others reach it.
    let sandbox = sandboxes::is_sandbox_device(conn, device_id);

    let now = now_rfc3339();
    let share = if sandbox {
        None
    } else if let Some(thread_id) = thread_id {
        // A share of the thread or of one of its three nearest ancestors.
        let mut ancestors = lineage.ancestors(device_id, thread_id).into_iter();
        let [first, second, third] = [(); 3].map(|_| ancestors.next());
        conn.prepare_cached(
            "SELECT id,thread_id,thread_access,workspace_access,workspace_id,expires_at
             FROM relay_shares
             WHERE target_user_id=?1 AND device_id=?2 AND thread_id IN (?3,?6,?7,?8)
               AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?4)
               AND (CASE WHEN ?5=2 THEN acceptance_state='pending'
                         ELSE pending=?5 AND acceptance_state='accepted' END)
             ORDER BY created_at DESC LIMIT 1",
        )
        .and_then(|mut stmt| {
            stmt.query_row(
                params![
                    user_id,
                    device_id,
                    thread_id,
                    now,
                    state as i64,
                    first,
                    second,
                    third
                ],
                |row| {
                    if let Some(expires) = row.get::<_, Option<String>>(5)? {
                        authz::note_expiry_text(&expires);
                    }
                    Ok(EffectiveAccess {
                        kind: "shared",
                        grant_id: None,
                        share_id: Some(row.get(0)?),
                        scope: "thread".to_string(),
                        thread_id: Some(thread_id.to_string()),
                        thread_access: row.get(2)?,
                        workspace_access: row.get(3)?,
                        workspace_id: row.get(4)?,
                        workspace_scope: Some("selected".to_string()),
                        workspace_ids: Vec::new(),
                        can_create_threads: false,
                        project_id: None,
                        allow_terminal: false,
                        own_profile: false,
                    })
                },
            )
        })
        .optional()
        .ok()
        .flatten()
    } else if let Some(workspace_id) = workspace_id {
        conn.query_row(
            "SELECT id,thread_id,thread_access,workspace_access,workspace_id,expires_at
             FROM relay_shares
             WHERE target_user_id=?1 AND device_id=?2 AND workspace_id=?3
               AND workspace_access<>'none' AND revoked_at IS NULL
               AND (expires_at IS NULL OR expires_at>?4)
               AND (CASE WHEN ?5=2 THEN acceptance_state='pending'
                         ELSE pending=?5 AND acceptance_state='accepted' END)
             ORDER BY created_at DESC LIMIT 1",
            params![user_id, device_id, workspace_id, now, state as i64],
            |row| {
                if let Some(expires) = row.get::<_, Option<String>>(5)? {
                    authz::note_expiry_text(&expires);
                }
                Ok(EffectiveAccess {
                    kind: "shared",
                    grant_id: None,
                    share_id: Some(row.get(0)?),
                    scope: "thread".to_string(),
                    thread_id: Some(row.get(1)?),
                    thread_access: row.get(2)?,
                    workspace_access: row.get(3)?,
                    workspace_id: row.get(4)?,
                    workspace_scope: Some("selected".to_string()),
                    workspace_ids: Vec::new(),
                    can_create_threads: false,
                    project_id: None,
                    allow_terminal: false,
                    own_profile: false,
                })
            },
        )
        .optional()
        .ok()
        .flatten()
    } else {
        None
    };
    let mut stmt = conn
        .prepare_cached(
            "SELECT id,scope,thread_id,workspace_id,workspace_scope,workspace_ids,
                    thread_access,workspace_access,can_create_threads,own_profile,expires_at
             FROM relay_access_grants
             WHERE target_user_id=?1 AND device_id=?2 AND revoked_at IS NULL
               AND (expires_at IS NULL OR expires_at>?3)
               AND (CASE WHEN ?4=2 THEN acceptance_state='pending'
                         ELSE pending=?4 AND acceptance_state='accepted' END)
             ORDER BY CASE scope WHEN 'device' THEN 3 WHEN 'workspace' THEN 2 ELSE 1 END DESC,
                      created_at DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map(params![user_id, device_id, now, state as i64], |row| {
            if let Some(expires) = row.get::<_, Option<String>>(10)? {
                authz::note_expiry_text(&expires);
            }
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
            ))
        })
        .ok()?;
    // The device reports which workspace each thread is in; a workspace grant
    // reaches a thread only through that report.
    let thread_workspaces = thread_id
        .map(|thread| lineage.workspaces(device_id, thread))
        .unwrap_or_default();
    let mut matching: Vec<(EffectiveAccess, Option<AccessVia>)> = Vec::new();
    for row in rows.flatten().filter(|_| !sandbox) {
        let (
            id,
            scope,
            grant_thread,
            grant_workspace,
            workspace_scope,
            workspace_ids,
            thread_access,
            workspace_access,
            can_create_threads,
            own_profile,
        ) = row;
        let selected: Vec<String> = serde_json::from_str(&workspace_ids).unwrap_or_default();
        // A row stored without the shape check gives no profile.
        let own_profile = own_profile == 1
            && pockymoe_protocol::access::own_profile_shape(
                &scope,
                &thread_access,
                can_create_threads == 1,
            );
        let grant = EffectiveAccess {
            kind: "shared",
            grant_id: Some(id),
            share_id: None,
            scope,
            thread_id: grant_thread,
            thread_access,
            workspace_access,
            workspace_id: grant_workspace,
            workspace_scope: Some(workspace_scope),
            workspace_ids: selected,
            can_create_threads: can_create_threads == 1,
            project_id: None,
            allow_terminal: false,
            own_profile,
        };
        // Database lookup supplies lineage evidence; the matching rule is shared.
        let lineage = grant
            .thread_id
            .as_deref()
            .filter(|parent| {
                thread_id.is_some_and(|target| lineage.contains(device_id, parent, target))
            })
            .map(|parent| vec![parent.to_owned()])
            .unwrap_or_default();
        if pockymoe_protocol::access::grant_matches_in(
            &grant,
            thread_id,
            workspace_id,
            &lineage,
            &thread_workspaces,
        ) {
            matching.push((grant, None));
        }
    }
    if state == RowState::Live {
        for row in org_access::project_rows(conn, user_id, Some(device_id)) {
            if row.approved
                && pockymoe_protocol::access::grant_matches_in(
                    &row.access,
                    thread_id,
                    workspace_id,
                    &[],
                    &thread_workspaces,
                )
            {
                matching.push((row.access.clone(), Some(AccessVia::Project(row))));
            }
        }
        for row in org_devices::member_rows(conn, user_id, Some(device_id)) {
            if pockymoe_protocol::access::grant_matches_in(
                &row.access,
                thread_id,
                workspace_id,
                &[],
                &thread_workspaces,
            ) {
                matching.push((row.access.clone(), Some(AccessVia::OrgDevice(row))));
            }
        }
        // Grants come first within a scope (the sort is stable), so the
        // representative row stays the one it was before projects existed.
        matching.sort_by_key(|(row, _)| {
            std::cmp::Reverse(match row.scope.as_str() {
                "device" => 3,
                "workspace" => 2,
                _ => 1,
            })
        });
    }
    let via = matching
        .first()
        .and_then(|(_, via)| via.clone())
        .or_else(|| matching.iter().find_map(|(_, via)| via.clone()));
    let rows: Vec<EffectiveAccess> = matching.into_iter().map(|(row, _)| row).collect();
    pockymoe_protocol::access::merge_access(false, share, &rows, thread_id, workspace_id)
        .map(|access| (access, via))
}

/// Whether `user` owns `device` for the relay: its relay owner, and, for a
/// sandbox, still a live member of its org, the org not disabled and the
/// sandbox not deleted (`sandboxes::owner_may_use`). Every owner-only check
/// goes through this.
pub(crate) fn owns_device(conn: &Connection, device: &str, user: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay_devices WHERE id=?1 AND owner_user_id=?2)",
        params![device, user],
        |row| row.get::<_, bool>(0),
    )
    .unwrap_or(false)
        && sandboxes::owner_may_use(conn, device, user)
}

/// Where an answer of `access_detail` comes from: `owner`, `share`, `grant`,
/// `project`, or `orgDevice`.
fn access_source(access: &EffectiveAccess, via: Option<&AccessVia>) -> &'static str {
    if access.kind == "owner" {
        "owner"
    } else if access.share_id.is_some() {
        "share"
    } else if access.grant_id.is_some() || via.is_none() {
        "grant"
    } else {
        match via {
            Some(AccessVia::OrgDevice(_)) => "orgDevice",
            _ => "project",
        }
    }
}

/// Refuses a plain (non-envelope) request to a route whose body is a secret
/// (`access::sealed_body_route`). An extractor, so it runs before the body is
/// read: the Relay never buffers or forwards such a body in the clear.
pub(crate) struct SealedSecretBody;

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for SealedSecretBody {
    type Rejection = axum::response::Response;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let target = parts
            .uri
            .path()
            .split_once("/api/")
            .map(|(_, rest)| format!("/api/{rest}"));
        // The sealed body is the request body (or `x-rcd-sealed` without one).
        let sealed = ["x-rcd-key", "x-rcd-request", "x-rcd-enc"]
            .iter()
            .all(|name| {
                parts
                    .headers
                    .get(*name)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| !value.is_empty())
            });
        if target.is_some_and(|path| pockymoe_protocol::access::sealed_body_route(&path)) && !sealed
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ApiError::new(
                    "encryption_required",
                    "This request carries a secret and must use the encrypted device channel.",
                )),
            )
                .into_response());
        }
        Ok(Self)
    }
}

fn grantee_registration_request(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    let encrypted = ["x-rcd-key", "x-rcd-request", "x-rcd-enc"]
        .iter()
        .all(|name| {
            headers
                .get(*name)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| !value.is_empty())
        });
    pockymoe_protocol::access::grantee_registration_allowed(method.as_str(), path, encrypted)
}

/// Registration has no resource id: any live row lets the device decide whether
/// the assertion belongs to one of its grants or project memberships. Never use
/// this for ordinary routes.
fn registration_access(conn: &Connection, user: &str, device: &str) -> Option<EffectiveAccess> {
    if !load_user_by_id(conn, user).is_some_and(|user| user.enabled == 1) {
        return None;
    }
    let shared = conn
        .query_row(
            "SELECT id,'share', 'thread',thread_id,workspace_id,thread_access,workspace_access
         FROM relay_shares WHERE target_user_id=?1 AND device_id=?2
           AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)
           AND pending=0 AND acceptance_state='accepted'
         UNION ALL
         SELECT id,'grant',scope,thread_id,workspace_id,thread_access,workspace_access
         FROM relay_access_grants WHERE target_user_id=?1 AND device_id=?2
           AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3)
           AND pending=0 AND acceptance_state='accepted'
           -- access::supported_grant_shape: a device grant covers all workspaces.
           AND (scope<>'device' OR workspace_scope='all')
         LIMIT 1",
            params![user, device, now_rfc3339()],
            |row| {
                let id: String = row.get(0)?;
                let share = row.get::<_, String>(1)? == "share";
                Ok(EffectiveAccess {
                    kind: "shared",
                    share_id: share.then(|| id.clone()),
                    grant_id: (!share).then_some(id),
                    scope: row.get(2)?,
                    thread_id: row.get(3)?,
                    workspace_id: row.get(4)?,
                    thread_access: row.get(5)?,
                    workspace_access: row.get(6)?,
                    workspace_scope: None,
                    workspace_ids: Vec::new(),
                    can_create_threads: false,
                    project_id: None,
                    allow_terminal: false,
                    own_profile: false,
                })
            },
        )
        .optional()
        .ok()
        .flatten();
    shared
        .filter(|_| !sandboxes::is_sandbox_device(conn, device))
        .or_else(|| org_access::registration_row(conn, user, device))
        .or_else(|| org_devices::registration_row(conn, user, device))
}

/// The self-verifying org-state push, which org admins may deliver to a device
/// attached to their org even without project access there.
fn org_state_push_request(method: &Method, path: &str, headers: &HeaderMap) -> bool {
    method == Method::PUT
        && path.split('?').next() == Some("/api/transport/org-state")
        && grantee_registration_request(method, path, headers)
}

/// The access a device API request runs with. Only the first steps of
/// [`device_request_access_with`] apply to most requests, so they read cached
/// decisions; the rest reads on the read pool.
async fn device_request_access(
    store: &RelayStore,
    user: &str,
    device: &str,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
) -> Option<EffectiveAccess> {
    let access = store
        .access(
            user,
            device,
            resource_id_from_path(path, "threads").as_deref(),
            resource_id_from_path(path, "workspaces").as_deref(),
        )
        .await;
    if access.as_ref().is_some_and(|access| access.kind == "owner") {
        return access;
    }
    if pockymoe_protocol::access::profile_route(path) {
        return store.profile_access(user, device).await.or(access);
    }
    if access.is_some()
        && !sandboxes::provisioner_route(method.as_str(), path)
        && !sandbox_offers::offer_route(method.as_str(), path)
    {
        return access;
    }
    device_request_access_with(
        &*store.read().await,
        user,
        device,
        method,
        path,
        headers,
        access,
    )
}

/// The rules of [`device_request_access`] after the caller's effective access.
fn device_request_access_with(
    conn: &Connection,
    user: &str,
    device: &str,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
    access: Option<EffectiveAccess>,
) -> Option<EffectiveAccess> {
    if access.as_ref().is_some_and(|access| access.kind == "owner") {
        return access;
    }
    // The caller-scoped profile routes are a route class of their own: only a
    // live `ownProfile` grant on this device reaches them, and the device
    // checks its signed grant again. Other callers keep their access, which
    // `route_acl` refuses there.
    if pockymoe_protocol::access::profile_route(path) {
        return profile_access(conn, user, device).or(access);
    }
    // A provisioner's sandbox paths, for org admins and sandbox assignees
    // (docs/sandboxes.md, Forwarding to P), whatever else they hold there.
    if let Some(access) = sandboxes::provisioner_access(conn, user, device, method.as_str(), path) {
        return Some(access);
    }
    // The friend of a sandbox offer on this host device (docs/environments.md,
    // "Joining an account"), for the offer routes only.
    if access.is_none() || sandbox_offers::offer_route(method.as_str(), path) {
        if let Some(access) =
            sandbox_offers::offer_access(conn, user, device, method.as_str(), path)
        {
            return Some(access);
        }
    }
    access
        .or_else(|| {
            // Runtime metadata (harness list, models) names no thread or workspace;
            // any live share or grant on the device may read it, for example to
            // start a thread in a shared workspace.
            (grantee_registration_request(method, path, headers)
                || pockymoe_protocol::access::shared_runtime_metadata_allowed(
                    method.as_str(),
                    path.split('?').next().unwrap_or(path),
                ))
            .then(|| registration_access(conn, user, device))
            .flatten()
        })
        .or_else(|| {
            (org_state_push_request(method, path, headers)
                && load_user_by_id(conn, user).is_some_and(|user| user.enabled == 1))
            .then(|| org_access::org_state_pusher(conn, user, device))
            .flatten()
        })
}

/// The live, approved grant that gives `user` their own profile on `device`
/// (`own_profile_shape` holds), as the access the profile routes forward with.
fn profile_access(conn: &Connection, user: &str, device: &str) -> Option<EffectiveAccess> {
    if !load_user_by_id(conn, user).is_some_and(|user| user.enabled == 1)
        || sandboxes::is_sandbox_device(conn, device)
    {
        return None;
    }
    let mut stmt = conn
        .prepare(
            "SELECT id,scope,workspace_id,workspace_scope,thread_access,workspace_access
             FROM relay_access_grants
             WHERE target_user_id=?1 AND device_id=?2 AND own_profile=1 AND can_create_threads=1
               AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at>?3) AND pending=0
               AND acceptance_state='accepted'
             ORDER BY CASE scope WHEN 'device' THEN 2 ELSE 1 END DESC, created_at DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map(params![user, device, now_rfc3339()], |row| {
            Ok(EffectiveAccess {
                kind: "shared",
                grant_id: Some(row.get(0)?),
                share_id: None,
                scope: row.get(1)?,
                thread_id: None,
                workspace_id: row.get(2)?,
                workspace_scope: Some(row.get(3)?),
                workspace_ids: Vec::new(),
                thread_access: row.get(4)?,
                workspace_access: row.get(5)?,
                can_create_threads: true,
                project_id: None,
                allow_terminal: false,
                own_profile: true,
            })
        })
        .ok()?;
    let found = rows.flatten().find(|access| {
        pockymoe_protocol::access::own_profile_shape(
            &access.scope,
            &access.thread_access,
            access.can_create_threads,
        ) && pockymoe_protocol::access::supported_grant_shape(
            &access.scope,
            access.workspace_scope.as_deref().unwrap_or("all"),
        )
    });
    found
}

async fn relay_access(
    headers: HeaderMap,
    Query(query): Query<AccessQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let Some(user) = authenticate(&state, &headers, &query.token_query()).await else {
        return unauthorized();
    };
    let Some(device_id) = query.device_id.filter(|value| !value.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "code": "bad_request", "message": "deviceId is required" })),
        )
            .into_response();
    };
    let conn = state.store.read().await;
    if let Some((access, via)) = access_detail(
        &conn,
        &state.store.lineage,
        &user.id,
        &device_id,
        query.thread_id.as_deref(),
        query.workspace_id.as_deref(),
        RowState::Live,
    ) {
        let mut value = access_json(&access);
        value["source"] = json!(access_source(&access, via.as_ref()));
        value["projectId"] = json!(via.as_ref().and_then(AccessVia::project_id));
        value["via"] = via.as_ref().map_or(Value::Null, AccessVia::via);
        return Json(value).into_response();
    }
    if sandboxes::provisioner_reader(&conn, &user.id, &device_id) {
        return Json(json!({
            "kind": "sandbox",
            "source": "sandbox",
            "scope": "sandbox",
            "threadAccess": "none",
            "workspaceAccess": "none",
            "canCreateThreads": false,
            "projectId": null,
            "via": null,
        }))
        .into_response();
    }
    if let Some(refusal) = share_verification::refusal(
        &conn,
        &state.store.lineage,
        &user.id,
        &device_id,
        query.thread_id.as_deref(),
        query.workspace_id.as_deref(),
    ) {
        return refusal;
    }
    if org_access::project_rows(&conn, &user.id, Some(&device_id))
        .iter()
        .any(|row| !row.approved)
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({
                "code": "owner_approval_pending",
                "message": "The device owner has not approved your project membership yet."
            })),
        )
            .into_response();
    }
    (
        StatusCode::FORBIDDEN,
        Json(json!({ "code": "forbidden", "message": "Device access is not allowed." })),
    )
        .into_response()
}

// Portal rows come from one query each: the device's current name (the share's
// snapshot once the device is gone) and the safety-code state are joined in,
// never looked up row by row.
fn relay_shares_for(conn: &Connection, column: &str, user_id: &str) -> Vec<Value> {
    let acceptance_filter = if column == "target_user_id" {
        " AND s.acceptance_state='accepted'"
    } else {
        ""
    };
    let sql = format!(
        "SELECT s.id,s.owner_user_id,s.owner_username,s.target_user_id,s.target_username,s.device_id,
                COALESCE(d.name,s.device_name),
                s.thread_id,s.thread_title,s.workspace_id,s.workspace_label,s.label,s.thread_access,
                s.workspace_access,s.created_at,s.revoked_at,s.expires_at,s.pending,s.verified_at,
                s.acceptance_state,s.accepted_at,s.declined_at
         FROM relay_shares s LEFT JOIN relay_devices d ON d.id=s.device_id
         WHERE s.{column}=?1 AND s.revoked_at IS NULL{acceptance_filter}
           AND (s.expires_at IS NULL OR s.expires_at>?2) ORDER BY s.created_at DESC"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    let mut rows: Vec<Value> = stmt.query_map(params![user_id, now_rfc3339()], |row| {
        Ok(json!({
            "id": row.get::<_, String>(0)?,
            "ownerUserId": row.get::<_, String>(1)?,
            "ownerUsername": row.get::<_, Option<String>>(2)?.unwrap_or_else(|| "unknown".to_string()),
            "targetUserId": row.get::<_, String>(3)?,
            "targetUsername": row.get::<_, Option<String>>(4)?.unwrap_or_else(|| "unknown".to_string()),
            "deviceId": row.get::<_, String>(5)?,
            "deviceName": row.get::<_, Option<String>>(6)?.unwrap_or_else(|| "Pockymoe device".to_string()),
            "threadId": row.get::<_, String>(7)?,
            "threadTitle": row.get::<_, Option<String>>(8)?,
            "workspaceId": row.get::<_, Option<String>>(9)?,
            "workspaceLabel": row.get::<_, Option<String>>(10)?,
            "label": row.get::<_, Option<String>>(11)?,
            "threadAccess": row.get::<_, String>(12)?,
            "workspaceAccess": row.get::<_, String>(13)?,
            "createdAt": row.get::<_, String>(14)?,
            "revokedAt": row.get::<_, Option<String>>(15)?,
            "expiresAt": row.get::<_, Option<String>>(16)?,
            "pending": row.get::<_, i64>(17)? != 0,
            "verifiedAt": row.get::<_, Option<String>>(18)?,
            "acceptanceState": row.get::<_, String>(19)?,
            "acceptedAt": row.get::<_, Option<String>>(20)?,
            "declinedAt": row.get::<_, Option<String>>(21)?
        }))
    })
    .ok()
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default();
    share_activity::attach(conn, "share", &mut rows);
    rows
}

fn relay_grants_for(conn: &Connection, column: &str, user_id: &str) -> Vec<Value> {
    let acceptance_filter = if column == "target_user_id" {
        " AND g.acceptance_state='accepted'"
    } else {
        ""
    };
    let sql = format!(
        "SELECT g.id,g.owner_user_id,g.owner_username,g.target_user_id,g.target_username,g.device_id,
                COALESCE(d.name,g.device_name),
                g.scope,g.thread_id,g.thread_title,g.workspace_id,g.workspace_label,g.workspace_scope,
                g.workspace_ids,g.label,g.thread_access,g.workspace_access,g.can_create_threads,
                g.created_at,g.revoked_at,g.expires_at,g.pending,g.verified_at,
                g.acceptance_state,g.accepted_at,g.declined_at,g.own_profile
         FROM relay_access_grants g LEFT JOIN relay_devices d ON d.id=g.device_id
         WHERE g.{column}=?1 AND g.revoked_at IS NULL{acceptance_filter}
           AND (g.expires_at IS NULL OR g.expires_at>?2) ORDER BY g.created_at DESC"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    let mut rows: Vec<Value> = stmt.query_map(params![user_id, now_rfc3339()], |row| {
        let workspace_ids: String = row.get(13)?;
        Ok(json!({
            "id": row.get::<_, String>(0)?,
            "ownerUserId": row.get::<_, String>(1)?,
            "ownerUsername": row.get::<_, Option<String>>(2)?.unwrap_or_else(|| "unknown".to_string()),
            "targetUserId": row.get::<_, String>(3)?,
            "targetUsername": row.get::<_, Option<String>>(4)?.unwrap_or_else(|| "unknown".to_string()),
            "deviceId": row.get::<_, String>(5)?,
            "deviceName": row.get::<_, Option<String>>(6)?.unwrap_or_else(|| "Pockymoe device".to_string()),
            "scope": row.get::<_, String>(7)?,
            "threadId": row.get::<_, Option<String>>(8)?,
            "threadTitle": row.get::<_, Option<String>>(9)?,
            "workspaceId": row.get::<_, Option<String>>(10)?,
            "workspaceLabel": row.get::<_, Option<String>>(11)?,
            "workspaceScope": row.get::<_, String>(12)?,
            "workspaceIds": serde_json::from_str::<Vec<String>>(&workspace_ids).unwrap_or_default(),
            "label": row.get::<_, Option<String>>(14)?,
            "threadAccess": row.get::<_, String>(15)?,
            "workspaceAccess": row.get::<_, String>(16)?,
            "canCreateThreads": row.get::<_, i64>(17)? == 1,
            "createdAt": row.get::<_, String>(18)?,
            "revokedAt": row.get::<_, Option<String>>(19)?,
            "expiresAt": row.get::<_, Option<String>>(20)?,
            "pending": row.get::<_, i64>(21)? != 0,
            "verifiedAt": row.get::<_, Option<String>>(22)?,
            "acceptanceState": row.get::<_, String>(23)?,
            "acceptedAt": row.get::<_, Option<String>>(24)?,
            "declinedAt": row.get::<_, Option<String>>(25)?,
            "ownProfile": row.get::<_, i64>(26)? == 1
        }))
    })
    .ok()
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default();
    share_activity::attach(conn, "grant", &mut rows);
    rows
}

async fn portal(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let Some(user) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let (shared_with_me, shared_by_me, grants_with_me, grants_by_me) = {
        let mut lists = {
            let conn = state.store.read().await;
            [
                relay_shares_for(&conn, "target_user_id", &user.id),
                relay_shares_for(&conn, "owner_user_id", &user.id),
                relay_grants_for(&conn, "target_user_id", &user.id),
                relay_grants_for(&conn, "owner_user_id", &user.id),
            ]
        };
        // Presence comes from the live sockets and their last frames (see
        // `presence`), read after the database lock is released and only as
        // long as it takes to look up the listed devices.
        let sockets = state.sockets.read().await;
        for list in &mut lists {
            share_presence::mark_connected(|device| state.presence.online(&sockets, device), list);
        }
        drop(sockets);
        let [incoming, outgoing, incoming_grants, outgoing_grants] = lists;
        (incoming, outgoing, incoming_grants, outgoing_grants)
    };
    let shared_devices_with_me: Vec<Value> = grants_with_me
        .iter()
        .filter(|grant| grant.get("scope").and_then(Value::as_str) == Some("device"))
        .cloned()
        .collect();
    let mut shared_threads_with_me = shared_with_me.clone();
    shared_threads_with_me.extend(
        grants_with_me
            .iter()
            .filter(|grant| grant.get("scope").and_then(Value::as_str) != Some("device"))
            .cloned(),
    );
    Json(json!({
        "user": user_json(&user),
        "devices": list_user_devices(&state, &user.id).await,
        "projectDevices": project_devices(&state, &user.id).await,
        "orgDevices": accessible_org_devices(&state, &user.id).await,
        "sharedWithMe": shared_with_me,
        "sharedByMe": shared_by_me,
        "sharedDevicesWithMe": shared_devices_with_me,
        "sharedThreadsWithMe": shared_threads_with_me,
        "grantsByMe": grants_by_me
    }))
    .into_response()
}

#[derive(Deserialize)]
struct CreateDeviceInput {
    name: String,
}

async fn create_device(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateDeviceInput>,
) -> impl IntoResponse {
    let user = {
        let conn = state.store.conn.lock().await;
        authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    };
    let Some(user) = user else {
        return unauthorized();
    };
    {
        let conn = state.store.conn.lock().await;
        let token = extract_session_token(&headers, &query).unwrap_or_default();
        if !auth_factors::recent(&conn, &token) {
            return (
                StatusCode::FORBIDDEN,
                Json(ApiError::new(
                    "reauthentication_required",
                    "Authenticate again to create a device",
                )),
            )
                .into_response();
        }
    }
    let name = body.name.trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new("bad_request", "Device name is required")),
        )
            .into_response();
    }
    let id = Uuid::new_v4().to_string();
    let mut token_bytes = [0_u8; 24];
    OsRng.fill_bytes(&mut token_bytes);
    let token = format!(
        "rcd_{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token_bytes)
    );
    let created_at = now_rfc3339();
    let token_preview = preview_token(&token);
    let token_hash = hash_device_token(&token);
    {
        let conn = state.store.conn.lock().await;
        let Ok(tx) = conn.unchecked_transaction() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        if tx
            .execute(
                "INSERT INTO relay_devices
                 (id,owner_user_id,name,token,token_hash,token_preview,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    id,
                    user.id,
                    name,
                    Option::<String>::None,
                    token_hash,
                    token_preview.clone(),
                    created_at
                ],
            )
            .map_err(anyhow::Error::from)
            .and_then(|_| device_tokens::save(&tx, &state.store.session_secret, &id, &token))
            .and_then(|_| tx.commit().map_err(anyhow::Error::from))
            .is_err()
        {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError::new("internal", "Failed to create device")),
            )
                .into_response();
        }
        security::audit(&conn, Some(&user.id), "device.created", Some(&id));
    }
    Json(json!({
        "device": device_json(DeviceJsonInput {
            id: &id,
            owner_user_id: &user.id,
            name,
            created_at: &created_at,
            token: Some(&token),
            token_preview: Some(&token_preview),
            shared_control: false,
        }),
        "token": token
    }))
    .into_response()
}

#[derive(Deserialize)]
struct RenameDeviceInput {
    name: String,
}

async fn rename_device(
    Path(device_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<RenameDeviceInput>,
) -> Response {
    let user_id = {
        let conn = state.store.conn.lock().await;
        let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
        else {
            return unauthorized();
        };
        let owner = conn
            .query_row(
                "SELECT owner_user_id FROM relay_devices WHERE id=?1",
                [&device_id],
                |row| row.get::<_, String>(0),
            )
            .optional();
        match owner {
            Ok(Some(owner))
                if owner == user.id && sandboxes::owner_may_use(&conn, &device_id, &user.id) => {}
            Ok(Some(_)) => {
                return (
                    StatusCode::FORBIDDEN,
                    Json(ApiError::new(
                        "forbidden",
                        "Only the device owner can rename this device",
                    )),
                )
                    .into_response()
            }
            Ok(None) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(ApiError::new("not_found", "Device not found")),
                )
                    .into_response()
            }
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
        let name = body.name.trim();
        if body.name.chars().any(char::is_control) || !(1..=64).contains(&name.chars().count()) {
            return (
                StatusCode::BAD_REQUEST,
                Json(ApiError::new(
                    "bad_request",
                    "Device name must contain 1–64 characters and no control characters",
                )),
            )
                .into_response();
        }
        match conn.execute(
            "UPDATE relay_devices SET name=?1 WHERE id=?2 AND owner_user_id=?3",
            params![name, device_id, user.id],
        ) {
            Ok(1) => {}
            Ok(_) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(ApiError::new("not_found", "Device not found")),
                )
                    .into_response()
            }
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
        security::audit(&conn, Some(&user.id), "device.renamed", Some(&device_id));
        user.id
    };
    // Use the collection serializer, preserving live presence and hosted fields.
    match list_user_devices(&state, &user_id)
        .await
        .into_iter()
        .find(|device| device["id"] == device_id)
    {
        Some(device) => Json(device).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Device not found")),
        )
            .into_response(),
    }
}

pub(crate) async fn delete_device(
    Path(device_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let user = {
        let conn = state.store.conn.lock().await;
        authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    };
    let Some(user) = user else {
        return unauthorized();
    };
    let conn = state.store.conn.lock().await;
    // A sandbox device is deleted only through its sandbox, whoever asks.
    if sandboxes::is_sandbox_device(&conn, &device_id) {
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "sandbox_device",
                "This device is an organization's sandbox; delete it from the sandbox",
            )),
        )
            .into_response();
    }
    // A failed delete is not "not found": the device would stay listed while
    // the page said it was gone. A provisioner's designation is retired in
    // the same transaction, rotating the sandbox tokens it holds.
    let deleted = match (|| -> std::result::Result<(usize, Vec<sandboxes::Retired>), String> {
        let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
        let owned: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM relay_devices WHERE id=?1 AND owner_user_id=?2)",
                params![device_id, user.id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let retired = if owned {
            sandboxes::retire_devices(
                &tx,
                &state.store.session_secret,
                std::slice::from_ref(&device_id),
            )
            .map_err(|_| "retire".to_string())?
        } else {
            Vec::new()
        };
        let deleted = tx
            .execute(
                "DELETE FROM relay_devices WHERE id=?1 AND owner_user_id=?2",
                params![device_id, user.id],
            )
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok((deleted, retired))
    })() {
        Ok((deleted, retired)) => {
            for (org, former, rotated) in retired {
                sandboxes::after_retired(&state, &org, former, rotated);
                org_access::schedule_org_push(&state, &org);
            }
            deleted
        }
        Err(error) => {
            tracing::error!(%error, "could not delete a device");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError::new("internal", "Failed to remove device")),
            )
                .into_response();
        }
    };
    if deleted == 0 {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Device not found")),
        )
            .into_response();
    }
    security::audit(&conn, Some(&user.id), "device.deleted", Some(&device_id));
    drop(conn);
    if let Some(socket) = state.sockets.write().await.remove(&device_id) {
        state
            .metrics
            .disconnected(socket.connection_id, metrics::EndReason::Deleted);
    }
    Json(json!({ "id": device_id })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateShareInput {
    #[serde(alias = "targetUsername")]
    target_identifier: Option<String>,
    device_id: Option<String>,
    thread_id: Option<String>,
    thread_title: Option<String>,
    workspace_id: Option<String>,
    workspace_label: Option<String>,
    label: Option<String>,
    thread_access: Option<String>,
    workspace_access: Option<String>,
    expires_at: Option<String>,
}

async fn create_share(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateShareInput>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let target_identifier = body
        .target_identifier
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let device_id = body.device_id.unwrap_or_default();
    let thread_id = body.thread_id.unwrap_or_default();
    if target_identifier.is_empty() || device_id.is_empty() || thread_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "targetIdentifier, deviceId and threadId are required",
            )),
        )
            .into_response();
    }
    if sandboxes::is_sandbox_device(&conn, &device_id) {
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "sandbox_device",
                "A sandbox is shared through its organization's projects, not shares or grants",
            )),
        )
            .into_response();
    }
    let device_name: Option<String> = owns_device(&conn, &device_id, &owner.id)
        .then(|| {
            conn.query_row(
                "SELECT name FROM relay_devices WHERE id=?1",
                params![device_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
        })
        .flatten();
    let Some(device_name) = device_name else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Device not found")),
        )
            .into_response();
    };
    let target: Option<(String, String)> = conn
        .query_row(
            "SELECT id,username FROM relay_users
             WHERE enabled=1 AND (username=?1 OR email=?1)",
            params![target_identifier],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((target_id, target_username)) = target else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Target user not found")),
        )
            .into_response();
    };
    if target_id == owner.id {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "You cannot share a session with yourself",
            )),
        )
            .into_response();
    }
    let fields = share_input::thread_access(body.thread_access.as_deref()).and_then(|thread| {
        Ok((
            thread,
            share_input::workspace_access(body.workspace_access.as_deref())?,
            share_input::expiry(body.expires_at.as_deref())?,
        ))
    });
    let (thread_access, workspace_access, expires_at) = match fields {
        Ok(fields) => fields,
        Err(invalid) => return invalid.into_response(),
    };
    let id = Uuid::new_v4().to_string();
    let created_at = now_rfc3339();
    // The row is written in its final state: a share that waits for the
    // safety-code check never exists, even briefly, as an active one.
    let created = share_verification::insert_new(&conn, false, &owner.id, |tx, pending| {
        tx.execute(
            "INSERT INTO relay_shares
         (id,owner_user_id,owner_username,target_user_id,target_username,device_id,device_name,
          thread_id,thread_title,workspace_id,workspace_label,label,thread_access,workspace_access,
          created_at,revoked_at,expires_at,pending,acceptance_state)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,NULL,?16,?17,'pending')",
            params![
                id,
                owner.id,
                owner.username,
                target_id,
                target_username,
                device_id,
                device_name,
                thread_id,
                body.thread_title,
                body.workspace_id,
                body.workspace_label,
                body.label,
                thread_access,
                workspace_access,
                created_at,
                expires_at,
                pending,
            ],
        )
    });
    let pending = match created {
        Ok(pending) => pending,
        Err(response) => return *response,
    };
    security::audit(&conn, Some(&owner.id), "share.created", Some(&id));
    Json(json!({
        "pending": pending,
        "acceptanceState": "pending",
        "acceptedAt": Value::Null,
        "declinedAt": Value::Null,
        "id": id,
        "ownerUserId": owner.id,
        "ownerUsername": owner.username,
        "targetUserId": target_id,
        "targetUsername": target_username,
        "deviceId": device_id,
        "deviceName": device_name,
        "threadId": thread_id,
        "threadTitle": body.thread_title,
        "workspaceId": body.workspace_id,
        "workspaceLabel": body.workspace_label,
        "label": body.label,
        "threadAccess": thread_access,
        "workspaceAccess": workspace_access,
        "createdAt": created_at,
        "revokedAt": Value::Null,
        "expiresAt": expires_at
    }))
    .into_response()
}

// Omitted PATCH fields preserve the row; explicit null restores nullable values.
// This distinction is needed when rolling back an edit after a device grant fails.
fn nullable_patch_string<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateShareInput {
    #[serde(default, deserialize_with = "nullable_patch_string")]
    thread_title: Option<Option<String>>,
    thread_access: Option<String>,
    workspace_access: Option<String>,
    #[serde(default, deserialize_with = "nullable_patch_string")]
    workspace_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_patch_string")]
    workspace_label: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_patch_string")]
    label: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_patch_string")]
    expires_at: Option<Option<String>>,
}

async fn update_share(
    Path(share_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdateShareInput>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let owned = conn
        .query_row(
            "SELECT 1 FROM relay_shares WHERE id=?1 AND owner_user_id=?2 AND revoked_at IS NULL",
            params![share_id, owner.id],
            |_| Ok(()),
        )
        .optional()
        .ok()
        .flatten()
        .is_some();
    if !owned {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Share not found")),
        )
            .into_response();
    }
    let mut patch = share_input::Patch::new();
    let fields = (|| -> std::result::Result<(), share_input::Invalid> {
        if let Some(thread_title) = body.thread_title {
            patch.set("thread_title", thread_title);
        }
        if let Some(access) = body.thread_access.as_deref() {
            patch.set(
                "thread_access",
                share_input::thread_access(Some(access))?.to_owned(),
            );
        }
        if let Some(access) = body.workspace_access.as_deref() {
            patch.set(
                "workspace_access",
                share_input::workspace_access(Some(access))?.to_owned(),
            );
        }
        if let Some(workspace_id) = body.workspace_id {
            patch.set("workspace_id", workspace_id);
        }
        if let Some(workspace_label) = body.workspace_label {
            patch.set("workspace_label", workspace_label);
        }
        if let Some(label) = body.label {
            patch.set("label", label);
        }
        if let Some(expires_at) = body.expires_at {
            patch.set("expires_at", share_input::expiry(expires_at.as_deref())?);
        }
        Ok(())
    })();
    if let Err(invalid) = fields {
        return invalid.into_response();
    }
    share_input::patch_response(
        patch.apply(&conn, "relay_shares", &share_id, &owner.id),
        &share_id,
        "Share not found",
    )
}

async fn revoke_share(
    Path(share_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let revoked_at = now_rfc3339();
    let changed = conn
        .execute(
            "UPDATE relay_shares SET revoked_at=?1 WHERE id=?2 AND owner_user_id=?3",
            params![revoked_at, share_id, owner.id],
        )
        .unwrap_or(0);
    if changed == 0 {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Share not found")),
        )
            .into_response();
    }
    security::audit(&conn, Some(&owner.id), "share.revoked", Some(&share_id));
    Json(json!({ "id": share_id, "revokedAt": revoked_at })).into_response()
}

async fn leave_share(
    Path(share_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    leave_access(&state, &headers, &query, "relay_shares", &share_id).await
}

async fn leave_grant(
    Path(grant_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    leave_access(&state, &headers, &query, "relay_access_grants", &grant_id).await
}

/// The recipient gives up a share or grant made to them. It ends like a revoke
/// from the owner, at the relay; a protected device keeps the owner's signed
/// grant until the owner removes it, but the relay no longer forwards for it.
async fn leave_access(
    state: &AppState,
    headers: &HeaderMap,
    query: &TokenQuery,
    table: &'static str,
    id: &str,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, headers, query) else {
        return unauthorized();
    };
    let revoked_at = now_rfc3339();
    let changed = conn
        .execute(
            &format!("UPDATE {table} SET revoked_at=?1 WHERE id=?2 AND target_user_id=?3 AND revoked_at IS NULL"),
            params![revoked_at, id, user.id],
        )
        .unwrap_or(0);
    if changed == 0 {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Shared access not found")),
        )
            .into_response();
    }
    security::audit(&conn, Some(&user.id), "shared_access_left", Some(id));
    Json(json!({ "id": id, "revokedAt": revoked_at })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateGrantInput {
    #[serde(alias = "targetUsername")]
    target_identifier: Option<String>,
    device_id: Option<String>,
    scope: Option<String>,
    thread_id: Option<String>,
    workspace_id: Option<String>,
    /// Shown to both sides for a workspace grant; the device never reads it.
    workspace_label: Option<String>,
    workspace_scope: Option<String>,
    workspace_ids: Option<Vec<String>>,
    label: Option<String>,
    thread_access: Option<String>,
    workspace_access: Option<String>,
    can_create_threads: Option<bool>,
    /// The recipient's own profile on the device (`access::own_profile_shape`).
    own_profile: Option<bool>,
    expires_at: Option<String>,
}

async fn create_grant(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateGrantInput>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let target_identifier = body
        .target_identifier
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let device_id = body.device_id.unwrap_or_default();
    let fields = share_input::scope(body.scope.as_deref()).and_then(|scope| {
        let workspace_scope = share_input::workspace_scope(body.workspace_scope.as_deref())?;
        share_input::grant_shape(scope, workspace_scope)?;
        Ok((
            scope,
            workspace_scope,
            share_input::thread_access(body.thread_access.as_deref())?,
            share_input::workspace_access(body.workspace_access.as_deref())?,
            share_input::expiry(body.expires_at.as_deref())?,
        ))
    });
    let (scope, workspace_scope, thread_access, workspace_access, expires_at) = match fields {
        Ok(fields) => fields,
        Err(invalid) => return invalid.into_response(),
    };
    let can_create_threads = body.can_create_threads.unwrap_or(false);
    let own_profile = body.own_profile.unwrap_or(false);
    if target_identifier.is_empty() || device_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "targetIdentifier and deviceId are required",
            )),
        )
            .into_response();
    }
    if (scope == "thread" && body.thread_id.as_deref().unwrap_or_default().is_empty())
        || (scope == "workspace" && body.workspace_id.as_deref().unwrap_or_default().is_empty())
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "The selected grant scope requires its resource id",
            )),
        )
            .into_response();
    }
    if sandboxes::is_sandbox_device(&conn, &device_id) {
        return (
            StatusCode::CONFLICT,
            Json(ApiError::new(
                "sandbox_device",
                "A sandbox is shared through its organization's projects, not shares or grants",
            )),
        )
            .into_response();
    }
    let device_name: Option<String> = owns_device(&conn, &device_id, &owner.id)
        .then(|| {
            conn.query_row(
                "SELECT name FROM relay_devices WHERE id=?1",
                params![device_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten()
        })
        .flatten();
    let Some(device_name) = device_name else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Device not found")),
        )
            .into_response();
    };
    let target: Option<(String, String)> = conn
        .query_row(
            "SELECT id,username FROM relay_users WHERE enabled=1 AND (username=?1 OR email=?1)",
            params![target_identifier],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((target_id, target_username)) = target else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Target user not found")),
        )
            .into_response();
    };
    if target_id == owner.id {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new(
                "bad_request",
                "You cannot grant access to yourself",
            )),
        )
            .into_response();
    }
    if own_profile {
        if let Err(invalid) = share_input::own_profile(
            scope,
            thread_access,
            can_create_threads,
            share_input::device_protected(&conn, &device_id),
        ) {
            return invalid.into_response();
        }
    }
    let id = Uuid::new_v4().to_string();
    let created_at = now_rfc3339();
    let workspace_ids = serde_json::to_string(&body.workspace_ids.clone().unwrap_or_default())
        .unwrap_or_else(|_| "[]".to_string());
    let created = share_verification::insert_new(&conn, true, &owner.id, |tx, pending| {
        tx.execute(
        "INSERT INTO relay_access_grants
         (id,owner_user_id,owner_username,target_user_id,target_username,device_id,device_name,
          scope,thread_id,thread_title,workspace_id,workspace_label,workspace_scope,workspace_ids,label,
          thread_access,workspace_access,can_create_threads,created_at,revoked_at,expires_at,pending,acceptance_state,
          own_profile)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,NULL,?10,?19,?11,?12,?13,?14,?15,?16,?17,NULL,?18,?20,'pending',?21)",
        params![
            id,
            owner.id,
            owner.username,
            target_id,
            target_username,
            device_id,
            device_name,
            scope,
            body.thread_id,
            body.workspace_id,
            workspace_scope,
            workspace_ids,
            body.label,
            thread_access,
            workspace_access,
            can_create_threads as i64,
            created_at,
            expires_at,
            body.workspace_label,
            pending,
            own_profile as i64,
        ],
    )
    });
    let pending = match created {
        Ok(pending) => pending,
        Err(response) => return *response,
    };
    security::audit(&conn, Some(&owner.id), "grant.created", Some(&id));
    Json(json!({ "id": id, "pending": pending, "acceptanceState": "pending", "acceptedAt": Value::Null, "declinedAt": Value::Null })).into_response()
}

async fn list_grants(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let Some(owner) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let conn = state.store.read().await;
    let mut stmt = conn
        .prepare(
            "SELECT id,target_username,device_id,scope,thread_id,thread_access,created_at
                  FROM relay_access_grants WHERE owner_user_id=?1 AND revoked_at IS NULL",
        )
        .expect("stmt");
    let grants: Vec<Value> = stmt
        .query_map(params![owner.id], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "targetUsername": row.get::<_, String>(1)?,
                "deviceId": row.get::<_, String>(2)?,
                "scope": row.get::<_, String>(3)?,
                "threadId": row.get::<_, Option<String>>(4)?,
                "threadAccess": row.get::<_, String>(5)?,
                "createdAt": row.get::<_, String>(6)?
            }))
        })
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    Json(json!({ "grants": grants })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateGrantInput {
    thread_access: Option<String>,
    workspace_access: Option<String>,
    can_create_threads: Option<bool>,
    own_profile: Option<bool>,
    workspace_scope: Option<String>,
    workspace_ids: Option<Vec<String>>,
    #[serde(default, deserialize_with = "nullable_patch_string")]
    label: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_patch_string")]
    expires_at: Option<Option<String>>,
}

async fn update_grant(
    Path(grant_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    Json(body): Json<UpdateGrantInput>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    type Current = (String, String, String, String, bool, bool);
    let current: Option<Current> = match conn
        .query_row(
            "SELECT scope,workspace_scope,device_id,thread_access,can_create_threads,own_profile
             FROM relay_access_grants
             WHERE id=?1 AND owner_user_id=?2 AND revoked_at IS NULL",
            params![grant_id, owner.id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get::<_, i64>(4)? == 1,
                    row.get::<_, i64>(5)? == 1,
                ))
            },
        )
        .optional()
    {
        Ok(current) => current,
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let Some((
        scope,
        current_workspace_scope,
        device_id,
        current_thread_access,
        current_can_create,
        current_own_profile,
    )) = current
    else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Grant not found")),
        )
            .into_response();
    };
    let mut patch = share_input::Patch::new();
    let fields = (|| -> std::result::Result<(), share_input::Invalid> {
        let thread_access = match body.thread_access.as_deref() {
            Some(access) => {
                let access = share_input::thread_access(Some(access))?;
                patch.set("thread_access", access.to_owned());
                access
            }
            None => current_thread_access.as_str(),
        };
        if let Some(access) = body.workspace_access.as_deref() {
            patch.set(
                "workspace_access",
                share_input::workspace_access(Some(access))?.to_owned(),
            );
        }
        if let Some(can) = body.can_create_threads {
            patch.set("can_create_threads", i64::from(can));
        }
        if let Some(own) = body.own_profile {
            patch.set("own_profile", i64::from(own));
        }
        // The edited row as a whole must still be able to carry the profile;
        // an edit that narrows it names `ownProfile: false` too.
        if body.own_profile.unwrap_or(current_own_profile) {
            share_input::own_profile(
                &scope,
                thread_access,
                body.can_create_threads.unwrap_or(current_can_create),
                share_input::device_protected(&conn, &device_id),
            )?;
        }
        let workspace_scope = match body.workspace_scope.as_deref() {
            Some(value) => {
                let value = share_input::workspace_scope(Some(value))?;
                patch.set("workspace_scope", value.to_owned());
                value
            }
            None => current_workspace_scope.as_str(),
        };
        share_input::grant_shape(&scope, workspace_scope)?;
        if let Some(ids) = body.workspace_ids {
            let ids = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_string());
            patch.set("workspace_ids", ids);
        }
        if let Some(label) = body.label {
            patch.set("label", label);
        }
        if let Some(expires_at) = body.expires_at {
            patch.set("expires_at", share_input::expiry(expires_at.as_deref())?);
        }
        Ok(())
    })();
    if let Err(invalid) = fields {
        return invalid.into_response();
    }
    share_input::patch_response(
        patch.apply(&conn, "relay_access_grants", &grant_id, &owner.id),
        &grant_id,
        "Grant not found",
    )
}

async fn revoke_grant(
    Path(grant_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let conn = state.store.conn.lock().await;
    let Some(owner) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let revoked_at = now_rfc3339();
    let changed = conn
        .execute(
            "UPDATE relay_access_grants SET revoked_at=?1 WHERE id=?2 AND owner_user_id=?3",
            params![revoked_at, grant_id, owner.id],
        )
        .unwrap_or(0);
    if changed == 0 {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Grant not found")),
        )
            .into_response();
    }
    security::audit(&conn, Some(&owner.id), "grant.revoked", Some(&grant_id));
    Json(json!({ "id": grant_id, "revokedAt": revoked_at })).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresenceQuery {
    #[serde(flatten)]
    auth: TokenQuery,
    thread_id: Option<String>,
    workspace_id: Option<String>,
    /// `1` or `true`: the browser went to this device; check it once (shared
    /// and rate limited, see `presence`) instead of answering from the cache.
    probe: Option<String>,
}

async fn device_presence(
    Path(device_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<PresenceQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let allowed = match authenticate(&state, &headers, &query.auth).await {
        None => false,
        Some(user) => {
            let (thread, workspace) = (query.thread_id.as_deref(), query.workspace_id.as_deref());
            state
                .store
                .access(&user.id, &device_id, thread, workspace)
                .await
                .is_some()
                // A share that waits for the safety-code check still shows
                // whether its device is online.
                || pending_access(
                    &*state.store.read().await,
                    &state.store.lineage,
                    &user.id,
                    &device_id,
                    thread,
                    workspace,
                )
                .is_some()
        }
    };
    if !allowed {
        return unauthorized();
    }
    // Only reachability, including to thread-only guests; reading it never
    // reaches the device, and a probe never drops the tunnel.
    let force = matches!(query.probe.as_deref(), Some("1" | "true"));
    let probed = if force {
        presence::probe(&state, &device_id).await
    } else {
        None
    };
    let connected = match probed {
        Some(connected) => connected,
        None => state
            .presence
            .online(&*state.sockets.read().await, &device_id),
    };
    (
        [("cache-control", "no-store")],
        Json(json!({ "connected": connected, "probed": probed.is_some() })),
    )
        .into_response()
}

async fn device_healthz(
    Path(device_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let allowed = match authenticate(&state, &headers, &query).await {
        Some(user) => state
            .store
            .access(&user.id, &device_id, None, None)
            .await
            .is_some(),
        None => false,
    };
    if !allowed {
        return unauthorized();
    }
    forward_device(
        state,
        device_id,
        "GET".into(),
        "/healthz".into(),
        None,
        None,
        json!({}),
    )
    .await
}

/// Who the relay authorized. A device that is not bound to an account key relies
/// on these, for example to show who sent a prompt; a bound device ignores them.
fn insert_actor(
    headers: &mut serde_json::Map<String, Value>,
    user_id: &str,
    username: &str,
    access: &EffectiveAccess,
) {
    headers.insert("x-rcd-file-actor".into(), json!(user_id));
    headers.insert(
        "x-rcd-actor-owner".into(),
        json!(if access.kind == "owner" { "1" } else { "0" }),
    );
    headers.insert("x-rcd-actor-name".into(), json!(username));
}

async fn device_api(
    Path((device_id, rest)): Path<(String, String)>,
    method: Method,
    uri: Uri,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    _sealed: SealedSecretBody,
    body: Bytes,
) -> impl IntoResponse {
    let path = relay_api_target_path(&rest, &uri);
    let (user_id, username, access) = {
        let Some(user) = authenticate(&state, &headers, &query).await else {
            return unauthorized();
        };
        match device_request_access(&state.store, &user.id, &device_id, &method, &path, &headers)
            .await
        {
            Some(access) => (user.id, user.username, access),
            // Shared access that waits for the owner's safety-code check says so.
            None => {
                return share_verification::path_refusal(
                    &*state.store.read().await,
                    &state.store.lineage,
                    &user.id,
                    &device_id,
                    &path,
                )
                .unwrap_or_else(unauthorized)
            }
        }
    };
    if !relay_target_allowed(&path)
        || !(access_allows(&access, &method, &path)
            || grantee_registration_request(&method, &path, &headers))
    {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                "forbidden",
                "This relay session does not allow that operation",
            )),
        )
            .into_response();
    }
    let mut forwarded_headers = [
        header::CONTENT_TYPE,
        header::ACCEPT,
        header::RANGE,
        "x-rcd-key".parse().unwrap(),
        "x-rcd-request".parse().unwrap(),
        "x-rcd-enc".parse().unwrap(),
        "x-rcd-sealed".parse().unwrap(),
        "x-rcd-resource".parse().unwrap(),
        "x-rcd-session".parse().unwrap(),
        "x-rcd-signature".parse().unwrap(),
    ]
    .into_iter()
    .filter_map(|name| {
        headers
            .get(&name)
            .and_then(|value| value.to_str().ok())
            .map(|value| (name.as_str().to_string(), Value::String(value.to_string())))
    })
    .collect::<serde_json::Map<String, Value>>();
    insert_actor(&mut forwarded_headers, &user_id, &username, &access);
    let (body, body_encoding) = encode_relay_request_body(&body);
    let response = forward_device(
        state.clone(),
        device_id.clone(),
        method.as_str().to_string(),
        path.clone(),
        body,
        body_encoding,
        Value::Object(forwarded_headers),
    )
    .await;
    share_activity::record_response(&state, &access, &user_id, &method, &path, response.status())
        .await;
    sandboxes::note_lifecycle(
        &state,
        &user_id,
        &device_id,
        &method,
        &path,
        response.status(),
    )
    .await;
    response
}

async fn relay_api_compat(
    Path(rest): Path<String>,
    method: Method,
    uri: Uri,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    _sealed: SealedSecretBody,
    body: Bytes,
) -> impl IntoResponse {
    let path = relay_api_target_path(&rest, &uri);
    let mut connected_device_ids: Vec<String> =
        state.sockets.read().await.keys().cloned().collect();
    let Some(user) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let resolved = {
        let conn = state.store.read().await;
        if let Ok(mut stmt) = conn.prepare("SELECT id FROM relay_devices ORDER BY created_at") {
            if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
                for id in rows.flatten() {
                    if !connected_device_ids.contains(&id) {
                        connected_device_ids.push(id);
                    }
                }
            }
        };
        // Every device, so not through the cache.
        connected_device_ids.iter().find_map(|device_id| {
            let access = effective_access(
                &conn,
                &state.store.lineage,
                &user.id,
                device_id,
                resource_id_from_path(&path, "threads").as_deref(),
                resource_id_from_path(&path, "workspaces").as_deref(),
            );
            device_request_access_with(&conn, &user.id, device_id, &method, &path, &headers, access)
                .map(|access| {
                    (
                        device_id.clone(),
                        user.id.clone(),
                        user.username.clone(),
                        access,
                    )
                })
        })
    };
    let Some((device_id, user_id, username, access)) = resolved else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError::new(
                "service_unavailable",
                "No accessible supervisor is connected to this relay",
            )),
        )
            .into_response();
    };
    if !relay_target_allowed(&path)
        || !(access_allows(&access, &method, &path)
            || grantee_registration_request(&method, &path, &headers))
    {
        return (
            StatusCode::FORBIDDEN,
            Json(ApiError::new(
                "forbidden",
                "This relay session does not allow that operation",
            )),
        )
            .into_response();
    }
    let mut forwarded_headers = [
        header::CONTENT_TYPE,
        header::ACCEPT,
        header::RANGE,
        "x-rcd-key".parse().unwrap(),
        "x-rcd-request".parse().unwrap(),
        "x-rcd-enc".parse().unwrap(),
        "x-rcd-sealed".parse().unwrap(),
        "x-rcd-resource".parse().unwrap(),
        "x-rcd-session".parse().unwrap(),
        "x-rcd-signature".parse().unwrap(),
    ]
    .into_iter()
    .filter_map(|name| {
        headers
            .get(&name)
            .and_then(|value| value.to_str().ok())
            .map(|value| (name.as_str().to_string(), Value::String(value.to_string())))
    })
    .collect::<serde_json::Map<String, Value>>();
    insert_actor(&mut forwarded_headers, &user_id, &username, &access);
    let (body, body_encoding) = encode_relay_request_body(&body);
    let response = forward_device(
        state.clone(),
        device_id.clone(),
        method.as_str().to_string(),
        path.clone(),
        body,
        body_encoding,
        Value::Object(forwarded_headers),
    )
    .await;
    share_activity::record_response(&state, &access, &user_id, &method, &path, response.status())
        .await;
    response
}

async fn internal_forward_json(
    state: &Arc<AppState>,
    device_id: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Value> {
    let response = forward_device(
        state.clone(),
        device_id.to_string(),
        method.to_string(),
        path.to_string(),
        body.as_ref().map(Value::to_string),
        None,
        if body.is_some() {
            json!({ "content-type": "application/json" })
        } else {
            json!({})
        },
    )
    .await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 32 * 1024 * 1024).await?;
    let payload: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        json!({ "message": String::from_utf8_lossy(&bytes).chars().take(300).collect::<String>() })
    });
    if !status.is_success() {
        let message = payload
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("supervisor bootstrap request failed");
        bail!("supervisor bootstrap request failed with {status}: {message}");
    }
    Ok(payload)
}

fn relay_api_target_path(rest: &str, uri: &Uri) -> String {
    // Axum's wildcard Path has already percent-decoded `rest`. Preserve the
    // wire spelling: the browser and device bind this exact path into HPKE AAD.
    let raw_rest = uri.path().split_once("/api/").map(|(_, rest)| rest);
    let mut path = format!("/api/{}", raw_rest.unwrap_or(rest));
    if let Some(raw) = uri.query() {
        let filtered: Vec<&str> = raw
            .split('&')
            .filter(|part| {
                let key = part.split('=').next().unwrap_or("");
                key != "token" && key != "deviceToken" && key != "relaySession"
            })
            .collect();
        if !filtered.is_empty() {
            path.push('?');
            path.push_str(&filtered.join("&"));
        }
    }
    path
}

fn encode_relay_request_body(body: &[u8]) -> (Option<String>, Option<String>) {
    if body.is_empty() {
        (None, None)
    } else {
        match String::from_utf8(body.to_vec()) {
            Ok(body) => (Some(body), None),
            Err(error) => (
                Some(base64::engine::general_purpose::STANDARD.encode(error.into_bytes())),
                Some("base64".to_string()),
            ),
        }
    }
}

async fn forward_device(
    state: Arc<AppState>,
    device_id: String,
    method: String,
    path: String,
    body: Option<String>,
    body_encoding: Option<String>,
    headers: Value,
) -> axum::response::Response {
    forward_device_with_timeout(
        state,
        device_id,
        method,
        path,
        body,
        body_encoding,
        headers,
        Duration::from_secs(30),
    )
    .await
}

struct PendingRequestGuard<'a> {
    pending: &'a StdMutex<HashMap<String, PendingDeviceRequest>>,
    request_id: &'a str,
}

impl Drop for PendingRequestGuard<'_> {
    fn drop(&mut self) {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(self.request_id);
    }
}

#[allow(clippy::too_many_arguments)]
async fn forward_device_with_timeout(
    state: Arc<AppState>,
    device_id: String,
    method: String,
    path: String,
    body: Option<String>,
    body_encoding: Option<String>,
    headers: Value,
    response_timeout: Duration,
) -> axum::response::Response {
    let mut request_payload = json!({
        "method": method,
        "path": path,
        "headers": headers,
        "body": body
    });
    if let Some(body_encoding) = body_encoding {
        request_payload["bodyEncoding"] = Value::String(body_encoding);
    }
    match forward_device_payload_with_timeout(
        state,
        device_id,
        request_payload,
        None,
        response_timeout,
    )
    .await
    {
        Ok(value) => forwarded_device_response(value),
        Err(DeviceForwardError::Busy) => StatusCode::TOO_MANY_REQUESTS.into_response(),
        Err(DeviceForwardError::Offline) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "code": "service_unavailable", "message": "device is offline" })),
        )
            .into_response(),
        Err(DeviceForwardError::Timeout) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({ "code": "timeout", "message": "device did not respond" })),
        )
            .into_response(),
    }
}

enum DeviceForwardError {
    Offline,
    Timeout,
    Busy,
}

/// Forwards one request and counts it for the admin statistics: sizes,
/// status class and latency only. The relay's own health probes are not
/// counted.
async fn forward_device_payload_with_timeout(
    state: Arc<AppState>,
    device_id: String,
    request_payload: Value,
    peer: Option<peer::Caller>,
    response_timeout: Duration,
) -> Result<Value, DeviceForwardError> {
    let path = request_payload["path"].as_str().unwrap_or_default();
    let metered = path.split('?').next() != Some("/healthz");
    let request_bytes = request_payload["body"].as_str().map_or(0, str::len) as u64;
    let started = std::time::Instant::now();
    let result = forward_device_payload_unmetered(
        state.clone(),
        device_id.clone(),
        request_payload,
        peer,
        response_timeout,
    )
    .await;
    if metered {
        let outcome = match &result {
            Ok(value) => metrics::Forwarded::Answered {
                status: value["statusCode"].as_u64().unwrap_or(200) as u16,
                response_bytes: value["body"]
                    .as_str()
                    .map(|body| {
                        if value["bodyEncoding"] == "base64" {
                            body.len() * 3 / 4
                        } else {
                            body.len()
                        }
                    })
                    .or_else(|| value["bodyBase64"].as_str().map(|body| body.len() * 3 / 4))
                    .unwrap_or(0) as u64,
            },
            Err(DeviceForwardError::Offline) => metrics::Forwarded::Offline,
            Err(DeviceForwardError::Timeout) => metrics::Forwarded::Timeout,
            Err(DeviceForwardError::Busy) => metrics::Forwarded::Busy,
        };
        state
            .metrics
            .forwarded(&device_id, request_bytes, &outcome, started.elapsed());
    }
    result
}

async fn forward_device_payload_unmetered(
    state: Arc<AppState>,
    device_id: String,
    request_payload: Value,
    peer: Option<peer::Caller>,
    response_timeout: Duration,
) -> Result<Value, DeviceForwardError> {
    let request_id = Uuid::new_v4().to_string();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _pending_guard = PendingRequestGuard {
        pending: &state.pending,
        request_id: &request_id,
    };
    let mut frame = json!({
        "type": "relay.request",
        "timestamp": now_rfc3339(),
        "requestId": request_id,
        "deviceId": device_id,
        "payload": request_payload
    });
    if let Some(caller) = peer.as_ref() {
        frame[caller.frame_key()] = caller.identity();
    }
    let payload = frame.to_string();
    let sent = {
        let sockets = state.sockets.read().await;
        if let Some(caller) = peer.as_ref() {
            if !sockets
                .get(&caller.device_id)
                .is_some_and(|socket| socket.connection_id == caller.connection_id)
            {
                return Err(DeviceForwardError::Offline);
            }
        }
        if let Some(socket) = sockets.get(&device_id) {
            // Register against the exact connection while it is still current.
            // A replaced connection must only cancel its own pending requests.
            let mut pending = state.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.len() >= 256
                || peer.as_ref().is_some_and(|caller| {
                    pending
                        .values()
                        .filter(|request| {
                            request.peer_device_id.as_deref() == Some(caller.device_id.as_str())
                        })
                        .count()
                        >= peer::MAX_IN_FLIGHT
                })
            {
                return Err(DeviceForwardError::Busy);
            }
            pending.insert(
                request_id.clone(),
                PendingDeviceRequest {
                    device_id: device_id.clone(),
                    connection_id: socket.connection_id,
                    peer_device_id: peer.as_ref().map(|caller| caller.device_id.clone()),
                    tx,
                },
            );
            match socket.tx.try_send(payload) {
                Ok(()) => Ok(()),
                // Connected but behind: busy, not offline.
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                    tracing::warn!(%device_id, "device queue full; request refused as busy");
                    Err(DeviceForwardError::Busy)
                }
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    Err(DeviceForwardError::Offline)
                }
            }
        } else {
            Err(DeviceForwardError::Offline)
        }
    };
    sent?;
    match tokio::time::timeout(response_timeout, rx).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(_)) => Err(DeviceForwardError::Offline),
        Err(_) => Err(DeviceForwardError::Timeout),
    }
}

fn forwarded_device_response(value: Value) -> Response {
    let status = value
        .get("statusCode")
        .and_then(Value::as_u64)
        .and_then(|status| StatusCode::from_u16(status as u16).ok())
        .unwrap_or(StatusCode::OK);
    let encoded_body = if value.get("bodyEncoding").and_then(Value::as_str) == Some("base64") {
        value.get("body").and_then(Value::as_str)
    } else {
        value.get("bodyBase64").and_then(Value::as_str)
    };
    let bytes = if let Some(encoded) = encoded_body {
        match base64::engine::general_purpose::STANDARD.decode(encoded) {
            Ok(bytes) => bytes,
            Err(_) => {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(json!({
                        "code": "invalid_supervisor_response",
                        "message": "Supervisor returned an invalid binary response."
                    })),
                )
                    .into_response();
            }
        }
    } else {
        match value.get("body").cloned().unwrap_or(Value::Null) {
            Value::String(raw) => raw.into_bytes(),
            Value::Null => Vec::new(),
            other => serde_json::to_vec(&other).unwrap_or_default(),
        }
    };

    let mut response = Response::builder().status(status);
    if let Some(headers) = value.get("headers").and_then(Value::as_object) {
        for name in [
            "content-type",
            "content-disposition",
            "cache-control",
            "x-content-type-options",
            "content-security-policy",
            "referrer-policy",
            "x-rcd-encrypted",
        ] {
            if let Some(header_value) = headers.get(name).and_then(Value::as_str) {
                response = response.header(name, header_value);
            }
        }
    }
    response
        .body(Body::from(bytes))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

async fn list_shares(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let Some(owner) = authenticate(&state, &headers, &query).await else {
        return unauthorized();
    };
    let conn = state.store.read().await;
    let mut stmt = conn
        .prepare(
            "SELECT id,target_username,device_id,thread_id,thread_access,created_at
                  FROM relay_shares WHERE owner_user_id=?1 AND revoked_at IS NULL",
        )
        .expect("stmt");
    let shares: Vec<Value> = stmt
        .query_map(params![owner.id], |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "targetUsername": row.get::<_, String>(1)?,
                "deviceId": row.get::<_, String>(2)?,
                "threadId": row.get::<_, String>(3)?,
                "threadAccess": row.get::<_, String>(4)?,
                "createdAt": row.get::<_, String>(5)?
            }))
        })
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    Json(json!({ "shares": shares })).into_response()
}

async fn supervisor_tunnel(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let token = query
        .device_token()
        .or_else(|| bearer_token(&headers))
        .unwrap_or_default();
    if token.is_empty() {
        return unauthorized();
    }
    let device_id = {
        let conn = state.store.conn.lock().await;
        device_id_for_supervisor_token(&conn, &token, state.legacy_supervisor_token.as_deref())
    };
    let Some(device_id) = device_id else {
        return unauthorized();
    };
    {
        let conn = state.store.conn.lock().await;
        if let Err(error) = device_tokens::remember_authenticated(
            &conn,
            &state.store.session_secret,
            &device_id,
            &token,
        ) {
            tracing::warn!(%error, "Could not retain authenticated device setup credential");
        }
    }
    ws.max_message_size(socket_queue::MESSAGE_LIMIT)
        .max_frame_size(socket_queue::MESSAGE_LIMIT)
        .on_upgrade(move |socket| handle_supervisor(socket, state, device_id))
        .into_response()
}

fn device_id_for_supervisor_token(
    conn: &Connection,
    token: &str,
    legacy_supervisor_token: Option<&str>,
) -> Option<String> {
    conn.query_row(
        "SELECT id FROM relay_devices WHERE token_hash=?1",
        params![hash_device_token(token)],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .or_else(|| conn.query_row("SELECT d.id FROM relay_devices d JOIN relay_device_setup_tokens s ON s.device_id=d.id WHERE s.token_hash=?1", params![hash_device_token(token)], |r| r.get(0)).optional().ok().flatten())
    .or_else(|| {
        legacy_supervisor_token
            .filter(|expected| token.as_bytes().ct_eq(expected.as_bytes()).into())
            .map(|_| "legacy-default".to_string())
    })
}

async fn handle_supervisor(socket: WebSocket, state: Arc<AppState>, device_id: String) {
    handle_supervisor_with_timeout(socket, state, device_id, Duration::from_secs(90)).await;
}

async fn handle_supervisor_with_timeout(
    socket: WebSocket,
    state: Arc<AppState>,
    device_id: String,
    receive_timeout: Duration,
) {
    let connection_id = Uuid::new_v4();
    let connected_at = now_rfc3339();
    let (tx, mut rx) = socket_queue::channel(&state.metrics.tunnel_queues);
    // The map holds the only lasting sender, so removing this connection there
    // (admin disconnect, deleted device, changed token, a newer connection)
    // ends the loop below at once instead of at the device's next message.
    let ack = Arc::downgrade(&tx);
    let replaced = state.sockets.write().await.insert(
        device_id.clone(),
        DeviceSocket {
            tx,
            connection_id,
            connected_at: connected_at.clone(),
            last_seen_at: connected_at.clone(),
            clock_skew_ms: None,
        },
    );
    if let Some(previous) = replaced {
        state
            .metrics
            .disconnected(previous.connection_id, metrics::EndReason::Replaced);
    }
    // Presence reads this connection's last frame; see `presence`.
    let last_frame = state.presence.connected(&device_id, connection_id);
    state.metrics.connected(&device_id, connection_id);
    let device_name = peer::device_name(&state, &device_id).await;
    let owner_name = peer::owner_name(&state, &device_id).await;
    let (mut sink, mut stream) = socket.split();
    let greeting = Message::Text(
        json!({
            "type": "relay.connected",
            "timestamp": connected_at,
            "deviceId": device_id,
            "deviceName": device_name,
            "ownerName": owner_name,
            "portPreviewBaseUrl": state.preview.base.as_ref().map(url::Url::as_str),
            "publicBaseUrl": state.oauth.public_base_url
        })
        .to_string()
        .into(),
    );
    if !matches!(
        tokio::time::timeout(Duration::from_secs(10), sink.send(greeting)).await,
        Ok(Ok(()))
    ) {
        state
            .metrics
            .disconnected(connection_id, metrics::EndReason::SendFailed);
        remove_supervisor_connection(&state, &device_id, connection_id).await;
        return;
    }
    let revocations = match account::device_revocations(&state, &device_id).await {
        Ok(frame) => frame,
        Err(_) => {
            state
                .metrics
                .disconnected(connection_id, metrics::EndReason::Error);
            remove_supervisor_connection(&state, &device_id, connection_id).await;
            return;
        }
    };
    if !matches!(
        tokio::time::timeout(
            Duration::from_secs(10),
            sink.send(Message::Text(revocations.into()))
        )
        .await,
        Ok(Ok(()))
    ) {
        state
            .metrics
            .disconnected(connection_id, metrics::EndReason::SendFailed);
        remove_supervisor_connection(&state, &device_id, connection_id).await;
        return;
    }
    // The org state of the device's attachments, self-verifying; a device
    // without the `projects` capability ignores the frame.
    let org_state = org_access::device_frame(&*state.store.conn.lock().await, &device_id)
        .unwrap_or_else(|_| {
            tracing::warn!(%device_id, "Org state for a connecting device could not be built");
            None
        });
    if let Some(frame) = org_state {
        if !matches!(
            tokio::time::timeout(
                Duration::from_secs(10),
                sink.send(Message::Text(frame.into()))
            )
            .await,
            Ok(Ok(()))
        ) {
            state
                .metrics
                .disconnected(connection_id, metrics::EndReason::SendFailed);
            remove_supervisor_connection(&state, &device_id, connection_id).await;
            return;
        }
    }
    // Sandbox device tokens this device, a provisioner, has not acknowledged,
    // and the stand-down of an org it stopped provisioning for meanwhile.
    sandboxes::schedule_device_tokens(&state, &device_id);
    sandboxes::resend_stand_down(&state, &*state.store.conn.lock().await, &device_id);
    // What this connection applied of the device's state frames; a device
    // reports `capabilities` in the first heartbeat of a connection.
    let mut device_state =
        heartbeat::TunnelState::new(heartbeat::LIVENESS_REFRESH.min(receive_timeout / 4));
    let mut last_received = tokio::time::Instant::now();
    // Why the connection ended. Removal by someone else (replaced, deleted,
    // token changed, admin) is recorded where it happens; recording another
    // end for an ended connection changes nothing.
    let mut end_reason = metrics::EndReason::Closed;
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep_until(last_received + receive_timeout) => {
                tracing::warn!(%device_id, "supervisor stopped responding; marking device offline");
                end_reason = metrics::EndReason::Timeout;
                break;
            }
            incoming = stream.next() => {
                last_received = tokio::time::Instant::now();
                // Any frame, a ping included, shows the device is alive; a
                // device sends state frames only when something changed. The
                // presence clock is read for online state; `seen` refreshes the
                // stored last-seen time at most every few seconds.
                if matches!(incoming, Some(Ok(_))) {
                    last_frame.touch();
                    if let (Some(frame), Some(tx)) = (device_state.seen(&state, &device_id, connection_id).await, ack.upgrade()) {
                        let _ = tx.try_send(frame);
                    }
                }
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if !state.sockets.read().await.get(&device_id).is_some_and(|socket|socket.connection_id==connection_id) {break;}
                        if let Ok(msg) = serde_json::from_str::<Value>(&text) {
                            match msg.get("type").and_then(Value::as_str) {
                                Some("peer.request") => {
                                    peer::request(state.clone(), device_id.clone(), connection_id, msg);
                                }
                                Some("peer.directory") => {
                                    peer::directory(&state, &device_id, connection_id, msg).await;
                                }
                                Some("project-peer.request") => {
                                    project_peer::request(state.clone(), device_id.clone(), connection_id, msg);
                                }
                                Some("project-peer.directory") => {
                                    project_peer::directory(&state, &device_id, connection_id, msg).await;
                                }
                                Some("relay.response") => {
                                    if let Some(request_id) = msg.get("requestId").and_then(Value::as_str) {
                                        let mut pending=state.pending.lock().unwrap_or_else(|p|p.into_inner());
                                        if pending.get(request_id).is_some_and(|request|request.device_id==device_id && request.connection_id==connection_id) {
                                            if let Some(request)=pending.remove(request_id) {
                                                let payload=msg.get("payload").cloned().unwrap_or(json!({}));
                                                let _=request.tx.send(payload);
                                            }
                                        }
                                    }
                                }
                                Some("relay.client.close") => {
                                    if let Some(id)=msg.get("clientId").and_then(Value::as_str) {
                                        let mut clients=state.clients.write().await;
                                        if clients.get(id).is_some_and(|c|c.device_id==device_id && c.supervisor_connection_id==connection_id) { clients.remove(id); }
                                    }
                                }
                                Some("relay.server.message") => {
                                    if let (Some(client_id), Some(payload)) = (
                                        msg.get("clientId").and_then(Value::as_str),
                                        msg.get("payload"),
                                    ) {
                                        forward_server_message_to_client(
                                            &state,
                                            &device_id,
                                            connection_id,
                                            client_id,
                                            payload,
                                        )
                                        .await;
                                    }
                                }
                                Some("pricing.sync") => {
                                    model_pricing::sync(&state,&device_id,connection_id,&msg).await;
                                }
                                Some("upstream.directory") => {
                                    upstream_catalog::directory(&state,&device_id,connection_id,msg).await;
                                }
                                Some("relay.heartbeat") => {
                                    device_state.apply(&state, &device_id, connection_id, &msg).await;
                                }
                                Some("relay.org-state.request") => {
                                    // A device that installed an attachment asks for its org's state.
                                    if let Some(frame) = org_access::org_state_request(&state, &device_id, &msg).await {
                                        send_required(&state, &device_id, connection_id, frame).await;
                                    }
                                }
                                Some("relay.sandbox-token.ack") => {
                                    sandboxes::token_ack(&state, &device_id, &msg).await;
                                }
                                Some("relay.sandbox-state") => {
                                    sandboxes::state_frame(&state, &device_id, &msg).await;
                                }
                                Some("preview.refused") => {
                                    preview::refused(&state, &device_id, connection_id, &msg);
                                }
                                Some("relay.notification") => {
                                    // The frame's own time first: the notice's time is corrected with it.
                                    device_state.observe_clock(&state, &device_id, connection_id, &msg).await;
                                    let result = notifications::accept(&*state.store.conn.lock().await, &device_id, &msg["payload"], device_state.clock());
                                    if let (Ok(turn_id), Some(tx)) = (result, ack.upgrade()) {
                                        let _ = tx.try_send(json!({"type":"relay.notification.ack","turnId":turn_id}).to_string());
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => {
                        end_reason = metrics::EndReason::Error;
                        break;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if !matches!(tokio::time::timeout(Duration::from_secs(10), sink.send(Message::Pong(payload))).await, Ok(Ok(()))) {
                            end_reason = metrics::EndReason::SendFailed;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            outgoing = rx.recv() => {
                match outgoing {
                    Some(frame) if !rx.is_closed() => {
                        if !matches!(tokio::time::timeout(Duration::from_secs(10),sink.send(Message::Text(frame.text.into()))).await,Ok(Ok(()))) {
                            end_reason = metrics::EndReason::SendFailed;
                            break;
                        }
                    }
                    _ => {
                        // Never drain stale work after removal or replacement.
                        // Removed by the relay: tell the device, which reconnects.
                        let _ = tokio::time::timeout(Duration::from_secs(2), sink.send(Message::Close(None))).await;
                        break;
                    }
                }
            }
        }
    }
    state.metrics.disconnected(connection_id, end_reason);
    remove_supervisor_connection(&state, &device_id, connection_id).await;
}

async fn remove_supervisor_connection(state: &AppState, device_id: &str, connection_id: Uuid) {
    preview::disconnected(state, device_id, connection_id);
    let mut sockets = state.sockets.write().await;
    if sockets
        .get(device_id)
        .is_some_and(|socket| socket.connection_id == connection_id)
    {
        sockets.remove(device_id);
    }
    drop(sockets);
    // After the socket: a socket without a clock would read as fresh.
    state.presence.disconnected(device_id, connection_id);
    state.clients.write().await.retain(|_, client| {
        client.device_id != device_id || client.supervisor_connection_id != connection_id
    });
    state
        .pending
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .retain(|_, request| {
            request.device_id != device_id || request.connection_id != connection_id
        });
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ClientWsQuery {
    token: Option<String>,
    relay_session: Option<String>,
    thread_id: Option<String>,
    #[serde(rename = "channelId")]
    channel_id: Option<String>,
}

impl ClientWsQuery {
    fn token_query(&self) -> TokenQuery {
        TokenQuery {
            token: self.token.clone(),
            device_token: None,
            relay_session: self.relay_session.clone(),
        }
    }
}

async fn client_ws(
    ws: WebSocketUpgrade,
    Path(device_id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<ClientWsQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let Some(user) = authenticate(&state, &headers, &query.token_query()).await else {
        return unauthorized();
    };
    let mut access = state
        .store
        .access(&user.id, &device_id, query.thread_id.as_deref(), None)
        .await;
    // A device-wide socket for the sign-in terminal of the caller's own
    // profile (docs/device-profiles.md#sign-in-terminal).
    if access.is_none() && query.thread_id.is_none() {
        access = state.store.profile_access(&user.id, &device_id).await;
    }
    let Some(access) = access else {
        return unauthorized();
    };
    if !state.sockets.read().await.contains_key(&device_id) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ApiError::new(
                "service_unavailable",
                "No supervisor is connected for this device",
            )),
        )
            .into_response();
    }
    let token = extract_session_token(&headers, &query.token_query()).unwrap_or_default();
    ws.on_upgrade(move |socket| {
        handle_client_socket(
            socket,
            state,
            device_id,
            user.id,
            query.thread_id,
            access,
            token,
            query.channel_id,
        )
    })
    .into_response()
}

async fn client_ws_compat(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    Query(query): Query<ClientWsQuery>,
    State(state): State<Arc<AppState>>,
) -> impl IntoResponse {
    let mut device_ids: Vec<String> = state.sockets.read().await.keys().cloned().collect();
    let resolved = match authenticate(&state, &headers, &query.token_query()).await {
        None => None,
        Some(user) => {
            let conn = state.store.read().await;
            if let Ok(mut stmt) = conn.prepare("SELECT id FROM relay_devices ORDER BY created_at") {
                if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) {
                    for id in rows.flatten() {
                        if !device_ids.contains(&id) {
                            device_ids.push(id);
                        }
                    }
                }
            };
            // Every device, so not through the cache.
            device_ids.iter().find_map(|device_id| {
                let access = effective_access(
                    &conn,
                    &state.store.lineage,
                    &user.id,
                    device_id,
                    query.thread_id.as_deref(),
                    None,
                )?;
                Some((device_id.clone(), user.clone(), access))
            })
        }
    };
    let Some((device_id, user, access)) = resolved else {
        return unauthorized();
    };
    let token = extract_session_token(&headers, &query.token_query()).unwrap_or_default();
    ws.on_upgrade(move |socket| {
        handle_client_socket(
            socket,
            state,
            device_id,
            user.id,
            query.thread_id,
            access,
            token,
            query.channel_id,
        )
    })
    .into_response()
}

/// Terminal messages that reach a socket only through `ownProfile` (not the
/// owner's, nor an org device's `allowTerminal`) pass only to a strict device
/// over an encrypted channel: the device then checks that the terminal is the
/// caller's own profile sign-in. A legacy or unpaired channel never carries
/// them.
fn profile_only_terminal(access: &EffectiveAccess) -> bool {
    access.kind != "owner"
        && !(access.allow_terminal && access.thread_access == "control")
        && access.own_profile
}

async fn device_filters_shells(state: &Arc<AppState>, device: &str, secure_channel: bool) -> bool {
    secure_channel
        && internal_forward_json(state, device, "GET", "/api/transport/key", None)
            .await
            .ok()
            .is_some_and(|key| key["trust"]["strict"] == true)
}

async fn shared_shell_scope_allowed(
    state: &Arc<AppState>,
    device: &str,
    thread: Option<&str>,
    shell: &str,
    secure_channel: bool,
) -> bool {
    // This hint chooses a redundant routing probe; the strict device always
    // authenticates the channel and authorizes the shell against its own grants.
    if device_filters_shells(state, device, secure_channel).await {
        return true;
    }
    // Retain relay shell ownership checks for legacy and unpaired channels:
    // there a shell is reached only through a thread it belongs to, so a
    // thread-less shell (a harness sign-in) never is.
    let Some(thread) = thread.filter(|thread| !thread.contains(['/', '?', '#'])) else {
        return false;
    };
    internal_forward_json(
        state,
        device,
        "GET",
        &format!("/api/threads/{thread}/transport/shell-scope"),
        None,
    )
    .await
    .ok()
    .is_some_and(|response| {
        response["shells"]
            .as_array()
            .is_some_and(|items| items.iter().any(|s| s["id"].as_str() == Some(shell)))
    })
}

async fn handle_client_socket(
    socket: WebSocket,
    state: Arc<AppState>,
    device_id: String,
    user_id: String,
    thread_id: Option<String>,
    _initial_access: EffectiveAccess,
    session_token: String,
    secure_channel_id: Option<String>,
) {
    let client_id = Uuid::new_v4().to_string();
    let (tx, mut rx) = socket_queue::channel(&state.metrics.browser_queues);
    let supervisor_connection_id = {
        let sockets = state.sockets.read().await;
        let Some(supervisor) = sockets.get(&device_id) else {
            return;
        };
        let supervisor_connection_id = supervisor.connection_id;
        state.clients.write().await.insert(
            client_id.clone(),
            ClientSocket {
                tx,
                device_id: device_id.clone(),
                supervisor_connection_id,
                user_id: user_id.clone(),
                thread_id: thread_id.clone(),
                attached_shell_id: None,
                session_token: session_token.clone(),
            },
        );
        supervisor_connection_id
    };
    send_to_supervisor_connection(
        &state,
        &device_id,
        supervisor_connection_id,
        json!({
            "type": "relay.client.connected",
            "timestamp": now_rfc3339(),
            "secureChannelId": secure_channel_id,
            "clientId": client_id
        }),
    )
    .await;

    let (mut sink, mut stream) = socket.split();
    let mut auth_tick = tokio::time::interval(Duration::from_secs(5));
    // Whether the device checks each terminal itself (strict, over this
    // encrypted channel): asked once when a terminal message first needs it,
    // and again after each authorization tick, not for every frame.
    let mut device_filters: Option<bool> = None;
    loop {
        tokio::select! {
            _ = auth_tick.tick() => {
                device_filters = None;
                // Cached decisions: this reads the store only after a change
                // that can alter them (`authz`), and closes an idle socket
                // whose access ended.
                if state.store.session(&session_token).await.is_none()
                    || (state.store.access(&user_id, &device_id, thread_id.as_deref(), None).await.is_none()
                        && (thread_id.is_some() || state.store.profile_access(&user_id, &device_id).await.is_none())) { break; }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        if rx.is_closed() { break; }
                        let Ok(payload) = serde_json::from_str::<Value>(&text) else { continue; };
                        let message_thread = payload.get("threadId").and_then(Value::as_str);
                        if thread_id.as_deref().zip(message_thread).is_some_and(|(a,b)| a != b) { break; }
                        let kind = payload.get("type").and_then(Value::as_str).unwrap_or_default();
                        if !pockymoe_protocol::access::client_message_allowed(&owner_access(), kind) { break; }
                        // Checked on every message, from cached decisions
                        // that a revocation invalidates at once (`authz`).
                        if state.store.session(&session_token).await.is_none() { break; }
                        let fresh_access = state
                            .store
                            .socket_access(
                                &user_id,
                                &device_id,
                                thread_id.as_deref().or(message_thread),
                                kind.starts_with("shell."),
                            )
                            .await;
                        let Some(fresh_access) = fresh_access else {
                            break;
                        };
                        if !pockymoe_protocol::access::client_message_allowed(&fresh_access, kind) {
                            break;
                        }
                        if kind.starts_with("shell.") {
                            let Some(shell_id) = payload.get("shellId").and_then(Value::as_str) else { break; };
                            // Every non-owner attach is checked, a device-wide org-device
                            // terminal grant included (sign-in shells stay the owner's).
                            let filters = fresh_access.kind != "owner"
                                && match device_filters {
                                    Some(filters) => filters,
                                    None => {
                                        let filters = device_filters_shells(&state, &device_id, secure_channel_id.is_some()).await;
                                        device_filters = Some(filters);
                                        filters
                                    }
                                };
                            if profile_only_terminal(&fresh_access) {
                                // Only to a device that checks the terminal is the caller's own profile sign-in.
                                if !filters { break; }
                                if kind != "shell.attach" {
                                    let clients = state.clients.read().await;
                                    if !clients.get(&client_id).is_some_and(|c| c.attached_shell_id.as_deref() == Some(shell_id)) { break; }
                                }
                            } else if kind == "shell.attach" && fresh_access.kind != "owner" {
                                let scope = thread_id.as_deref().or(message_thread);
                                // A strict device checks the shell itself; otherwise the legacy ownership probe.
                                if !filters && !shared_shell_scope_allowed(&state,&device_id,scope,shell_id,false).await { break; }
                            } else if kind != "shell.attach" {
                                let clients = state.clients.read().await;
                                if !clients.get(&client_id).is_some_and(|c| c.attached_shell_id.as_deref() == Some(shell_id)) { break; }
                            }
                        }
                        match payload.get("type").and_then(Value::as_str) {
                            Some("shell.attach") => {
                                if let Some(shell_id) = payload.get("shellId").and_then(Value::as_str) {
                                    if let Some(client) = state.clients.write().await.get_mut(&client_id) {
                                        client.attached_shell_id = Some(shell_id.to_string());
                                    }
                                }
                            }
                            Some("shell.detach") => {
                                if let Some(client) = state.clients.write().await.get_mut(&client_id) {
                                    client.attached_shell_id = None;
                                }
                            }
                            _ => {}
                        }
                        state.metrics.ws_frame(text.len());
                        send_to_supervisor_connection(
                            &state,
                            &device_id,
                            supervisor_connection_id,
                            json!({
                                "type": "relay.client.message",
                                "timestamp": now_rfc3339(),
                                "clientId": client_id,
                                "payload": payload
                            }),
                        ).await;
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
            outgoing = rx.recv() => {
                match outgoing {
                    Some(frame) if !rx.is_closed() => {
                        // A slow browser may still have events buffered when
                        // a session, share or terminal permission is revoked.
                        let Some(scope) = &frame.scope else { break };
                        let allowed = scope.allowed(&state.store, &session_token, &user_id, &device_id, thread_id.as_deref()).await;
                        if !allowed || rx.is_closed() || !matches!(tokio::time::timeout(Duration::from_secs(10),sink.send(Message::Text(frame.text.into()))).await,Ok(Ok(()))) {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }
    }
    state.clients.write().await.remove(&client_id);
    send_to_supervisor_connection(
        &state,
        &device_id,
        supervisor_connection_id,
        json!({
            "type": "relay.client.disconnected",
            "timestamp": now_rfc3339(),
            "clientId": client_id
        }),
    )
    .await;
}

async fn send_to_supervisor_connection(
    state: &AppState,
    device_id: &str,
    connection_id: Uuid,
    message: Value,
) {
    send_required(state, device_id, connection_id, message.to_string()).await;
}

/// Losing a client lifecycle frame, org state or revocation would leave
/// inconsistent state on the device. Reconnect to receive a fresh snapshot.
async fn send_required(state: &AppState, device_id: &str, connection_id: Uuid, frame: String) {
    let overflow = state
        .sockets
        .read()
        .await
        .get(device_id)
        .is_some_and(|supervisor| {
            supervisor.connection_id == connection_id && supervisor.tx.try_send(frame).is_err()
        });
    if overflow {
        tracing::warn!(%device_id, "device queue full; dropping its connection");
        state
            .metrics
            .disconnected(connection_id, metrics::EndReason::QueueFull);
        remove_supervisor_connection(state, device_id, connection_id).await;
    }
}

struct EventScope {
    // Configured threads are already held by the browser socket.
    thread: Option<String>,
    terminal: bool,
    attached: bool,
}

impl EventScope {
    async fn allowed(
        &self,
        store: &RelayStore,
        token: &str,
        user: &str,
        device: &str,
        configured: Option<&str>,
    ) -> bool {
        store.session(token).await.is_some()
            && store
                .socket_access(
                    user,
                    device,
                    configured.or(self.thread.as_deref()),
                    self.terminal,
                )
                .await
                .is_some_and(|access| self.permitted(&access))
    }

    fn permitted(&self, access: &EffectiveAccess) -> bool {
        !self.terminal
            || access.kind == "owner"
            || (access.allow_terminal && access.thread_access == "control")
            || (access.own_profile && self.attached)
    }
}

async fn forward_server_message_to_client(
    state: &AppState,
    device_id: &str,
    connection_id: Uuid,
    client_id: &str,
    payload: &Value,
) {
    let client = {
        let clients = state.clients.read().await;
        clients.get(client_id).and_then(|client| {
            (client.device_id == device_id && client.supervisor_connection_id == connection_id)
                .then(|| {
                    (
                        Arc::downgrade(&client.tx),
                        client.user_id.clone(),
                        client.thread_id.clone(),
                        client.attached_shell_id.clone(),
                        client.session_token.clone(),
                    )
                })
        })
    };
    let Some((tx, user_id, configured_thread, attached_shell, session_token)) = client else {
        return;
    };
    let event_thread = payload.get("threadId").and_then(Value::as_str);
    if !pockymoe_protocol::access::outbound_event_in_scope(
        configured_thread.as_deref(),
        attached_shell.as_deref(),
        payload,
    ) {
        return;
    }
    let terminal = terminal_event(payload);
    // The terminal this client attached to (a profile holder's own sign-in
    // terminal, which the device checked when it was attached).
    let attached = attached_shell
        .as_deref()
        .is_some_and(|shell| payload.get("shellId").and_then(Value::as_str) == Some(shell));
    let scope = EventScope {
        thread: event_thread
            .filter(|_| configured_thread.is_none())
            .map(str::to_owned),
        terminal,
        attached,
    };
    let access = state
        .store
        .socket_access(
            &user_id,
            device_id,
            configured_thread.as_deref().or(event_thread),
            terminal,
        )
        .await;
    if let Some(access) = access {
        if state.store.session(&session_token).await.is_some() {
            // A terminal event outside the grant is filtered without
            // interrupting other authorized events.
            if !scope.permitted(&access) {
                return;
            }
            let text = payload.to_string();
            let bytes = text.len();
            if tx
                .upgrade()
                .is_some_and(|tx| tx.try_send_event(text, scope).is_ok())
            {
                state.metrics.ws_frame(bytes);
                return;
            }
        }
    }
    state.clients.write().await.remove(client_id);
}

fn terminal_event(payload: &Value) -> bool {
    // Encrypted envelopes retain shellId:null for non-terminal events. Only a
    // non-null shell target (or shell event type) makes this terminal output.
    payload.get("shellId").is_some_and(|id| !id.is_null())
        || payload
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.starts_with("shell."))
}

const RELAY_BOOTSTRAP: &str = r#"<script>window.__POCKYMOE_BOOTSTRAP__={"mode":"relay"};</script>"#;

fn inject_bootstrap(html: &str) -> String {
    // The relay serves the Web UI at its root. The installed index carries a
    // relative <base> that would otherwise resolve against a deep link.
    let html = html.replacen(
        r#"<base href="./" data-pockymoe-base />"#,
        r#"<base href="/" data-pockymoe-base />"#,
        1,
    );
    if html.contains("</head>") {
        html.replacen("</head>", &format!("{RELAY_BOOTSTRAP}</head>"), 1)
    } else {
        format!("{RELAY_BOOTSTRAP}{html}")
    }
}

fn mime_for(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn served_index_resolves_assets_from_the_root_on_deep_links() {
        let html = inject_bootstrap(
            r#"<head><base href="./" data-pockymoe-base /><script src="./assets/app.js"></script></head>"#,
        );
        assert!(html.contains(r#"<base href="/" data-pockymoe-base />"#));
        assert!(html.contains(RELAY_BOOTSTRAP));
    }

    fn temporary_test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("pockymoe-relay-{name}-{}", Uuid::new_v4().simple()))
    }

    #[tokio::test]
    async fn device_rename_validates_names_preserves_dto_and_denies_nonowners() {
        let (state, data_dir) = test_app_state("device-rename");
        let (owner_token, guest_token, stranger_token) = {
            let conn = state.store.conn.lock().await;
            for (id, role) in [("owner", "user"), ("guest", "user"), ("stranger", "user")] {
                conn.execute(
                    "INSERT INTO relay_users VALUES (?1,?1,?1,?2,1,NULL,'now','salt','hash')",
                    params![id, role],
                )
                .unwrap();
            }
            conn.execute("INSERT INTO relay_devices VALUES ('device','owner','Laptop',NULL,'hash','preview','2026-01-01T00:00:00Z')",[]).unwrap();
            conn.execute("INSERT INTO relay_shares(id,owner_user_id,target_user_id,device_id,thread_id,thread_access,created_at) VALUES ('share','owner','guest','device','thread','control','now')",[]).unwrap();
            (
                create_session(&conn, "test-secret", "owner").unwrap(),
                create_session(&conn, "test-secret", "guest").unwrap(),
                create_session(&conn, "test-secret", "stranger").unwrap(),
            )
        };
        let (socket, _rx) = device_socket(Uuid::new_v4());
        state.sockets.write().await.insert("device".into(), socket);
        let app = Router::new()
            .route(
                "/relay/devices/{device_id}",
                patch(rename_device).delete(delete_device),
            )
            .route("/relay/devices", get(list_devices))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::new();
        let target = format!("{base}/relay/devices/device");
        let reply = http
            .patch(&target)
            .bearer_auth(&owner_token)
            .json(&json!({"name":"  Work Laptop  "}))
            .send()
            .await
            .unwrap();
        assert_eq!(reply.status(), StatusCode::OK);
        let renamed: Value = reply.json().await.unwrap();
        assert_eq!(renamed["name"], "Work Laptop");
        assert_eq!(renamed["ownerUserId"], "owner");
        assert_eq!(renamed["connected"], true);
        assert_eq!(renamed["connectedAt"], "2026-01-01T00:00:00Z");
        assert!(renamed["token"].is_null());
        let listed: Value = http
            .get(format!("{base}/relay/devices"))
            .bearer_auth(&owner_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(renamed, listed["devices"][0]);
        for name in [
            "",
            "   ",
            "line\nbreak",
            "\tLaptop",
            "nul\0byte",
            "control\u{0085}char",
            &"x".repeat(65),
        ] {
            let reply = http
                .patch(&target)
                .bearer_auth(&owner_token)
                .json(&json!({"name":name}))
                .send()
                .await
                .unwrap();
            assert_eq!(reply.status(), StatusCode::BAD_REQUEST);
        }
        // Character limit is Unicode characters, not UTF-8 byte length.
        for name in ["x".to_string(), "机".repeat(64)] {
            let reply = http
                .patch(&target)
                .bearer_auth(&owner_token)
                .json(&json!({"name":name}))
                .send()
                .await
                .unwrap();
            assert_eq!(reply.status(), StatusCode::OK);
            assert_eq!(reply.json::<Value>().await.unwrap()["name"], name);
        }
        assert_eq!(
            http.patch(&target)
                .json(&json!({"name":"Anonymous"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        for token in [&guest_token, &stranger_token] {
            assert_eq!(
                http.patch(&target)
                    .bearer_auth(token)
                    .json(&json!({"name":"Stolen"}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        for scope in ["thread", "workspace", "device"] {
            {
                let conn = state.store.conn.lock().await;
                conn.execute("INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,thread_id,workspace_id,thread_access,workspace_access,can_create_threads,created_at) VALUES (?1,'owner','guest','device',?1,'thread','workspace','control','write',1,'now')",[scope]).unwrap();
            }
            assert_eq!(
                http.patch(&target)
                    .bearer_auth(&guest_token)
                    .json(&json!({"name":"Granted"}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::FORBIDDEN
            );
        }
        assert_eq!(
            http.patch(format!("{base}/relay/devices/missing"))
                .bearer_auth(&owner_token)
                .json(&json!({"name":"Missing"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let conn = state.store.conn.lock().await;
        assert_eq!(
            conn.query_row(
                "SELECT name FROM relay_devices WHERE id='device'",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            "机".repeat(64)
        );
        drop(conn);
        server.abort();
        let _ = server.await;
        drop(state);
        std::fs::remove_dir_all(data_dir).unwrap();
    }

    #[tokio::test]
    async fn an_unpaired_shell_attach_without_a_thread_is_refused_without_asking_the_device() {
        // A device-wide org-device terminal grant still reaches shells only
        // through their thread on a channel the device does not filter, so
        // a sign-in terminal (no thread) is never attached there.
        let (state, dir) = test_app_state("shell-no-thread");
        assert!(!shared_shell_scope_allowed(&state, "device", None, "shell", false).await);
        assert!(!shared_shell_scope_allowed(&state, "device", Some("a/b"), "shell", false).await);
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn strict_encrypted_shells_skip_plaintext_probe_and_unpaired_shells_keep_scope_checks() {
        for (secure, strict, shell_present, expected) in [
            (true, true, false, true),
            (true, false, true, true),
            (true, false, false, false),
            (false, false, false, false),
            (false, true, false, false),
        ] {
            let (state, dir) = test_app_state("shell-probe");
            let (tx, mut requests) = crate::socket_queue::test_channel(4);
            state.sockets.write().await.insert(
                "device".into(),
                DeviceSocket {
                    tx,
                    connection_id: Uuid::new_v4(),
                    connected_at: "now".into(),
                    last_seen_at: "now".into(),
                    clock_skew_ms: None,
                },
            );
            let request_state = state.clone();
            let task = tokio::spawn(async move {
                shared_shell_scope_allowed(
                    &request_state,
                    "device",
                    Some("thread"),
                    "shell",
                    secure,
                )
                .await
            });
            if secure {
                let request: Value = serde_json::from_str(&requests.recv().await.unwrap()).unwrap();
                assert_eq!(request["payload"]["path"], "/api/transport/key");
                let pending = state
                    .pending
                    .lock()
                    .unwrap()
                    .remove(request["requestId"].as_str().unwrap())
                    .unwrap();
                pending.tx.send(json!({"statusCode":200,"headers":{"content-type":"application/json"},"body":json!({"trust":{"strict":strict}}).to_string()})).unwrap();
            }
            if !secure || !strict {
                let request: Value = serde_json::from_str(&requests.recv().await.unwrap()).unwrap();
                assert_eq!(
                    request["payload"]["path"],
                    "/api/threads/thread/transport/shell-scope"
                );
                let pending = state
                    .pending
                    .lock()
                    .unwrap()
                    .remove(request["requestId"].as_str().unwrap())
                    .unwrap();
                let response = if strict {
                    json!({"statusCode":403,"body":json!({"code":"device_strict_mode"}).to_string()})
                } else {
                    json!({"statusCode":200,"body":json!({"shells":if shell_present {json!([{"id":"shell"}])} else {json!([{"id":"other"}])}}).to_string()})
                };
                pending.tx.send(response).unwrap();
            }
            assert_eq!(task.await.unwrap(), expected);
            assert!(
                requests.try_recv().is_err(),
                "strict devices received an unexpected plaintext scope probe"
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    pub(super) fn test_app_state(name: &str) -> (Arc<AppState>, PathBuf) {
        let data_dir = temporary_test_dir(name);
        let store = RelayStore::open(
            data_dir.join("relay-store.sqlite"),
            "test-secret".to_string(),
        )
        .unwrap();
        (
            Arc::new(AppState {
                store,
                sockets: RwLock::new(HashMap::new()),
                clients: RwLock::new(HashMap::new()),
                pending: StdMutex::new(HashMap::new()),
                web_dist: None,
                legacy_supervisor_token: None,
                oauth: OAuthConfig::default(),
                oauth_client: reqwest::Client::new(),
                admission: security::Admission::default(),
                trusted_proxies: security::TrustedProxies::default(),
                preview: preview::Hub::default(),
                admin: admin::AdminState::default(),
                metrics: metrics::Metrics::default(),
                presence: presence::Presence::default(),
            }),
            data_dir,
        )
    }

    #[test]
    fn avatar_rejects_remote_active_invalid_and_oversized_content() {
        assert_eq!(avatar_data(&Value::Null).unwrap(), None);
        for value in [
            json!("https://example.test/avatar.png"),
            json!("data:image/svg+xml;base64,PHN2Zy8+"),
            json!("data:image/png;base64,aGVsbG8="),
            json!("data:image/png;base64,!!!"),
            json!(42),
            json!(format!("data:image/png;base64,{}", "A".repeat(131072))),
        ] {
            assert!(avatar_data(&value).is_err());
        }
        let image = json!("data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(avatar_data(&image).unwrap(), image.as_str());
    }

    fn device_socket(connection_id: Uuid) -> (DeviceSocket, crate::socket_queue::TestReceiver) {
        let (tx, rx) = crate::socket_queue::test_channel(64);
        (
            DeviceSocket {
                tx,
                connection_id,
                connected_at: "2026-01-01T00:00:00Z".to_string(),
                last_seen_at: "2026-01-01T00:00:00Z".to_string(),
                clock_skew_ms: None,
            },
            rx,
        )
    }

    fn client_socket(device_id: &str, supervisor_connection_id: Uuid) -> ClientSocket {
        let (tx, _rx) = crate::socket_queue::test_channel(64);
        ClientSocket {
            tx,
            device_id: device_id.to_string(),
            supervisor_connection_id,
            user_id: "user".to_string(),
            thread_id: None,
            attached_shell_id: None,
            session_token: String::new(),
        }
    }

    #[tokio::test]
    async fn silent_supervisor_expires_even_with_outgoing_traffic_and_future_heartbeat() {
        use tokio_tungstenite::{connect_async, tungstenite::Message as ClientMessage};
        let (state, data_dir) = test_app_state("silent-supervisor");
        let app_state = state.clone();
        let app = Router::new().route(
            "/tunnel",
            get(move |ws: WebSocketUpgrade| async move {
                ws.on_upgrade(move |socket| {
                    handle_supervisor_with_timeout(
                        socket,
                        app_state,
                        "device".into(),
                        Duration::from_millis(250),
                    )
                })
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let (mut socket, _) = connect_async(format!("ws://{address}/tunnel"))
            .await
            .unwrap();
        // relay.connected and the initial durable revocation list
        socket.next().await.unwrap().unwrap();
        socket.next().await.unwrap().unwrap();
        // A healthy device must remain online across multiple lease periods.
        for _ in 0..4 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            socket
                .send(ClientMessage::Text(
                    json!({"type":"relay.heartbeat"}).to_string().into(),
                ))
                .await
                .unwrap();
            socket
                .send(ClientMessage::Ping(Vec::new().into()))
                .await
                .unwrap();
            assert!(matches!(
                socket.next().await.unwrap().unwrap(),
                ClientMessage::Pong(_)
            ));
            assert!(state.sockets.read().await.contains_key("device"));
        }
        socket
            .send(ClientMessage::Text(
                json!({"type":"relay.heartbeat","timestamp":"2999-01-01T00:00:00Z"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        // Receiving a pong proves the preceding heartbeat has been processed.
        socket
            .send(ClientMessage::Ping(Vec::new().into()))
            .await
            .unwrap();
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            ClientMessage::Pong(_)
        ));
        let (connection_id, tx) = {
            let sockets = state.sockets.read().await;
            let device = sockets.get("device").unwrap();
            assert!(!device.last_seen_at.starts_with("2999"));
            (device.connection_id, device.tx.clone())
        };
        state
            .clients
            .write()
            .await
            .insert("client".into(), client_socket("device", connection_id));
        let request_state = state.clone();
        let request = tokio::spawn(async move {
            forward_device_with_timeout(
                request_state,
                "device".into(),
                "GET".into(),
                "/api/transport/key".into(),
                None,
                None,
                json!({}),
                Duration::from_secs(10),
            )
            .await
        });
        assert!(matches!(
            socket.next().await.unwrap().unwrap(),
            ClientMessage::Text(_)
        ));
        // Simulate a half-open connection: continue writing towards it, but no
        // supervisor frames arrive. Outbound traffic must not renew liveness.
        let writer = tokio::spawn(async move {
            while tx.try_send("{}".into()).is_ok() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        let response = tokio::time::timeout(Duration::from_secs(2), request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(!state.sockets.read().await.contains_key("device"));
        assert!(!state.clients.read().await.contains_key("client"));
        assert!(state.pending.lock().unwrap().is_empty());
        writer.await.unwrap();
        server.abort();
        let _ = server.await;
        drop(socket);
        drop(state);
        std::fs::remove_dir_all(data_dir).unwrap();
    }

    #[tokio::test]
    async fn stale_supervisor_cleanup_preserves_replacement_socket_and_clients() {
        let (state, data_dir) = test_app_state("connection-replacement");
        let device_id = "device";
        let old_connection_id = Uuid::new_v4();
        let new_connection_id = Uuid::new_v4();
        let (new_socket, _new_socket_rx) = device_socket(new_connection_id);
        state
            .sockets
            .write()
            .await
            .insert(device_id.to_string(), new_socket);
        {
            let mut clients = state.clients.write().await;
            clients.insert(
                "old-client".to_string(),
                client_socket(device_id, old_connection_id),
            );
            clients.insert(
                "new-client".to_string(),
                client_socket(device_id, new_connection_id),
            );
            clients.insert(
                "other-device-client".to_string(),
                client_socket("other-device", old_connection_id),
            );
        }

        let (old_tx, old_rx) = tokio::sync::oneshot::channel();
        let (new_tx, mut new_rx) = tokio::sync::oneshot::channel();
        {
            let mut pending = state.pending.lock().unwrap();
            pending.insert(
                "old".into(),
                PendingDeviceRequest {
                    device_id: device_id.into(),
                    connection_id: old_connection_id,
                    peer_device_id: None,
                    tx: old_tx,
                },
            );
            pending.insert(
                "new".into(),
                PendingDeviceRequest {
                    device_id: device_id.into(),
                    connection_id: new_connection_id,
                    peer_device_id: None,
                    tx: new_tx,
                },
            );
        }
        remove_supervisor_connection(&state, device_id, old_connection_id).await;
        assert!(old_rx.await.is_err());
        assert!(matches!(
            new_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        assert!(state.pending.lock().unwrap().contains_key("new"));

        assert_eq!(
            state
                .sockets
                .read()
                .await
                .get(device_id)
                .map(|socket| socket.connection_id),
            Some(new_connection_id)
        );
        let clients = state.clients.read().await;
        assert!(!clients.contains_key("old-client"));
        assert!(clients.contains_key("new-client"));
        assert!(clients.contains_key("other-device-client"));
        drop(clients);

        drop(state);
        std::fs::remove_dir_all(data_dir).unwrap();
    }

    #[test]
    fn signed_sessions_round_trip_and_reject_tampering() {
        let dir = temporary_test_dir("signed-sessions");
        let store = RelayStore::open(dir.join("db"), "session-secret".into()).unwrap();
        let conn = store.conn.try_lock().unwrap();
        conn.execute("INSERT INTO relay_users VALUES ('owner','o@example.test','owner','user',1,NULL,'now','salt','hash')", []).unwrap();
        let token = create_session(&conn, "session-secret", "owner").unwrap();
        assert_eq!(
            verify_session("session-secret", &token)
                .expect("new session must verify")
                .user_id,
            "owner"
        );
        let mut tampered = token.into_bytes();
        let last = tampered.last_mut().expect("session is non-empty");
        *last = if *last == b'a' { b'b' } else { b'a' };
        assert!(
            verify_session("session-secret", std::str::from_utf8(&tampered).unwrap()).is_none()
        );
    }

    #[tokio::test]
    async fn snapshots_existing_node_database_before_first_rust_open() {
        let data_dir = temporary_test_dir("node-backup");
        std::fs::create_dir_all(&data_dir).unwrap();
        let database_path = data_dir.join("relay-store.sqlite");
        let initial = RelayStore::open(database_path.clone(), "secret".to_string()).unwrap();
        {
            let conn = initial.conn.lock().await;
            let (salt, hash) = hash_password("password-1").unwrap();
            conn.execute(
                "INSERT INTO relay_users
                 (id,email,username,role,enabled,last_seen_at,created_at,password_salt,password_hash)
                 VALUES ('user','user@example.com','user','user',1,NULL,'2026-01-01T00:00:00Z',?1,?2)",
                params![salt, hash],
            )
            .unwrap();
        }
        drop(initial);

        let plan = inspect_relay_migration(&data_dir).unwrap();
        assert_eq!(plan.source_kind, "node");
        assert!(!plan.ready_for_rust);
        let refusal = RelayStore::open_data_dir(&data_dir, "secret".to_string(), false)
            .err()
            .expect("normal startup must refuse an unapproved Node database");
        assert!(refusal.to_string().contains("relay-migrate"));
        let report = migrate_relay_data_dir(&data_dir).unwrap();
        assert!(report.ready_for_rust);
        assert_eq!(report.user_count, 1);
        let reopened = RelayStore::open_data_dir(&data_dir, "secret".to_string(), false).unwrap();
        let backup_path = data_dir.join("relay-store.pre-rust-0.12.sqlite");
        assert!(backup_path.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&backup_path)
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let backup =
            Connection::open_with_flags(backup_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(
            backup
                .query_row("SELECT COUNT(*) FROM relay_users", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(backup);
        drop(reopened);
        std::fs::remove_dir_all(&data_dir).unwrap();
    }

    #[test]
    fn legacy_import_fails_on_unmappable_rows_and_keeps_source() {
        let data_dir = temporary_test_dir("invalid-legacy-import");
        std::fs::create_dir_all(&data_dir).unwrap();
        let legacy_path = data_dir.join("relay.sqlite");
        let legacy = Connection::open(&legacy_path).unwrap();
        legacy
            .execute_batch(
                "
                CREATE TABLE users (
                  id TEXT PRIMARY KEY,email TEXT NOT NULL,username TEXT NOT NULL,
                  password_hash TEXT NOT NULL,role TEXT NOT NULL,enabled INTEGER NOT NULL,created_at TEXT NOT NULL
                );
                CREATE TABLE devices (
                  id TEXT PRIMARY KEY,user_id TEXT NOT NULL,name TEXT NOT NULL,token TEXT,
                  token_hash TEXT NOT NULL,token_preview TEXT,created_at TEXT NOT NULL
                );
                CREATE TABLE shares (
                  id TEXT PRIMARY KEY,owner_user_id TEXT NOT NULL,target_username TEXT NOT NULL,
                  device_id TEXT NOT NULL,thread_id TEXT,workspace_id TEXT,thread_access TEXT NOT NULL,
                  workspace_access TEXT NOT NULL,created_at TEXT NOT NULL,revoked_at TEXT
                );
                CREATE TABLE grants (
                  id TEXT PRIMARY KEY,owner_user_id TEXT NOT NULL,target_username TEXT NOT NULL,
                  device_id TEXT NOT NULL,scope TEXT NOT NULL,thread_id TEXT,workspace_id TEXT,
                  thread_access TEXT NOT NULL,workspace_access TEXT NOT NULL,
                  can_create_threads INTEGER NOT NULL,created_at TEXT NOT NULL,revoked_at TEXT
                );
                INSERT INTO users VALUES
                  ('owner','owner@example.com','owner','legacy','user',1,'2026-01-01T00:00:00Z');
                INSERT INTO devices VALUES
                  ('device','owner','Laptop','rcd_old','old-hash','rcd_old','2026-01-01T00:00:00Z');
                INSERT INTO shares VALUES
                  ('share','owner','missing-target','device','thread',NULL,'read','none','2026-01-01T00:00:00Z',NULL);
                ",
            )
            .unwrap();
        drop(legacy);

        let error = migrate_relay_data_dir(&data_dir).unwrap_err();
        assert!(error.to_string().contains("count mismatch"));
        assert!(legacy_path.exists());
        assert!(!data_dir.join("relay-store.sqlite").exists());
        std::fs::remove_dir_all(&data_dir).unwrap();
    }
}

fn safe_dist_path(dist: &FsPath, url_path: &str) -> Option<PathBuf> {
    let rel = url_path.trim_start_matches('/');
    if rel.is_empty() {
        return Some(dist.join("index.html"));
    }
    if rel.split('/').any(|segment| segment == "..") {
        return None;
    }
    Some(dist.join(rel))
}

fn retired_worker_asset_path(path: &str) -> bool {
    path.starts_with("/assets/relayServiceWorker-")
        && path.ends_with(".js")
        && !path.trim_start_matches("/assets/").contains('/')
}

async fn spa_fallback(State(state): State<Arc<AppState>>, req: Request) -> Response {
    // API-only relays cannot supply executable content to the trusted Web origin.
    let path = req.uri().path();
    let api = path == "/relay"
        || path.starts_with("/relay/")
        || path == "/healthz"
        || path == "/supervisor/tunnel";
    if state.oauth.api_only(req.headers()) {
        // Updating an installed worker must succeed at its original URL rather
        // than redirecting across origins. This worker retires the old site.
        let retired_asset = retired_worker_asset_path(path);
        let old_worker =
            retired_asset || matches!(path, "/service-worker.js" | "/relayServiceWorker.js");
        if old_worker && matches!(*req.method(), Method::GET | Method::HEAD) {
            let mut response = Response::builder()
                .header(
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                )
                .header(header::CACHE_CONTROL, "no-store");
            // The installed asset worker already has scope /. Its replacement
            // needs the same maximum scope for the browser's update check.
            if retired_asset {
                response = response.header("service-worker-allowed", "/");
            }
            return response
                .body(if req.method() == Method::HEAD {
                    Body::empty()
                } else {
                    Body::from(include_str!("retired_service_worker.js"))
                })
                .unwrap();
        }
        if api {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "code": "not_found", "message": "not found" })),
            )
                .into_response();
        }
        if req.method() != Method::GET && req.method() != Method::HEAD {
            return StatusCode::NOT_FOUND.into_response();
        }
        let target = format!(
            "{}{}",
            state.oauth.web_origin.as_deref().unwrap(),
            req.uri()
                .path_and_query()
                .map(|p| p.as_str())
                .unwrap_or("/")
        );
        return Redirect::temporary(&target).into_response();
    }
    let Some(dist) = state.web_dist.as_ref() else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "code": "not_found", "message": "not found" })),
        )
            .into_response();
    };
    if req.method() != Method::GET && req.method() != Method::HEAD {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "code": "not_found", "message": "not found" })),
        )
            .into_response();
    }
    let path = req.uri().path();
    if path.starts_with("/relay/") || path == "/healthz" || path == "/supervisor/tunnel" {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "code": "not_found", "message": "not found" })),
        )
            .into_response();
    }
    let Some(candidate) = safe_dist_path(dist, path) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let has_ext = FsPath::new(path).extension().is_some();
    let file_path = if tokio::fs::metadata(&candidate)
        .await
        .map(|meta| meta.is_file())
        .unwrap_or(false)
    {
        candidate
    } else if has_ext {
        return StatusCode::NOT_FOUND.into_response();
    } else {
        dist.join("index.html")
    };
    match tokio::fs::read(&file_path).await {
        Ok(bytes) => {
            let is_html = file_path.extension().and_then(|ext| ext.to_str()) == Some("html");
            let (body, content_type) = if is_html {
                let html = String::from_utf8_lossy(&bytes);
                (
                    Body::from(inject_bootstrap(&html)),
                    "text/html; charset=utf-8",
                )
            } else {
                (Body::from(bytes), mime_for(&file_path))
            };
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, content_type)
                .header(
                    header::CACHE_CONTROL,
                    if is_html {
                        "no-cache"
                    } else {
                        "public, max-age=31536000, immutable"
                    },
                )
                .body(body)
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(_) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "code": "not_found",
                "message": "Relay web frontend is not built."
            })),
        )
            .into_response(),
    }
}
