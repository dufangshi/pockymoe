//! The direct Plane REST API source (docs/plane.md#plane-api-source). It polls
//! each project's work items by `updated_at`, turns new activity and comment
//! rows into the bridge's event model, and appends them to a local log
//! (`api-log.jsonl`) that the poller reads from a cursor exactly as it reads the
//! bridge feed. Event keys come from Plane's own row ids, so the journal and the
//! Supervisor's request ids de-duplicate as they do for the bridge.
//!
//! Plane limits each API key (60 requests a minute by default): requests take
//! from a local budget, a 429 is waited out, and the poll interval grows when a
//! cycle needed many requests.
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::{json, Value};

use super::index::{Index, Item, Person};
use super::poll::Clock;
use super::source::{
    client, read_body, retry_after, transport_error, ErrorKind, EventSource, Page, SourceError,
    StartFrom,
};
use super::store::{append_lines, atomic_write, read_json, read_lines};

/// Items changed this long before the watermark are read again, so a write that
/// committed late is not skipped; their rows are de-duplicated by key.
pub const OVERLAP_SECONDS: i64 = 120;
pub const LOG_KEEP: usize = 2000;
pub const ITEM_PAGE: usize = 50;
pub const MAX_ITEM_PAGES: usize = 20;
pub const MAX_ROW_PAGES: usize = 4;
pub const CACHE_SECONDS: f64 = 600.0;
pub const DEFAULT_POLL_SECONDS: u64 = 30;
pub const DEFAULT_REQUESTS_PER_MINUTE: u64 = 30;
pub const DEFAULT_RECONCILE_MINUTES: u64 = 30;
const EXPAND_ITEM: &str = "state,labels,assignees,project,created_by";
/// Work items per page when the index lists a whole project.
const SYNC_PAGE: usize = 100;
/// Pages of one listing (10 000 work items, 100 modules).
const MAX_SYNC_PAGES: usize = 100;
/// Index upkeep starts another project only while it used fewer requests
/// than this in the cycle; the rest waits for the next cycle.
const MAINTAIN_REQUESTS: u64 = 10;
/// A failed reconciliation is tried again after this long.
const RECONCILE_RETRY_SECONDS: f64 = 300.0;
const ME_REFRESH_SECONDS: f64 = 86_400.0;
/// Live lookups `show` may make a minute, across every caller.
pub const SHOW_PER_MINUTE: usize = 6;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub struct ApiConfig {
    pub base_url: String,
    pub workspace: String,
    pub api_key: String,
    /// Project ids; empty means every project the key can read.
    pub projects: Vec<String>,
    pub poll_seconds: u64,
    pub requests_per_minute: u64,
    /// Where `api-log.jsonl` and `api-state.json` live.
    pub dir: PathBuf,
    /// Work item pages read per project and cycle (`MAX_ITEM_PAGES`); a longer
    /// sweep continues on the next cycle.
    pub max_pages: usize,
    /// The work-item index this instance keeps current (the poll loop's
    /// instance only; read-only instances have none).
    pub index: Option<Arc<Index>>,
    /// How often each project is reconciled (deletions, modules).
    pub reconcile_seconds: u64,
}

#[derive(Default)]
struct Inner {
    loaded: bool,
    log: Vec<Value>,
    state: Value,
    tokens: f64,
    refilled: f64,
    next_poll: f64,
    interval: f64,
    backoff_until: f64,
    used_last_cycle: u64,
    last_poll_at: Option<f64>,
    members: Option<(f64, HashMap<String, Value>)>,
    project_list: Option<(f64, Vec<String>)>,
    /// When each project was last reconciled by this instance: empty after a
    /// start, so the first cycles reconcile everything.
    reconciled: HashMap<String, f64>,
    me_at: f64,
    index_error: Option<String>,
    /// Times of recent live `show` lookups.
    lookups: VecDeque<f64>,
}

/// What `show` could read from Plane itself.
pub struct Lookup {
    /// The item, when it was not indexed and Plane has it.
    pub item: Option<Item>,
    /// The latest comments (oldest first), or why they were not read.
    pub comments: Result<Vec<Value>, String>,
}

pub struct PlaneApi {
    config: ApiConfig,
    source_key: String,
    http: reqwest::Client,
    clock: Clock,
    inner: tokio::sync::Mutex<Inner>,
}

fn parse_time(value: Option<&Value>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value?.as_str()?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn results(body: &Value) -> Vec<Value> {
    match body {
        Value::Array(items) => items.clone(),
        other => other["results"].as_array().cloned().unwrap_or_default(),
    }
}

static BREAKS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)<br\s*/?>|</(p|div|li|h[1-6]|blockquote|pre|tr|ul|ol)\s*>").unwrap()
});
static ITEMS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<li[^>]*>").unwrap());
static IMAGES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<img[^>]*>").unwrap());
static MENTIONS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?is)<mention-component[^>]*\blabel="([^"]*)"[^>]*>(\s*</mention-component>)?"#)
        .unwrap()
});
static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static ENTITIES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&(#[0-9]+|#x[0-9a-fA-F]+|[a-zA-Z]+);").unwrap());
static RUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t\u{a0}]+").unwrap());
static GAPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n\s*\n\s*\n+").unwrap());

/// Plane's HTML to plain text, as the bridge does: block elements become
/// newlines, mentions `@Name`, images `[image]`, whitespace runs collapse.
pub fn html_to_text(html: &str) -> String {
    let text = MENTIONS.replace_all(html, "@$1");
    let text = IMAGES.replace_all(&text, "[image]");
    let text = ITEMS.replace_all(&text, "- ");
    let text = BREAKS.replace_all(&text, "\n");
    let text = TAGS.replace_all(&text, "");
    let text = ENTITIES.replace_all(&text, |caps: &regex::Captures| {
        let e = &caps[1];
        let ch = if let Some(hex) = e.strip_prefix("#x") {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = e.strip_prefix('#') {
            dec.parse().ok().and_then(char::from_u32)
        } else {
            match e {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => None,
            }
        };
        ch.map(String::from).unwrap_or_else(|| caps[0].to_string())
    });
    let text = RUNS.replace_all(&text, " ");
    let text: Vec<&str> = text.split('\n').map(str::trim).collect();
    GAPS.replace_all(&text.join("\n"), "\n\n")
        .trim()
        .to_string()
}

fn capped(text: &str, limit: usize) -> (String, bool) {
    if text.chars().count() <= limit {
        (text.to_string(), false)
    } else {
        (text.chars().take(limit).collect(), true)
    }
}

fn person(user: &Value) -> Value {
    if !user.is_object() {
        return Value::Null;
    }
    let display = user["display_name"].as_str().filter(|s| !s.is_empty());
    let full = format!(
        "{} {}",
        user["first_name"].as_str().unwrap_or(""),
        user["last_name"].as_str().unwrap_or("")
    );
    let name = display
        .map(str::to_string)
        .or_else(|| Some(full.trim().to_string()).filter(|s| !s.is_empty()));
    json!({
        "id": user["id"],
        "name": name.map(|n| n.chars().take(100).collect::<String>()),
        "email": user["email"].as_str().filter(|s| !s.is_empty()),
    })
}

impl PlaneApi {
    pub fn new(config: ApiConfig, clock: Clock) -> anyhow::Result<Self> {
        let base = super::source::validate_origin(&config.base_url, true)?;
        anyhow::ensure!(
            !config.workspace.is_empty()
                && config.workspace.len() <= 100
                && config
                    .workspace
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "the workspace slug is required (letters, digits, - and _)"
        );
        let source_key = format!("api|{base}|{}", config.workspace);
        Ok(Self {
            config: ApiConfig {
                base_url: base,
                ..config
            },
            source_key,
            http: client(),
            clock,
            inner: tokio::sync::Mutex::new(Inner::default()),
        })
    }

    pub fn source_key(&self) -> &str {
        &self.source_key
    }

    fn now(&self) -> f64 {
        (self.clock)()
    }

    fn log_path(&self) -> PathBuf {
        self.config.dir.join("api-log.jsonl")
    }
    fn state_path(&self) -> PathBuf {
        self.config.dir.join("api-state.json")
    }

    fn load(&self, inner: &mut Inner) {
        if inner.loaded {
            return;
        }
        inner.loaded = true;
        inner.log = read_lines(&self.log_path());
        inner.state = read_json(&self.state_path())
            .ok()
            .flatten()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        if !inner.state["projects"].is_object() {
            inner.state["projects"] = json!({});
        }
        if let Some(projects) = inner.state["projects"].as_object_mut() {
            projects.retain(|_, v| v.is_object());
        }
        if inner.state["source"].as_str() != Some(self.source_key.as_str()) {
            inner.state["source"] = json!(self.source_key);
            inner.state["projects"] = json!({});
            inner.state["since"] = Value::Null;
        }
        if !inner.state["epoch"].is_string() {
            inner.state["epoch"] = json!(format!(
                "{}-{}",
                iso(Utc::now()),
                hex::encode(rand::random::<[u8; 3]>())
            ));
        }
        inner.tokens = self.config.requests_per_minute as f64;
        inner.refilled = self.now();
        inner.interval = self.config.poll_seconds as f64;
        if let Some(index) = &self.config.index {
            if let Err(e) = index.bind(&self.source_key) {
                inner.index_error = Some(format!("{e:#}"));
            }
        }
    }

    fn save_state(&self, inner: &Inner) -> Result<(), SourceError> {
        atomic_write(
            &self.state_path(),
            &serde_json::to_vec(&inner.state).unwrap_or_default(),
        )
        .map_err(|e| SourceError::invalid(format!("saving the Plane poll state failed: {e}")))
    }

    fn bounds(inner: &Inner) -> (i64, i64) {
        let head = inner.state["nextId"].as_i64().unwrap_or(1) - 1;
        let oldest = inner
            .log
            .first()
            .and_then(|e| e["id"].as_i64())
            .unwrap_or(head + 1);
        (head, oldest)
    }

    fn page(inner: &Inner, after: i64, limit: usize) -> Page {
        let (head, oldest) = Self::bounds(inner);
        let newer: Vec<&Value> = inner
            .log
            .iter()
            .filter(|e| e["id"].as_i64().unwrap_or(0) > after)
            .collect();
        let events: Vec<Value> = newer.iter().take(limit).map(|e| (*e).clone()).collect();
        Page {
            cursor: events
                .last()
                .and_then(|e| e["id"].as_i64())
                .unwrap_or(after),
            more: newer.len() > events.len(),
            events,
            head,
            oldest,
            epoch: inner.state["epoch"].as_str().map(str::to_string),
        }
    }

    /// Take one request from the budget, waiting for it when it is spent.
    async fn take(&self, inner: &mut Inner) {
        let rate = self.config.requests_per_minute.max(1) as f64 / 60.0;
        loop {
            let now = self.now();
            if inner.backoff_until > now {
                tokio::time::sleep(Duration::from_secs_f64(inner.backoff_until - now)).await;
                continue;
            }
            inner.tokens = (inner.tokens + (now - inner.refilled) * rate)
                .min(self.config.requests_per_minute as f64);
            inner.refilled = now;
            if inner.tokens >= 1.0 {
                inner.tokens -= 1.0;
                inner.used_last_cycle += 1;
                return;
            }
            tokio::time::sleep(Duration::from_secs_f64((1.0 - inner.tokens) / rate)).await;
        }
    }

    /// Take one request from the budget only if it is there now (`show`
    /// never waits for the poll loop's budget).
    fn try_take(&self, inner: &mut Inner) -> bool {
        let rate = self.config.requests_per_minute.max(1) as f64 / 60.0;
        let now = self.now();
        if inner.backoff_until > now {
            return false;
        }
        inner.tokens = (inner.tokens + (now - inner.refilled) * rate)
            .min(self.config.requests_per_minute as f64);
        inner.refilled = now;
        if inner.tokens < 1.0 {
            return false;
        }
        inner.tokens -= 1.0;
        inner.used_last_cycle += 1;
        true
    }

    async fn get(
        &self,
        inner: &mut Inner,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Value, SourceError> {
        self.take(inner).await;
        let url = format!(
            "{}/api/v1/workspaces/{}{path}",
            self.config.base_url, self.config.workspace
        );
        self.send(inner, url, query).await
    }

    /// One request already taken from the budget.
    async fn send(
        &self,
        inner: &mut Inner,
        url: String,
        query: &[(&str, String)],
    ) -> Result<Value, SourceError> {
        let response = self
            .http
            .get(url)
            .query(query)
            .header("X-API-Key", &self.config.api_key)
            .header(reqwest::header::ACCEPT, "application/json")
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await
            .map_err(|e| transport_error(&e, REQUEST_TIMEOUT))?;
        let status = response.status().as_u16();
        let wait = retry_after(response.headers());
        let raw = read_body(response).await?;
        if status == 200 {
            return serde_json::from_slice(&raw)
                .map_err(|_| SourceError::invalid("Plane returned malformed JSON"));
        }
        let mut error = match status {
            401 => SourceError::new(ErrorKind::Unauthorized, "Plane rejected the API key (401)"),
            403 => SourceError::new(
                ErrorKind::Forbidden,
                "Plane refused access (403): check the key's workspace and project membership",
            ),
            404 => SourceError::new(ErrorKind::NotFound, "not found in Plane (404)"),
            429 => {
                let pause = wait.unwrap_or(Duration::from_secs(60));
                inner.backoff_until = self.now() + pause.as_secs_f64();
                let mut e = SourceError::transient(format!(
                    "Plane's rate limit was reached (429); waiting {} s",
                    pause.as_secs()
                ));
                e.retry_after = Some(pause);
                e
            }
            s if s >= 500 => SourceError::transient(format!("Plane answered HTTP {s}")),
            s => SourceError::invalid(format!("Plane answered HTTP {s}")),
        };
        if error.retry_after.is_none() {
            error.retry_after = wait;
        }
        Err(error)
    }

    async fn members(&self, inner: &mut Inner) -> Option<HashMap<String, Value>> {
        let now = self.now();
        if let Some((at, members)) = &inner.members {
            if now - at < CACHE_SECONDS {
                return Some(members.clone());
            }
        }
        let body = self.get(inner, "/members/", &[]).await.ok()?;
        let members: HashMap<String, Value> = results(&body)
            .iter()
            .filter_map(|m| Some((m["id"].as_str()?.to_string(), person(m))))
            .collect();
        inner.members = Some((now, members.clone()));
        Some(members)
    }

    async fn project_ids(&self, inner: &mut Inner) -> Result<Vec<String>, SourceError> {
        if !self.config.projects.is_empty() {
            return Ok(self.config.projects.clone());
        }
        let now = self.now();
        if let Some((at, ids)) = &inner.project_list {
            if now - at < CACHE_SECONDS {
                return Ok(ids.clone());
            }
        }
        let ids: Vec<String> = self
            .list_projects_with(inner)
            .await?
            .iter()
            .filter_map(|p| p["id"].as_str().map(str::to_string))
            .collect();
        inner.project_list = Some((now, ids.clone()));
        Ok(ids)
    }

    async fn list_projects_with(&self, inner: &mut Inner) -> Result<Vec<Value>, SourceError> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_ITEM_PAGES {
            let mut query = vec![("per_page", "100".to_string())];
            if let Some(c) = &cursor {
                query.push(("cursor", c.clone()));
            }
            let body = self.get(inner, "/projects/", &query).await?;
            out.extend(
                results(&body).iter().map(
                    |p| json!({"id": p["id"], "identifier": p["identifier"], "name": p["name"]}),
                ),
            );
            if body["next_page_results"] != json!(true) {
                break;
            }
            cursor = body["next_cursor"].as_str().map(str::to_string);
        }
        Ok(out)
    }

    /// The workspace's projects, for the settings' allowlist.
    pub async fn list_projects(&self) -> Result<Vec<Value>, SourceError> {
        let mut inner = self.inner.lock().await;
        self.load(&mut inner);
        self.list_projects_with(&mut inner).await
    }

    fn work_item(&self, item: &Value) -> Value {
        let project = &item["project"];
        let ident = match (project["identifier"].as_str(), item["sequence_id"].as_i64()) {
            (Some(p), Some(seq)) => Some(format!("{p}-{seq}")),
            _ => None,
        };
        let html = item["description_html"].as_str().unwrap_or("");
        let (description, truncated) = capped(&html_to_text(html), 4000);
        let names = |items: &Value, f: &dyn Fn(&Value) -> Value| -> Vec<Value> {
            items
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v.is_object())
                .map(f)
                .collect()
        };
        json!({
            "id": item["id"],
            "sequenceId": item["sequence_id"],
            "identifier": ident,
            "url": ident.as_ref().map(|i| format!("{}/{}/browse/{i}/", self.config.base_url, self.config.workspace)),
            "title": capped(item["name"].as_str().unwrap_or(""), 300).0,
            "description": description,
            "descriptionTruncated": truncated,
            "priority": item["priority"],
            "state": if item["state"].is_object() {
                json!({"id": item["state"]["id"], "name": item["state"]["name"], "group": item["state"]["group"]})
            } else { Value::Null },
            "labels": names(&item["labels"], &|l| json!({"id": l["id"], "name": capped(l["name"].as_str().unwrap_or(""), 100).0})),
            "assignees": names(&item["assignees"], &person),
            "project": if project.is_object() {
                json!({"id": project["id"], "identifier": project["identifier"], "name": project["name"]})
            } else { json!({"id": item["project"], "identifier": null, "name": null}) },
            "createdBy": person(&item["created_by"]),
            "createdAt": parse_time(item.get("created_at")).map(iso),
            "updatedAt": parse_time(item.get("updated_at")).map(iso),
            "isIntake": false,
        })
    }

    /// Rows of an item's activities or comments newer than `since`, newest first.
    async fn rows(
        &self,
        inner: &mut Inner,
        project: &str,
        item: &str,
        kind: &str,
        since: DateTime<Utc>,
    ) -> Result<Vec<Value>, SourceError> {
        let path = format!("/projects/{project}/work-items/{item}/{kind}/");
        let expand = if kind == "activities" {
            "actor"
        } else {
            "created_by,actor"
        };
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_ROW_PAGES {
            let mut query = vec![
                ("per_page", ITEM_PAGE.to_string()),
                ("expand", expand.to_string()),
                ("order_by", "-created_at".to_string()),
            ];
            if let Some(c) = &cursor {
                query.push(("cursor", c.clone()));
            }
            let body = self.get(inner, &path, &query).await?;
            let rows = results(&body);
            let mut older = false;
            for row in rows {
                let created = parse_time(row.get("created_at"));
                let updated = parse_time(row.get("updated_at"));
                if created.is_some_and(|c| c >= since) || updated.is_some_and(|u| u >= since) {
                    out.push(row);
                } else {
                    older = true;
                }
            }
            // Comments come newest first regardless of order_by; an edit to an
            // old comment is found on the first pages only.
            if older || body["next_page_results"] != json!(true) {
                break;
            }
            cursor = body["next_cursor"].as_str().map(str::to_string);
        }
        Ok(out)
    }

    /// Normalised events for one changed item, oldest first.
    fn events_for(
        &self,
        item: &Value,
        activities: &[Value],
        comments: &[Value],
        since: DateTime<Utc>,
        members: Option<&HashMap<String, Value>>,
    ) -> Vec<Value> {
        let wi = self.work_item(item);
        let mut events: Vec<(DateTime<Utc>, Value)> = Vec::new();
        let base = |key: String, kind: &str, at: DateTime<Utc>, actor: Value| {
            json!({
                "key": key, "type": kind, "occurredAt": iso(at), "actor": actor,
                "origin": "plane", "enrichment": "full", "workItem": wi.clone(),
                "changes": [], "comment": null,
            })
        };
        // One event per request: Plane writes one row per changed field (and per
        // label or assignee), all with the same actor and `epoch`.
        let mut groups: BTreeMap<(String, String), Vec<&Value>> = BTreeMap::new();
        let mut order: Vec<(String, String)> = Vec::new();
        for row in activities.iter().rev() {
            let Some(at) = parse_time(row.get("created_at")) else {
                continue;
            };
            if at < since {
                continue;
            }
            let actor_id = match &row["actor"] {
                Value::Object(a) => a
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                other => other.as_str().unwrap_or("").to_string(),
            };
            let group = (
                actor_id,
                row["epoch"]
                    .as_f64()
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| row["id"].to_string()),
            );
            if !groups.contains_key(&group) {
                order.push(group.clone());
            }
            groups.entry(group).or_default().push(row);
        }
        for group in order {
            let rows = &groups[&group];
            let first = rows[0];
            let at = parse_time(first.get("created_at")).unwrap();
            let actor = match &first["actor"] {
                a @ Value::Object(_) => person(a),
                Value::String(id) => members
                    .and_then(|m| m.get(id))
                    .cloned()
                    .unwrap_or_else(|| json!({"id": id, "name": null, "email": null})),
                _ => Value::Null,
            };
            // The smallest row id of the group: rows written in the same request
            // can come back in any order, the key must not.
            let key = format!(
                "plane-api:activity:{}",
                rows.iter()
                    .filter_map(|r| r["id"].as_str())
                    .min()
                    .unwrap_or("")
            );
            let created = rows.iter().any(|r| {
                r["verb"].as_str() == Some("created")
                    && r["field"].as_str().is_none_or(str::is_empty)
            });
            if created {
                events.push((at, base(key, "work_item.created", at, actor)));
                continue;
            }
            let mut changes: BTreeMap<String, Value> = BTreeMap::new();
            let mut partial = false;
            for row in rows {
                let Some(raw) = row["field"].as_str().filter(|f| !f.is_empty()) else {
                    continue;
                };
                let field = match raw {
                    "name" => "title",
                    "description_html" => "description",
                    "cycles" => "cycle",
                    "sort_order" | "comment" => continue,
                    other => other,
                };
                let entry = changes
                    .entry(field.to_string())
                    .or_insert_with(|| json!({"field": field, "old": null, "new": null}));
                let old = row["old_value"].as_str().filter(|s| !s.is_empty());
                let new = row["new_value"].as_str().filter(|s| !s.is_empty());
                match field {
                    "labels" | "assignees" | "modules" => {
                        for k in ["added", "removed"] {
                            if !entry[k].is_array() {
                                entry[k] = json!([]);
                            }
                        }
                        if let Some(n) = new {
                            entry["added"]
                                .as_array_mut()
                                .unwrap()
                                .push(json!(capped(n, 100).0));
                        }
                        if let Some(o) = old {
                            entry["removed"]
                                .as_array_mut()
                                .unwrap()
                                .push(json!(capped(o, 100).0));
                        }
                        if field == "assignees" {
                            for (id_key, list) in [
                                ("new_identifier", "addedEmails"),
                                ("old_identifier", "removedEmails"),
                            ] {
                                if !entry[list].is_array() {
                                    entry[list] = json!([]);
                                }
                                if let Some(id) = row[id_key].as_str() {
                                    match members
                                        .and_then(|m| m.get(id))
                                        .and_then(|p| p["email"].as_str())
                                    {
                                        Some(email) => {
                                            entry[list].as_array_mut().unwrap().push(json!(email))
                                        }
                                        None => partial = members.is_none(),
                                    }
                                }
                            }
                        }
                    }
                    "description" => {}
                    _ => {
                        entry["old"] = json!(old.map(|s| capped(s, 300).0));
                        entry["new"] = json!(new.map(|s| capped(s, 300).0));
                    }
                }
            }
            if changes.is_empty() {
                continue;
            }
            // Lists hold names; `new` is the item's current labels, `old` that
            // minus what was added plus what was removed.
            for (field, list) in [("labels", "labels"), ("assignees", "assignees")] {
                if let Some(change) = changes.get_mut(field) {
                    let current: Vec<String> = wi[list]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["name"].as_str().map(str::to_string))
                        .collect();
                    let added: HashSet<String> = change["added"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect();
                    let mut old: Vec<String> = current
                        .iter()
                        .filter(|n| !added.contains(*n))
                        .cloned()
                        .collect();
                    old.extend(
                        change["removed"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(str::to_string)),
                    );
                    change["new"] = if current.is_empty() {
                        Value::Null
                    } else {
                        json!(current)
                    };
                    change["old"] = if old.is_empty() {
                        Value::Null
                    } else {
                        json!(old)
                    };
                }
            }
            let mut event = base(key, "work_item.updated", at, actor);
            event["changes"] = json!(changes.into_values().collect::<Vec<_>>());
            if partial {
                event["enrichment"] = json!("partial");
                event["enrichmentError"] =
                    json!("workspace members could not be read; assignee emails are unknown");
            }
            events.push((at, event));
        }
        for comment in comments {
            let Some(created) = parse_time(comment.get("created_at")) else {
                continue;
            };
            let updated = parse_time(comment.get("updated_at")).unwrap_or(created);
            let author = match &comment["created_by"] {
                a @ Value::Object(_) => person(a),
                Value::String(id) => members
                    .and_then(|m| m.get(id))
                    .cloned()
                    .unwrap_or_else(|| json!({"id": id, "name": null, "email": null})),
                _ => match &comment["actor"] {
                    a @ Value::Object(_) => person(a),
                    _ => Value::Null,
                },
            };
            let slack = comment["external_source"].as_str() == Some("slack");
            let html = comment["comment_html"].as_str().unwrap_or("");
            let (text, truncated) = capped(&html_to_text(html), 4000);
            let body = json!({
                "id": comment["id"], "text": text, "textTruncated": truncated,
                "author": author, "createdAt": iso(created), "viaSlack": slack,
            });
            let id = comment["id"].as_str().unwrap_or("");
            let mut add = |key: String, kind: &str, at: DateTime<Utc>| {
                let mut event = base(key, kind, at, author.clone());
                event["comment"] = body.clone();
                if slack {
                    event["origin"] = json!("slack");
                }
                events.push((at, event));
            };
            if created >= since {
                add(
                    format!("plane-api:comment:{id}"),
                    "comment.created",
                    created,
                );
            }
            if updated >= since && (updated - created).num_seconds() > 2 {
                add(
                    format!("plane-api:comment:{id}:{}", updated.timestamp_millis()),
                    "comment.updated",
                    updated,
                );
            }
        }
        events.sort_by_key(|(at, _)| *at);
        events.into_iter().map(|(_, e)| e).collect()
    }

    fn append(&self, inner: &mut Inner, events: Vec<Value>) -> Result<(), SourceError> {
        let known: HashSet<String> = inner
            .log
            .iter()
            .filter_map(|e| e["key"].as_str().map(str::to_string))
            .collect();
        let mut next = inner.state["nextId"].as_i64().unwrap_or(1);
        let mut added = Vec::new();
        for mut event in events {
            let key = event["key"].as_str().unwrap_or("").to_string();
            if key.is_empty()
                || known.contains(&key)
                || added.iter().any(|e: &Value| e["key"] == key)
            {
                continue;
            }
            event["id"] = json!(next);
            next += 1;
            added.push(event);
        }
        if added.is_empty() {
            return Ok(());
        }
        // Ids are assigned before the write; a torn write only loses events
        // that are fetched again next cycle (their keys are not in the log).
        inner.state["nextId"] = json!(next);
        self.save_state(inner)?;
        append_lines(&self.log_path(), &added)
            .map_err(|e| SourceError::invalid(format!("writing the event log failed: {e}")))?;
        inner.log.extend(added);
        if inner.log.len() > LOG_KEEP + LOG_KEEP / 4 {
            let skip = inner.log.len() - LOG_KEEP;
            inner.log.drain(..skip);
            let mut data = Vec::new();
            for e in &inner.log {
                data.extend(serde_json::to_vec(e).unwrap_or_default());
                data.push(b'\n');
            }
            atomic_write(&self.log_path(), &data)
                .map_err(|e| SourceError::invalid(format!("writing the event log failed: {e}")))?;
        }
        Ok(())
    }

    /// One pass over every project: new rows become events in the local log.
    async fn poll_plane(&self, inner: &mut Inner) -> Result<(), SourceError> {
        inner.used_last_cycle = 0;
        let started = self.now();
        let projects = self.project_ids(inner).await?;
        let mut members = MembersCache::default();
        for project in projects.iter() {
            if !inner.state["projects"][project].is_object() {
                inner.state["projects"][project] = json!({});
            }
            match self.poll_project(inner, project, &mut members).await {
                Ok(()) => {
                    inner.state["projects"][project]
                        .as_object_mut()
                        .unwrap()
                        .remove("error");
                }
                // One project the key may not read is skipped and reported;
                // the others keep their deliveries.
                Err(e) if e.kind == ErrorKind::Forbidden => {
                    inner.state["projects"][project]["error"] = json!(e.message);
                }
                Err(e) => {
                    self.save_state(inner)?;
                    return Err(e);
                }
            }
            self.save_state(inner)?;
        }
        inner.state["since"] = Value::Null;
        self.save_state(inner)?;
        if let Some(index) = &self.config.index {
            let _ = index.mark_polled();
        }
        self.maintain_index(inner, &projects).await?;
        inner.last_poll_at = Some(started);
        // Average use stays within the budget: a cycle that needed n requests
        // waits at least n / (budget per second) before the next one.
        let need =
            inner.used_last_cycle as f64 * 60.0 / self.config.requests_per_minute.max(1) as f64;
        inner.interval = (self.config.poll_seconds as f64).max(need).min(3600.0);
        Ok(())
    }

    /// One project. A sweep that needs more than `MAX_ITEM_PAGES` pages to
    /// reach the watermark continues from where it stopped on the next cycle,
    /// and the watermark moves only once the sweep is complete: no changed item
    /// is ever passed over. (Items updated meanwhile move to the front, so they
    /// are seen again rather than skipped.)
    async fn poll_project(
        &self,
        inner: &mut Inner,
        project: &str,
        members: &mut MembersCache,
    ) -> Result<(), SourceError> {
        let watermark = parse_time(inner.state["projects"][project].get("watermark"));
        let since_all = parse_time(inner.state.get("since"));
        let threshold = watermark
            .map(|w| w - chrono::Duration::seconds(OVERLAP_SECONDS))
            .or(since_all);
        let sweep = inner.state["projects"][project]["sweep"].clone();
        let mut cursor: Option<String> =
            threshold.and_then(|_| sweep["cursor"].as_str().map(str::to_string));
        let mut sweep_max = parse_time(sweep.get("max"));
        let mut changed: Vec<Value> = Vec::new();
        let mut newest: Option<DateTime<Utc>> = None;
        let mut complete = false;
        for _ in 0..self.config.max_pages.max(1) {
            let mut query = vec![
                ("order_by", "-updated_at".to_string()),
                ("expand", EXPAND_ITEM.to_string()),
                ("per_page", ITEM_PAGE.to_string()),
            ];
            if let Some(c) = &cursor {
                query.push(("cursor", c.clone()));
            }
            let body = match self
                .get(inner, &format!("/projects/{project}/work-items/"), &query)
                .await
            {
                Ok(body) => body,
                // A project removed from Plane must not stop the others.
                Err(e) if e.kind == ErrorKind::NotFound => {
                    complete = true;
                    break;
                }
                Err(e) => return Err(e),
            };
            let mut older = false;
            let listed = results(&body);
            // Every listed item is current: the index takes the whole page.
            self.index_items(inner, &listed);
            for item in listed {
                let Some(updated) = parse_time(item.get("updated_at")) else {
                    continue;
                };
                newest = Some(newest.map_or(updated, |n| n.max(updated)));
                match threshold {
                    Some(t) if updated >= t => changed.push(item),
                    // First poll: start at "now", nothing is old news.
                    _ => older = true,
                }
            }
            if older || body["next_page_results"] != json!(true) {
                complete = true;
                break;
            }
            cursor = body["next_cursor"].as_str().map(str::to_string);
        }
        let Some(threshold) = threshold else {
            let start = newest.unwrap_or_else(Utc::now);
            inner.state["projects"][project] = json!({"watermark": start.to_rfc3339()});
            return Ok(());
        };
        // Items read again only because of the overlap cost nothing: each
        // item's last handled `updated_at` inside the window is remembered.
        let seen = inner.state["projects"][project]["seen"].clone();
        changed
            .retain(|i| seen[i["id"].as_str().unwrap_or("")].as_str() != i["updated_at"].as_str());
        changed.sort_by_key(|i| parse_time(i.get("updated_at")));
        let mut failure = None;
        for item in changed {
            let id = item["id"].as_str().unwrap_or("").to_string();
            let updated = parse_time(item.get("updated_at")).unwrap();
            let rows = async {
                let activities = self
                    .rows(inner, project, &id, "activities", threshold)
                    .await?;
                let comments = self
                    .rows(inner, project, &id, "comments", threshold)
                    .await?;
                Ok::<_, SourceError>((activities, comments))
            }
            .await;
            let (activities, comments) = match rows {
                Ok(rows) => rows,
                // Deleted since it was listed.
                Err(e) if e.kind == ErrorKind::NotFound => (vec![], vec![]),
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            };
            let needs_members = activities
                .iter()
                .any(|r| r["field"].as_str() == Some("assignees") || r["actor"].is_string());
            if needs_members && !members.tried {
                members.tried = true;
                members.map = self.members(inner).await;
            }
            let events = self.events_for(
                &item,
                &activities,
                &comments,
                threshold,
                members.map.as_ref(),
            );
            self.append(inner, events)?;
            sweep_max = Some(sweep_max.map_or(updated, |m| m.max(updated)));
            if !inner.state["projects"][project]["seen"].is_object() {
                inner.state["projects"][project]["seen"] = json!({});
            }
            inner.state["projects"][project]["seen"][&id] = item["updated_at"].clone();
        }
        let state = &mut inner.state["projects"][project];
        if complete && failure.is_none() {
            // The sweep reached the watermark: everything newer is handled.
            if let Some(mark) = sweep_max.filter(|m| watermark.is_none_or(|w| *m > w)) {
                let floor = mark - chrono::Duration::seconds(OVERLAP_SECONDS);
                if let Some(seen) = state["seen"].as_object_mut() {
                    seen.retain(|_, at| parse_time(Some(at)).is_some_and(|t| t >= floor));
                }
                state["watermark"] = json!(mark.to_rfc3339());
            }
            state.as_object_mut().unwrap().remove("sweep");
        } else if failure.is_none() {
            state["sweep"] = json!({"cursor": cursor, "max": sweep_max.map(|m| m.to_rfc3339())});
        } else {
            // Read again from the same place: processed items are in `seen`.
            state["sweep"] =
                json!({"cursor": sweep["cursor"], "max": sweep_max.map(|m| m.to_rfc3339())});
        }
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
    // ---- the work-item index ------------------------------------------------------

    fn index_items(&self, inner: &mut Inner, raw: &[Value]) {
        let Some(index) = &self.config.index else {
            return;
        };
        let items: Vec<Item> = raw.iter().filter_map(Item::from_plane).collect();
        if let Err(e) = index.upsert(&items) {
            inner.index_error = Some(format!("{e:#}"));
        }
    }

    /// Every page of a listing. `None` when Plane answers 404 (the project
    /// is gone); the flag is false when the listing was longer than allowed.
    async fn list_all(
        &self,
        inner: &mut Inner,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Option<(Vec<Value>, bool)>, SourceError> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_SYNC_PAGES {
            let mut q: Vec<(&str, String)> = query.to_vec();
            q.push(("per_page", SYNC_PAGE.to_string()));
            if let Some(c) = &cursor {
                q.push(("cursor", c.clone()));
            }
            let body = match self.get(inner, path, &q).await {
                Ok(body) => body,
                Err(e) if e.kind == ErrorKind::NotFound && cursor.is_none() => return Ok(None),
                Err(e) => return Err(e),
            };
            out.extend(results(&body));
            if body["next_page_results"] != json!(true) {
                return Ok(Some((out, true)));
            }
            cursor = body["next_cursor"].as_str().map(str::to_string);
        }
        Ok(Some((out, false)))
    }

    /// Every work item of the project, with its fields: the first sync, and
    /// when a reconciliation found ids the index did not know.
    async fn full_sync(
        &self,
        inner: &mut Inner,
        index: &Index,
        project: &str,
    ) -> Result<(), SourceError> {
        let listed = self
            .list_all(
                inner,
                &format!("/projects/{project}/work-items/"),
                &[
                    ("order_by", "created_at".into()),
                    ("expand", EXPAND_ITEM.into()),
                ],
            )
            .await?;
        let Some((items, complete)) = listed else {
            return index.remove_project(project).map_err(index_error);
        };
        let items: Vec<Item> = items.iter().filter_map(Item::from_plane).collect();
        index.upsert(&items).map_err(index_error)?;
        if complete {
            let ids: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
            index.retain(project, &ids).map_err(index_error)?;
            index.mark_synced(project).map_err(index_error)?;
        }
        Ok(())
    }

    /// Ids only: items gone from Plane leave the index; ids the index does not
    /// know mean a full listing. Then module membership.
    async fn reconcile_project(
        &self,
        inner: &mut Inner,
        index: &Index,
        project: &str,
    ) -> Result<(), SourceError> {
        let mut full = !index.synced(project).map_err(index_error)?;
        if !full {
            let listed = self
                .list_all(
                    inner,
                    &format!("/projects/{project}/work-items/"),
                    &[("order_by", "created_at".into()), ("fields", "id".into())],
                )
                .await?;
            let Some((rows, complete)) = listed else {
                return index.remove_project(project).map_err(index_error);
            };
            if complete {
                let ids: HashSet<String> = rows
                    .iter()
                    .filter_map(|r| r["id"].as_str().map(str::to_string))
                    .collect();
                let known = index.ids(project).map_err(index_error)?;
                index.retain(project, &ids).map_err(index_error)?;
                full = ids.iter().any(|id| !known.contains(id));
            }
        }
        if full {
            self.full_sync(inner, index, project).await?;
        }
        // Plane answers 404 (or 403) for modules when a project has them off.
        let modules = match self
            .list_all(inner, &format!("/projects/{project}/modules/"), &[])
            .await
        {
            Ok(Some((modules, _))) => modules,
            Ok(None) => vec![],
            Err(e) if matches!(e.kind, ErrorKind::Forbidden | ErrorKind::Invalid) => vec![],
            Err(e) => return Err(e),
        };
        let mut membership = Vec::new();
        for module in modules.iter().take(MAX_SYNC_PAGES) {
            let Some(id) = module["id"].as_str() else {
                continue;
            };
            let name: String = module["name"]
                .as_str()
                .unwrap_or(id)
                .chars()
                .take(100)
                .collect();
            let rows = match self
                .list_all(
                    inner,
                    &format!("/projects/{project}/modules/{id}/module-issues/"),
                    &[],
                )
                .await
            {
                Ok(listed) => listed.map(|(rows, _)| rows).unwrap_or_default(),
                Err(e) if matches!(e.kind, ErrorKind::Forbidden | ErrorKind::Invalid) => vec![],
                Err(e) => return Err(e),
            };
            // A row is the work item, or a link whose `issue` is the item's id.
            let items: Vec<String> = rows
                .iter()
                .filter_map(|r| {
                    r["issue"]
                        .as_str()
                        .or_else(|| r["issue"]["id"].as_str())
                        .or_else(|| r["id"].as_str())
                        .map(str::to_string)
                })
                .collect();
            membership.push((id.to_string(), name, items));
        }
        index.set_modules(project, &membership).map_err(index_error)
    }

    /// Index upkeep after a poll: who "me" is, then the projects whose
    /// reconciliation is due, most overdue first, while the cycle's upkeep
    /// stays small. Only a refused key stops the cycle; other failures are
    /// recorded and tried again later.
    async fn maintain_index(
        &self,
        inner: &mut Inner,
        projects: &[String],
    ) -> Result<(), SourceError> {
        let Some(index) = self.config.index.clone() else {
            return Ok(());
        };
        let now = self.now();
        if let Err(e) = index.retain_projects(projects) {
            inner.index_error = Some(format!("{e:#}"));
            return Ok(());
        }
        if now - inner.me_at >= ME_REFRESH_SECONDS {
            inner.me_at = now;
            self.take(inner).await;
            let url = format!("{}/api/v1/users/me/", self.config.base_url);
            match self.send(inner, url, &[]).await {
                Ok(me) => {
                    if let Some(me) = Person::from_value(&me) {
                        let _ = index.set_me(&me);
                    }
                }
                Err(e) if e.kind == ErrorKind::Unauthorized => return Err(e),
                Err(_) => inner.me_at = now - ME_REFRESH_SECONDS + RECONCILE_RETRY_SECONDS,
            }
        }
        let every = self.config.reconcile_seconds.max(60) as f64;
        let mut due: Vec<(f64, &String)> = projects
            .iter()
            .map(|p| (inner.reconciled.get(p).copied().unwrap_or(0.0), p))
            .filter(|(at, _)| now - at >= every)
            .collect();
        due.sort_by(|a, b| a.0.total_cmp(&b.0));
        let start = inner.used_last_cycle;
        for (_, project) in due {
            if inner.used_last_cycle - start >= MAINTAIN_REQUESTS {
                break;
            }
            match self.reconcile_project(inner, &index, project).await {
                Ok(()) => {
                    inner.reconciled.insert(project.clone(), now);
                    let _ = index.mark_reconciled(project, None);
                    inner.index_error = None;
                }
                Err(e) if e.kind == ErrorKind::Unauthorized => return Err(e),
                Err(e) => {
                    inner
                        .reconciled
                        .insert(project.clone(), now - every + RECONCILE_RETRY_SECONDS);
                    let _ = index.mark_reconciled(project, Some(&e.message));
                    if e.kind == ErrorKind::Transient {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// Reconcile every project again from the next cycle (the plugin was
    /// turned on again).
    pub async fn request_reconcile(&self) {
        self.inner.lock().await.reconciled.clear();
    }

    pub fn index(&self) -> Option<&Arc<Index>> {
        self.config.index.as_ref()
    }

    pub fn index_error(&self) -> Option<String> {
        self.inner
            .try_lock()
            .ok()
            .and_then(|i| i.index_error.clone())
    }

    /// The live part of `show`: the item when the index does not have it
    /// (`known` is None), and its latest comments. At most `SHOW_PER_MINUTE`
    /// lookups a minute, only from budget that is there now, and never longer
    /// than `wait` for a poll that holds the source.
    pub async fn lookup(
        &self,
        identifier: &str,
        known: Option<(String, String)>,
        wait: Duration,
    ) -> Result<Lookup, SourceError> {
        let unread = |why: &str| Lookup {
            item: None,
            comments: Err(why.to_string()),
        };
        let Ok(mut inner) = tokio::time::timeout(wait, self.inner.lock()).await else {
            return Ok(unread(
                "not read: Plane is busy with a poll; try again shortly",
            ));
        };
        self.load(&mut inner);
        let now = self.now();
        while inner.lookups.front().is_some_and(|t| now - t >= 60.0) {
            inner.lookups.pop_front();
        }
        if inner.lookups.len() >= SHOW_PER_MINUTE {
            return Ok(unread(&format!(
                "not read: at most {SHOW_PER_MINUTE} live lookups a minute; try again shortly"
            )));
        }
        inner.lookups.push_back(now);
        let mut item = None;
        let (project, id) = match known {
            Some(known) => known,
            None => {
                if !self.try_take(&mut inner) {
                    return Err(SourceError::transient(
                        "the Plane request budget is spent; try again in a minute",
                    ));
                }
                let url = format!(
                    "{}/api/v1/workspaces/{}/work-items/{identifier}/",
                    self.config.base_url, self.config.workspace
                );
                let raw = match self
                    .send(&mut inner, url, &[("expand", EXPAND_ITEM.to_string())])
                    .await
                {
                    Ok(raw) => raw,
                    Err(e) if e.kind == ErrorKind::NotFound => {
                        return Ok(Lookup {
                            item: None,
                            comments: Ok(vec![]),
                        })
                    }
                    Err(e) => return Err(e),
                };
                let found = Item::from_plane(&raw)
                    .ok_or_else(|| SourceError::invalid("Plane returned a malformed work item"))?;
                // Only an item of a project this plugin reads.
                if !self.config.projects.is_empty()
                    && !self.config.projects.contains(&found.project_id)
                {
                    return Ok(Lookup {
                        item: None,
                        comments: Ok(vec![]),
                    });
                }
                if let Some(index) = &self.config.index {
                    let _ = index.upsert(std::slice::from_ref(&found));
                }
                let known = (found.project_id.clone(), found.id.clone());
                item = Some(found);
                known
            }
        };
        if !self.try_take(&mut inner) {
            return Ok(Lookup {
                item,
                comments: Err(
                    "not read: the Plane request budget is spent; try again in a minute".into(),
                ),
            });
        }
        let url = format!(
            "{}/api/v1/workspaces/{}/projects/{project}/work-items/{id}/comments/",
            self.config.base_url, self.config.workspace
        );
        let query = [
            ("per_page", "20".to_string()),
            ("expand", "created_by".to_string()),
            ("order_by", "-created_at".to_string()),
        ];
        let comments = match self.send(&mut inner, url, &query).await {
            Ok(body) => {
                let mut rows: Vec<Value> = results(&body)
                    .iter()
                    .filter_map(|c| {
                        let at = parse_time(c.get("created_at"))?;
                        let author = match &c["created_by"] {
                            a @ Value::Object(_) => person(a),
                            _ => person(&c["actor"]),
                        };
                        let html = c["comment_html"].as_str().unwrap_or("");
                        Some(json!({
                            "author": author["name"].as_str().or(author["email"].as_str()).unwrap_or("?"),
                            "createdAt": iso(at),
                            "text": capped(&html_to_text(html), 4000).0,
                        }))
                    })
                    .collect();
                rows.sort_by(|a, b| b["createdAt"].as_str().cmp(&a["createdAt"].as_str()));
                rows.truncate(super::query::SHOW_COMMENTS);
                rows.reverse();
                Ok(rows)
            }
            Err(e) if e.kind == ErrorKind::Unauthorized => return Err(e),
            Err(e) => Err(format!("not read: {e}")),
        };
        Ok(Lookup { item, comments })
    }
}

fn index_error(e: anyhow::Error) -> SourceError {
    SourceError::invalid(format!("the work-item index failed: {e:#}"))
}

#[derive(Default)]
struct MembersCache {
    tried: bool,
    map: Option<HashMap<String, Value>>,
}

/// Outside a project, a refused key means the whole source needs a new one.
fn unauthorized(mut e: SourceError) -> SourceError {
    if e.kind == ErrorKind::Forbidden {
        e.kind = ErrorKind::Unauthorized;
    }
    e
}

#[async_trait]
impl EventSource for PlaneApi {
    fn kind(&self) -> &'static str {
        "api"
    }

    fn as_api(&self) -> Option<&PlaneApi> {
        Some(self)
    }

    async fn fetch(&self, after: i64, wait: u64, limit: usize) -> Result<Page, SourceError> {
        let mut inner = self.inner.lock().await;
        self.load(&mut inner);
        let (head, oldest) = Self::bounds(&inner);
        let bounds = json!({"oldest": oldest, "head": head, "epoch": inner.state["epoch"]});
        if limit > 0 && after > head {
            let mut e = SourceError::new(
                ErrorKind::CursorAhead,
                "cursor is beyond the local event log",
            );
            e.body = bounds;
            return Err(e);
        }
        if limit > 0 && after < oldest - 1 {
            let mut e = SourceError::new(
                ErrorKind::CursorExpired,
                "cursor is older than the local event log's retention",
            );
            e.body = bounds;
            return Err(e);
        }
        if limit == 0 {
            return Ok(Self::page(&inner, after, 0));
        }
        let deadline = self.now() + wait as f64;
        loop {
            let page = Self::page(&inner, after, limit);
            if !page.events.is_empty() {
                return Ok(page);
            }
            let now = self.now();
            if now >= inner.next_poll {
                let result = self.poll_plane(&mut inner).await.map_err(unauthorized);
                inner.next_poll = self.now() + inner.interval;
                result?;
                let page = Self::page(&inner, after, limit);
                if !page.events.is_empty() || self.now() >= deadline {
                    return Ok(page);
                }
                continue;
            }
            let until = inner.next_poll.min(deadline);
            if until <= now {
                return Ok(page);
            }
            // Others (status, the dry run) may read while this one waits.
            drop(inner);
            tokio::time::sleep(Duration::from_secs_f64(until - now)).await;
            inner = self.inner.lock().await;
            if self.now() >= deadline && self.now() < inner.next_poll {
                return Ok(Self::page(&inner, after, limit));
            }
        }
    }

    async fn probe(&self) -> Result<Page, SourceError> {
        let mut inner = self.inner.lock().await;
        self.load(&mut inner);
        self.get(&mut inner, "/projects/", &[("per_page", "1".into())])
            .await
            .map_err(unauthorized)?;
        Ok(Self::page(&inner, i64::MAX, 0))
    }

    async fn latest(&self, identifier: &str) -> Result<Option<Value>, SourceError> {
        let ident = identifier.trim().to_uppercase();
        if !ident.contains('-') {
            return Ok(None);
        }
        let mut inner = self.inner.lock().await;
        self.load(&mut inner);
        let item = match self
            .get(
                &mut inner,
                &format!("/work-items/{ident}/"),
                &[("expand", EXPAND_ITEM.to_string())],
            )
            .await
        {
            Ok(item) => item,
            Err(e) if e.kind == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let project = item["project"]
            .get("id")
            .or(Some(&item["project"]))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let id = item["id"].as_str().unwrap_or("").to_string();
        let epoch = DateTime::<Utc>::MIN_UTC;
        let activities = self
            .rows(&mut inner, &project, &id, "activities", epoch)
            .await?;
        let comments = self
            .rows(&mut inner, &project, &id, "comments", epoch)
            .await?;
        let members = self.members(&mut inner).await;
        let mut events = self.events_for(&item, &activities, &comments, epoch, members.as_ref());
        Ok(events.pop().or_else(|| {
            let wi = self.work_item(&item);
            Some(json!({
                "key": format!("plane-api:item:{id}:created"), "type": "work_item.created",
                "occurredAt": wi["createdAt"], "actor": wi["createdBy"], "origin": "plane",
                "enrichment": "full", "workItem": wi, "changes": [], "comment": null,
            }))
        }))
    }

    async fn restart(&self, start: StartFrom) -> Result<(), SourceError> {
        let mut inner = self.inner.lock().await;
        // The epoch a probe on this instance already reported (connect saves
        // it as the plugin's) must survive when no state file exists yet:
        // reloading would otherwise make up another and the first poll would
        // see a "changed" epoch.
        let saved_epoch = read_json(&self.state_path())
            .ok()
            .flatten()
            .is_some_and(|s| s["epoch"].is_string());
        let reported = Some(inner.state["epoch"].clone()).filter(|e| inner.loaded && e.is_string());
        // Read the state as the loop left it: an earlier probe on this instance
        // loaded it before the loop was stopped, and writing that back would
        // undo the loop's newer watermarks and log ids.
        inner.loaded = false;
        self.load(&mut inner);
        if !saved_epoch {
            if let Some(epoch) = reported {
                inner.state["epoch"] = epoch;
            }
            self.save_state(&inner)?;
        }
        if start == StartFrom::Keep {
            return Ok(());
        }
        inner.state["projects"] = json!({});
        inner.state["since"] = if start == StartFrom::Oldest {
            json!((Utc::now() - chrono::Duration::hours(24)).to_rfc3339())
        } else {
            Value::Null
        };
        inner.next_poll = 0.0;
        self.save_state(&inner)
    }

    fn status(&self) -> Value {
        let Ok(inner) = self.inner.try_lock() else {
            return json!({"kind": "api", "busy": true});
        };
        let at = |t: f64| (t > 0.0).then(|| super::store::now_iso(t));
        json!({
            "kind": "api",
            "requestsPerMinute": self.config.requests_per_minute,
            "pollSeconds": self.config.poll_seconds,
            "intervalSeconds": inner.interval.round() as u64,
            "requestsLastCycle": inner.used_last_cycle,
            "lastPlanePollAt": inner.last_poll_at.and_then(at),
            "nextPollAt": at(inner.next_poll),
            "backoffUntil": (inner.backoff_until > self.now()).then(|| super::store::now_iso(inner.backoff_until)),
            "projects": if self.config.projects.is_empty() { json!("all") } else { json!(self.config.projects.len()) },
            "projectErrors": inner.state["projects"].as_object().map(|p| p.iter()
                .filter_map(|(id, v)| Some(json!({"project": id, "error": v["error"].as_str()?})))
                .collect::<Vec<_>>()).unwrap_or_default(),
            "sweeping": inner.state["projects"].as_object().is_some_and(|p| p.values().any(|v| v["sweep"].is_object())),
        })
    }
}
