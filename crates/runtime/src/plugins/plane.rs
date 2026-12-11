//! `pockymoe.plane`: sends Plane work items that match the owner's rules to
//! threads, as inbox mail or queued tasks (docs/plane.md). It replaces the
//! git-installed `matterlab.plane-issues` plugin and can import its state.
//!
//! Events come from an [`EventSource`]: the Plane REST API (default, polled) or
//! the Plane-Slack bridge's feed (long-polled). Credentials are saved upstream
//! connections (`plane_api`, `plane_feed`); settings hold only their id. A
//! background task runs poll cycles while the plugin is enabled.
//!
//! The API source also keeps a local index of the work items it reads, which
//! the `query` and `show` actions (and `pockymoe plane`) answer from.
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use async_trait::async_trait;
use pockymoe_protocol::PluginDto;
use serde_json::{json, Value};

use super::BuiltinPlugin;
use crate::Supervisor;

pub mod api;
pub mod bridge;
pub mod create;
pub mod index;
pub mod message;
pub mod poll;
pub mod query;
pub mod rules;
pub mod source;
pub mod store;

#[cfg(test)]
mod tests;

use index::Index;
use poll::{Clock, Deliver, DeliverError, Delivery, Generation, Outcome, Poller};
use source::{ErrorKind, EventSource, SourceError, StartFrom};
use store::Store;

pub const PLANE_PLUGIN_ID: &str = "pockymoe.plane";
/// The `slack.report` a `--slack-ref` names, as this device received it
/// (docs/plane.md#creating-work-items). A thread caller (`callerLineage`: the
/// thread and its ancestors, from the credential) may name only a report this
/// device received; when the report was delivered to threads, one of them must
/// be in the caller's lineage. The owner may pass `allowUnknownRef`. Returns the
/// event when the recent events still have it.
fn known_report(
    store: &store::Store,
    reference: &str,
    lineage: Option<&Value>,
    allow_unknown: bool,
) -> Result<Option<Value>> {
    let event = store
        .recent()
        .into_iter()
        .rev()
        .find(|e| e["type"] == SLACK_REPORT_TYPE && e["ref"].as_str() == Some(reference));
    let Some(lineage) = lineage.and_then(Value::as_array) else {
        // The owner: any well-formed ref, unknown ones only when asked.
        let journal_has = !delivered_to(store, reference).is_empty();
        ensure!(
            event.is_some() || journal_has || allow_unknown,
            "not_found: this device has not received the Slack report {reference}; check the ref, or pass --allow-unknown-ref"
        );
        return Ok(event);
    };
    let threads = delivered_to(store, reference);
    ensure!(
        event.is_some() || !threads.is_empty(),
        "not_found: this device has not received the Slack report {reference}; use the ref line of a Slack report in your inbox"
    );
    let named: Vec<&String> = threads.iter().flatten().collect();
    if !named.is_empty() {
        let mine = named
            .iter()
            .any(|t| lineage.iter().any(|l| l.as_str() == Some(t.as_str())));
        ensure!(
            mine,
            "forbidden: the Slack report {reference} was delivered to another thread, not to this one or its parents"
        );
    }
    Ok(event)
}

/// The threads a `slack.report` was delivered to (`None` for older journal
/// records that did not keep the thread).
fn delivered_to(store: &store::Store, reference: &str) -> Vec<Option<String>> {
    let bare = reference.strip_prefix("slack:").unwrap_or(reference);
    let keys = [
        format!("{SLACK_REPORT_TYPE}:{bare}"),
        format!("{SLACK_REPORT_TYPE}:{reference}"),
    ];
    store
        .journal()
        .into_values()
        .filter(|r| {
            r["t"] == "delivered"
                && r["eventKey"]
                    .as_str()
                    .is_some_and(|k| keys.iter().any(|x| x == k))
        })
        .map(|r| r["thread"].as_str().map(str::to_string))
        .collect()
}

const SLACK_REPORT_TYPE: &str = "slack.report";

/// What `create --slack-ref` says about the bridge linking the item back.
pub const SLACK_LINK_NOTE: &str = "note: the Plane-Slack bridge links this work item to the Slack message only if the plugin's Plane key belongs to the bridge's Plane bot or to a member in the bridge's TRIAGE_LINK_CREATORS; otherwise it ignores it";
/// The external plugin this one replaces (docs/plane.md#migration).
pub const LEGACY_PLUGIN_ID: &str = "matterlab.plane-issues";
const SETTINGS_KEYS: [&str; 13] = [
    "agentQuery",
    "agentCreate",
    "writeConnectionId",
    "indexReconcileMinutes",
    "source",
    "connectionId",
    "workspace",
    "projects",
    "apiPollSeconds",
    "apiRequestsPerMinute",
    "pollWaitSeconds",
    "maxAttempts",
    "rules",
];

pub fn default_settings() -> Value {
    json!({
        "source": "api",
        "connectionId": "",
        "workspace": "",
        "projects": [],
        "apiPollSeconds": api::DEFAULT_POLL_SECONDS,
        "apiRequestsPerMinute": api::DEFAULT_REQUESTS_PER_MINUTE,
        "pollWaitSeconds": poll::DEFAULT_WAIT,
        "maxAttempts": poll::DEFAULT_MAX_ATTEMPTS,
        "agentQuery": false,
        "agentCreate": false,
        "writeConnectionId": "",
        "indexReconcileMinutes": api::DEFAULT_RECONCILE_MINUTES,
        "rules": [],
    })
}

fn int_in(values: &Value, key: &str, lo: u64, hi: u64) -> Result<()> {
    if let Some(v) = values.get(key) {
        ensure!(
            v.as_u64().is_some_and(|n| (lo..=hi).contains(&n)),
            "{key} must be an integer {lo}..{hi}"
        );
    }
    Ok(())
}

/// Saved settings are complete and valid: every rule parses (the Web form
/// checks the same rules before saving).
pub fn validate_settings(values: &Value) -> Result<()> {
    let object = values.as_object().context("settings must be an object")?;
    if let Some(key) = object.keys().find(|k| !SETTINGS_KEYS.contains(&k.as_str())) {
        bail!(
            "unknown setting {key}; allowed: {}",
            SETTINGS_KEYS.join(", ")
        );
    }
    if let Some(source) = values.get("source") {
        ensure!(
            matches!(source.as_str(), Some("api" | "bridge")),
            "source must be \"api\" or \"bridge\""
        );
    }
    for key in ["connectionId", "writeConnectionId"] {
        if let Some(id) = values.get(key) {
            let id = id
                .as_str()
                .with_context(|| format!("{key} must be a string"))?;
            ensure!(
                id.is_empty() || uuid::Uuid::parse_str(id).is_ok(),
                "{key} must be a saved connection id"
            );
        }
    }
    if let Some(ws) = values.get("workspace") {
        let ws = ws.as_str().context("workspace must be a string")?;
        ensure!(
            ws.len() <= 100
                && ws
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')),
            "workspace must be a Plane workspace slug"
        );
    }
    if let Some(projects) = values.get("projects") {
        let projects = projects.as_array().context("projects must be a list")?;
        ensure!(projects.len() <= 100, "at most 100 projects");
        ensure!(
            projects
                .iter()
                .all(|p| p.as_str().is_some_and(|p| uuid::Uuid::parse_str(p).is_ok())),
            "projects must be Plane project ids"
        );
    }
    int_in(values, "apiPollSeconds", 10, 3600)?;
    int_in(values, "apiRequestsPerMinute", 1, 600)?;
    int_in(values, "pollWaitSeconds", 0, 50)?;
    int_in(values, "maxAttempts", 1, 20)?;
    int_in(values, "indexReconcileMinutes", 5, 1440)?;
    for key in ["agentQuery", "agentCreate"] {
        if let Some(v) = values.get(key) {
            ensure!(v.is_boolean(), "{key} must be true or false");
        }
    }
    if let Some(list) = values.get("rules") {
        ensure!(list.is_array(), "rules must be a list");
        let set = rules::parse_rules(values);
        if let Some(bad) = set.invalid.first() {
            let name = bad["name"]
                .as_str()
                .map(|n| format!("rule \"{n}\""))
                .unwrap_or_else(|| format!("rule #{}", bad["index"]));
            let errors: Vec<&str> = bad["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            bail!("{name}: {}", errors.join("; "));
        }
    }
    Ok(())
}

pub fn data_dir(supervisor: &Supervisor) -> std::path::PathBuf {
    super::external::data_dir(&supervisor.config.database_url, PLANE_PLUGIN_ID)
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn connection(
    supervisor: &Supervisor,
    id: &str,
) -> Result<crate::upstreams::connections::Connection> {
    crate::upstreams::connections::get(
        &crate::upstreams::directory(&supervisor.config.database_url),
        id,
    )
}

/// Check a saved Plane connection's credential (Settings > Upstreams: Test).
pub async fn probe_connection(c: &crate::upstreams::connections::Connection) -> Result<()> {
    let result = match c.protocol.as_str() {
        "plane_feed" => bridge::BridgeFeed::new(&c.base_url, &c.api_key)?
            .probe()
            .await
            .map(|_| ()),
        "plane_api" => {
            let base = source::validate_origin(&c.base_url, true)?;
            let timeout = Duration::from_secs(20);
            let response = source::client()
                .get(format!("{base}/api/v1/users/me/"))
                .header("X-API-Key", &c.api_key)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| source::transport_error(&e, timeout));
            match response.map(|r| r.status().as_u16()) {
                Ok(200) => Ok(()),
                Ok(401 | 403) => Err(SourceError::new(
                    ErrorKind::Unauthorized,
                    "Plane rejected the API key",
                )),
                Ok(s) => Err(SourceError::invalid(format!("Plane answered HTTP {s}"))),
                Err(e) => Err(e),
            }
        }
        _ => bail!("not a Plane connection"),
    };
    result.map_err(|e| anyhow::anyhow!("{e}"))
}

struct Built {
    source: Arc<dyn EventSource>,
    generation_id: String,
    source_key: String,
}

impl Built {
    fn generation(&self) -> Generation {
        Generation {
            id: self.generation_id.clone(),
            source: self.source_key.clone(),
        }
    }
}

/// The source the settings name, or why there is none. Only the poll loop's
/// instance gets the work-item index.
fn build_source(
    supervisor: &Supervisor,
    settings: &Value,
    clock: Clock,
    index: Option<Arc<Index>>,
) -> Result<Built> {
    let kind = settings["source"].as_str().unwrap_or("api");
    let id = settings["connectionId"].as_str().unwrap_or("");
    ensure!(
        !id.is_empty(),
        "notConfigured: choose a saved Plane connection"
    );
    let c = connection(supervisor, id)
        .map_err(|_| anyhow::anyhow!("notConfigured: the selected connection was removed"))?;
    let generation_id = format!("{}:{}", c.id, c.revision);
    match kind {
        "bridge" => {
            ensure!(
                c.protocol == "plane_feed",
                "notConfigured: the bridge source needs a \"Plane bridge feed\" connection"
            );
            let feed = bridge::BridgeFeed::new(&c.base_url, &c.api_key)?;
            Ok(Built {
                source: Arc::new(feed),
                generation_id,
                source_key: format!("bridge|{}", source::validate_origin(&c.base_url, false)?),
            })
        }
        _ => {
            ensure!(
                c.protocol == "plane_api",
                "notConfigured: the Plane API source needs a \"Plane API\" connection"
            );
            let workspace = settings["workspace"].as_str().unwrap_or("");
            ensure!(
                !workspace.is_empty(),
                "notConfigured: enter the Plane workspace slug"
            );
            let api = api::PlaneApi::new(
                api::ApiConfig {
                    base_url: c.base_url.clone(),
                    workspace: workspace.into(),
                    api_key: c.api_key.clone(),
                    projects: settings["projects"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p.as_str().map(str::to_string))
                        .collect(),
                    poll_seconds: settings["apiPollSeconds"]
                        .as_u64()
                        .unwrap_or(api::DEFAULT_POLL_SECONDS),
                    requests_per_minute: settings["apiRequestsPerMinute"]
                        .as_u64()
                        .unwrap_or(api::DEFAULT_REQUESTS_PER_MINUTE),
                    dir: data_dir(supervisor),
                    max_pages: api::MAX_ITEM_PAGES,
                    index,
                    reconcile_seconds: settings["indexReconcileMinutes"]
                        .as_u64()
                        .unwrap_or(api::DEFAULT_RECONCILE_MINUTES)
                        * 60,
                },
                clock,
            )?;
            let source_key = api.source_key().to_string();
            Ok(Built {
                source: Arc::new(api),
                generation_id,
                source_key,
            })
        }
    }
}

/// Delivery through the Supervisor's own send path, attributed to the plugin.
pub struct SupervisorDeliver {
    pub supervisor: Arc<Supervisor>,
}

fn resolve_thread(supervisor: &Supervisor, thread: &str) -> std::result::Result<String, String> {
    if let Ok(id) = uuid::Uuid::parse_str(thread) {
        return Ok(id.to_string());
    }
    // A name: the one open thread whose agent name or title it is.
    let threads = supervisor
        .list_threads(None, true)
        .map_err(|e| e.to_string())?;
    let found: Vec<_> = threads
        .iter()
        .filter(|t| {
            t.closed_at.is_none() && (t.agent_name.as_deref() == Some(thread) || t.title == thread)
        })
        .collect();
    match found.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(format!("thread not found: {thread}")),
        _ => Err(format!("several threads are named {thread}; use its id")),
    }
}

#[async_trait]
impl Deliver for SupervisorDeliver {
    async fn send(&self, d: &Delivery) -> std::result::Result<Value, DeliverError> {
        let thread = resolve_thread(&self.supervisor, &d.thread).map_err(DeliverError::Failed)?;
        let (delivery, accepted) = poll::expected_delivery(&d.mode);
        let input = crate::interaction::SendInput {
            text: d.text.clone(),
            delivery: delivery.into(),
            notify_delivery: "inbox".into(),
            from_thread_id: None,
            notify_on_complete: false,
            client_request_id: Some(d.request_id.clone()),
            subject: Some(d.subject.clone()),
            kind: Some(d.kind.clone()),
            in_reply_to: None,
            interrupt_reason: None,
            topic_key: None,
            retry_failed: false,
            timing_unspecified: false,
        };
        let supervisor = self.supervisor.clone();
        let result = tokio::task::spawn_blocking(move || {
            supervisor.send_to_thread_from_plugin(&thread, input, PLANE_PLUGIN_ID)
        })
        .await
        .map_err(|e| DeliverError::Failed(format!("delivery task failed: {e}")))?;
        let receipt = match result {
            Ok(receipt) => receipt,
            Err(e) if e.to_string().contains(poll::REQUEST_ID_REUSED) => {
                return Err(DeliverError::AlreadyAccepted(e.to_string()))
            }
            Err(e) => return Err(DeliverError::Failed(format!("{e:#}"))),
        };
        let got = receipt["delivery"].as_str();
        if got != Some(accepted)
            || receipt["threadId"].as_str().is_none_or(str::is_empty)
            || receipt["messageId"].as_str().is_none_or(str::is_empty)
        {
            return Err(DeliverError::Failed(format!(
                "message not accepted: delivery={} (expected '{accepted}')",
                got.map(|g| format!("'{g}'"))
                    .unwrap_or_else(|| "None".into())
            )));
        }
        Ok(receipt)
    }
}

#[derive(Default)]
struct Inner {
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Held by a poll cycle and by actions that rewrite state.
    lock: tokio::sync::Mutex<()>,
    /// The current source, kept across cycles (its budget and caches).
    cache: Mutex<Option<(String, Arc<dyn EventSource>)>>,
    /// What the loop is doing: `{state, until?, error?}`.
    activity: Mutex<Value>,
    /// One store for the data directory, so its journal stays parsed.
    store: Mutex<Option<Arc<Store>>>,
    /// The work-item index of the data directory.
    index: Mutex<Option<Arc<Index>>>,
    /// Times of recent `create` and `comment` attempts (the hourly limits).
    creates: Mutex<std::collections::VecDeque<f64>>,
    comments: Mutex<std::collections::VecDeque<f64>>,
}

/// Take one of `limit` attempts an hour from `log`, or say when the next is free.
fn take_hourly(
    log: &Mutex<std::collections::VecDeque<f64>>,
    limit: usize,
    what: &str,
) -> Result<()> {
    let now = now();
    let mut log = log.lock().unwrap();
    while log.front().is_some_and(|t| now - t >= 3600.0) {
        log.pop_front();
    }
    if log.len() >= limit {
        let wait = (3600.0 - (now - log.front().copied().unwrap_or(now))).ceil() as u64;
        bail!(
            "rate_limited: at most {limit} {what} an hour on this device; the next is possible in {} min",
            wait.div_ceil(60).max(1)
        );
    }
    log.push_back(now);
    Ok(())
}

/// What a query reads: the index, its status, the browse URL prefix and the
/// project allowlist (empty: every project).
type QueryScope = (Arc<Index>, Value, Option<String>, Vec<String>);

#[derive(Default)]
pub struct PlanePlugin {
    inner: Arc<Inner>,
}

impl Inner {
    fn store(&self, supervisor: &Supervisor) -> Result<Arc<Store>> {
        let mut store = self.store.lock().unwrap();
        let dir = data_dir(supervisor);
        if let Some(existing) = store.as_ref().filter(|s| s.dir == dir) {
            return Ok(existing.clone());
        }
        let opened = Arc::new(Store::open(&dir)?);
        *store = Some(opened.clone());
        Ok(opened)
    }

    fn index(&self, supervisor: &Supervisor) -> Result<Arc<Index>> {
        let mut index = self.index.lock().unwrap();
        let dir = data_dir(supervisor);
        if let Some(existing) = index
            .as_ref()
            .filter(|i| i.path.parent() == Some(dir.as_path()))
        {
            return Ok(existing.clone());
        }
        let opened = Arc::new(Index::open(&dir)?);
        *index = Some(opened.clone());
        Ok(opened)
    }

    /// The source the loop polls with (and owns): built or reused under
    /// `lock`. Only the loop calls this, so one instance writes the API state.
    fn source(
        &self,
        supervisor: &Supervisor,
        settings: &Value,
    ) -> Result<(Arc<dyn EventSource>, Generation)> {
        let index = self.index(supervisor).ok();
        let built = build_source(supervisor, settings, poll::system_clock(), index)?;
        let fingerprint = json!([
            built.generation_id,
            built.source_key,
            settings["projects"],
            settings["apiPollSeconds"],
            settings["apiRequestsPerMinute"],
            settings["indexReconcileMinutes"]
        ])
        .to_string();
        let mut cache = self.cache.lock().unwrap();
        if let Some((f, source)) = cache.as_ref() {
            if *f == fingerprint {
                return Ok((source.clone(), built.generation()));
            }
        }
        let generation = built.generation();
        *cache = Some((fingerprint, built.source.clone()));
        Ok((built.source, generation))
    }

    /// A source for reading only (the dry run): the loop's own instance when
    /// it matches, else a new one that is not kept and writes nothing.
    fn read_source(
        &self,
        supervisor: &Supervisor,
        settings: &Value,
    ) -> Result<Arc<dyn EventSource>> {
        let built = build_source(supervisor, settings, poll::system_clock(), None)?;
        let fingerprint = json!([
            built.generation_id,
            built.source_key,
            settings["projects"],
            settings["apiPollSeconds"],
            settings["apiRequestsPerMinute"],
            settings["indexReconcileMinutes"]
        ])
        .to_string();
        if let Some((f, source)) = self.cache.lock().unwrap().as_ref() {
            if *f == fingerprint {
                return Ok(source.clone());
            }
        }
        Ok(built.source)
    }

    fn set_activity(&self, value: Value) {
        *self.activity.lock().unwrap() = value;
    }

    /// Stop the loop and take the state lock; the next tick restarts the loop.
    async fn pause(&self) -> tokio::sync::MutexGuard<'_, ()> {
        if let Some(task) = self.task.lock().unwrap().take() {
            task.abort();
        }
        self.lock.lock().await
    }

    async fn run(self: Arc<Self>, supervisor: Weak<Supervisor>) {
        let mut failures: u32 = 0;
        loop {
            let Some(s) = supervisor.upgrade() else {
                return;
            };
            if !s.plugin_enabled(PLANE_PLUGIN_ID, false) {
                return;
            }
            let started = std::time::Instant::now();
            // Settings are read and the source chosen under the lock, so connect
            // and import (which hold it) never race a cycle that started before.
            let guard = self.lock.lock().await;
            let settings = s
                .plugin_settings(PLANE_PLUGIN_ID)
                .map(|p| p.values)
                .unwrap_or_else(|_| default_settings());
            let prepared = self
                .source(&s, &settings)
                .and_then(|(source, generation)| Ok((source, generation, self.store(&s)?)));
            let sleep = match prepared {
                Err(e) => {
                    drop(guard);
                    let message = e.to_string();
                    let message = message.strip_prefix("notConfigured: ").unwrap_or(&message);
                    self.set_activity(json!({"state": "notConfigured", "error": message}));
                    Duration::from_secs(5)
                }
                Ok((source, generation, store)) => {
                    let outcome = {
                        let sender = SupervisorDeliver {
                            supervisor: s.clone(),
                        };
                        self.set_activity(json!({"state": "polling"}));
                        let index = self.index(&s).ok();
                        let outcome = Poller::new(
                            &store,
                            source.as_ref(),
                            &sender,
                            &settings,
                            generation,
                            poll::system_clock(),
                        )
                        .with_index(index.as_deref())
                        .run()
                        .await;
                        drop(guard);
                        // Index upkeep after the cycle's deliveries, bounded and
                        // never holding the source during a request.
                        if matches!(outcome, Ok(Outcome::Ok(_))) {
                            if let Some(api) = source.as_api() {
                                api.upkeep().await;
                            }
                        }
                        outcome
                    };
                    match outcome {
                        Ok(Outcome::Ok(out)) => {
                            failures = 0;
                            self.set_activity(json!({"state": "polling", "last": out}));
                            // A zero long-poll wait must not spin.
                            if started.elapsed() < Duration::from_secs(1) && out["fetched"] == 0 {
                                Duration::from_secs(2)
                            } else {
                                Duration::ZERO
                            }
                        }
                        Ok(Outcome::NeedsReauth) => {
                            self.set_activity(json!({"state": "needs_reauth"}));
                            Duration::from_secs(15)
                        }
                        Ok(Outcome::Failed(e)) => {
                            failures += 1;
                            let pause = e.retry_after.unwrap_or_else(|| {
                                Duration::from_secs((5u64 << failures.min(6)).min(300))
                            });
                            self.set_activity(json!({
                                "state": if e.kind == ErrorKind::Unauthorized { "needs_reauth" } else { "backoff" },
                                "error": e.message,
                                "until": store::now_iso(now() + pause.as_secs_f64()),
                            }));
                            pause
                        }
                        Err(e) => {
                            failures += 1;
                            self.set_activity(json!({"state": "error", "error": format!("{e:#}")}));
                            Duration::from_secs(30)
                        }
                    }
                }
            };
            drop(s);
            if !sleep.is_zero() {
                tokio::time::sleep(sleep).await;
            }
        }
    }
}

impl PlanePlugin {
    fn status(&self, s: &Supervisor) -> Result<Value> {
        let store = self.inner.store(s)?;
        let mut state = store.state()?;
        poll::normalize(&mut state);
        let settings = s.plugin_settings(PLANE_PLUGIN_ID)?.values;
        let mut warnings = Vec::new();
        poll::settings_number(
            &settings,
            "pollWaitSeconds",
            poll::DEFAULT_WAIT,
            0,
            50,
            &mut warnings,
        );
        poll::settings_number(
            &settings,
            "maxAttempts",
            poll::DEFAULT_MAX_ATTEMPTS,
            1,
            20,
            &mut warnings,
        );
        let set = rules::parse_rules(&settings);
        let pending = state["pending"].as_object().cloned().unwrap_or_default();
        let rule_rows: Vec<Value> = set
            .rules
            .iter()
            .map(|r| {
                let stats = &state["rules"][&r.name];
                let retrying = pending.values().filter(|p| p["rule"].as_str() == Some(r.name.as_str())).count();
                json!({
                    "name": r.name, "enabled": r.enabled, "thread": r.thread, "mode": r.mode, "once": r.once,
                    "matched": stats["matched"].as_u64().unwrap_or(0),
                    "delivered": stats["delivered"].as_u64().unwrap_or(0),
                    "failedAttempts": stats["failedAttempts"].as_u64().unwrap_or(0),
                    "gaveUp": stats["gaveUp"].as_u64().unwrap_or(0),
                    "onceSkipped": stats["onceSkipped"].as_u64().unwrap_or(0),
                    "lastError": stats["lastError"], "lastDeliveredAt": stats["lastDeliveredAt"],
                    "lastMatchAt": stats["lastMatchAt"], "retrying": retrying,
                })
            })
            .collect();
        let id = settings["connectionId"].as_str().unwrap_or("");
        let conn = (!id.is_empty())
            .then(|| connection(s, id).ok())
            .flatten()
            .map(|c| {
                json!({
                    "id": c.id, "name": c.name, "protocol": c.protocol,
                    "host": url::Url::parse(&c.base_url).ok().and_then(|u| u.host_str().map(str::to_string)),
                })
            });
        let source_status = self
            .inner
            .cache
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, source)| source.status())
            .unwrap_or_else(|| json!({}));
        let index_error = self
            .inner
            .cache
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|(_, source)| source.as_api().and_then(|a| a.index_error()));
        let mut index = self
            .inner
            .index(s)
            .and_then(|i| i.status())
            .unwrap_or_else(|e| json!({"error": format!("{e:#}")}));
        if let Some(error) = index_error {
            index["error"] = json!(error);
        }
        index["agentQuery"] = json!(settings["agentQuery"] == true);
        let writes = match self.write_target(s, &settings) {
            Ok((c, _)) => json!({"agentCreate": settings["agentCreate"] == true, "available": true,
                "connection": {"id": c.id, "name": c.name}}),
            Err(e) => json!({"agentCreate": settings["agentCreate"] == true, "available": false,
                "error": format!("{e:#}")}),
        };
        index["available"] = json!(settings["source"].as_str().unwrap_or("api") == "api");
        let legacy = s.plugin_module(LEGACY_PLUGIN_ID).is_ok();
        let legacy_data = super::external::data_dir(&s.config.database_url, LEGACY_PLUGIN_ID);
        Ok(json!({
            "enabled": s.plugin_enabled(PLANE_PLUGIN_ID, false),
            "source": settings["source"].as_str().unwrap_or("api"),
            "connection": conn,
            "connectionMissing": !id.is_empty() && conn.is_none(),
            "activity": self.inner.activity.lock().unwrap().clone(),
            "feed": {
                "status": state["lastFeedStatus"].as_str().unwrap_or("notConfigured"),
                "error": state["lastFeedError"],
                "lastPollAt": state["lastPollAt"],
                "lastPollOk": state["lastPollOk"],
                "cursor": state["cursor"],
                "head": state["head"],
                "lastEventId": state["lastEventId"],
                "lastEventAt": state["lastEventAt"],
            },
            "sourceStatus": source_status,
            "index": index,
            "writes": writes,
            "pending": pending.len(),
            "rules": rule_rows,
            "invalidRules": set.invalid,
            "warnings": warnings,
            "errors": state["errors"].as_array().map(|e| e.iter().take(10).cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "migration": {
                "pluginId": LEGACY_PLUGIN_ID,
                "installed": legacy,
                "enabled": legacy && s.plugin_enabled(LEGACY_PLUGIN_ID, false),
                "dataFound": legacy_data.join("state.json").is_file() || legacy_data.join("journal.jsonl").is_file(),
                "importedAt": state["importedFrom"]["at"],
            },
        }))
    }

    /// The index queries read, or why there is none to read.
    fn query_index(&self, s: &Supervisor) -> Result<QueryScope> {
        ensure!(
            s.plugin_enabled(PLANE_PLUGIN_ID, false),
            "the Plane plugin is off on this device; the owner turns it on in Settings > Plugins > Plane"
        );
        let settings = s.plugin_settings(PLANE_PLUGIN_ID)?.values;
        ensure!(
            settings["source"].as_str().unwrap_or("api") == "api",
            "Plane queries need a Plane API connection: this device reads the bridge feed, which cannot list work items or see deletions. The owner can switch the source to the Plane API in Settings > Plugins > Plane"
        );
        let id = settings["connectionId"].as_str().unwrap_or("");
        let c = (!id.is_empty())
            .then(|| connection(s, id).ok())
            .flatten()
            .filter(|c| c.protocol == "plane_api")
            .context("Plane queries need a Plane API connection; the owner has not connected the Plane plugin yet")?;
        let index = self.inner.index(s)?;
        let workspace = settings["workspace"].as_str().unwrap_or("");
        // Only a copy of the instance and workspace the plugin reads now.
        let current = api::source_key_for(&c.base_url, workspace).ok();
        ensure!(
            current.is_some() && index.source()? == current,
            "the Plane work-item index is being rebuilt for the current connection; try again in a minute"
        );
        let status = index.status()?;
        ensure!(
            status["ready"] == true,
            "the Plane work-item index is still being built (the first full sync runs after connecting); try again in a minute"
        );
        let base = source::validate_origin(&c.base_url, true)
            .ok()
            .map(|base| format!("{base}/{workspace}/browse"));
        let allowed: Vec<String> = settings["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_string))
            .collect();
        Ok((index, status, base, allowed))
    }

    /// `query`: work items from the local index that match every filter
    /// (docs/plane.md#querying-work-items). Never asks Plane.
    fn query(&self, s: &Supervisor, input: &Value) -> Result<Value> {
        let (index, status, browse, allowed) = self.query_index(s)?;
        let filter = query::Filter::parse(input, chrono::Utc::now())?;
        let mut items = index.all()?;
        // Projects taken off the allowlist since the last poll are not shown.
        items.retain(|i| allowed.is_empty() || allowed.contains(&i.project_id));
        let parents: std::collections::HashMap<String, String> = items
            .iter()
            .filter_map(|i| Some((i.id.clone(), i.identifier()?)))
            .collect();
        let me = index.me()?;
        let matched = query::run(&filter, items, me.as_ref())?;
        let url = |i: &index::Item| Some(format!("{}/{}/", browse.as_deref()?, i.identifier()?));
        Ok(json!({
            "untrusted": query::DATA_HEADER,
            "text": query::render(&matched, &parents, &status, filter.limit),
            "items": matched.items.iter().map(|i| query::item_json(i, &parents, url(i))).collect::<Vec<_>>(),
            "total": matched.total,
            "shown": matched.items.len(),
            "truncated": matched.items.len() < matched.total,
            "index": {"items": status["items"], "projects": status["projects"], "projectsSynced": status["projectsSynced"], "lastSyncAt": status["lastSyncAt"], "lastReconcileAt": status["lastReconcileAt"]},
        }))
    }

    /// `show`: one work item's fields and description from the index, and its
    /// latest comments read live (bounded, within the request budget). An item
    /// the index does not have yet is read from Plane once.
    async fn show(&self, s: &Supervisor, input: &Value) -> Result<Value> {
        let ident = input["identifier"]
            .as_str()
            .map(|i| i.trim().to_uppercase())
            .filter(|i| {
                i.split_once('-').is_some_and(|(p, n)| {
                    (1..=12).contains(&p.len())
                        && p.bytes().all(|b| b.is_ascii_alphanumeric())
                        && (1..=9).contains(&n.len())
                        && n.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .context("identifier must look like PROJ-12")?;
        let (index, status, browse, allowed) = self.query_index(s)?;
        let mut item = index
            .by_identifier(&ident)?
            .filter(|i| allowed.is_empty() || allowed.contains(&i.project_id));
        let source = self
            .inner
            .cache
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, source)| source.clone());
        let api = source.as_ref().and_then(|s| s.as_api());
        let comments = match api {
            None => Err("not read: the plugin is not polling Plane right now".to_string()),
            Some(api) => {
                let known = item.as_ref().map(|i| (i.project_id.clone(), i.id.clone()));
                match api.lookup(&ident, known, Duration::from_secs(10)).await {
                    Ok(lookup) => {
                        if item.is_none() {
                            // The loop's source may still have the old allowlist.
                            item = lookup
                                .item
                                .filter(|i| allowed.is_empty() || allowed.contains(&i.project_id));
                        }
                        lookup.comments
                    }
                    Err(e) if item.is_none() => {
                        bail!("{ident} is not in the index and Plane could not be asked: {e}")
                    }
                    Err(e) => Err(format!("not read: {e}")),
                }
            }
        };
        let item = item.with_context(|| {
            format!("{ident} is not a work item in the Plane projects this device reads")
        })?;
        let parents = index.identifiers()?;
        let url = browse
            .as_deref()
            .and_then(|b| Some(format!("{b}/{}/", item.identifier()?)));
        let (list, note) = match &comments {
            Ok(list) => (list.as_slice(), None),
            Err(note) => (&[][..], Some(note.as_str())),
        };
        let mut out = query::item_json(&item, &parents, url.clone());
        out["description"] = json!(message::clean_str(
            &item.description,
            query::SHOW_DESCRIPTION_MAX,
            true
        ));
        out["comments"] = json!(list
            .iter()
            .map(|c| json!({
                "author": query::field(c["author"].as_str().unwrap_or("?"), 60),
                "createdAt": c["createdAt"],
                "text": message::clean_str(c["text"].as_str().unwrap_or(""), query::SHOW_COMMENT_MAX, true),
            }))
            .collect::<Vec<_>>());
        out["commentsNote"] = json!(note);
        Ok(json!({
            "untrusted": query::DATA_HEADER,
            "text": query::render_show(&item, &parents, url.as_deref(), list, note, &status),
            "item": out,
            "index": {"items": status["items"], "projects": status["projects"], "projectsSynced": status["projectsSynced"], "lastSyncAt": status["lastSyncAt"], "lastReconcileAt": status["lastReconcileAt"]},
        }))
    }

    /// The Plane API connection and workspace writes use: the source's own
    /// connection with the API source, `writeConnectionId` with the bridge.
    fn write_target(
        &self,
        s: &Supervisor,
        settings: &Value,
    ) -> Result<(crate::upstreams::connections::Connection, String)> {
        let bridge = settings["source"].as_str() == Some("bridge");
        let key = if bridge {
            "writeConnectionId"
        } else {
            "connectionId"
        };
        let id = settings[key].as_str().unwrap_or("");
        let c = (!id.is_empty())
            .then(|| connection(s, id).ok())
            .flatten()
            .filter(|c| c.protocol == "plane_api")
            .with_context(|| {
                if bridge {
                    "creating Plane work items needs a Plane API connection: the owner chooses one under Settings > Plugins > Plane > Agent writes (the bridge feed cannot write)"
                } else {
                    "creating Plane work items needs a Plane API connection; the owner has not connected the Plane plugin yet"
                }
            })?;
        let workspace = settings["workspace"].as_str().unwrap_or("").to_string();
        ensure!(
            !workspace.is_empty(),
            "creating Plane work items needs the Plane workspace slug (Settings > Plugins > Plane)"
        );
        Ok((c, workspace))
    }

    fn writer(&self, s: &Supervisor) -> Result<(create::Writer, Value, Vec<String>)> {
        ensure!(
            s.plugin_enabled(PLANE_PLUGIN_ID, false),
            "the Plane plugin is off on this device; the owner turns it on in Settings > Plugins > Plane"
        );
        let settings = s.plugin_settings(PLANE_PLUGIN_ID)?.values;
        let (c, workspace) = self.write_target(s, &settings)?;
        let writer = create::Writer::new(&c.base_url, &workspace, &c.api_key)?;
        let allowed: Vec<String> = settings["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_string))
            .collect();
        let source = api::source_key_for(&c.base_url, &workspace).ok();
        Ok((writer, json!({"source": source}), allowed))
    }

    /// `create`: a new work item through the plugin's Plane API connection
    /// (docs/plane.md#creating-work-items). One Slack message gets one work
    /// item unless `allowDuplicate`; the new item goes into the index.
    async fn create(&self, s: &Supervisor, input: &Value) -> Result<Value> {
        create::check_input_size(input)?;
        let request = create::CreateRequest::parse(input)?;
        let (writer, scope, allowed) = self.writer(s)?;
        let store = self.inner.store(s)?;
        let report = match &request.slack_ref {
            Some(reference) => known_report(
                &store,
                reference,
                input.get("callerLineage"),
                input["allowUnknownRef"] == true,
            )?,
            None => None,
        };
        // A follow-up belongs to its report's work item (one Slack thread, one
        // work item): answer it there instead.
        if let Some(event) = report.as_ref().filter(|e| message::is_followup(e)) {
            let (parent, item) = message::followup_fields(event);
            let target = match item {
                Ok(Some(item)) => format!("comment on {item} with `pockymoe plane comment {item}`"),
                _ => format!(
                    "handle the parent report {parent} first, then comment on its work item"
                ),
            };
            bail!(
                "conflict: {} is a follow-up in the Slack thread of {parent}, not a new report; {target}",
                request.slack_ref.as_deref().unwrap_or("?")
            );
        }
        if let (Some(reference), false) = (&request.slack_ref, request.allow_duplicate) {
            if let Some(done) = store.created_for(reference) {
                bail!(
                    "conflict: {} was already created for this Slack message ({}); pass --allow-duplicate to create another",
                    done["identifier"].as_str().unwrap_or("?"),
                    done["url"].as_str().unwrap_or("")
                );
            }
        }
        take_hourly(&self.inner.creates, create::CREATES_PER_HOUR, "work items")?;
        let created = writer.create(&request, &allowed).await?;
        if let Some(reference) = &request.slack_ref {
            let _ = store
                .record_created(&json!({"ref": reference, "identifier": created.identifier,
                "url": created.url, "id": created.id, "at": pockymoe_protocol::now_rfc3339()}));
        }
        // Into the index when it is a copy of this Plane and workspace.
        let mut indexed = false;
        if let (Some(raw), Ok(index)) = (&created.expanded, self.inner.index(s)) {
            let current = index.source().ok().flatten();
            if current.is_some() && current.as_deref() == scope["source"].as_str() {
                if let Some(item) = index::Item::from_plane(raw) {
                    indexed = index
                        .upsert(std::slice::from_ref(&item))
                        .is_ok_and(|n| n > 0);
                }
            }
        }
        // A report from a private channel: the work item may reach more people.
        let private = report.is_some_and(|e| e["slack"]["isPrivate"] == true);
        let warning = private.then(|| {
            "warning: this Slack report comes from a private channel; the work item may be visible to people who cannot read that channel".to_string()
        });
        let note = request.slack_ref.as_ref().map(|_| SLACK_LINK_NOTE);
        let mut text = format!("Created {}: {}", created.identifier, created.url);
        if let Some(note) = note {
            text.push('\n');
            text.push_str(note);
        }
        Ok(json!({
            "identifier": created.identifier, "url": created.url, "id": created.id,
            "projectId": created.project_id, "slackRef": request.slack_ref,
            "externalSource": request.external_id.as_ref().map(|_| "slack"),
            "externalId": request.external_id, "indexed": indexed, "text": text,
            "privateChannel": private, "warning": warning, "note": note,
        }))
    }

    /// `comment`: a comment on a work item, with the same footer.
    async fn comment(&self, s: &Supervisor, input: &Value) -> Result<Value> {
        create::check_input_size(input)?;
        let identifier = input["identifier"]
            .as_str()
            .map(|i| i.trim().to_uppercase())
            .filter(|i| {
                i.split_once('-').is_some_and(|(p, n)| {
                    (1..=12).contains(&p.len())
                        && p.bytes().all(|b| b.is_ascii_alphanumeric())
                        && (1..=9).contains(&n.len())
                        && n.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .context("identifier must look like PROJ-12")?;
        let body = input["body"]
            .as_str()
            .filter(|b| !b.trim().is_empty())
            .context("the comment is empty")?;
        let mut html = create::body_html(body, input["bodyFormat"].as_str())?;
        html.push_str(&create::Footer::from_value(&input["footer"]).html("Commented"));
        let (writer, _, allowed) = self.writer(s)?;
        take_hourly(&self.inner.comments, create::COMMENTS_PER_HOUR, "comments")?;
        let id = writer.comment(&identifier, &html, &allowed).await?;
        let url = writer.browse_url(&identifier);
        Ok(
            json!({"identifier": identifier, "url": url, "commentId": id,
            "text": format!("Commented on {identifier}: {url}")}),
        )
    }

    async fn connect(&self, s: &Arc<Supervisor>, input: &Value) -> Result<Value> {
        let start = StartFrom::parse(input["startFrom"].as_str())
            .context("startFrom must be \"now\", \"oldest\" or \"keep\"")?;
        let settings = s.plugin_settings(PLANE_PLUGIN_ID)?.values;
        let built = build_source(s, &settings, poll::system_clock(), None).map_err(|e| {
            let message = e.to_string();
            anyhow::anyhow!("{}", message.trim_start_matches("notConfigured: "))
        })?;
        let probe = built.source.probe().await.map_err(|e| {
            if e.kind == ErrorKind::Unauthorized {
                anyhow::anyhow!("the source rejected the credential; nothing changed")
            } else {
                anyhow::anyhow!("could not reach the source: {e}; nothing changed")
            }
        })?;
        let _guard = self.inner.pause().await;
        *self.inner.cache.lock().unwrap() = None;
        let store = self.inner.store(s)?;
        let mut state = store.state()?;
        poll::normalize(&mut state);
        let same = state["sourceKey"].as_str() == Some(built.source_key.as_str())
            && state["cursor"].is_i64();
        let start = match start {
            StartFrom::Keep if same => StartFrom::Keep,
            StartFrom::Keep => StartFrom::Now,
            other => other,
        };
        built
            .source
            .restart(start)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let object = state.as_object_mut().unwrap();
        object.remove("authFailedFor");
        object.insert("generation".into(), json!(built.generation_id));
        object.insert("sourceKey".into(), json!(built.source_key));
        object.remove("start");
        // The position is fixed now, at the head this probe saw: events that
        // arrive before the loop's next cycle are delivered.
        let cursor = match (start, built.source.kind()) {
            (StartFrom::Keep, _) => None,
            (StartFrom::Oldest, "bridge") => Some((probe.oldest - 1).max(0)),
            _ => Some(probe.head),
        };
        if let Some(cursor) = cursor {
            object.insert("cursor".into(), json!(cursor));
            object.insert("epoch".into(), json!(probe.epoch));
            object.insert("highWater".into(), Value::Null);
            object.insert("pending".into(), json!({}));
        }
        state["lastFeedStatus"] = json!("ok");
        state["lastFeedError"] = Value::Null;
        store.save_state(&state)?;
        Ok(json!({
            "connected": true,
            "source": built.source.kind(),
            "head": probe.head,
            "oldest": probe.oldest,
            "startFrom": match start { StartFrom::Keep => "keep", StartFrom::Now => "now", StartFrom::Oldest => "oldest" },
            "cursor": state["cursor"],
        }))
    }

    async fn dry_run(&self, s: &Arc<Supervisor>, input: &Value) -> Result<Value> {
        let store = self.inner.store(s)?;
        let mut settings = s.plugin_settings(PLANE_PLUGIN_ID)?.values;
        if let Some(rules) = input.get("rules") {
            settings["rules"] = rules.clone();
        }
        let mut source_name = "input";
        let mut event = input.get("event").cloned().filter(|e| !e.is_null());
        if event.is_none() {
            if let Some(ident) = input["identifier"]
                .as_str()
                .filter(|i| !i.trim().is_empty())
            {
                let ident = ident.trim().to_uppercase();
                if ident.starts_with("SLACK:") {
                    // A Slack report, by its ref (only from recent events).
                    let wanted = ident.to_lowercase();
                    let found = store.recent().into_iter().rev().find(|e| {
                        e["ref"].as_str().map(str::to_lowercase).as_deref() == Some(wanted.as_str())
                    });
                    let Some(found) = found else {
                        bail!(
                            "no recent Slack report has the ref {}",
                            input["identifier"].as_str().unwrap_or("").trim()
                        );
                    };
                    event = Some(found);
                    source_name = "cache";
                }
            }
        }
        if event.is_none() {
            if let Some(ident) = input["identifier"]
                .as_str()
                .filter(|i| !i.trim().is_empty())
            {
                let ident = ident.trim().to_uppercase();
                event = store.recent().into_iter().rev().find(|e| {
                    e["workItem"]["identifier"]
                        .as_str()
                        .map(str::to_uppercase)
                        .as_deref()
                        == Some(ident.as_str())
                });
                source_name = "cache";
                if event.is_none() {
                    let source = self.inner.read_source(s, &settings).map_err(|_| {
                        anyhow::anyhow!(
                            "{ident} is not in the local cache and the plugin is not connected"
                        )
                    })?;
                    event = source
                        .latest(&ident)
                        .await
                        .map_err(|e| anyhow::anyhow!("could not fetch {ident}: {e}"))?;
                    ensure!(event.is_some(), "no event found for {ident}");
                    source_name = source.kind();
                }
            }
        }
        let Some(mut event) = event.filter(Value::is_object) else {
            bail!("input must be {{\"event\": {{...}}}}, {{\"identifier\": \"PROJ-12\"}} or {{\"identifier\": \"slack:T:C:ts\"}} (optionally with \"rules\": [...])");
        };
        if event["key"].as_str().is_none_or(str::is_empty) {
            use sha2::Digest;
            let digest = hex::encode(sha2::Sha256::digest(serde_json::to_vec(&event)?));
            event["key"] = json!(format!("test:{}", &digest[..32]));
        }
        let set = rules::parse_rules(&settings);
        let journal = store.journal();
        let salt = store.salt()?;
        let key = event["key"].as_str().unwrap().to_string();
        let results: Vec<Value> = set
            .rules
            .iter()
            .map(|rule| {
                let (matched, reason) = rules::explain(rule, &event);
                let mut item = json!({"rule": rule.name, "enabled": rule.enabled, "matched": matched, "reason": reason});
                if matched {
                    let dkey = poll::delivery_key(&rule.name, &key, &rule.thread);
                    let skip = if !rule.enabled {
                        Some("rule is disabled".to_string())
                    } else if let Some(r) = journal.get(&dkey) {
                        Some(format!("already {} for this event", r["t"].as_str().unwrap_or("handled")))
                    } else if rule.once
                        && journal.contains_key(&poll::once_key(&rule.name, &poll::work_item_id(&event), &rule.thread))
                    {
                        Some("once: this work item was already sent to this thread by this rule".into())
                    } else {
                        None
                    };
                    let (subject, text) = message::render(rule, &event, &salt, &dkey);
                    let (delivery, _) = poll::expected_delivery(&rule.mode);
                    item["wouldSend"] = json!(skip.is_none());
                    item["skipReason"] = json!(skip);
                    item["send"] = json!({"thread": rule.thread, "kind": rule.kind, "delivery": delivery,
                        "requestId": poll::request_id(&dkey), "subject": subject, "text": text});
                }
                item
            })
            .collect();
        Ok(json!({
            "source": source_name,
            "event": {"id": event["id"], "key": event["key"], "type": event["type"],
                "identifier": if event["type"] == rules::SLACK_REPORT { event["ref"].clone() } else { event["workItem"]["identifier"].clone() }},
            "invalidRules": set.invalid,
            "results": results,
            "sent": false,
        }))
    }

    async fn projects(&self, s: &Arc<Supervisor>, input: &Value) -> Result<Value> {
        let settings = s.plugin_settings(PLANE_PLUGIN_ID)?.values;
        let id = input["connectionId"]
            .as_str()
            .or(settings["connectionId"].as_str())
            .unwrap_or("");
        let workspace = input["workspace"]
            .as_str()
            .or(settings["workspace"].as_str())
            .unwrap_or("");
        let c = connection(s, id).context("choose a saved Plane API connection")?;
        ensure!(
            c.protocol == "plane_api",
            "choose a saved Plane API connection"
        );
        let api = api::PlaneApi::new(
            api::ApiConfig {
                base_url: c.base_url,
                workspace: workspace.into(),
                api_key: c.api_key,
                projects: vec![],
                poll_seconds: api::DEFAULT_POLL_SECONDS,
                requests_per_minute: 600,
                dir: data_dir(s),
                max_pages: api::MAX_ITEM_PAGES,
                index: None,
                reconcile_seconds: api::DEFAULT_RECONCILE_MINUTES * 60,
            },
            poll::system_clock(),
        )?;
        let projects = api
            .list_projects()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(json!({ "projects": projects }))
    }

    /// Import the external plugin's rules, cursor, `once` records and journal,
    /// then turn it off (docs/plane.md#migration). Everything is checked before
    /// anything changes; if a later step fails the external plugin is turned
    /// back on. A second import needs `{"force": true}`: it would replace rules
    /// edited since and move the cursor back.
    async fn import(&self, s: &Arc<Supervisor>, input: &Value) -> Result<Value> {
        let legacy_dir = super::external::data_dir(&s.config.database_url, LEGACY_PLUGIN_ID);
        let installed = s.plugin_module(LEGACY_PLUGIN_ID).is_ok();
        ensure!(
            installed || legacy_dir.is_dir(),
            "the Plane issue push plugin ({LEGACY_PLUGIN_ID}) is not installed and left no data"
        );
        let store = self.inner.store(s)?;
        if let Some(at) = store.state()?["importedFrom"]["at"].as_str() {
            ensure!(
                input["force"] == true,
                "already imported at {at}; importing again replaces the rules edited since and moves the position back. Run it with {{\"force\": true}} to do that anyway"
            );
        }
        let read = |name: &str| store::read_json(&legacy_dir.join(name)).ok().flatten();
        // Its effective settings: `configure` keys replace device settings.
        let mut legacy_settings =
            s.db.get_kv(&format!("plugin:{LEGACY_PLUGIN_ID}:settings"))?
                .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
                .map(|v| v["values"].clone())
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
        if let Some(Value::Object(local)) = read("settings.json") {
            for key in ["pollWaitSeconds", "maxAttempts", "rules"] {
                if let Some(v) = local.get(key) {
                    legacy_settings[key] = v.clone();
                }
            }
        }
        let mut imported_rules = Vec::new();
        let mut skipped = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        for (index, raw) in legacy_settings["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let (rule, errors) = rules::parse_rule(raw);
            match rule {
                Some(_) if imported_rules.len() >= rules::MAX_RULES => skipped.push(
                    json!({"index": index, "name": raw["name"], "errors": [format!("only the first {} rules are used", rules::MAX_RULES)]}),
                ),
                Some(rule) if names.insert(rule.name.to_lowercase()) => {
                    imported_rules.push(raw.clone())
                }
                Some(rule) => skipped.push(
                    json!({"index": index, "name": rule.name, "errors": ["duplicate rule name"]}),
                ),
                None => {
                    skipped.push(json!({"index": index, "name": raw["name"], "errors": errors}))
                }
            }
        }
        let feed = read("connection.json").and_then(|conn| {
            Some((
                source::validate_origin(conn["feedUrl"].as_str()?, false).ok()?,
                conn["token"].as_str()?.to_string(),
            ))
        });
        // The settings as they will be saved, checked now (with a stand-in id
        // for a connection not created yet).
        let current = s.plugin_settings(PLANE_PLUGIN_ID)?;
        let mut values = current.values.clone();
        for key in ["pollWaitSeconds", "maxAttempts"] {
            let v = &legacy_settings[key];
            let range = if key == "pollWaitSeconds" {
                0..=50
            } else {
                1..=20
            };
            if v.as_u64().is_some_and(|n| range.contains(&n)) {
                values[key] = v.clone();
            }
        }
        values["rules"] = json!(imported_rules);
        if feed.is_some() {
            values["source"] = json!("bridge");
            values["connectionId"] = json!(uuid::Uuid::nil().to_string());
        }
        validate_settings(&values)?;

        let was_enabled = installed && s.plugin_enabled(LEGACY_PLUGIN_ID, false);
        let set_legacy = |enabled: bool| async move {
            if s.set_plugin_enabled(LEGACY_PLUGIN_ID, enabled).is_ok() {
                if let Ok(module) = s.plugin_module(LEGACY_PLUGIN_ID) {
                    module.enabled_changed(s, enabled).await;
                }
            }
        };
        // Off first, so no new run starts; a run already polling may finish.
        if was_enabled {
            set_legacy(false).await;
        }
        for _ in 0..40 {
            if !s.external_action_running(LEGACY_PLUGIN_ID, "poll") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let result = self
            .import_apply(s, &store, &legacy_dir, feed, values, current.revision)
            .await;
        let (connection_id, journal_lines, cursor) = match result {
            Ok(done) => done,
            Err(error) => {
                if was_enabled {
                    set_legacy(true).await;
                }
                return Err(error);
            }
        };
        let mut state = store.state()?;
        poll::normalize(&mut state);
        state["importedFrom"] = json!({"pluginId": LEGACY_PLUGIN_ID, "at": pockymoe_protocol::now_rfc3339(),
            "rules": imported_rules.len(), "skipped": skipped.len(), "journalLines": journal_lines});
        store.save_state(&state)?;
        if was_enabled {
            s.set_plugin_enabled(PLANE_PLUGIN_ID, true)?;
        }
        Ok(json!({
            "imported": true,
            "rules": imported_rules.len(),
            "skippedRules": skipped,
            "connectionId": connection_id,
            "cursor": cursor,
            "journalLines": journal_lines,
            "legacyDisabled": was_enabled,
            "enabled": s.plugin_enabled(PLANE_PLUGIN_ID, false),
        }))
    }

    /// The changing half of `import`: the connection, the settings (with the
    /// revision read before, so an edit made meanwhile wins), then the files.
    async fn import_apply(
        &self,
        s: &Arc<Supervisor>,
        store: &Store,
        legacy_dir: &std::path::Path,
        feed: Option<(String, String)>,
        mut values: Value,
        revision: u64,
    ) -> Result<(Option<String>, usize, Value)> {
        // The credential becomes a saved connection; it never enters settings.
        let dir = crate::upstreams::directory(&s.config.database_url);
        let mut created = None;
        let connection_id = match &feed {
            None => None,
            Some((url, token)) => {
                let existing = crate::upstreams::connections::with_all(&dir)?
                    .into_iter()
                    .find(|c| {
                        c.protocol == "plane_feed"
                            && c.base_url.trim_end_matches('/') == url
                            && &c.api_key == token
                    });
                Some(match existing {
                    Some(c) => c.id,
                    None => {
                        let saved = crate::upstreams::connections::upsert(
                            &dir,
                            serde_json::from_value(json!({
                                "name": "Plane bridge feed", "protocol": "plane_feed",
                                "baseUrl": url, "apiKey": token, "authType": "bearer",
                            }))?,
                        )?;
                        let id = saved["id"].as_str().unwrap_or("").to_string();
                        created = Some(id.clone());
                        id
                    }
                })
            }
        };
        if let Some(id) = &connection_id {
            values["connectionId"] = json!(id);
        }
        let _guard = self.inner.pause().await;
        *self.inner.cache.lock().unwrap() = None;
        if let Err(error) =
            s.save_plugin_settings(PLANE_PLUGIN_ID, super::PluginSettings { revision, values })
        {
            if let Some(id) = created {
                let _ = crate::upstreams::connections::remove(&dir, &id);
            }
            return Err(error);
        }
        let read = |name: &str| store::read_json(&legacy_dir.join(name)).ok().flatten();
        let legacy_journal = store::read_lines(&legacy_dir.join("journal.jsonl"));
        let ours_empty = store.journal().is_empty();
        store.append_journal(&legacy_journal)?;
        // The same salt keeps a retried message byte-identical, so the
        // Supervisor's request-id de-duplication covers the hand-over.
        if ours_empty {
            if let Ok(salt) = std::fs::read(legacy_dir.join("salt")) {
                if salt.len() >= 16 {
                    store::atomic_write(&store.path("salt"), &salt)?;
                }
            }
        }
        if store.recent().is_empty() {
            store.remember(&store::read_lines(&legacy_dir.join("recent.jsonl")))?;
        }
        let mut state = store.state()?;
        poll::normalize(&mut state);
        if let Some(Value::Object(old)) = read("state.json") {
            for key in [
                "cursor",
                "epoch",
                "highWater",
                "head",
                "rules",
                "pending",
                "errors",
                "lastEventAt",
                "lastEventId",
                "lastPollAt",
            ] {
                if let Some(v) = old.get(key) {
                    state[key] = v.clone();
                }
            }
        }
        poll::normalize(&mut state);
        if let Some(id) = &connection_id {
            let c = connection(s, id)?;
            state["generation"] = json!(format!("{}:{}", c.id, c.revision));
            state["sourceKey"] = json!(format!(
                "bridge|{}",
                source::validate_origin(&c.base_url, false)?
            ));
        }
        let object = state.as_object_mut().unwrap();
        object.remove("authFailedFor");
        object.remove("start");
        store.save_state(&state)?;
        Ok((connection_id, legacy_journal.len(), state["cursor"].clone()))
    }
}

#[async_trait]
impl BuiltinPlugin for PlanePlugin {
    fn id(&self) -> &'static str {
        PLANE_PLUGIN_ID
    }
    fn enabled_by_default(&self) -> bool {
        false
    }
    fn scopes(&self) -> &'static [&'static str] {
        &["device"]
    }
    fn descriptor(&self, s: &Supervisor) -> PluginDto {
        PluginDto {
            id: PLANE_PLUGIN_ID.into(),
            name: "Plane".into(),
            version: s.config.app_version.clone(),
            description: "Sends Plane work items that match your rules to threads, as inbox mail or queued tasks.".into(),
            remote_codex: format!(">={}", s.config.app_version),
            capabilities: json!({"artifactTypes": [], "timelineRenderers": [], "threadPanels": []}),
            enabled: false,
            source: Some("builtin".into()),
            available: Some(true),
            default_enabled: None,
            unavailable_reason_code: None,
            unavailable_reason: None,
        }
    }
    fn default_settings(&self) -> Value {
        default_settings()
    }
    fn validate_settings(&self, values: &Value) -> Result<()> {
        validate_settings(values)
    }
    fn check_references(&self, s: &Supervisor, values: &Value) -> Result<()> {
        if let Some(id) = values["writeConnectionId"]
            .as_str()
            .filter(|id| !id.is_empty())
        {
            if let Ok(c) = connection(s, id) {
                ensure!(
                    c.protocol == "plane_api",
                    "writeConnectionId needs a plane_api connection, not {}",
                    c.protocol
                );
            }
        }
        let Some(id) = values["connectionId"].as_str().filter(|id| !id.is_empty()) else {
            return Ok(());
        };
        if let Ok(c) = connection(s, id) {
            let wanted = if values["source"] == "bridge" {
                "plane_feed"
            } else {
                "plane_api"
            };
            ensure!(
                c.protocol == wanted,
                "the {} source needs a {wanted} connection, not {}",
                values["source"].as_str().unwrap_or("api"),
                c.protocol
            );
        }
        Ok(())
    }
    fn device_actions(&self) -> &'static [&'static str] {
        &[
            "status", "connect", "test", "projects", "import", "query", "show", "create", "comment",
        ]
    }
    async fn device_action(
        &self,
        s: &Arc<Supervisor>,
        action: &str,
        input: Value,
    ) -> Result<Value> {
        match action {
            "status" => self.status(s),
            "connect" => self.connect(s, &input).await,
            "test" => self.dry_run(s, &input).await,
            "projects" => self.projects(s, &input).await,
            "import" => self.import(s, &input).await,
            "query" => self.query(s, &input),
            "show" => self.show(s, &input).await,
            "create" => self.create(s, &input).await,
            "comment" => self.comment(s, &input).await,
            _ => bail!("plugin action not found"),
        }
    }
    async fn enabled_changed(&self, s: &Arc<Supervisor>, enabled: bool) {
        if !enabled {
            if let Some(task) = self.inner.task.lock().unwrap().take() {
                task.abort();
            }
            self.inner.set_activity(json!({"state": "off"}));
        } else {
            // Turned on again: changes while it was off include deletions.
            let cached = self
                .inner
                .cache
                .lock()
                .unwrap()
                .as_ref()
                .map(|(_, s)| s.clone());
            if let Some(api) = cached.as_ref().and_then(|s| s.as_api()) {
                api.request_reconcile().await;
            }
            self.background(s);
        }
    }
    fn background(&self, s: &Arc<Supervisor>) {
        let enabled = s.plugin_enabled(PLANE_PLUGIN_ID, false);
        let mut task = self.inner.task.lock().unwrap();
        let running = task.as_ref().is_some_and(|t| !t.is_finished());
        if enabled && !running {
            let inner = self.inner.clone();
            *task = Some(tokio::spawn(inner.run(Arc::downgrade(s))));
        } else if !enabled && running {
            task.take().unwrap().abort();
        }
    }
}
