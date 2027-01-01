use super::{connections::Connection, discovery::ReasoningCapabilities, *};
use anyhow::ensure;
use pockymoe_protocol::ReasoningEffortOptionDto;
use sha2::{Digest, Sha256};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelPolicy {
    pub model_ids: Vec<String>,
    pub default_model: String,
    #[serde(default)]
    pub overrides: BTreeMap<String, ModelOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_model: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepts_images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

pub struct Group {
    pub base_url: String,
    pub members: Vec<Connection>,
}

fn agreed<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|value| value == first).then_some(first)
}

pub(super) fn dsh_defaults(connection: &Connection) -> BTreeMap<String, ModelOverride> {
    let policies = &connection.model_policies;
    let supports_efforts = matches!(
        connection.protocol_for("deepseek"),
        Some("openai_chat" | "openai_responses")
    );
    let mut result = BTreeMap::new();
    for id in policies
        .values()
        .flat_map(|policy| policy.overrides.keys())
        .collect::<BTreeSet<_>>()
    {
        let own = policies
            .get("deepseek")
            .and_then(|policy| policy.overrides.get(id));
        let edits = policies
            .values()
            .filter_map(|policy| policy.overrides.get(id));
        let mut shared = ModelOverride::default();
        if own.and_then(|edit| edit.accepts_images).is_none()
            && !connection.model_inputs.contains_key(id)
        {
            shared.accepts_images = agreed(edits.clone().filter_map(|edit| edit.accepts_images));
        }
        if supports_efforts && own.and_then(|edit| edit.efforts.as_ref()).is_none() {
            shared.efforts = agreed(edits.filter_map(|edit| edit.efforts.as_ref())).map(|levels| {
                levels
                    .iter()
                    .filter(|level| !matches!(level.as_str(), "ultra" | "persistent"))
                    .cloned()
                    .collect()
            });
        }
        if shared.accepts_images.is_some() || shared.efforts.is_some() {
            result.insert(id.clone(), shared);
        }
    }
    result
}

impl ModelPolicy {
    pub fn validate(&self, harness: &str) -> Result<()> {
        ensure!(
            matches!(harness, "codex" | "claude" | "gemini" | "grok" | "deepseek"),
            "Unknown model policy harness"
        );
        let ids: BTreeSet<_> = self.model_ids.iter().collect();
        ensure!(
            ids.len() == self.model_ids.len()
                && ids.len() <= 200
                && ids.contains(&self.default_model),
            "Select up to 200 distinct models including the default"
        );
        for id in &ids {
            ensure!(
                !id.is_empty()
                    && id.len() <= 200
                    && !id.chars().any(|ch| ch.is_control() || ch.is_whitespace())
                    && !id.starts_with("pmroute-")
                    && !id.starts_with("pmthread-"),
                "Invalid model identifier"
            );
        }
        if let Some(id) = &self.subagent_model {
            ensure!(
                matches!(harness, "codex" | "claude") && ids.contains(id),
                "Select an available subagent model"
            );
        }
        if let Some(id) = &self.review_model {
            ensure!(
                harness == "codex" && ids.contains(id),
                "Select an available review model"
            );
        }
        for (id, edit) in &self.overrides {
            ensure!(ids.contains(id), "Overrides require a selected model");
            if let Some(size) = edit.context_window {
                ensure!(
                    matches!(harness, "codex" | "deepseek" | "grok")
                        && (1024..=100_000_000).contains(&size),
                    "Invalid model context window"
                );
            }
            if let Some(name) = &edit.display_name {
                ensure!(
                    !name.trim().is_empty()
                        && name.len() <= 200
                        && !name.chars().any(char::is_control),
                    "Invalid model display name"
                );
            }
            if let Some(levels) = &edit.efforts {
                ensure!(
                    levels.len() <= 9
                        && (harness == "codex"
                            || !levels.iter().any(|level| level == "persistent"))
                        && levels.iter().collect::<BTreeSet<_>>().len() == levels.len()
                        && levels
                            .iter()
                            .all(|level| normalize_effort(level).as_ref() == Some(level)),
                    "Invalid reasoning efforts"
                );
            }
            if let Some(default) = &edit.default_effort {
                ensure!(
                    edit.efforts
                        .as_ref()
                        .is_some_and(|levels| levels.contains(default)),
                    "Default reasoning effort must be selected"
                );
            }
        }
        Ok(())
    }

    pub(super) fn resolve(&self, connection: &Connection, pricing: &Value) -> Vec<DiscoveredModel> {
        let mut models: Vec<_> = self
            .model_ids
            .iter()
            .map(|id| {
                let mut model = connection
                    .catalog
                    .as_ref()
                    .and_then(|catalog| catalog.model(id))
                    .cloned()
                    .unwrap_or_default();
                model.id = id.clone();
                model.aliases.clear();
                if model.name.is_empty() {
                    model.name = id.clone()
                }
                model
            })
            .collect();
        discovery::enrich_models(&mut models, &self.default_model, pricing);
        connections::apply_model_inputs(&mut models, &connection.model_inputs);
        models.retain(|model| self.model_ids.contains(&model.id));
        for model in &mut models {
            let Some(edit) = self.overrides.get(&model.id) else {
                continue;
            };
            if let Some(name) = &edit.display_name {
                model.name = name.clone()
            }
            model.context_window = edit.context_window.or(model.context_window);
            edit.apply_capabilities(model);
        }
        models
    }
}

impl ModelOverride {
    pub(super) fn apply_capabilities(&self, model: &mut DiscoveredModel) {
        if let Some(images) = self.accepts_images {
            model.input.retain(|value| value != "image");
            if !model.input.iter().any(|value| value == "text") {
                model.input.push("text".into());
            }
            if images {
                model.input.push("image".into());
            }
        }
        if let Some(levels) = &self.efforts {
            model.reasoning = Some(ReasoningCapabilities {
                default: self
                    .default_effort
                    .clone()
                    .or_else(|| levels.first().cloned()),
                efforts: levels
                    .iter()
                    .map(|level| ReasoningEffortOptionDto {
                        reasoning_effort: level.clone(),
                        description: level.clone(),
                    })
                    .collect(),
            });
        }
    }
}

pub fn routed_id(connection: &str, model: &str) -> String {
    format!("pmroute-{connection}-{model}")
}

pub fn wire_id(id: &str) -> &str {
    route(id).map(|(_, model)| model).unwrap_or(id)
}

pub fn route(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("pmroute-")?;
    let source = rest.get(..36)?;
    uuid::Uuid::parse_str(source).ok()?;
    Some((source, rest.get(36..)?.strip_prefix('-')?))
}

pub(super) fn remove_managed_settings(harness: &str, config: &mut Value, previous: &Value) {
    let fields: &[(&str, &str)] = match harness {
        "codex" => &[
            ("", "model_catalog_json"),
            ("", "review_model"),
            ("/agents", "default_subagent_model"),
        ],
        "claude" => &[("/env", "CLAUDE_CODE_SUBAGENT_MODEL")],
        _ => &[],
    };
    for (parent, key) in fields {
        if let Some(object) = config.pointer_mut(parent).and_then(Value::as_object_mut) {
            if object.get(*key) == previous.pointer(parent).and_then(|value| value.get(*key)) {
                object.remove(*key);
            }
        }
    }
}

pub fn decode_body(data: &[u8], limit: usize) -> Result<Vec<u8>> {
    Ok(zstd::bulk::decompress(data, limit)?)
}

pub fn request_price(pricing: &Value, id: &str, total: &Value, tier: Option<&str>) -> Option<f64> {
    crate::usage::estimate_price_with_catalog(
        &json!({"total":total}),
        Some(id),
        tier,
        pricing,
        None,
    )?["totalUsd"]
        .as_f64()
}

pub(super) fn clear_global_windows(config: &mut Value) {
    if let Some(map) = config.as_object_mut() {
        map.remove("model_context_window");
        map.remove("model_auto_compact_token_limit");
    }
}

fn codex_catalog(models: &mut [DiscoveredModel], bundled: &Value) -> Result<Value> {
    let entries = bundled["models"]
        .as_array()
        .context("Codex returned an invalid model catalog")?;
    let template = entries
        .iter()
        .find(|row| row["visibility"] == "list")
        .context("No Codex model template available")?;
    let mut result = Vec::new();
    for (priority, model) in models.iter_mut().enumerate() {
        let known = entries.iter().find(|row| row["slug"] == wire_id(&model.id));
        let mut entry = known.unwrap_or(template).clone();
        entry["slug"] = json!(model.id);
        entry["display_name"] = json!(model.name);
        entry["description"] = json!(model.name);
        entry["visibility"] = json!("list");
        entry["supported_in_api"] = json!(true);
        entry["priority"] = json!(priority);
        entry["upgrade"] = Value::Null;
        if known.is_none() {
            entry["apply_patch_tool_type"] = Value::Null;
            entry["model_messages"] = Value::Null;
            entry["base_instructions"] =
                json!("You are a coding assistant. Use the available tools to help the user.");
        }
        if let Some(window) = model
            .context_window
            .or_else(|| known.is_none().then_some(128000))
        {
            entry["context_window"] = json!(window);
            entry["max_context_window"] = json!(window);
            entry["auto_compact_token_limit"] = Value::Null;
        }
        model.context_window = entry["context_window"].as_i64();
        if !model.input.is_empty() {
            entry["input_modalities"] = json!(model
                .input
                .iter()
                .filter(|value| matches!(value.as_str(), "text" | "image"))
                .collect::<Vec<_>>());
        }
        if let Some(reasoning) = &model.reasoning {
            let mut efforts: Vec<_> = reasoning.efforts.iter()
                .filter(|level| normalize_effort(&level.reasoning_effort).is_some())
                .map(|level| json!({"effort": level.reasoning_effort, "description": level.description}))
                .collect();
            if efforts.is_empty() {
                efforts.push(json!({"effort":"none","description":"None"}));
            }
            entry["default_reasoning_level"] = efforts
                .iter()
                .find(|level| level["effort"].as_str() == reasoning.default.as_deref())
                .unwrap_or(&efforts[0])["effort"]
                .clone();
            entry["supported_reasoning_levels"] = json!(efforts);
        }
        result.push(entry);
    }
    Ok(json!({"models":result}))
}

fn catalog_file(root: &Path, content: &[u8]) -> PathBuf {
    root.join(format!(
        "pockymoe-models-{}.json",
        hex::encode(Sha256::digest(content))
    ))
}

/// Whether Pockymoe generated this Codex model catalog.
pub(super) fn is_catalog_file(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("pockymoe-models-"))
}

/// A generated catalog without one source's models, as a new file: the running
/// harness may still read the old one.
pub(super) fn catalog_without_source(
    root: &Path,
    content: &str,
    source: &str,
) -> Result<(PathBuf, String)> {
    let mut catalog: Value =
        serde_json::from_str(content).map_err(|_| anyhow!("The Codex model catalog is invalid"))?;
    catalog["models"]
        .as_array_mut()
        .context("The Codex model catalog is invalid")?
        .retain(|row| !is_from_source(row["slug"].as_str().unwrap_or(""), source));
    let content = serde_json::to_string(&catalog)?;
    Ok((
        std::path::absolute(catalog_file(root, content.as_bytes()))?,
        content,
    ))
}

pub(super) fn is_from_source(model: &str, source: &str) -> bool {
    route(model).is_some_and(|(id, _)| id == source)
}

fn write_codex_catalog(profile: &mut Profile, root: &Path, rules: &ModelPolicy) -> Result<()> {
    let binary = which::which_in(
        "codex",
        Some(crate::acp::child_path()),
        std::env::current_dir()?,
    )?;
    let bytes = model_meta::run(&binary, &["debug", "models", "--bundled"])
        .map_err(|reason| anyhow!("Unable to load the bundled Codex catalog: {reason}"))?;
    let content = serde_json::to_vec(&codex_catalog(
        &mut profile.models,
        &serde_json::from_slice(&bytes)?,
    )?)?;
    let path = catalog_file(root, &content);
    private_write(&path, &content)?;
    let cfg = &mut profile.settings_config;
    clear_global_windows(cfg);
    cfg["model_catalog_json"] = json!(std::path::absolute(path)?);
    if let Some(id) = &rules.subagent_model {
        cfg["agents"]["default_subagent_model"] = json!(id);
    }
    if let Some(id) = &rules.review_model {
        cfg["review_model"] = json!(id);
    }
    Ok(())
}

pub(super) fn project(
    profile: &mut Profile,
    primary: &Connection,
    root: &Path,
    pricing: &Value,
    group: Option<Group>,
) -> Result<BTreeMap<String, String>> {
    let mut sources = BTreeMap::new();
    let harness = profile.harness.as_str();
    let Some(rules) = primary.model_policies.get(harness) else {
        ensure!(
            group.is_none(),
            "Choose models on the primary connection first"
        );
        if harness == "codex"
            && profile.settings_config["model_catalog_json"]
                .as_str()
                .is_some_and(is_catalog_file)
        {
            profile
                .settings_config
                .as_object_mut()
                .unwrap()
                .remove("model_catalog_json");
        }
        return Ok(sources);
    };
    rules.validate(harness)?;
    ensure!(
        rules.model_ids.contains(&profile.model),
        "Default model is outside the selection"
    );
    profile.curated = true;
    let mut settings = rules.clone();
    profile.models = rules.resolve(primary, pricing);
    profile.context_window = profile
        .models
        .iter()
        .find(|model| model.id == profile.model)
        .and_then(|model| model.context_window)
        .unwrap_or_else(context_window);
    if let Some(group) = group {
        ensure!(
            matches!(harness, "codex" | "claude") && (1..=16).contains(&group.members.len()),
            "Unsupported model group"
        );
        sources.insert(primary.id.clone(), primary.revision.clone());
        for model in &mut profile.models {
            model.name = format!("{} · {}", primary.name, model.name);
            model.id = routed_id(&primary.id, &model.id);
            ensure!(model.id.len() <= 200, "Model group exceeds the ID limit");
        }
        profile.model = routed_id(&primary.id, &profile.model);
        settings.subagent_model = rules
            .subagent_model
            .as_ref()
            .map(|id| routed_id(&primary.id, id));
        settings.review_model = rules
            .review_model
            .as_ref()
            .map(|id| routed_id(&primary.id, id));
        for member in group.members {
            member.validate_application(harness)?;
            ensure!(
                sources
                    .insert(member.id.clone(), member.revision.clone())
                    .is_none(),
                "Duplicate model source"
            );
            let selection = member
                .model_policies
                .get(harness)
                .context("Select models on each connection before grouping")?;
            selection.validate(harness)?;
            for mut model in selection.resolve(&member, pricing) {
                model.name = format!("{} · {}", member.name, model.name);
                model.id = routed_id(&member.id, &model.id);
                ensure!(
                    model.id.len() <= 200 && profile.models.len() < 200,
                    "Model group exceeds the model or ID limit"
                );
                profile.models.push(model);
            }
        }
        profile.base_url = group.base_url;
        profile.auth_type = "api_key".into();
        profile.api_key = format!(
            "pmg_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        profile.settings_config = json!({});
    }
    if harness == "claude" {
        if let Some(id) = &settings.subagent_model {
            profile.settings_config["env"]["CLAUDE_CODE_SUBAGENT_MODEL"] = json!(id);
        }
    } else if harness == "codex" {
        write_codex_catalog(profile, root, &settings)?;
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection() -> ModelPolicy {
        serde_json::from_value(json!({"modelIds":["m1","m2"],"defaultModel":"m2","overrides":{"m1":{"contextWindow":1000000,"displayName":"Long","acceptsImages":true,"efforts":["medium","high"]}}})).unwrap()
    }

    #[test]
    fn validates_membership_and_harness_capabilities() {
        let mut policy = selection();
        policy.validate("codex").unwrap();
        assert!(policy.validate("claude").is_err());
        policy.subagent_model = Some("missing".into());
        assert!(policy.validate("codex").is_err());
        policy.subagent_model = None;
        policy.model_ids.push("m2".into());
        assert!(policy.validate("codex").is_err());
        policy.model_ids.pop();
        policy.overrides.get_mut("m1").unwrap().context_window = Some(0);
        assert!(policy.validate("codex").is_err());
        policy.overrides.clear();
        policy.default_model = "missing".into();
        assert!(policy.validate("codex").is_err());
    }

    #[test]
    fn persistent_reaches_only_the_selected_codex_model() {
        let mut policy = selection();
        let edit = policy.overrides.get_mut("m1").unwrap();
        edit.efforts = Some(
            "none minimal low medium high xhigh max ultra persistent"
                .split_whitespace()
                .map(str::to_string)
                .collect(),
        );
        edit.default_effort = Some("persistent".into());
        policy.validate("codex").unwrap();
        assert!(policy.validate("deepseek").is_err());
        let source: Connection = serde_json::from_value(json!({"name":"Example","protocol":"openai_responses","baseUrl":"https://example.invalid"})).unwrap();
        let mut models = policy.resolve(&source, &json!({}));
        let bundled = json!({"models":[{"slug":"m1","visibility":"list"}]});
        let catalog = codex_catalog(&mut models, &bundled).unwrap();
        let selected = &catalog["models"][0];
        assert_eq!(selected["default_reasoning_level"], "persistent");
        assert_eq!(
            selected["supported_reasoning_levels"][8]["effort"],
            "persistent"
        );
        assert!(catalog["models"][1]["supported_reasoning_levels"].is_null());
    }

    #[test]
    fn default_effort_must_belong_to_explicit_levels_and_reaches_codex() {
        let mut policy = selection();
        policy.overrides.get_mut("m1").unwrap().default_effort = Some("high".into());
        policy.validate("codex").unwrap();
        assert_eq!(
            serde_json::to_value(&policy).unwrap()["overrides"]["m1"]["defaultEffort"],
            "high"
        );
        let source: Connection = serde_json::from_value(json!({"name":"Example","protocol":"openai_responses","baseUrl":"https://example.invalid"})).unwrap();
        let mut models = policy.resolve(&source, &json!({}));
        let bundled = json!({"models":[{"slug":"m1","visibility":"list"}]});
        let catalog = codex_catalog(&mut models, &bundled).unwrap();
        assert_eq!(catalog["models"][0]["default_reasoning_level"], "high");
        for efforts in [None, Some(vec![]), Some(vec!["medium".into()])] {
            policy.overrides.get_mut("m1").unwrap().efforts = efforts;
            assert!(policy.validate("codex").is_err());
        }
    }

    #[test]
    fn resolves_only_selected_models_and_preserves_reported_facts() {
        let source:Connection=serde_json::from_value(json!({"name":"Example","protocol":"openai_responses","baseUrl":"https://example.invalid","modelInputs":{"not-selected":["text"],"m1":["text"]},"catalog":{"checkedAt":"today","models":[{"id":"m1","name":"reported","contextWindow":272000}]}})).unwrap();
        let mut resolved = selection().resolve(&source, &json!({}));
        assert_eq!(resolved.len(), 2);
        assert_eq!(resolved[0].input, ["text", "image"]);
        assert_eq!(
            source.catalog.unwrap().models[0].context_window,
            Some(272000)
        );
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        resolved[0].id = routed_id(&first, "m1");
        assert_eq!(route(&resolved[0].id), Some((first.as_str(), "m1")));
        assert_ne!(resolved[0].id, routed_id(&second, "m1"));
        let bundled = json!({"models":[{"slug":"m1","visibility":"list","context_window":272000,"auto_compact_token_limit":250000}]});
        let result = codex_catalog(&mut resolved, &bundled).unwrap();
        let entry = &result["models"][0];
        assert_eq!(entry["context_window"], 1000000);
        assert_eq!(entry["max_context_window"], 1000000);
        assert!(entry["auto_compact_token_limit"].is_null());
        assert_eq!(entry["default_reasoning_level"], "medium");
        assert_eq!(entry["display_name"], "Long");
        assert_eq!(result["models"][1]["slug"], "m2");
    }
}
