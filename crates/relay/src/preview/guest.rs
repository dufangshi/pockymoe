use super::*;
use std::time::Instant;

const UNLOCK: &str = "/.pockymoe/preview-unlock";

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Access {
    pub(super) parent: String,
    verifier: Option<String>,
    expires: i64,
}

pub(super) fn alias(mapping: &Mapping, input: &Value) -> Option<Mapping> {
    let id = input["id"].as_str()?;
    let expires = input["expiresAt"].as_i64()?;
    let remaining = expires.saturating_sub(chrono::Utc::now().timestamp_millis());
    if id == mapping.id
        || id.len() != 32
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || !(1..=9 * 3600 * 1000).contains(&remaining)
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
        }),
        ..mapping.clone()
    })
}

pub(super) fn matches(mapping: &Mapping, grant: &Grant) -> bool {
    grant.session.is_empty()
        && grant.device == mapping.device
        && grant.mapping == mapping.id
        && grant.expires > Instant::now()
        && grant
            .lease
            .as_deref()
            .and_then(|value| value.strip_prefix("guest:"))
            == Some(mapping.id.as_str())
        && mapping
            .guest
            .as_ref()
            .is_some_and(|access| access.expires > chrono::Utc::now().timestamp_millis())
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
    grant: Grant,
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
    if !allow_attempt(hub, &grant.mapping) {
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
    let salt = grant.mapping.clone();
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
    let mut sessions = hub.guest_sessions.lock().unwrap();
    sessions.retain(|_, entry| entry.expires > Instant::now());
    if sessions.len() >= 4096 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let token = Uuid::new_v4().to_string();
    let age = grant
        .expires
        .saturating_duration_since(Instant::now())
        .as_secs();
    sessions.insert(token.clone(), grant);
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, destination.as_str())
        .header(
            header::SET_COOKIE,
            format!("{COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={age}"),
        )
        .body(Body::empty())
        .unwrap()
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
    let remaining = access
        .expires
        .saturating_sub(chrono::Utc::now().timestamp_millis());
    if remaining <= 0 {
        return StatusCode::GONE.into_response();
    }
    static CLOCK: std::sync::OnceLock<(Instant, i64)> = std::sync::OnceLock::new();
    let (start, epoch) =
        CLOCK.get_or_init(|| (Instant::now(), chrono::Utc::now().timestamp_millis()));
    let expires =
        *start + Duration::from_millis(access.expires.saturating_sub(*epoch).max(0) as u64);
    let mut grant = Grant {
        mapping: mapping.id.clone(),
        device: mapping.device.clone(),
        session: String::new(),
        lease: Some(format!("guest:{}", mapping.id)),
        expires,
    };
    if request.headers().contains_key("service-worker")
        || matches!(*request.method(), Method::CONNECT | Method::TRACE)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.uri().path() == UNLOCK {
        return match &access.verifier {
            Some(verifier) => unlock(&state.preview, request, &origin, grant, verifier).await,
            None => StatusCode::NOT_FOUND.into_response(),
        };
    }
    if access.verifier.is_some() {
        let session = security::cookie(request.headers(), COOKIE).and_then(|token| {
            state
                .preview
                .guest_sessions
                .lock()
                .unwrap()
                .get(&token)
                .cloned()
        });
        let Some(session) = session.filter(|entry| matches(&mapping, entry)) else {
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
        };
        grant = session;
    }
    proxy(state, request, mapping, grant, origin).await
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
