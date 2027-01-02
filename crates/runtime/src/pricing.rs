//! Local overrides and durable account pricing snapshots; usage stays on device.
use crate::Supervisor;
use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Utc};
use pockymoe_protocol::{ModelOptionDto, ReasoningEffortOptionDto};
use serde_json::{json, Value};

pub(crate) use pockymoe_protocol::pricing::match_model;

/// Force a fresh Relay catalog snapshot at least once a day even if a cached
/// version hash is present, so a device cannot stay stuck on a stale snapshot.
pub const RELAY_PRICING_REFRESH_INTERVAL: std::time::Duration =
    std::time::Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug)]
pub(crate) struct RelayPricingCatalogState {
    pub relay_catalog_missing: bool,
    pub source: &'static str,
    pub synced_at: Option<String>,
    pub stale: bool,
}

#[derive(Default)]
pub(crate) struct PricingCache {
    catalog: std::sync::Mutex<Option<Option<std::sync::Arc<Value>>>>,
    last_synced_at: std::sync::Mutex<Option<DateTime<Utc>>>,
    usage: std::sync::Mutex<ModelNames>,
}

fn parse_catalog_timestamp(catalog: &Value) -> Option<DateTime<Utc>> {
    catalog
        .get("receivedAt")
        .and_then(Value::as_str)
        .or_else(|| catalog.get("syncedAt").and_then(Value::as_str))
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
}

fn merge_bundled_and_relay_catalog(mut bundled: Value, synced: &Value) -> Value {
    for field in [
        "version",
        "syncedAt",
        "receivedAt",
        "source",
        "scope",
        "currency",
        "tiers",
    ] {
        if let Some(value) = synced.get(field) {
            bundled[field] = value.clone();
        }
    }
    for (id, rates) in synced["models"].as_object().into_iter().flatten() {
        let bundled_has_price = bundled["models"]
            .get(id)
            .is_some_and(|entry| entry["inputUsdPerMillion"].is_number());
        if rates["unpriced"] == true && bundled_has_price {
            // An older Relay snapshot may mark a newly bundled model unpriced;
            // keep this binary's bundled rates until Relay supplies real rates.
            continue;
        }
        let mut merged = rates.clone();
        if let Some(bundled_aliases) = bundled["models"][id]["aliases"].as_array() {
            let mut aliases = merged["aliases"].as_array().cloned().unwrap_or_default();
            for alias in bundled_aliases {
                if !aliases.contains(alias) {
                    aliases.push(alias.clone());
                }
            }
            merged["aliases"] = json!(aliases);
        }
        if merged.get("input").is_none() {
            if let Some(input) = bundled["models"][id].get("input") {
                merged["input"] = input.clone();
            }
        }
        bundled["models"][id] = merged;
    }
    bundled
}

#[derive(Default)]
struct ModelNames {
    initialized: bool,
    turns: std::collections::BTreeMap<String, (String, std::collections::BTreeSet<String>)>,
    #[cfg(test)]
    parsed: usize,
}

const CHANGED_TURNS: &str = "SELECT d.id,t.thread_id,t.model,t.pricing_model_key,t.token_usage_json
     FROM pricing_dirty_turns d LEFT JOIN thread_turns t ON t.id=d.id";
/// Looks each changed turn up by its id in both tables. Joining the
/// `all_turn_accounting` view here instead makes SQLite copy every turn, usage
/// included, into a temporary file: tens of megabytes written at every turn's
/// end, while the one database lock is held.
const CHANGED_TURNS_WITH_ARCHIVE: &str = "SELECT d.id,ifnull(t.thread_id,r.thread_id),
       CASE WHEN t.id IS NULL THEN r.model ELSE t.model END,
       CASE WHEN t.id IS NULL THEN r.pricing_model_key ELSE t.pricing_model_key END,
       CASE WHEN t.id IS NULL THEN r.token_usage_json ELSE t.token_usage_json END
     FROM pricing_dirty_turns d LEFT JOIN thread_turns t ON t.id=d.id
       LEFT JOIN rewound_turn_accounting r ON t.id IS NULL AND r.id=d.id";

impl ModelNames {
    fn observe(&mut self, c: &rusqlite::Connection, thread: Option<&str>) -> Result<Vec<String>> {
        if !self.initialized {
            // Temporary triggers cover every SQL writer (including imports and deletes)
            // without a migration or a second durable copy of usage data.
            c.execute_batch("CREATE TEMP TABLE pricing_dirty_turns(id TEXT PRIMARY KEY);
                CREATE TEMP TRIGGER pricing_turn_insert AFTER INSERT ON main.thread_turns BEGIN INSERT OR IGNORE INTO pricing_dirty_turns VALUES(new.id); END;
                CREATE TEMP TRIGGER pricing_turn_update AFTER UPDATE OF model,pricing_model_key,token_usage_json,thread_id ON main.thread_turns
                WHEN old.model IS NOT new.model OR old.pricing_model_key IS NOT new.pricing_model_key OR old.token_usage_json IS NOT new.token_usage_json OR old.thread_id IS NOT new.thread_id
                BEGIN INSERT OR IGNORE INTO pricing_dirty_turns VALUES(new.id); END;
                CREATE TEMP TRIGGER pricing_turn_delete AFTER DELETE ON main.thread_turns BEGIN INSERT OR IGNORE INTO pricing_dirty_turns VALUES(old.id); END;
                INSERT INTO pricing_dirty_turns SELECT id FROM thread_turns;")?;
            if c.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='all_turn_accounting')",
                [],
                |r| r.get::<_, bool>(0),
            )? {
                c.execute(
                    "INSERT OR IGNORE INTO pricing_dirty_turns SELECT id FROM all_turn_accounting",
                    [],
                )?;
            }
            self.initialized = true;
        }
        let archived: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='all_turn_accounting')",
            [],
            |r| r.get(0),
        )?;
        let mut stmt = c.prepare_cached(if archived {
            CHANGED_TURNS_WITH_ARCHIVE
        } else {
            CHANGED_TURNS
        })?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (id, owner, model, key, usage) = row?;
            let (Some(owner), Some(usage)) = (owner, usage) else {
                self.turns.remove(&id);
                continue;
            };
            let mut names = std::collections::BTreeSet::new();
            for name in [model, key].into_iter().flatten() {
                names.insert(crate::usage::model_name(&name));
            }
            #[cfg(test)]
            {
                self.parsed += 1;
            }
            if let Ok(usage) = serde_json::from_str::<Value>(&usage) {
                for request in usage["requests"].as_array().into_iter().flatten() {
                    if let Some(name) = request["model"].as_str() {
                        names.insert(crate::usage::model_name(name));
                    }
                }
            }
            names.retain(|n| {
                !n.is_empty()
                    && n.len() <= 160
                    && !n.chars().any(char::is_control)
                    && n != "<synthetic>"
            });
            self.turns.insert(id, (owner, names));
        }
        c.execute("DELETE FROM pricing_dirty_turns", [])?;
        Ok(self
            .turns
            .values()
            .filter(|(owner, _)| thread.is_none_or(|t| t == owner))
            .flat_map(|(_, names)| names.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .take(10000)
            .collect())
    }
}

fn enrich_model_options_with_catalog(models: &mut [ModelOptionDto], catalog: &Value) {
    for model in models {
        let raw = pockymoe_protocol::pricing::model_id(&model.model);
        let provider_prefix = if matches!(raw, std::borrow::Cow::Owned(_)) {
            model
                .display_name
                .split_once(" · ")
                .map(|(provider, _)| format!("{provider} · "))
        } else {
            None
        };
        if let Some(name) = pockymoe_protocol::pricing::model_display_name(catalog, &model.model) {
            model.display_name = format!("{}{name}", provider_prefix.unwrap_or_default());
        }
        // DSH validates against its native definition. Shared effort and input
        // hints must be projected there on apply, never offered only in the menu.
        if matches!(raw, std::borrow::Cow::Owned(_)) {
            continue;
        }
        let Some((key, _)) = pockymoe_protocol::pricing::resolve_model(catalog, &model.model)
        else {
            continue;
        };
        if model.input.is_empty() {
            if let Some(input) =
                pockymoe_protocol::pricing::model_input_modalities(catalog, &model.model)
            {
                model.input = input;
            }
        }
        let metadata = &catalog["models"][&key];
        // A harness or the upstream /models response is more precise than a
        // shared LiteLLM capability hint. Use the shared list only when the
        // active endpoint did not advertise per-model effort choices.
        if !model.supported_reasoning_efforts.is_empty() {
            continue;
        }
        let Some(efforts) = metadata["reasoningEfforts"].as_array() else {
            continue;
        };
        let efforts: Vec<_> = efforts
            .iter()
            .filter_map(|entry| {
                let value = entry["reasoningEffort"].as_str()?.trim();
                (!value.is_empty()).then(|| ReasoningEffortOptionDto {
                    reasoning_effort: value.to_owned(),
                    description: entry["description"]
                        .as_str()
                        .filter(|description| !description.is_empty())
                        .unwrap_or(value)
                        .to_owned(),
                })
            })
            .collect();
        if efforts.is_empty() {
            continue;
        }
        model.supported_reasoning_efforts = efforts;
        model.default_reasoning_effort = metadata["defaultReasoningEffort"]
            .as_str()
            .filter(|effort| {
                model
                    .supported_reasoning_efforts
                    .iter()
                    .any(|option| option.reasoning_effort == *effort)
            })
            .map(str::to_owned)
            .or_else(|| {
                model
                    .supported_reasoning_efforts
                    .iter()
                    .find(|option| option.reasoning_effort == "medium")
                    .or_else(|| model.supported_reasoning_efforts.first())
                    .map(|option| option.reasoning_effort.clone())
            });
    }
}

impl Supervisor {
    /// Add account-wide presentation hints to model choices. Context windows
    /// deliberately stay on the upstream/ACP path, where endpoint and config
    /// specific limits are available.
    pub fn enrich_model_options(&self, models: &mut [ModelOptionDto]) {
        enrich_model_options_with_catalog(models, &self.model_pricing());
    }

    pub fn model_pricing(&self) -> Value {
        let synced = self.cached_relay_model_pricing();
        let mut config = match synced.as_deref() {
            Some(relay) => merge_bundled_and_relay_catalog(crate::usage::pricing().clone(), relay),
            None => {
                let mut bundled = crate::usage::pricing().clone();
                pockymoe_protocol::pricing::apply_overrides(
                    &mut bundled,
                    &self.local_model_price_overrides(),
                );
                bundled
            }
        };
        // A harness may advertise opaque IDs and readable names. Remember both.
        let names: Value = self
            .db
            .get_kv("model_display_names")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({}));
        for (id, name) in names.as_object().into_iter().flatten() {
            if let Some(key) = pockymoe_protocol::pricing::resolve_model(&config, id)
                .filter(|(_, variant)| variant.is_none())
                .map(|(key, _)| key)
                .or_else(|| {
                    name.as_str()
                        .and_then(|n| pockymoe_protocol::pricing::resolve_model(&config, n))
                        .filter(|(_, variant)| variant.is_none())
                        .map(|(key, _)| key)
                })
            {
                let mut aliases = config["models"][&key]["aliases"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                for alias in [json!(id), name.clone()] {
                    if !aliases.contains(&alias) {
                        aliases.push(alias);
                    }
                }
                config["models"][&key]["aliases"] = json!(aliases);
            }
        }
        config
    }

    pub fn update_model_pricing(&self, input: &Value) -> Result<Value> {
        if self.config.mode == pockymoe_protocol::Mode::Relay {
            bail!("Manage reference prices in account settings");
        }
        let mut overrides = self.local_model_price_overrides();
        pockymoe_protocol::pricing::update_override(&self.model_pricing(), &mut overrides, input)
            .map_err(anyhow::Error::msg)?;
        self.db.set_kv("model_pricing", &overrides.to_string())?;
        Ok(self.model_pricing())
    }

    pub fn local_model_price_overrides(&self) -> Value {
        self.db
            .get_kv("model_pricing")
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({}))
    }

    // Bind cached prices to this Relay credential without persisting the secret.
    fn pricing_cache_key(&self) -> String {
        use sha2::{Digest, Sha256};
        format!(
            "relay_model_pricing:{:x}",
            Sha256::digest(
                format!(
                    "{}\n{}",
                    self.config.relay_server_url.as_deref().unwrap_or(""),
                    self.config.relay_agent_token.as_deref().unwrap_or("")
                )
                .as_bytes()
            )
        )
    }

    fn cached_relay_model_pricing(&self) -> Option<std::sync::Arc<Value>> {
        let mut cache = self.pricing_cache.catalog.lock().unwrap();
        let value = cache
            .get_or_insert_with(|| {
                (self.config.mode == pockymoe_protocol::Mode::Relay)
                    .then(|| {
                        self.db
                            .get_kv(&self.pricing_cache_key())
                            .ok()
                            .flatten()
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .map(std::sync::Arc::new)
                    })
                    .flatten()
            })
            .clone();
        if let Some(catalog) = value.as_deref() {
            let mut synced_at = self.pricing_cache.last_synced_at.lock().unwrap();
            if synced_at.is_none() {
                *synced_at = parse_catalog_timestamp(catalog);
            }
        }
        value
    }

    pub fn model_pricing_is_stale(&self) -> bool {
        self.model_pricing_is_stale_at(Utc::now())
    }

    pub fn model_pricing_is_stale_at(&self, now: DateTime<Utc>) -> bool {
        if self.config.mode != pockymoe_protocol::Mode::Relay {
            return false;
        }
        let Some(cached) = self.cached_relay_model_pricing() else {
            return true;
        };
        let last = self
            .pricing_cache
            .last_synced_at
            .lock()
            .unwrap()
            .or_else(|| parse_catalog_timestamp(&cached));
        match last {
            Some(at) => {
                (now - at) >= Duration::seconds(RELAY_PRICING_REFRESH_INTERVAL.as_secs() as i64)
            }
            None => true,
        }
    }

    pub(crate) fn relay_pricing_catalog_state(
        &self,
        now: DateTime<Utc>,
    ) -> RelayPricingCatalogState {
        let synced = self.cached_relay_model_pricing();
        let relay_mode = self.config.mode == pockymoe_protocol::Mode::Relay;
        let synced_at = synced.as_deref().and_then(|v| {
            v.get("syncedAt")
                .and_then(Value::as_str)
                .or_else(|| v.get("receivedAt").and_then(Value::as_str))
                .map(str::to_owned)
        });
        RelayPricingCatalogState {
            relay_catalog_missing: relay_mode && synced.is_none(),
            source: if synced.is_some() { "relay" } else { "bundled" },
            synced_at,
            stale: self.model_pricing_is_stale_at(now),
        }
    }

    /// Report model names from changed turns only; reconnects reuse parsed names.
    /// No token counts, prompts or credentials enter the synchronization frame.
    /// When the cached Relay catalog is missing or older than 24 h, `version` is
    /// omitted (`null`) so the Relay sends a fresh snapshot.
    pub fn model_pricing_sync(&self, observe: bool, thread: Option<&str>) -> Result<Value> {
        self.model_pricing_sync_with_force(observe, thread, self.model_pricing_is_stale())
    }

    pub fn model_pricing_sync_with_force(
        &self,
        observe: bool,
        thread: Option<&str>,
        force: bool,
    ) -> Result<Value> {
        let version = if force {
            None
        } else {
            self.cached_relay_model_pricing()
                .and_then(|v| v["version"].as_str().map(str::to_owned))
        };
        let mut frame = json!({"type":"pricing.sync", "version":version});
        if observe {
            let mut cache = self.pricing_cache.usage.lock().unwrap();
            let models = self.db.with(|c| cache.observe(c, thread))?;
            frame["models"] = json!(models);
        }
        Ok(frame)
    }

    pub fn accept_relay_model_pricing(&self, catalog: &Value) -> Result<bool> {
        anyhow::ensure!(
            catalog["models"].is_object() && catalog["version"].is_string(),
            "Invalid price snapshot"
        );
        self.cached_relay_model_pricing();
        let now = Utc::now();
        let was_stale = self.model_pricing_is_stale_at(now);
        let mut stamped = catalog.clone();
        if let Some(obj) = stamped.as_object_mut() {
            obj.insert(
                "receivedAt".into(),
                json!(now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            );
        }
        let mut cache = self.pricing_cache.catalog.lock().unwrap();
        let unchanged = cache
            .as_ref()
            .and_then(Option::as_ref)
            .is_some_and(|old| old["version"] == stamped["version"]);
        if unchanged {
            *self.pricing_cache.last_synced_at.lock().unwrap() = Some(now);
            if was_stale {
                // Persist refreshed verification timestamp so restarts do not re-force immediately.
                let _ = self
                    .db
                    .set_kv(&self.pricing_cache_key(), &stamped.to_string());
                *cache = Some(Some(std::sync::Arc::new(stamped)));
            }
            return Ok(false);
        }
        self.db
            .set_kv(&self.pricing_cache_key(), &stamped.to_string())?;
        *cache = Some(Some(std::sync::Arc::new(stamped)));
        *self.pricing_cache.last_synced_at.lock().unwrap() = Some(now);
        drop(cache);
        // Existing readers already refresh summaries on thread.updated. Pricing
        // changes are infrequent; no transcript or usage record is rewritten.
        let threads = self.db.with(|c| {
            let mut stmt = c.prepare(
                "SELECT DISTINCT thread_id FROM thread_turns WHERE token_usage_json IS NOT NULL",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        for thread in threads {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: thread,
                timestamp: pockymoe_protocol::now_rfc3339(),
                payload: json!({"reason":"model_pricing_updated"}),
            });
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_names_reparse_only_changed_turns_and_track_deletes() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch("CREATE TABLE thread_turns(id TEXT PRIMARY KEY,thread_id TEXT,model TEXT,pricing_model_key TEXT,token_usage_json TEXT);
            INSERT INTO thread_turns VALUES ('a','thread-a','model-a',NULL,'{\"requests\":[{\"model\":\"request-a\"}]}');").unwrap();
        let mut cache = ModelNames::default();
        assert_eq!(
            cache.observe(&c, None).unwrap(),
            vec!["model-a", "request-a"]
        );
        assert_eq!(cache.parsed, 1);
        for _ in 0..100 {
            cache.observe(&c, None).unwrap();
        }
        assert_eq!(cache.parsed, 1, "reconnect must not parse unchanged usage");
        c.execute(
            "INSERT INTO thread_turns VALUES ('b','thread-b','model-b',NULL,'{}')",
            [],
        )
        .unwrap();
        assert_eq!(
            cache.observe(&c, Some("thread-b")).unwrap(),
            vec!["model-b"]
        );
        assert_eq!(cache.parsed, 2, "turn end must only parse the new turn");
        c.execute(
            "UPDATE thread_turns SET token_usage_json=token_usage_json",
            [],
        )
        .unwrap();
        cache.observe(&c, None).unwrap();
        assert_eq!(cache.parsed, 2);
        c.execute("UPDATE thread_turns SET model='new-model' WHERE id='a'", [])
            .unwrap();
        assert_eq!(
            cache.observe(&c, Some("thread-a")).unwrap(),
            vec!["new-model", "request-a"]
        );
        assert_eq!(cache.parsed, 3);
        c.execute("DELETE FROM thread_turns WHERE id='a'", [])
            .unwrap();
        assert_eq!(cache.observe(&c, None).unwrap(), vec!["model-b"]);
        assert_eq!(cache.parsed, 3);
        c.execute("UPDATE thread_turns SET token_usage_json=NULL", [])
            .unwrap();
        assert!(cache.observe(&c, None).unwrap().is_empty());
    }

    #[test]
    fn changed_turns_are_looked_up_by_id_with_rewound_ones_included() {
        let c = rusqlite::Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE thread_turns(id TEXT PRIMARY KEY,thread_id TEXT,model TEXT,pricing_model_key TEXT,token_usage_json TEXT);
             CREATE TABLE rewound_turn_accounting AS SELECT * FROM thread_turns;
             CREATE UNIQUE INDEX rewound_accounting_id ON rewound_turn_accounting(id);
             CREATE VIEW all_turn_accounting AS SELECT * FROM thread_turns UNION ALL SELECT * FROM rewound_turn_accounting;
             INSERT INTO thread_turns VALUES('kept','t','live',NULL,'{}'),('gone','t','rewound','key','{}'),('lost','t','x',NULL,'{}');",
        )
        .unwrap();
        let mut cache = ModelNames::default();
        cache.observe(&c, None).unwrap();
        // A rewind moves the turn's accounting; a deletion keeps nothing.
        c.execute_batch(
            "INSERT INTO rewound_turn_accounting SELECT * FROM thread_turns WHERE id='gone';
             DELETE FROM thread_turns WHERE id IN ('gone','lost');",
        )
        .unwrap();
        assert_eq!(
            cache.observe(&c, Some("t")).unwrap(),
            vec!["key", "live", "rewound"]
        );
        assert_eq!(cache.parsed, 4, "only the moved turn is read again");

        let plan = c
            .prepare(&format!("EXPLAIN QUERY PLAN {CHANGED_TURNS_WITH_ARCHIVE}"))
            .unwrap()
            .query_map([], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        // The changed ids are the only table read whole; nothing is copied.
        assert!(
            plan.iter()
                .all(|step| step.starts_with("SCAN d") || step.starts_with("SEARCH ")),
            "{plan:?}"
        );
    }

    #[test]
    fn dsh_presentation_preserves_channel_and_wire_id_without_inventing_native_controls() {
        let wire = r#"["remote-codex-channel","gemini-4-argon-high"]"#;
        let mut models: Vec<ModelOptionDto> = serde_json::from_value(json!([{
            "id":wire, "model":wire, "displayName":"Gemini channel · gemini-4-argon-high",
            "description":"", "isDefault":true,"hidden":false,
            "supportedReasoningEfforts":[],"defaultReasoningEffort":null
        }]))
        .unwrap();
        let catalog = json!({"models":{"gemini-4-argon":{
            "displayName":"Gemini 4 Argon", "reasoningEfforts":[{"reasoningEffort":"high","description":"High"}]
        }}});
        enrich_model_options_with_catalog(&mut models, &catalog);
        assert_eq!(
            models[0].display_name,
            "Gemini channel · Gemini 4 Argon · high"
        );
        assert_eq!(models[0].model, wire);
        assert!(models[0].supported_reasoning_efforts.is_empty());
        models[0].display_name = "Gemini channel · My custom model".into();
        enrich_model_options_with_catalog(&mut models, &catalog);
        assert_eq!(
            models[0].display_name,
            "Gemini channel · Gemini 4 Argon · high"
        );
    }

    #[test]
    fn gateway_modifiers_use_short_labels_without_inheriting_capabilities() {
        let wire = r#"["remote-codex-channel","deepseek-v4.1-flash-abliterated"]"#;
        let mut models: Vec<ModelOptionDto> = serde_json::from_value(json!([{
            "id":wire, "model":wire, "displayName":"Channel · Long endpoint display name",
            "description":"", "isDefault":true,"hidden":false,"supportedReasoningEfforts":[]
        }]))
        .unwrap();
        let catalog = json!({"models":{"deepseek-v4.1-flash":{
            "displayName":"DeepSeek V4.1 Flash", "reasoningEfforts":[{"reasoningEffort":"high","description":"High"}]
        }}});
        enrich_model_options_with_catalog(&mut models, &catalog);
        assert_eq!(
            models[0].display_name,
            "Channel · DeepSeek V4.1 Flash · abliterated"
        );
        assert_eq!(models[0].model, wire);
        assert!(models[0].supported_reasoning_efforts.is_empty());
        // Both ACP tuples and plain gateway IDs preserve native capabilities.
        models[0].model = "deepseek-v4.1-flash-abliterated".into();
        enrich_model_options_with_catalog(&mut models, &catalog);
        assert_eq!(models[0].display_name, "DeepSeek V4.1 Flash · abliterated");
        assert!(models[0].supported_reasoning_efforts.is_empty());
    }

    #[test]
    fn relay_catalog_enriches_opaque_model_options() {
        let mut models = vec![ModelOptionDto {
            id: "claude-opus-5-5".into(),
            model: "claude-opus-5-5".into(),
            display_name: "claude-opus-5-5".into(),
            description: "upstream · claude".into(),
            is_default: true,
            hidden: false,
            supported_reasoning_efforts: vec![],
            default_reasoning_effort: None,
            input: vec![],
            context_window: None,
            auto_approval: None,
            selection_kind: Some("model".into()),
            acp_agent: None,
        }];
        let catalog = json!({"models": {"claude-opus-5-5": {
            "displayName": "Opus 5.5",
            "aliases": ["anthropic/claude-opus-5-5"],
            "reasoningEfforts": [
                {"reasoningEffort":"low", "description":"Low"},
                {"reasoningEffort":"medium", "description":"Medium"},
                {"reasoningEffort":"high", "description":"High"}
            ],
            "defaultReasoningEffort": "medium"
        }}});

        enrich_model_options_with_catalog(&mut models, &catalog);

        assert_eq!(models[0].display_name, "Opus 5.5");
        assert_eq!(
            models[0].default_reasoning_effort.as_deref(),
            Some("medium")
        );
        assert_eq!(
            models[0]
                .supported_reasoning_efforts
                .iter()
                .map(|option| option.reasoning_effort.as_str())
                .collect::<Vec<_>>(),
            ["low", "medium", "high"]
        );
    }

    #[test]
    fn shared_labels_win_while_upstream_capabilities_remain_authoritative() {
        let mut models = vec![ModelOptionDto {
            id: "claude-opus-5-5".into(),
            model: "claude-opus-5-5".into(),
            display_name: "Proxy Opus".into(),
            description: "upstream · claude".into(),
            is_default: true,
            hidden: false,
            supported_reasoning_efforts: vec![ReasoningEffortOptionDto {
                reasoning_effort: "high".into(),
                description: "Endpoint high".into(),
            }],
            default_reasoning_effort: Some("high".into()),
            input: vec![],
            context_window: None,
            auto_approval: None,
            selection_kind: Some("model".into()),
            acp_agent: None,
        }];
        let catalog = json!({"models": {"claude-opus-5-5": {
            "displayName": "Opus 5.5",
            "reasoningEfforts": [
                {"reasoningEffort":"low", "description":"Low"},
                {"reasoningEffort":"medium", "description":"Medium"}
            ],
            "defaultReasoningEffort": "medium"
        }}});

        enrich_model_options_with_catalog(&mut models, &catalog);

        assert_eq!(models[0].display_name, "Opus 5.5");
        assert_eq!(models[0].default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(
            models[0].supported_reasoning_efforts[0].reasoning_effort,
            "high"
        );
    }

    #[test]
    fn catalog_enriches_input_modalities_for_non_dsh_models_while_leaving_dsh_authoritative() {
        let mut models = vec![
            ModelOptionDto {
                id: "deepseek-v4-1-flash-1017".into(),
                model: "deepseek-v4-1-flash-1017".into(),
                display_name: "deepseek-v4-1-flash-1017".into(),
                description: "upstream".into(),
                is_default: true,
                hidden: false,
                supported_reasoning_efforts: vec![],
                default_reasoning_effort: None,
                input: vec![],
                context_window: None,
                auto_approval: None,
                selection_kind: Some("model".into()),
                acp_agent: None,
            },
            ModelOptionDto {
                id: r#"["remote-codex-1","deepseek-v4-1-flash-1017"]"#.into(),
                model: r#"["remote-codex-1","deepseek-v4-1-flash-1017"]"#.into(),
                display_name: "DeepSeek V4.1 Flash 1017".into(),
                description: String::new(),
                is_default: false,
                hidden: false,
                supported_reasoning_efforts: vec![],
                default_reasoning_effort: None,
                // DSH bridge already resolved its actual runtime modality as text-only.
                input: vec!["text".into()],
                context_window: None,
                auto_approval: None,
                selection_kind: None,
                acp_agent: Some("deepseek".into()),
            },
        ];
        let catalog = json!({"models": {
            "deepseek-v4-1-flash-1017": {
                "displayName": "DeepSeek V4.1 Flash 1017",
                "input": ["text", "image"]
            }
        }});
        enrich_model_options_with_catalog(&mut models, &catalog);
        assert_eq!(models[0].input, ["text", "image"]);
        assert_eq!(models[1].input, ["text"]);
    }
}
