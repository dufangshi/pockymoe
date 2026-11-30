//! The Plane-Slack bridge's event feed (docs/plane.md#bridge-feed-contract), a
//! port of `feed.py`.
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use super::source::{
    check_page, client, read_body, retry_after, transport_error, ErrorKind, EventSource, Page,
    SourceError,
};

pub const MAX_WAIT: u64 = 50;
pub const MAX_LIMIT: usize = 100;

pub struct BridgeFeed {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl BridgeFeed {
    pub fn new(feed_url: &str, token: &str) -> anyhow::Result<Self> {
        Ok(Self {
            base: super::source::validate_origin(feed_url, false)?,
            token: token.to_string(),
            http: client(),
        })
    }

    async fn get(
        &self,
        path: &str,
        query: &[(&str, String)],
        timeout: Duration,
    ) -> Result<Value, SourceError> {
        let response = self
            .http
            .get(format!("{}{path}", self.base))
            .query(query)
            .bearer_auth(&self.token)
            .header(reqwest::header::ACCEPT, "application/json")
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| transport_error(&e, timeout))?;
        let status = response.status().as_u16();
        let wait = retry_after(response.headers());
        let raw = read_body(response).await?;
        let body: Option<Value> = serde_json::from_slice(&raw).ok();
        if status == 200 {
            return body
                .filter(Value::is_object)
                .ok_or_else(|| SourceError::invalid("feed returned malformed JSON"));
        }
        let body = body.filter(Value::is_object).unwrap_or_default();
        let code = body.get("error").and_then(Value::as_str);
        let detail = body
            .get("message")
            .and_then(Value::as_str)
            .map(|m| format!(": {}", m.chars().take(200).collect::<String>()))
            .unwrap_or_default();
        let mut error = match (status, code) {
            (401, _) => SourceError::new(ErrorKind::Unauthorized, "feed rejected the token (401)"),
            (403, _) => SourceError::new(ErrorKind::Unauthorized, "feed refused access (403)"),
            (410, Some("cursor_expired")) => SourceError::new(
                ErrorKind::CursorExpired,
                "cursor is older than the feed's retention",
            ),
            (409, Some("cursor_ahead")) => {
                SourceError::new(ErrorKind::CursorAhead, "cursor is beyond the feed head")
            }
            (404, _) => SourceError::new(ErrorKind::NotFound, format!("not found (404){detail}")),
            (429, _) => SourceError::transient(format!(
                "feed answered HTTP 429{}",
                code.map(|c| format!(" ({c})")).unwrap_or_default()
            )),
            (s, _) if s >= 500 => SourceError::transient(format!("feed answered HTTP {s}")),
            (s, _) => SourceError::invalid(format!("feed answered HTTP {s}{detail}")),
        };
        error.body = body;
        error.retry_after = wait;
        Err(error)
    }
}

#[async_trait]
impl EventSource for BridgeFeed {
    fn kind(&self) -> &'static str {
        "bridge"
    }

    async fn fetch(&self, after: i64, wait: u64, limit: usize) -> Result<Page, SourceError> {
        let wait = wait.min(MAX_WAIT);
        let limit = limit.min(MAX_LIMIT);
        let body = self
            .get(
                "/pockymoe/feed",
                &[
                    ("after", after.to_string()),
                    ("wait", wait.to_string()),
                    ("limit", limit.to_string()),
                ],
                Duration::from_secs(wait + 15),
            )
            .await
            .map_err(|e| {
                if e.kind == ErrorKind::NotFound {
                    SourceError::invalid(
                        "feed endpoint not found (404): is the bridge's /pockymoe/feed deployed and POCKYMOE_FEED_TOKEN set?",
                    )
                } else {
                    e
                }
            })?;
        check_page(&body, after, limit)
    }

    async fn probe(&self) -> Result<Page, SourceError> {
        self.fetch(0, 0, 0).await
    }

    async fn latest(&self, identifier: &str) -> Result<Option<Value>, SourceError> {
        match self
            .get(
                "/pockymoe/feed/latest",
                &[("identifier", identifier.to_string())],
                Duration::from_secs(15),
            )
            .await
        {
            Ok(body) => Ok(body.get("event").filter(|e| e.is_object()).cloned()),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}
