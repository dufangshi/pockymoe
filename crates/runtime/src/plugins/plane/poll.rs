//! One poll cycle: read the event log from the cursor, deliver what matches,
//! journal each accepted delivery before the cursor moves past it. A port of
//! `Poller` in `actions.py`, without its process run budget: the built-in plugin
//! runs cycles back to back in a background task (docs/plane.md#delivery).
use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::message;
use super::rules::{self, Rule};
use super::source::{ErrorKind, EventSource, SourceError};
use super::store::{add_error, now_iso, Store};

pub const DEFAULT_WAIT: u64 = 45;
pub const DEFAULT_MAX_ATTEMPTS: u64 = 5;
pub const PAGE_LIMIT: usize = 50;
pub const BACKOFF_BASE: f64 = 15.0;
pub const BACKOFF_MAX: f64 = 600.0;
/// Kept from the external plugin so a send retried across the migration keeps
/// its Supervisor request id.
pub const REQUEST_PREFIX: &str = "plane-issues-";
pub const REQUEST_ID_REUSED: &str = "clientRequestId was used with different input";

pub fn delivery_key(rule: &str, event_key: &str, thread: &str) -> String {
    hex::encode(Sha256::digest(format!(
        "deliver\0{rule}\0{event_key}\0{thread}"
    )))
}
pub fn once_key(rule: &str, work_item: &str, thread: &str) -> String {
    hex::encode(Sha256::digest(format!(
        "once\0{rule}\0{work_item}\0{thread}"
    )))
}
pub fn request_id(dkey: &str) -> String {
    format!("{REQUEST_PREFIX}{}", &dkey[..40])
}
/// What `once` remembers an event by: its work item, or for a `slack.report`
/// (which has none) the report's stable key, one per Slack message.
pub fn work_item_id(event: &Value) -> String {
    if event["type"].as_str() == Some(rules::SLACK_REPORT) {
        return format!("key:{}", event["key"].as_str().unwrap_or(""));
    }
    let wi = &event["workItem"];
    match (wi.get("id"), wi.get("identifier")) {
        (Some(Value::String(id)), _) if !id.is_empty() => id.clone(),
        (_, Some(Value::String(ident))) if !ident.is_empty() => ident.clone(),
        (Some(v), _) if !v.is_null() && v.as_str() != Some("") => v.to_string(),
        _ => String::new(),
    }
}
/// `(delivery, accepted receipt value)` for a rule's mode.
pub fn expected_delivery(mode: &str) -> (&'static str, &'static str) {
    if mode == "task" {
        ("queue", "queued")
    } else {
        ("inbox", "inbox")
    }
}

pub struct Delivery {
    pub thread: String,
    pub mode: String,
    pub kind: String,
    pub subject: String,
    pub text: String,
    pub request_id: String,
}

#[derive(Debug)]
pub enum DeliverError {
    /// The Supervisor already holds a message with this request id.
    AlreadyAccepted(String),
    Failed(String),
}

#[async_trait]
pub trait Deliver: Send + Sync {
    /// The receipt of an accepted message.
    async fn send(&self, delivery: &Delivery) -> Result<Value, DeliverError>;
}

pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0)
    })
}

pub fn settings_number(
    settings: &Value,
    key: &str,
    default: u64,
    lo: u64,
    hi: u64,
    warnings: &mut Vec<String>,
) -> u64 {
    match settings.get(key) {
        None => default,
        Some(v) => match v.as_u64() {
            Some(n) if (lo..=hi).contains(&n) && !v.is_boolean() => n,
            _ => {
                warnings.push(format!(
                    "settings.{key} must be an integer {lo}..{hi}; using {default}"
                ));
                default
            }
        },
    }
}

fn rule_stats<'a>(state: &'a mut Value, name: &str) -> &'a mut Value {
    if !state["rules"].is_object() {
        state["rules"] = json!({});
    }
    let stats = state["rules"]
        .as_object_mut()
        .unwrap()
        .entry(name.to_string())
        .or_insert_with(|| json!({}));
    // A corrupt or hand-edited (imported) entry must not crash every cycle.
    if !stats.is_object() {
        *stats = json!({});
    }
    for k in [
        "matched",
        "delivered",
        "failedAttempts",
        "gaveUp",
        "onceSkipped",
    ] {
        if !stats[k].is_u64() {
            stats[k] = json!(0);
        }
    }
    stats
}

fn bump(stats: &mut Value, key: &str) {
    stats[key] = json!(stats[key].as_u64().unwrap_or(0) + 1);
}

/// Give every container field of the saved state its expected shape, so an
/// imported or corrupt `state.json` degrades to empty values instead of a panic.
pub fn normalize(state: &mut Value) {
    if !state.is_object() {
        *state = super::store::default_state();
    }
    for key in ["rules", "pending"] {
        if !state[key].is_object() {
            state[key] = json!({});
        }
    }
    if !state["errors"].is_array() {
        state["errors"] = json!([]);
    }
    if let Some(pending) = state["pending"].as_object_mut() {
        pending.retain(|_, v| v.is_object());
    }
    for key in ["cursor", "highWater"] {
        if !state[key].is_null() && !state[key].is_i64() {
            state[key] = Value::Null;
        }
    }
}

/// Identity of what the cursor belongs to: a different source restarts at
/// "now", the same source with a new credential keeps its place.
pub struct Generation {
    /// Changes with the connection's revision; a refused token waits for it.
    pub id: String,
    /// `kind|url|workspace`.
    pub source: String,
}

pub struct Poller<'a> {
    pub store: &'a Store,
    pub source: &'a dyn EventSource,
    pub sender: &'a dyn Deliver,
    pub clock: Clock,
    pub generation: Generation,
    pub wait: u64,
    pub max_attempts: u64,
    pub rules: Vec<Rule>,
    pub invalid: Vec<Value>,
    pub warnings: Vec<String>,
    pub out: Value,
    /// The work-item index, updated from bridge events that carry the item.
    pub index: Option<&'a super::index::Index>,
    state: Value,
    journal: HashMap<String, Value>,
    salt: Vec<u8>,
}

pub enum Outcome {
    Ok(Value),
    /// The credential was refused earlier; nothing was requested.
    NeedsReauth,
    Failed(SourceError),
}

impl<'a> Poller<'a> {
    pub fn new(
        store: &'a Store,
        source: &'a dyn EventSource,
        sender: &'a dyn Deliver,
        settings: &Value,
        generation: Generation,
        clock: Clock,
    ) -> Self {
        let mut warnings = Vec::new();
        let wait = settings_number(
            settings,
            "pollWaitSeconds",
            DEFAULT_WAIT,
            0,
            50,
            &mut warnings,
        );
        let max_attempts = settings_number(
            settings,
            "maxAttempts",
            DEFAULT_MAX_ATTEMPTS,
            1,
            20,
            &mut warnings,
        );
        let set = rules::parse_rules(settings);
        Self {
            store,
            source,
            sender,
            clock,
            generation,
            wait,
            max_attempts,
            rules: set.rules.into_iter().filter(|r| r.enabled).collect(),
            invalid: set.invalid,
            warnings,
            out: json!({"fetched":0,"new":0,"delivered":0,"failed":0,"gaveUp":0}),
            index: None,
            state: json!({}),
            journal: HashMap::new(),
            salt: Vec::new(),
        }
    }

    /// Keep `index` current from bridge events (the API source fills it itself).
    pub fn with_index(mut self, index: Option<&'a super::index::Index>) -> Self {
        self.index = index;
        self
    }

    fn now(&self) -> f64 {
        (self.clock)()
    }

    pub async fn run(mut self) -> anyhow::Result<Outcome> {
        let store = self.store;
        let mut state = store.state()?;
        let now = self.now();
        state["lastPollAt"] = json!(now_iso(now));
        state["invalidRules"] = json!(self.invalid.len());
        if state["authFailedFor"].as_str() == Some(self.generation.id.as_str()) {
            // Stop hammering the source with a credential it refused; a new
            // connection revision or Connect clears this.
            return Ok(Outcome::NeedsReauth);
        }
        normalize(&mut state);
        if state["generation"].as_str() != Some(self.generation.id.as_str()) {
            if state["sourceKey"].as_str() != Some(self.generation.source.as_str()) {
                for k in ["cursor", "epoch", "highWater"] {
                    state[k] = Value::Null;
                }
                state["pending"] = json!({});
            }
            state["generation"] = json!(self.generation.id);
            state["sourceKey"] = json!(self.generation.source);
            state.as_object_mut().unwrap().remove("authFailedFor");
        }
        self.state = state;
        self.journal = store.journal();
        self.salt = store.salt()?;
        let result = self.cycle().await;
        let outcome = match result {
            Ok(()) => {
                self.state["lastFeedStatus"] = json!("ok");
                self.state["lastFeedError"] = Value::Null;
                self.state["lastPollOk"] = self.state["lastPollAt"].clone();
                None
            }
            Err(e) => {
                self.state["lastFeedError"] = json!(e.message);
                if e.kind == ErrorKind::Unauthorized {
                    self.state["lastFeedStatus"] = json!("needs_reauth");
                    self.state["authFailedFor"] = json!(self.generation.id);
                } else {
                    self.state["lastFeedStatus"] = json!("transient");
                }
                let now = self.now();
                add_error(&mut self.state, now, "feed", &e.message);
                Some(e)
            }
        };
        self.finish()?;
        Ok(match outcome {
            Some(e) => Outcome::Failed(e),
            None => {
                let invalid: Vec<Value> = self
                    .invalid
                    .iter()
                    .map(|i| match i["name"].as_str() {
                        Some(n) => json!(n),
                        None => json!(format!("#{}", i["index"])),
                    })
                    .collect();
                self.out["ok"] = json!(true);
                self.out["cursor"] = self.state["cursor"].clone();
                self.out["pending"] =
                    json!(self.state["pending"].as_object().map_or(0, |p| p.len()));
                self.out["invalidRules"] = json!(invalid);
                if !self.warnings.is_empty() {
                    self.out["warnings"] = json!(self.warnings);
                }
                Outcome::Ok(self.out)
            }
        })
    }

    fn finish(&mut self) -> anyhow::Result<()> {
        let live: Vec<&str> = self.rules.iter().map(|r| r.name.as_str()).collect();
        if let Some(pending) = self.state["pending"].as_object_mut() {
            pending.retain(|_, v| v["rule"].as_str().is_some_and(|r| live.contains(&r)));
        }
        self.store.save_state(&self.state)?;
        let now = self.now();
        if let Err(e) = self
            .store
            .compact_journal(self.state["cursor"].as_i64(), now)
        {
            add_error(
                &mut self.state,
                now,
                "journal",
                &format!("compaction failed: {e}"),
            );
        }
        Ok(())
    }

    fn reset_to_oldest(&mut self, body: &Value, why: &str) -> Result<(), SourceError> {
        let oldest = body["oldest"]
            .as_i64()
            .ok_or_else(|| SourceError::invalid(format!("{why} without an integer oldest")))?;
        self.state["cursor"] = json!((oldest - 1).max(0));
        if !body["epoch"].is_null() {
            self.state["epoch"] = body["epoch"].clone();
        }
        let now = self.now();
        add_error(
            &mut self.state,
            now,
            "feed",
            &format!("{why}; continuing from event {oldest} (events in between may be missing)"),
        );
        Ok(())
    }

    /// Seconds until the earliest waiting retry, if any.
    fn retry_in(&self) -> Option<u64> {
        let now = self.now();
        self.state["pending"]
            .as_object()?
            .values()
            .filter_map(|p| p["nextAttemptAt"].as_f64())
            .map(|at| (at - now).max(0.0).ceil() as u64)
            .min()
    }

    async fn cycle(&mut self) -> Result<(), SourceError> {
        if let Some(start) = self.state["start"].as_str().map(str::to_string) {
            let probe = self.source.probe().await?;
            self.state["cursor"] = json!(if start == "oldest" && self.source.kind() == "bridge" {
                (probe.oldest - 1).max(0)
            } else {
                probe.head
            });
            self.state["epoch"] = json!(probe.epoch);
            self.state["pending"] = json!({});
            self.state["highWater"] = Value::Null;
            self.state.as_object_mut().unwrap().remove("start");
        }
        if !self.state["cursor"].is_i64() {
            let head = self.source.probe().await?;
            self.state["cursor"] = json!(head.head);
            self.state["epoch"] = json!(head.epoch);
        }
        let mut commit = self.state["cursor"].as_i64().unwrap();
        let mut read = commit;
        let mut high = self.state["highWater"].as_i64().unwrap_or(commit);
        let mut news = false;
        let mut more = false;
        let mut resets = 0;
        loop {
            // Long-poll only when nothing known is waiting behind the cursor and
            // this cycle has not handled new events yet.
            let behind = read < high;
            if news && !behind && !more {
                break;
            }
            let mut wait = if behind || more { 0 } else { self.wait };
            if let Some(retry) = self.retry_in() {
                wait = wait.min(retry);
            }
            let page = match self.source.fetch(read, wait, PAGE_LIMIT).await {
                Ok(page) => page,
                Err(e)
                    if matches!(e.kind, ErrorKind::CursorExpired | ErrorKind::CursorAhead)
                        && resets < 1 =>
                {
                    resets += 1;
                    self.reset_to_oldest(&e.body, &e.message)?;
                    commit = self.state["cursor"].as_i64().unwrap();
                    read = commit;
                    high = commit;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let saved_epoch = self.state["epoch"].as_str().map(str::to_string);
            if let (Some(saved), Some(epoch)) = (&saved_epoch, &page.epoch) {
                if saved != epoch {
                    if resets >= 1 {
                        return Err(SourceError::invalid("feed epoch keeps changing"));
                    }
                    resets += 1;
                    let body = json!({"oldest": page.oldest, "epoch": page.epoch});
                    self.reset_to_oldest(&body, "feed epoch changed (bridge log recreated)")?;
                    commit = self.state["cursor"].as_i64().unwrap();
                    read = commit;
                    high = commit;
                    continue;
                }
            }
            if saved_epoch.is_none() {
                self.state["epoch"] = json!(page.epoch);
            }
            self.state["head"] = json!(page.head);
            let events = page.events;
            more = page.more && !events.is_empty();
            self.out["fetched"] =
                json!(self.out["fetched"].as_u64().unwrap() + events.len() as u64);
            let fresh: Vec<Value> = events
                .iter()
                .filter(|e| e["id"].as_i64().unwrap() > high)
                .cloned()
                .collect();
            if let Some(last) = fresh.last() {
                news = true;
                self.out["new"] = json!(self.out["new"].as_u64().unwrap() + fresh.len() as u64);
                let _ = self.store.remember(&fresh);
                if let Some(index) = self.index.filter(|_| self.source.kind() == "bridge") {
                    for ev in &fresh {
                        let _ = index.apply_event(ev);
                    }
                }
                self.state["lastEventId"] = last["id"].clone();
                if let Some(at) = last["occurredAt"].as_str() {
                    self.state["lastEventAt"] = json!(at.chars().take(40).collect::<String>());
                }
            }
            let mut all_done = commit == read;
            for ev in &events {
                let id = ev["id"].as_i64().unwrap();
                let done = self.process(ev, id > high).await;
                if done && all_done {
                    commit = id;
                } else {
                    all_done = false;
                }
            }
            if let Some(last) = events.last() {
                high = high.max(last["id"].as_i64().unwrap());
            }
            read = page.cursor;
            if all_done {
                commit = read;
            }
            self.state["cursor"] = json!(commit);
            self.state["highWater"] = json!(high);
            self.store
                .save_state(&self.state)
                .map_err(|e| SourceError::invalid(format!("saving state failed: {e}")))?;
            if events.is_empty() {
                break; // the long-poll expired, or nothing is left behind the cursor
            }
        }
        Ok(())
    }

    fn journal_records(&mut self, records: Vec<Value>) {
        if let Err(e) = self.store.append_journal(&records) {
            // Without the journal the no-resend guarantee rests on request ids.
            let now = self.now();
            add_error(
                &mut self.state,
                now,
                "journal",
                &format!("write failed: {e}"),
            );
        }
        for r in records {
            if let Some(k) = r["k"].as_str() {
                self.journal.insert(k.to_string(), r.clone());
            }
        }
    }

    /// Deliver `ev` to every matching rule. True when nothing is left to retry.
    async fn process(&mut self, ev: &Value, is_new: bool) -> bool {
        let mut complete = true;
        let now = self.now();
        let event_key = ev["key"].as_str().unwrap_or("").to_string();
        let event_id = ev["id"].clone();
        for index in 0..self.rules.len() {
            let rule = &self.rules[index];
            if !rules::matches(rule, ev) {
                continue;
            }
            let (name, thread, mode, kind, once) = (
                rule.name.clone(),
                rule.thread.clone(),
                rule.mode.clone(),
                rule.kind.clone(),
                rule.once,
            );
            if is_new {
                let stats = rule_stats(&mut self.state, &name);
                bump(stats, "matched");
                stats["lastMatchAt"] = json!(now_iso(now));
            }
            let dkey = delivery_key(&name, &event_key, &thread);
            if self.journal.contains_key(&dkey) {
                continue;
            }
            let okey = once.then(|| once_key(&name, &work_item_id(ev), &thread));
            if let Some(okey) = &okey {
                if self.journal.contains_key(okey) {
                    if is_new {
                        bump(rule_stats(&mut self.state, &name), "onceSkipped");
                    }
                    continue;
                }
                let waiting = self.state["pending"].as_object().is_some_and(|p| {
                    p.iter()
                        .any(|(k, v)| k != &dkey && v["once"].as_str() == Some(okey))
                });
                if waiting {
                    complete = false; // an earlier event for this item is still being retried
                    continue;
                }
            }
            let entry = self.state["pending"][&dkey].clone();
            if entry["nextAttemptAt"].as_f64().is_some_and(|at| at > now) {
                complete = false;
                continue;
            }
            let (subject, text) = message::render(&self.rules[index], ev, &self.salt, &dkey);
            let delivery = Delivery {
                thread: thread.clone(),
                mode,
                kind,
                subject,
                text,
                request_id: request_id(&dkey),
            };
            let note = match self.sender.send(&delivery).await {
                Ok(receipt) => json!({
                    "messageId": receipt["messageId"].as_str().unwrap_or("").chars().take(80).collect::<String>(),
                    "delivery": receipt["delivery"],
                }),
                Err(DeliverError::AlreadyAccepted(_)) => {
                    json!({"note": "Supervisor already had this request id"})
                }
                Err(DeliverError::Failed(error)) => {
                    let error: String = error.chars().take(300).collect();
                    let attempts = entry["attempts"].as_u64().unwrap_or(0) + 1;
                    let stats = rule_stats(&mut self.state, &name);
                    bump(stats, "failedAttempts");
                    stats["lastError"] = json!(error);
                    self.out["failed"] = json!(self.out["failed"].as_u64().unwrap() + 1);
                    if attempts >= self.max_attempts {
                        self.journal_records(vec![
                            json!({"k": dkey, "t": "gave_up", "rule": name, "eventId": event_id,
                            "eventKey": event_key, "ts": now, "error": error}),
                        ]);
                        if let Some(p) = self.state["pending"].as_object_mut() {
                            p.remove(&dkey);
                        }
                        bump(rule_stats(&mut self.state, &name), "gaveUp");
                        self.out["gaveUp"] = json!(self.out["gaveUp"].as_u64().unwrap() + 1);
                        add_error(
                            &mut self.state,
                            now,
                            &format!("rule {name}"),
                            &format!(
                                "gave up on event {event_id} after {attempts} attempts: {error}"
                            ),
                        );
                    } else {
                        let delay =
                            (BACKOFF_BASE * 2f64.powi(attempts as i32 - 1)).min(BACKOFF_MAX);
                        if !self.state["pending"].is_object() {
                            self.state["pending"] = json!({});
                        }
                        self.state["pending"][&dkey] = json!({"rule": name, "eventId": event_id, "eventKey": event_key,
                            "attempts": attempts, "nextAttemptAt": now + delay, "lastError": error, "once": okey});
                        add_error(
                            &mut self.state,
                            now,
                            &format!("rule {name}"),
                            &format!("event {event_id} attempt {attempts}: {error}"),
                        );
                        complete = false;
                    }
                    continue;
                }
            };
            // The thread, so `create --slack-ref` can tell whose lineage got the report.
            let mut record = json!({"k": dkey, "t": "delivered", "rule": name, "eventId": event_id,
                "eventKey": event_key, "thread": thread, "ts": now});
            for (k, v) in note.as_object().unwrap() {
                record[k] = v.clone();
            }
            let mut records = vec![record];
            if let Some(okey) = okey {
                records.push(json!({"k": okey, "t": "once", "rule": name, "ts": now}));
            }
            self.journal_records(records);
            if let Some(p) = self.state["pending"].as_object_mut() {
                p.remove(&dkey);
            }
            let stats = rule_stats(&mut self.state, &name);
            bump(stats, "delivered");
            stats["lastDeliveredAt"] = json!(now_iso(now));
            stats.as_object_mut().unwrap().remove("lastError");
            self.out["delivered"] = json!(self.out["delivered"].as_u64().unwrap() + 1);
        }
        complete
    }
}
