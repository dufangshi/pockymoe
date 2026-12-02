//! Where Plane events come from. Rules, messages and delivery see only this
//! interface: an append-only log of normalised events (the bridge feed's event
//! model, docs/plane.md#event-model) read from a cursor. The bridge serves such
//! a log itself; the Plane API source builds one locally from polling.
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// 401/403: stop until the owner reconnects.
    Unauthorized,
    /// A 403 on one Plane project: that project is skipped and reported; the
    /// source keeps polling the others. Elsewhere it counts as Unauthorized.
    Forbidden,
    /// 410: the cursor is older than retention.
    CursorExpired,
    /// 409: the cursor is beyond the head (log recreated, or another log).
    CursorAhead,
    /// Network, timeout, 429, 5xx: retried later.
    Transient,
    /// Malformed answers and other 4xx.
    Invalid,
    NotFound,
}

#[derive(Clone, Debug)]
pub struct SourceError {
    pub kind: ErrorKind,
    pub message: String,
    /// The error body (`oldest`, `head`, `epoch` for 409/410).
    pub body: Value,
    /// From `Retry-After` on a 429.
    pub retry_after: Option<Duration>,
}

impl SourceError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            body: json!({}),
            retry_after: None,
        }
    }
    pub fn transient(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Transient, message)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Invalid, message)
    }
}

impl std::fmt::Display for SourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// One page of the log (FEED.md "Response 200").
#[derive(Clone, Debug)]
pub struct Page {
    pub events: Vec<Value>,
    pub cursor: i64,
    pub head: i64,
    pub oldest: i64,
    pub epoch: Option<String>,
    pub more: bool,
}

/// Where the next read starts after (re)connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartFrom {
    /// Only events from now on.
    Now,
    /// Everything still retained (bridge) or the last 24 hours (Plane API).
    Oldest,
    /// The saved cursor, when the source is the same.
    Keep,
}

impl StartFrom {
    pub fn parse(value: Option<&str>) -> Option<Self> {
        match value {
            None | Some("keep") => Some(Self::Keep),
            Some("now") => Some(Self::Now),
            Some("oldest") => Some(Self::Oldest),
            _ => None,
        }
    }
}

#[async_trait]
pub trait EventSource: Send + Sync {
    /// `bridge` or `api`.
    fn kind(&self) -> &'static str;
    /// Events with `id > after`, waiting up to `wait` seconds when there are none.
    async fn fetch(&self, after: i64, wait: u64, limit: usize) -> Result<Page, SourceError>;
    /// Reachability and credential check; returns no events, at once.
    async fn probe(&self) -> Result<Page, SourceError>;
    /// The newest event for one work item, for the dry run.
    async fn latest(&self, identifier: &str) -> Result<Option<Value>, SourceError>;
    /// Prepare for a new start position (the API source moves its watermarks).
    async fn restart(&self, _start: StartFrom) -> Result<(), SourceError> {
        Ok(())
    }
    /// Source-specific status (request budget, next poll).
    fn status(&self) -> Value {
        json!({})
    }
    /// The Plane API source itself (its work-item index and live lookups).
    fn as_api(&self) -> Option<&super::api::PlaneApi> {
        None
    }
}

/// FEED.md's consistency checks on a page.
pub fn check_page(body: &Value, after: i64, limit: usize) -> Result<Page, SourceError> {
    let events = body
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::invalid("feed response has no events list"))?;
    let int = |name: &str| {
        body.get(name)
            .and_then(Value::as_i64)
            .filter(|_| body[name].is_i64() || body[name].is_u64())
            .ok_or_else(|| {
                SourceError::invalid(format!("feed response field {name} is not an integer"))
            })
    };
    let cursor = int("cursor")?;
    let head = int("head")?;
    let oldest = int("oldest")?;
    let mut last = after;
    for ev in events {
        let id = ev
            .get("id")
            .filter(|v| v.is_i64() || v.is_u64())
            .and_then(Value::as_i64)
            .ok_or_else(|| SourceError::invalid("feed event without an integer id"))?;
        if id <= last {
            return Err(SourceError::invalid(
                "feed events are not in ascending id order after the cursor",
            ));
        }
        if !ev
            .get("key")
            .and_then(Value::as_str)
            .is_some_and(|k| !k.is_empty())
        {
            return Err(SourceError::invalid(format!("feed event {id} has no key")));
        }
        last = id;
    }
    if cursor != last {
        return Err(SourceError::invalid(
            "feed cursor does not match its last event",
        ));
    }
    if events.len() > limit {
        return Err(SourceError::invalid(
            "feed returned more events than the limit",
        ));
    }
    Ok(Page {
        events: events.clone(),
        cursor,
        head,
        oldest,
        epoch: body
            .get("epoch")
            .and_then(Value::as_str)
            .map(str::to_string),
        more: body.get("more").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// `https://` origin, or `http://` for loopback; no credentials, query or fragment.
pub fn validate_origin(url: &str, allow_path: bool) -> anyhow::Result<String> {
    let url = url.trim().trim_end_matches('/');
    anyhow::ensure!(!url.is_empty(), "the URL is required");
    let parsed = url::Url::parse(url).map_err(|_| anyhow::anyhow!("invalid URL"))?;
    let local = matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    );
    anyhow::ensure!(
        parsed.scheme() == "https" || (parsed.scheme() == "http" && local),
        "the URL must be https:// (http:// only for localhost)"
    );
    anyhow::ensure!(
        parsed.host_str().is_some()
            && parsed.query().is_none()
            && parsed.fragment().is_none()
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && (allow_path || matches!(parsed.path(), "" | "/")),
        "the URL must be a plain origin such as https://plane.example.com"
    );
    Ok(url.to_string())
}

/// An HTTP client that never follows redirects (the credential must not reach
/// another host) and ignores proxy variables.
pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("pockymoe-plane/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("http client")
}

pub const MAX_RESPONSE: usize = 4 * 1024 * 1024;

/// Read a body up to `MAX_RESPONSE` bytes.
pub async fn read_body(mut response: reqwest::Response) -> Result<Vec<u8>, SourceError> {
    let mut out = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                out.extend_from_slice(&chunk);
                if out.len() > MAX_RESPONSE {
                    return Err(SourceError::invalid("response exceeds 4 MiB"));
                }
            }
            Ok(None) => return Ok(out),
            Err(e) if e.is_timeout() => {
                return Err(SourceError::transient("the server did not answer in time"))
            }
            Err(_) => return Err(SourceError::transient("reading the response failed")),
        }
    }
}

pub fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(|s| Duration::from_secs(s.min(3600)))
}

/// A transport error without the URL (which never holds the credential, but
/// keeps messages short) or the request headers.
pub fn transport_error(error: &reqwest::Error, timeout: Duration) -> SourceError {
    if error.is_timeout() {
        SourceError::transient(format!(
            "the server did not answer within {}s",
            timeout.as_secs()
        ))
    } else if error.is_connect() {
        SourceError::transient("the server is unreachable")
    } else {
        SourceError::transient("the request failed")
    }
}
