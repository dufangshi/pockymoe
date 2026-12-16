//! Authentication state is server-owned. Signed tokens without a live session
//! record (including legacy sessions) intentionally require a new login.
use anyhow::{bail, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::{rngs::OsRng, RngCore};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::{fs::OpenOptions, io::Write, path::Path};

pub(crate) fn random_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(crate) fn token_hash(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

pub(crate) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS relay_security_events (id INTEGER PRIMARY KEY, user_id TEXT, event TEXT NOT NULL, resource_id TEXT, created_at INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS relay_auth_sessions (
        token_hash TEXT PRIMARY KEY,
        user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        strong_auth_at INTEGER,
        environment TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE IF NOT EXISTS relay_oauth_challenges (
        state_hash TEXT PRIMARY KEY, browser_hash TEXT NOT NULL, verifier TEXT NOT NULL,
        callback TEXT NOT NULL, expires_at INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS relay_auth_sessions_user ON relay_auth_sessions(user_id);
    CREATE INDEX IF NOT EXISTS relay_security_events_time ON relay_security_events(created_at);
    CREATE INDEX IF NOT EXISTS relay_security_events_user ON relay_security_events(user_id,created_at);
    DROP TRIGGER IF EXISTS relay_password_revoke_sessions;
    CREATE TRIGGER relay_password_revoke_sessions AFTER UPDATE OF password_hash ON relay_users
    WHEN NEW.password_hash<>''
    BEGIN DELETE FROM relay_auth_sessions WHERE user_id=NEW.id; END;
    CREATE TRIGGER IF NOT EXISTS relay_disabled_revoke_sessions AFTER UPDATE OF enabled ON relay_users
    WHEN NEW.enabled=0 BEGIN DELETE FROM relay_auth_sessions WHERE user_id=NEW.id; END;")?;
    if conn
        .prepare("SELECT trusted_browser_id FROM relay_auth_sessions LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_auth_sessions ADD COLUMN trusted_browser_id TEXT",
            [],
        )?;
    }
    if conn
        .prepare("SELECT renewed_at FROM relay_auth_sessions LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_auth_sessions ADD COLUMN renewed_at INTEGER",
            [],
        )?;
    }
    // Hash of the invite code given when a Google/GitHub sign-up started; the
    // callback checks it before creating an account. NULL for sign-in starts.
    if conn
        .prepare("SELECT invite_hash FROM relay_oauth_challenges LIMIT 0")
        .is_err()
    {
        conn.execute(
            "ALTER TABLE relay_oauth_challenges ADD COLUMN invite_hash TEXT",
            [],
        )?;
    }
    Ok(())
}

pub(crate) fn revoke_session(conn: &Connection, token: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM relay_auth_sessions WHERE token_hash=?1",
        params![token_hash(token)],
    )?;
    Ok(())
}

pub(crate) fn session_secret(data_dir: &Path) -> Result<String> {
    if let Ok(secret) = std::env::var("POCKYMOE_RELAY_SESSION_SECRET") {
        if secret.len() < 32 {
            bail!("POCKYMOE_RELAY_SESSION_SECRET must contain at least 32 characters");
        }
        return Ok(secret);
    }
    std::fs::create_dir_all(data_dir)?;
    let path = data_dir.join("session-secret");
    if path.exists() {
        let secret = std::fs::read_to_string(path)?.trim().to_owned();
        if secret.len() < 32 {
            bail!("Persisted relay session-secret is invalid; restore its backup");
        }
        return Ok(secret);
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    let secret = random_token();
    file.write_all(secret.as_bytes())?;
    file.sync_all()?;
    Ok(secret)
}

pub(crate) fn origin_allowed(headers: &axum::http::HeaderMap, public_base: Option<&str>) -> bool {
    let Some(origin) = headers.get("origin").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let raw_origin = origin;
    let Ok(origin) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(origin.scheme(), "http" | "https")
        || origin.host_str().is_none()
        || raw_origin != origin.origin().ascii_serialization()
    {
        return false;
    }
    if let Some(base) = public_base {
        return url::Url::parse(base).is_ok_and(|base| base.origin() == origin.origin());
    }
    let Some(host) = headers.get("host").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    // Host is the requested server authority. Never use arbitrary forwarded-host.
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");
    url::Url::parse(&format!("{scheme}://{host}"))
        .is_ok_and(|base| base.origin() == origin.origin())
}

/// Only configured transport peers may supply a visitor header/forwarding chain.
/// Default chain mode stops at the rightmost untrusted hop. Explicit CDN-header
/// mode relies on ingress access restrictions; the header is not authentication.
/// An empty peer configuration trusts neither header.
#[derive(Default)]
pub(crate) struct TrustedProxies {
    peers: Vec<std::net::IpAddr>,
    client_ip_header: Option<axum::http::HeaderName>,
}
impl TrustedProxies {
    pub fn parse(value: &str) -> Result<Self> {
        value
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| {
                part.parse().map(normalize_ip).map_err(|_| {
                    anyhow::anyhow!(
                        "POCKYMOE_TRUSTED_PROXY_IPS must contain comma-separated IP addresses"
                    )
                })
            })
            .collect::<Result<Vec<_>>>()
            .map(|peers| Self {
                peers,
                client_ip_header: None,
            })
    }
    pub fn with_client_ip_header(mut self, value: &str) -> Result<Self> {
        self.client_ip_header = match value.trim() {
            "" => None,
            value if value.eq_ignore_ascii_case("CF-Connecting-IP") => {
                Some(axum::http::HeaderName::from_static("cf-connecting-ip"))
            }
            _ => bail!("POCKYMOE_CLIENT_IP_HEADER must be empty or CF-Connecting-IP"),
        };
        Ok(self)
    }
    pub fn from_env() -> Result<Self> {
        Self::parse(&std::env::var("POCKYMOE_TRUSTED_PROXY_IPS").unwrap_or_default())?
            .with_client_ip_header(&std::env::var("POCKYMOE_CLIENT_IP_HEADER").unwrap_or_default())
    }
    pub fn client_ip(
        &self,
        peer: Option<std::net::IpAddr>,
        headers: &axum::http::HeaderMap,
    ) -> String {
        let Some(peer) = peer.map(normalize_ip) else {
            return "unknown".into();
        };
        if !self.peers.contains(&peer) {
            return peer.to_string();
        }
        if let Some(name) = &self.client_ip_header {
            // This deployment-specific header is authoritative only inside the
            // configured proxy boundary. Never fall back to attacker XFF when
            // it is missing/malformed; origin access must be restricted at ingress.
            let mut values = headers.get_all(name).iter();
            let value = values.next();
            if values.next().is_some() {
                return peer.to_string();
            }
            return value
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse().ok())
                .map(normalize_ip)
                .unwrap_or(peer)
                .to_string();
        }
        let values = headers
            .get_all("x-forwarded-for")
            .iter()
            .map(|value| value.to_str())
            .collect::<std::result::Result<Vec<_>, _>>();
        let Ok(values) = values else {
            return peer.to_string();
        };
        for raw in values.iter().rev().flat_map(|value| value.rsplit(',')) {
            let Ok(ip) = raw.trim().parse::<std::net::IpAddr>() else {
                return peer.to_string();
            };
            let ip = normalize_ip(ip);
            if !self.peers.contains(&ip) {
                return ip.to_string();
            }
        }
        peer.to_string()
    }
}
fn normalize_ip(ip: std::net::IpAddr) -> std::net::IpAddr {
    match ip {
        std::net::IpAddr::V6(ip) => ip
            .to_ipv4_mapped()
            .map(std::net::IpAddr::V4)
            .unwrap_or(std::net::IpAddr::V6(ip)),
        ip => ip,
    }
}

// CORS wraps all API responses, including authentication and CSRF errors.
pub(crate) async fn browser_security(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<super::AppState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::{
        http::{header, Method, StatusCode},
        response::IntoResponse,
    };
    let api = request.uri().path().starts_with("/relay/");
    let allowed = api && origin_allowed(request.headers(), state.oauth.browser_origin().as_deref());
    let origin = allowed.then(|| request.headers()[header::ORIGIN].clone());
    let preflight = api
        && request.method() == Method::OPTIONS
        && request
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let requested = request
        .headers()
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .cloned();
    let mut response = if preflight {
        let method_allowed = request
            .headers()
            .get(header::ACCESS_CONTROL_REQUEST_METHOD)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|m| {
                matches!(
                    m,
                    "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
                )
            });
        let headers_allowed = requested
            .as_ref()
            .map(|h| {
                h.to_str().ok().is_some_and(|h| {
                    h.split(',').all(|name| {
                        let name = name.trim().to_ascii_lowercase();
                        matches!(
                            name.as_str(),
                            "content-type"
                                | "accept"
                                | "range"
                                | "authorization"
                                | "if-none-match"
                                | "x-remote-codex-auth-realm"
                        ) || (name.starts_with("x-rcd-")
                            && name.parse::<header::HeaderName>().is_ok())
                    })
                })
            })
            .unwrap_or(true);
        if allowed && method_allowed && headers_allowed {
            let mut response = StatusCode::NO_CONTENT.into_response();
            let h = response.headers_mut();
            h.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS"
                    .parse()
                    .unwrap(),
            );
            if let Some(requested) = requested {
                h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested);
            }
            response
        } else {
            StatusCode::FORBIDDEN.into_response()
        }
    } else {
        browser_security_response(axum::extract::State(state), request, next).await
    };
    if api {
        response
            .headers_mut()
            .append(header::VARY, "Origin".parse().unwrap());
        if preflight {
            response.headers_mut().append(
                header::VARY,
                "Access-Control-Request-Method, Access-Control-Request-Headers"
                    .parse()
                    .unwrap(),
            );
        }
    }
    // Overwrite downstream device CORS: a device cannot widen the relay allowlist.
    response
        .headers_mut()
        .remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    response
        .headers_mut()
        .remove(header::ACCESS_CONTROL_ALLOW_CREDENTIALS);
    response
        .headers_mut()
        .remove(header::ACCESS_CONTROL_EXPOSE_HEADERS);
    if let Some(origin) = origin {
        let mut expose = vec![
            "allow".to_owned(),
            "content-disposition".to_owned(),
            "content-range".to_owned(),
            "accept-ranges".to_owned(),
            "etag".to_owned(),
            "x-total-count".to_owned(),
            "link".to_owned(),
        ];
        expose.extend(
            response
                .headers()
                .keys()
                .filter(|h| h.as_str().starts_with("x-rcd-"))
                .map(|h| h.as_str().to_owned()),
        );
        let h = response.headers_mut();
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        h.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            "true".parse().unwrap(),
        );
        h.insert(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            expose.join(", ").parse().unwrap(),
        );
    }
    response
}

async fn browser_security_response(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<super::AppState>>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::{
        http::{header, Method, StatusCode},
        response::IntoResponse,
    };
    let path = request.uri().path();
    // This document route either consumes an existing owner lease + cookie or
    // falls back to the Web sign-in flow. It never serves application content.
    let preview_entry = matches!(*request.method(), Method::GET | Method::HEAD)
        && super::preview::browser_entry_path(path);
    if state.oauth.api_only(request.headers())
        && !(path == "/relay"
            || path.starts_with("/relay/")
            || path == "/healthz"
            || path == "/supervisor/tunnel"
            || path.starts_with("/supervisor/port-stream/")
            || preview_entry)
    {
        return super::spa_fallback(axum::extract::State(state), request).await;
    }
    // This header is internal; callers cannot supply a resolved credential.
    request.headers_mut().remove("x-pockymoe-resolved-session");
    let headers = request.headers();
    if request.uri().path().starts_with("/relay/auth/") && request.method() != Method::GET {
        let peer = request
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|p| p.0.ip());
        let peer = state.trusted_proxies.client_ip(peer, headers);
        if !state.admission.allow(format!("auth-ip:{peer}"), 120, 60) {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
    }
    let websocket = headers
        .get("upgrade")
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let mutation = !matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    let has_origin = headers.contains_key("origin");
    let authenticated_native = super::bearer_token(headers).is_some();
    // Older supervisors authenticate this native-only endpoint with a query token.
    // Its handler still validates the device-token hash; browser Origin checks apply.
    let native_device_tunnel = request.uri().path() == "/supervisor/tunnel";
    let cross_site = headers
        .get("sec-fetch-site")
        .is_some_and(|v| v == "cross-site");
    // The server-rendered consent form posts from the Relay origin, not the
    // separately hosted Web origin. This exception is restricted to this route.
    let mutation_origin = if request.uri().path() == "/relay/auth/mobile/consent" {
        state.oauth.public_base_url.clone()
    } else {
        state.oauth.browser_origin()
    };
    if (mutation || websocket)
        && ((has_origin && !origin_allowed(headers, mutation_origin.as_deref()))
            || cross_site
            || (websocket && !has_origin && !authenticated_native && !native_device_tunnel))
    {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(
                serde_json::json!({"code":"forbidden","message":"Request origin is not allowed"}),
            ),
        )
            .into_response();
    }
    // A cookie-authenticated mutation must prove same-origin, even for requests
    // which avoid CORS preflight. Explicit native bearer clients have no cookies.
    if mutation
        && (super::relay_cookie(headers).is_some()
            || cookie(headers, "remote_codex_relay_admin_session").is_some())
        && !authenticated_native
        && !has_origin
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let query: super::TokenQuery = super::TokenQuery {
        token: request.uri().query().and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "token")
                .map(|(_, v)| v.into_owned())
        }),
        relay_session: request.uri().query().and_then(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .find(|(k, _)| k == "relaySession")
                .map(|(_, v)| v.into_owned())
        }),
        ..Default::default()
    };
    let resolved_token = if request.uri().path().starts_with("/relay/admin/") {
        super::bearer_token(headers).or_else(|| cookie(headers, "remote_codex_relay_admin_session"))
    } else {
        super::extract_session_token(headers, &query)
    };
    if let Some(token) = &resolved_token {
        // Every request with a session: from the access cache, not the store
        // lock (`authz`).
        if let Some(session) = state.store.session(token).await {
            if !preview_entry
                && !super::account::request_allowed(
                    &session.user,
                    &session.mode,
                    request.method(),
                    request.uri(),
                )
            {
                return (StatusCode::FORBIDDEN, axum::Json(serde_json::json!({
                    "code":"forbidden",
                    "message":if session.mode == super::account::RECOVERY { "Complete account recovery first" } else { "Secure your account first" }
                }))).into_response();
            }
        }
    }
    let Ok(resolved_header) = resolved_token.as_deref().unwrap_or("").parse() else {
        return super::unauthorized();
    };
    request
        .headers_mut()
        .insert("x-pockymoe-resolved-session", resolved_header);
    let transport_worker = request
        .uri()
        .path()
        .starts_with("/assets/relayServiceWorker-");
    let api_only = state.oauth.api_only(request.headers());
    let retired_worker = api_only
        && matches!(*request.method(), Method::GET | Method::HEAD)
        && super::retired_worker_asset_path(request.uri().path());
    let consent_document = request.uri().path() == "/relay/auth/mobile/consent"
        || (request.uri().path().starts_with("/relay/auth/oauth/")
            && request.uri().path().ends_with("/start"));
    let mut response = next.run(request).await;
    let retirement_response = retired_worker && response.status() == StatusCode::OK;
    let h = response.headers_mut();
    if api_only && !retirement_response {
        h.remove("service-worker-allowed");
    }
    if transport_worker && !api_only {
        h.insert("service-worker-allowed", "/".parse().unwrap());
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    // Only the Relay-owned HTML consent form needs a same-origin referrer
    // policy to retain the browser's POST Origin. All other responses keep the
    // existing no-referrer clamp, regardless of upstream response headers.
    let consent_html = consent_document
        && h.get(header::CONTENT_TYPE).is_some_and(|value| {
            value
                .to_str()
                .is_ok_and(|value| value.starts_with("text/html"))
        });
    h.insert(
        header::REFERRER_POLICY,
        if consent_html {
            "same-origin"
        } else {
            "no-referrer"
        }
        .parse()
        .unwrap(),
    );
    h.insert(header::X_FRAME_OPTIONS, "DENY".parse().unwrap());
    let bootstrap = super::RELAY_BOOTSTRAP
        .trim_start_matches("<script>")
        .trim_end_matches("</script>");
    let bootstrap_hash =
        base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bootstrap.as_bytes()));
    // The Web frames embeddable previews (an editor panel). CSP cannot say
    // `p-*`, so this allows every subdomain of the preview base; each
    // preview's own frame-ancestors limits who may frame it.
    let preview_frames = state
        .preview
        .frame_source()
        .map(|source| format!(" {source}"))
        .unwrap_or_default();
    h.entry(header::CONTENT_SECURITY_POLICY).or_insert(format!("default-src 'self'; script-src 'self' 'wasm-unsafe-eval' 'sha256-{bootstrap_hash}'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self'; worker-src 'self'; frame-src 'self' blob:{preview_frames}; object-src 'none'; base-uri 'self'; frame-ancestors 'none'").parse().unwrap());
    if h.contains_key(header::SET_COOKIE) {
        h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    }
    if state
        .oauth
        .public_base_url
        .as_deref()
        .is_some_and(|u| u.starts_with("https://"))
    {
        h.insert(
            header::STRICT_TRANSPORT_SECURITY,
            "max-age=31536000".parse().unwrap(),
        );
    }
    response
}

pub(crate) fn cookie(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get("cookie")?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key == name && !value.is_empty()).then(|| value.to_string())
        })
}

/// `invite_hash` is the `token_hash` of an invite code the browser supplied;
/// it stays on the relay and never travels through the provider.
pub(crate) fn start_oauth(
    conn: &Connection,
    state: &str,
    callback: &str,
    invite_hash: Option<&str>,
) -> Result<(String, String)> {
    let browser = random_token();
    let verifier = random_token();
    let now = chrono::Utc::now().timestamp_millis();
    conn.execute(
        "DELETE FROM relay_oauth_challenges WHERE expires_at<=?1",
        params![now],
    )?;
    let count: i64 = conn.query_row("SELECT count(*) FROM relay_oauth_challenges", [], |r| {
        r.get(0)
    })?;
    if count >= 4096 {
        bail!("Too many pending OAuth logins");
    }
    conn.execute("INSERT INTO relay_oauth_challenges(state_hash,browser_hash,verifier,callback,expires_at,invite_hash) VALUES (?1,?2,?3,?4,?5,?6)",
        params![token_hash(state), token_hash(&browser), verifier, callback, now + 600_000, invite_hash])?;
    Ok((browser, verifier))
}

pub(crate) struct OAuthChallenge {
    pub verifier: String,
    pub callback: String,
    pub invite_hash: Option<String>,
}

pub(crate) fn consume_oauth(
    conn: &Connection,
    state: &str,
    browser: &str,
) -> Option<OAuthChallenge> {
    conn.query_row("DELETE FROM relay_oauth_challenges WHERE state_hash=?1 AND browser_hash=?2 AND expires_at>?3 RETURNING verifier,callback,invite_hash",
        params![token_hash(state), token_hash(browser), chrono::Utc::now().timestamp_millis()],
        |r| Ok(OAuthChallenge { verifier: r.get(0)?, callback: r.get(1)?, invite_hash: r.get(2)? })).ok()
}

/// Process-local admission bounds supplement the durable per-challenge limits.
/// Peer addresses come from the listener, never untrusted forwarding headers.
#[derive(Default)]
pub(crate) struct Admission {
    buckets: std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, u32)>>,
    /// Refusals by kind (the key's prefix, such as `login`) since the last
    /// statistics sample. The key's subject (account, address) is not kept.
    refused: std::sync::Mutex<std::collections::HashMap<String, u64>>,
}
impl Admission {
    pub fn allow(&self, key: String, limit: u32, seconds: u64) -> bool {
        let allowed = self.check(&key, limit, seconds);
        if !allowed {
            let kind = key.split(':').next().unwrap_or("other").to_string();
            *self
                .refused
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .entry(kind)
                .or_insert(0) += 1;
        }
        allowed
    }
    pub fn take_refusals(&self) -> Vec<(String, u64)> {
        std::mem::take(&mut *self.refused.lock().unwrap_or_else(|e| e.into_inner()))
            .into_iter()
            .collect()
    }
    fn check(&self, key: &str, limit: u32, seconds: u64) -> bool {
        let mut buckets = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        let now = std::time::Instant::now();
        buckets.retain(|_, (start, _)| now.duration_since(*start).as_secs() < 600);
        if buckets.len() >= 8192 && !buckets.contains_key(key) {
            return false;
        }
        let (start, count) = buckets.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(*start).as_secs() >= seconds {
            *start = now;
            *count = 0;
        }
        if *count >= limit {
            return false;
        }
        *count += 1;
        true
    }
}

// Deliberately no passwords, tokens, OTPs, request bodies, or raw user agents.
// Retention (days, with a row cap) is applied by the statistics maintenance
// (metrics::prune), not on every write.
pub(crate) fn audit(conn: &Connection, user: Option<&str>, event: &str, resource: Option<&str>) {
    let now = chrono::Utc::now().timestamp_millis();
    if conn.execute("INSERT INTO relay_security_events(user_id,event,resource_id,created_at) VALUES (?1,?2,?3,?4)",params![user,event,resource,now]).is_err() {tracing::warn!(event,"Security audit write failed");}
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn oauth_requires_original_browser_and_is_single_use() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE relay_oauth_challenges(state_hash TEXT PRIMARY KEY,browser_hash TEXT,verifier TEXT,callback TEXT,expires_at INTEGER)").unwrap();
        // The invite column arrives through the additive migration.
        conn.execute_batch(
            "CREATE TABLE relay_users(id TEXT PRIMARY KEY, password_hash TEXT, enabled INTEGER)",
        )
        .unwrap();
        ensure_schema(&conn).unwrap();
        ensure_schema(&conn).unwrap();
        let (browser, verifier) =
            start_oauth(&conn, "state", "https://relay.example/callback", None).unwrap();
        assert!(consume_oauth(&conn, "state", "another browser").is_none());
        let result = consume_oauth(&conn, "state", &browser).unwrap();
        assert_eq!(
            (result.verifier, result.callback, result.invite_hash),
            (verifier, "https://relay.example/callback".into(), None)
        );
        assert!(consume_oauth(&conn, "state", &browser).is_none());
        let (browser, _) = start_oauth(
            &conn,
            "invited",
            "https://relay.example/callback",
            Some(&token_hash("invite code")),
        )
        .unwrap();
        let result = consume_oauth(&conn, "invited", &browser).unwrap();
        assert_eq!(result.invite_hash, Some(token_hash("invite code")));
    }
    #[test]
    fn configured_origin_is_not_overridden_by_proxy_headers() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("host", "attacker.example".parse().unwrap());
        headers.insert("x-forwarded-host", "relay.example".parse().unwrap());
        headers.insert("origin", "https://attacker.example".parse().unwrap());
        assert!(!origin_allowed(&headers, Some("https://relay.example")));
        headers.insert("origin", "https://relay.example".parse().unwrap());
        assert!(origin_allowed(&headers, Some("https://relay.example")));
        headers.insert("origin", "null".parse().unwrap());
        assert!(!origin_allowed(&headers, Some("https://relay.example")));
    }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;
    #[test]
    fn trusted_proxy_chain_ignores_untrusted_prefixes_and_rejects_invalid_configuration() {
        let policy = TrustedProxies::parse("127.0.0.1,::1,10.0.0.1").unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("cf-connecting-ip", "203.0.113.250".parse().unwrap());
        headers.insert(
            "x-forwarded-for",
            "203.0.113.66, 198.51.100.20, 10.0.0.1".parse().unwrap(),
        );
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "198.51.100.20"
        );
        assert_eq!(
            policy.client_ip(Some("::ffff:127.0.0.1".parse().unwrap()), &headers),
            "198.51.100.20"
        );
        assert_eq!(
            policy.client_ip(Some("192.0.2.1".parse().unwrap()), &headers),
            "192.0.2.1"
        );
        assert_eq!(
            TrustedProxies::default().client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "127.0.0.1"
        );
        headers.insert("x-forwarded-for", "198.51.100.20, invalid".parse().unwrap());
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "127.0.0.1"
        );
        assert!(TrustedProxies::parse("https://proxy.example.com").is_err());
    }
    #[test]
    fn configured_cloudflare_header_is_trusted_only_from_explicit_peers_and_ignores_xff() {
        let policy = TrustedProxies::parse("127.0.0.1")
            .unwrap()
            .with_client_ip_header("CF-Connecting-IP")
            .unwrap();
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("cf-connecting-ip", "198.51.100.41".parse().unwrap());
        headers.insert(
            "x-forwarded-for",
            "203.0.113.234, 192.0.2.1".parse().unwrap(),
        );
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "198.51.100.41"
        );
        assert_eq!(
            policy.client_ip(Some("192.0.2.2".parse().unwrap()), &headers),
            "192.0.2.2"
        );
        headers.insert("x-forwarded-for", "203.0.113.235".parse().unwrap());
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "198.51.100.41"
        );
        headers.remove("cf-connecting-ip");
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "127.0.0.1"
        );
        headers.insert("cf-connecting-ip", "invalid".parse().unwrap());
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "127.0.0.1"
        );
        headers.insert("cf-connecting-ip", "198.51.100.41".parse().unwrap());
        headers.append("cf-connecting-ip", "198.51.100.42".parse().unwrap());
        assert_eq!(
            policy.client_ip(Some("127.0.0.1".parse().unwrap()), &headers),
            "127.0.0.1"
        );
        assert!(TrustedProxies::default()
            .with_client_ip_header("X-Anything")
            .is_err());
    }
    #[tokio::test]
    async fn auth_middleware_uses_proxied_client_buckets_too() {
        let (mut state, dir) = crate::tests::test_app_state("auth-proxy-limit");
        std::sync::Arc::get_mut(&mut state).unwrap().trusted_proxies =
            TrustedProxies::parse("127.0.0.1")
                .unwrap()
                .with_client_ip_header("CF-Connecting-IP")
                .unwrap();
        let app = axum::Router::new()
            .route(
                "/relay/auth/proxy-test",
                axum::routing::post(|| async { axum::http::StatusCode::OK }),
            )
            .layer(axum::middleware::from_fn_with_state(
                state.clone(),
                browser_security,
            ));
        use tower::ServiceExt;
        for index in 0..121 {
            let mut request = axum::http::Request::post("/relay/auth/proxy-test")
                .header("cf-connecting-ip", "198.51.100.30")
                .body(axum::body::Body::empty())
                .unwrap();
            request.extensions_mut().insert(axum::extract::ConnectInfo(
                "127.0.0.1:40000".parse::<std::net::SocketAddr>().unwrap(),
            ));
            assert_eq!(
                app.clone().oneshot(request).await.unwrap().status(),
                if index < 120 {
                    axum::http::StatusCode::OK
                } else {
                    axum::http::StatusCode::TOO_MANY_REQUESTS
                }
            );
        }
        let mut request = axum::http::Request::post("/relay/auth/proxy-test")
            .header("cf-connecting-ip", "198.51.100.31")
            .body(axum::body::Body::empty())
            .unwrap();
        request.extensions_mut().insert(axum::extract::ConnectInfo(
            "127.0.0.1:40000".parse::<std::net::SocketAddr>().unwrap(),
        ));
        assert_eq!(
            app.oneshot(request).await.unwrap().status(),
            axum::http::StatusCode::OK
        );
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
