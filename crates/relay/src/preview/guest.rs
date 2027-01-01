use super::*;
use std::time::Instant;

const UNLOCK: &str = "/.pockymoe/preview-unlock";

/// The longest a guest link an older Supervisor made can last (eight hours and
/// room for clocks that differ).
const LEGACY_LIFETIME_MS: i64 = 9 * 3600 * 1000;
/// How long entering the passphrase lasts without another visit. The link
/// itself may have no end; what a browser holds always does.
const SESSION_LIFETIME: Duration = Duration::from_secs(8 * 3600);
/// Passphrase sessions in total, and per link: one busy link cannot keep
/// others from being unlocked.
const SESSIONS: usize = 4096;
const SESSIONS_PER_LINK: usize = 256;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Access {
    pub(super) parent: String,
    verifier: Option<String>,
    /// `None`: until the device reports that it was revoked.
    expires: Option<i64>,
    /// Which terms these are. The device refuses a connection opened under
    /// others. Absent for a link an older Supervisor made.
    revision: Option<String>,
}
impl Access {
    /// The device showed that the address is its own ([`alias`]).
    pub(super) fn proven(&self) -> bool {
        self.revision.is_some()
    }
}

/// One browser that entered the passphrase.
#[derive(Clone)]
pub(super) struct Session {
    mapping: String,
    device: String,
    /// The passphrase it knew. A new one ends the session.
    verifier: String,
    expires: Instant,
}
impl Session {
    pub(super) fn device(&self) -> &str {
        &self.device
    }
    pub(super) fn mapping(&self) -> &str {
        &self.mapping
    }
    pub(super) fn opens(&self, mapping: &Mapping) -> bool {
        self.expires > Instant::now()
            && self.mapping == mapping.id
            && self.device == mapping.device
            && mapping
                .guest
                .as_ref()
                .is_some_and(|access| access.verifier.as_ref() == Some(&self.verifier))
    }
}

/// What the device checks when it opens a guest connection.
fn lease(mapping: &Mapping) -> Option<String> {
    let access = mapping.guest.as_ref()?;
    Some(match &access.revision {
        Some(revision) => format!("guest:{}:{revision}", mapping.id),
        None => format!("guest:{}", mapping.id),
    })
}

fn token(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|value| (16..=64).contains(&value.len()))
        .filter(|value| value.bytes().all(|byte| byte.is_ascii_alphanumeric()))
}

pub(super) fn alias(mapping: &Mapping, input: &Value) -> Option<Mapping> {
    let id = input["id"].as_str()?;
    let now = chrono::Utc::now().timestamp_millis();
    let (expires, revision) = match (&input["seed"], &input["revision"]) {
        (Value::Null, Value::Null) => {
            let expires = input["expiresAt"].as_i64()?;
            if !(1..=LEGACY_LIFETIME_MS).contains(&expires.saturating_sub(now)) {
                return None;
            }
            (Some(expires), None)
        }
        (seed, revision) => {
            // A link that may have no end outlives its device being offline.
            // Its ID commits to the device, so nobody else can serve it then.
            if pockymoe_protocol::preview::guest_id(&mapping.device, token(seed)?) != id {
                return None;
            }
            let expires = match input.get("expiresAt")? {
                Value::Null => None,
                value => Some(value.as_i64().filter(|expires| *expires > now)?),
            };
            (expires, Some(token(revision)?.to_owned()))
        }
    };
    if id == mapping.id
        || id.len() != 32
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return None;
    }
    let verifier = match input["mode"].as_str()? {
        "public" if input["verifier"].is_null() => None,
        "password" => Some(
            input["verifier"]
                .as_str()
                .filter(|value| valid_lease(value))?
                .to_owned(),
        ),
        _ => return None,
    };
    Some(Mapping {
        id: id.into(),
        thread: None,
        embed: false,
        guest: Some(Access {
            parent: mapping.id.clone(),
            verifier,
            expires,
            revision,
        }),
        ..mapping.clone()
    })
}

pub(super) fn matches(mapping: &Mapping, grant: &Grant) -> bool {
    grant.session.is_empty()
        && grant.device == mapping.device
        && grant.mapping == mapping.id
        && grant.expires > Instant::now()
        && grant.lease.is_some()
        && grant.lease == lease(mapping)
        && mapping.guest.as_ref().is_some_and(|access| {
            access
                .expires
                .is_none_or(|at| at > chrono::Utc::now().timestamp_millis())
        })
}

fn chinese(request: &Request) -> bool {
    request
        .headers()
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().starts_with("zh"))
}

fn prompt(target: &str, incorrect: bool, chinese: bool) -> Response {
    let destination: String = url::form_urlencoded::byte_serialize(target.as_bytes()).collect();
    let (lang, heading, label, button, invalid) = if chinese {
        (
            "zh-CN",
            "此预览需要访问口令",
            "访问口令",
            "打开预览",
            "口令不正确，请重试。",
        )
    } else {
        (
            "en",
            "This preview is protected",
            "Passphrase",
            "Open preview",
            "Incorrect passphrase. Try again.",
        )
    };
    let error = if incorrect {
        format!("<p role=alert>{invalid}</p>")
    } else {
        String::new()
    };
    let html = format!(
        r#"<!doctype html><html lang="{lang}"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{label} · Pockymoe</title>
<style>
html{{color-scheme:light dark;font:16px system-ui;background:light-dark(#f7f8f6,#101315);color:light-dark(#16201d,#eef3f0)}}
body{{min-height:96svh;display:grid;place-items:center;margin:0}}
main{{width:min(84vw,21rem)}}small{{font-weight:650;color:light-dark(#167654,#53d7a5)}}
h1{{font-size:1.35rem;margin:12px 0 22px}}
input,button{{display:block;box-sizing:border-box;width:100%;padding:13px;border:1px solid #8886;border-radius:10px;font:inherit}}
input:focus{{outline:2px solid #28ac80;outline-offset:2px}}
button{{margin-top:14px;background:#167654;color:white;cursor:pointer;font-weight:600}}
p{{color:light-dark(#a43131,#ffb4ab)}}
</style>
<main><small>Pockymoe</small><h1>{heading}</h1><form method="post" action="{UNLOCK}?to={destination}">
<input aria-label="{label}" placeholder="{label}" type="password" name="password" autocomplete="off" required autofocus>
{error}<button>{button}</button></form></main></html>"#
    );
    Response::builder().status(StatusCode::UNAUTHORIZED).header(header::CONTENT_TYPE,"text/html; charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY,"default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'")
        .body(Body::from(html)).unwrap()
}

fn allow_attempt(hub: &Hub, id: &str) -> bool {
    let mut attempts = hub.attempts.lock().unwrap();
    attempts.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(60));
    if attempts.len() >= 4096 && !attempts.contains_key(id) {
        return false;
    }
    let (_, count) = attempts.entry(id.to_owned()).or_insert((Instant::now(), 0));
    if *count >= 8 {
        return false;
    }
    *count += 1;
    true
}

async fn unlock(
    hub: &Hub,
    request: Request,
    origin: &url::Url,
    mapping: &Mapping,
    remaining: Duration,
    verifier: &str,
) -> Response {
    if request.method() != Method::POST
        || request
            .headers()
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok())
            != Some(origin.origin().ascii_serialization().as_str())
        || !request
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|value| {
                value
                    .as_bytes()
                    .starts_with(b"application/x-www-form-urlencoded")
            })
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let target = url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
        .find(|(key, _)| key == "to")
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| "/".into());
    let Ok(destination) = origin.join(&target) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !target.starts_with('/')
        || target.starts_with("//")
        || target.contains('\\')
        || target.len() > 8192
        || destination.origin() != origin.origin()
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !allow_attempt(hub, &mapping.id) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            "Too many attempts. Retry in one minute.",
        )
            .into_response();
    }
    let zh = chinese(&request);
    let Ok(body) = axum::body::to_bytes(request.into_body(), 1024).await else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(password) = url::form_urlencoded::parse(&body)
        .find(|(key, _)| key == "password")
        .map(|(_, value)| value.into_owned())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let Ok(permit) = LIMIT.try_acquire() else {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    };
    let salt = mapping.id.clone();
    let expected = verifier.to_owned();
    let valid = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        crate::verify_password(&password, &salt, &expected)
    })
    .await
    .unwrap_or(false);
    if !valid {
        return prompt(&target, true, zh);
    }
    let token = Uuid::new_v4().to_string();
    let age = remaining.min(SESSION_LIFETIME);
    let mut sessions = hub.guest_sessions.lock().unwrap();
    let now = Instant::now();
    sessions.retain(|_, entry| entry.expires > now);
    let ours = sessions
        .iter()
        .filter(|(_, entry)| entry.mapping == mapping.id);
    if ours.clone().count() >= SESSIONS_PER_LINK {
        let oldest = ours
            .min_by_key(|(_, entry)| entry.expires)
            .map(|(token, _)| token.clone());
        if let Some(oldest) = oldest {
            sessions.remove(&oldest);
        }
    }
    if sessions.len() >= SESSIONS {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    sessions.insert(
        token.clone(),
        Session {
            mapping: mapping.id.clone(),
            device: mapping.device.clone(),
            verifier: verifier.to_owned(),
            expires: now + age,
        },
    );
    drop(sessions);
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, destination.as_str())
        .header(header::SET_COOKIE, session_cookie(&token, age))
        .body(Body::empty())
        .unwrap()
}

fn session_cookie(token: &str, age: Duration) -> String {
    format!(
        "{COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
        age.as_secs().max(1)
    )
}

/// The passphrase session of a request, and a fresh cookie once half of its
/// time has passed: a browser that keeps visiting is not asked again.
fn session(
    hub: &Hub,
    headers: &HeaderMap,
    mapping: &Mapping,
    remaining: Duration,
) -> Option<Option<String>> {
    let token = security::cookie(headers, COOKIE)?;
    let mut sessions = hub.guest_sessions.lock().unwrap();
    let entry = sessions
        .get_mut(&token)
        .filter(|entry| entry.opens(mapping))?;
    let now = Instant::now();
    let age = remaining.min(SESSION_LIFETIME);
    if entry.expires.saturating_duration_since(now) < age / 2 {
        entry.expires = now + age;
        return Some(Some(session_cookie(&token, age)));
    }
    Some(None)
}

async fn serve(state: Arc<AppState>, request: Request, mapping: Mapping) -> Response {
    let Some(origin) = state
        .preview
        .origin(&mapping.id)
        .filter(|url| url.scheme() == "https")
    else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let access = mapping.guest.as_ref().unwrap();
    // No end: still a point in time, far enough that none of this outlives it.
    const FAR: Duration = Duration::from_secs(3650 * 24 * 3600);
    let remaining = match access.expires {
        Some(expires) => {
            let left = expires.saturating_sub(chrono::Utc::now().timestamp_millis());
            if left <= 0 {
                return StatusCode::GONE.into_response();
            }
            Duration::from_millis(left as u64).min(FAR)
        }
        None => FAR,
    };
    // Requests of one link share pooled connections, which compare their
    // grants: the end must be the same instant for all of them.
    static CLOCK: std::sync::OnceLock<(Instant, i64)> = std::sync::OnceLock::new();
    let (start, epoch) =
        CLOCK.get_or_init(|| (Instant::now(), chrono::Utc::now().timestamp_millis()));
    let end = access.expires.map_or(FAR * 2, |expires| {
        Duration::from_millis(expires.saturating_sub(*epoch).max(0) as u64).min(FAR * 2)
    });
    let grant = Grant {
        mapping: mapping.id.clone(),
        device: mapping.device.clone(),
        session: String::new(),
        lease: lease(&mapping),
        expires: *start + end,
    };
    if request.headers().contains_key("service-worker")
        || matches!(*request.method(), Method::CONNECT | Method::TRACE)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.uri().path() == UNLOCK {
        return match &access.verifier {
            Some(verifier) => {
                unlock(
                    &state.preview,
                    request,
                    &origin,
                    &mapping,
                    remaining,
                    verifier,
                )
                .await
            }
            None => StatusCode::NOT_FOUND.into_response(),
        };
    }
    let mut renewed = None;
    if access.verifier.is_some() {
        match session(&state.preview, request.headers(), &mapping, remaining) {
            Some(cookie) => renewed = cookie,
            None => {
                return if navigation(&request) && !request.headers().contains_key(header::UPGRADE) {
                    prompt(
                        request
                            .uri()
                            .path_and_query()
                            .map_or("/", |path| path.as_str()),
                        false,
                        chinese(&request),
                    )
                } else {
                    StatusCode::UNAUTHORIZED.into_response()
                };
            }
        }
    }
    let mut response = proxy(state, request, mapping, grant, origin).await;
    if let Some(cookie) = renewed.and_then(|cookie| cookie.parse().ok()) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    response
}

pub(super) async fn gateway(state: Arc<AppState>, request: Request, mapping: Mapping) -> Response {
    let mut response = serve(state, request, mapping).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    response
        .headers_mut()
        .insert(header::REFERRER_POLICY, "same-origin".parse().unwrap());
    response
        .headers_mut()
        .insert("x-robots-tag", "noindex, nofollow".parse().unwrap());
    response
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Moves every passphrase session `by` closer to its end.
    pub(in crate::preview) fn age_sessions(hub: &Hub, by: Duration) {
        for session in hub.guest_sessions.lock().unwrap().values_mut() {
            session.expires -= by;
        }
    }
}
