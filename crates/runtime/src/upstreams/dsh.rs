//! DSH upstream projection. Only the active DSH profile's provider/default-model
//! overrides and a dedicated credential reference are changed.
use super::*;
use serde_yaml::Value as Yaml;
const KEY_REF: &str = "REMOTE_CODEX_DSH_API_KEY"; // Legacy managed reference remains importable.
pub(super) const DEFAULT_PROFILE: &str = "web";
pub(super) fn provider_id(p: &Profile) -> String {
    // Each consumer profile belongs to one connection and keeps its identity
    // across model switches. Leave the old shared slot intact for session resume.
    format!("remote-codex-{}", p.id)
}
pub(crate) fn selected_provider(p: &Profile) -> String {
    if p.api_type == "anthropic" {
        "deepseek-official".to_owned()
    } else {
        provider_id(p)
    }
}
fn credential_ref(p: &Profile) -> String {
    format!(
        "REMOTE_CODEX_DSH_{}",
        p.id.replace('-', "_").to_ascii_uppercase()
    )
}
fn profile_name(p: &Profile) -> Result<&str> {
    let name = p
        .settings_config
        .get("profile")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_PROFILE);
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        bail!("Invalid DSH profile name");
    }
    Ok(name)
}
/// Prefer `profiles/web/cordis.patch.yml` (the active Pockymoe profile), falling
/// back to a pre-P1 `profiles/acp/cordis.patch.yml` when `web` has not been written yet.
pub(super) fn live_patch_path(root: &Path) -> PathBuf {
    let web = root.join("profiles/web/cordis.patch.yml");
    if web.is_file() {
        return web;
    }
    let acp = root.join("profiles/acp/cordis.patch.yml");
    if acp.is_file() {
        return acp;
    }
    web
}
pub fn paths(p: &Profile, root: &Path) -> Result<Vec<PathBuf>> {
    let name = profile_name(p)?;
    let mut out = vec![
        root.join(".credentials.yaml"),
        root.join("profiles").join(name).join("cordis.patch.yml"),
    ];
    // Pre-P1 saved profiles store `"profile": "acp"`; mirror edits into `web`
    // so applying a saved upstream updates the live `--profile web` runtime.
    if name == "acp" {
        out.push(root.join("profiles/web/cordis.patch.yml"));
    }
    Ok(out)
}
fn yaml_doc(path: &Path, default: &str) -> Result<Yaml> {
    serde_yaml::from_str(&read(path)?.unwrap_or(default.into()))
        .map_err(|_| anyhow!("Existing DSH YAML is invalid; repair it before switching upstreams"))
}
/// The model list for an entry: the selected model first, then the models
/// written before. DSH threads keep their `["provider","model"]` value, so a
/// switched model must stay configured or those threads can no longer resume.
fn models_with(rows: &[Yaml], id: &str, path: &[&str], model: Value) -> Result<Value> {
    let selected = model["id"].clone();
    let mut models = vec![model];
    for entry in previous_models(rows, id, path)? {
        if entry["id"] != selected {
            models.push(entry);
        }
    }
    Ok(Value::Array(models))
}

/// Model entries an earlier switch wrote for this entry.
fn previous_models(rows: &[Yaml], id: &str, path: &[&str]) -> Result<Vec<Value>> {
    let existing = rows
        .iter()
        .rev()
        .find(|row| row.get("id").and_then(Yaml::as_str) == Some(id) && row.get("insert").is_none())
        .and_then(|row| {
            path.iter()
                .try_fold(row.get("config")?, |value, key| value.get(*key))
        })
        .and_then(Yaml::as_sequence);
    let mut models = Vec::new();
    for entry in existing.into_iter().flatten() {
        let entry: Value = serde_json::to_value(entry)?;
        if entry["id"].is_string() {
            models.push(entry);
        }
    }
    Ok(models)
}

/// DSH's reasoning levels; Codex-only levels (`ultra`) have no DSH equivalent.
const DSH_EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// DSH's reasoning levels as pi-ai routes declare them, keyed by DSH level
/// with the upstream's own spelling as the wire value. DSH calls "no
/// reasoning" `off`; Codex-only levels (`ultra`) have no DSH equivalent.
fn dsh_efforts<'a>(efforts: impl Iterator<Item = &'a str>) -> serde_json::Map<String, Value> {
    efforts
        .filter_map(|effort| match effort {
            "none" | "off" => Some(("off", effort)),
            effort if DSH_EFFORTS.contains(&effort) => Some((effort, effort)),
            _ => None,
        })
        .map(|(level, wire)| (level.to_string(), json!(wire)))
        .collect()
}

fn declared_efforts<'a>(levels: impl Iterator<Item = &'a str>) -> Value {
    let efforts = dsh_efforts(levels);
    if efforts.keys().any(|level| level != "off") {
        Value::Object(efforts)
    } else {
        Value::Bool(false)
    }
}

fn model_efforts(model: &DiscoveredModel) -> Option<Value> {
    let levels = &model.reasoning.as_ref()?.efforts;
    Some(declared_efforts(
        levels.iter().map(|level| level.reasoning_effort.as_str()),
    ))
}

pub(super) fn legacy_effort_patch(
    root: &Path,
    profile: &Profile,
    connection: &connections::Connection,
) -> Option<Value> {
    let mut defaults = policy::dsh_defaults(connection);
    if let Some(own) = connection.model_policies.get("deepseek") {
        for (id, edit) in &own.overrides {
            if edit.efforts.is_some() {
                defaults.insert(id.clone(), edit.clone());
            }
        }
    }
    if !defaults.values().any(|edit| edit.efforts.is_some()) {
        return None;
    }
    let raw = std::fs::read_to_string(root.join("profiles/web/cordis.patch.yml")).ok()?;
    if raw.contains("!!js") || raw.contains("__jsExpr") || root.join("cordis.patch.yml").exists() {
        return None;
    }
    let rows = serde_yaml::from_str::<Vec<Value>>(&raw).ok()?;
    let mut entries = rows
        .into_iter()
        .filter(|row| row["id"] == "llm-pi-ai" && row.get("insert").is_none());
    let mut config = entries.next()?.get_mut("config")?.take();
    if entries.next().is_some() {
        return None;
    }
    let route = config.get_mut("providers")?.get_mut(provider_id(profile))?;
    let api = match profile.api_type.as_str() {
        "responses" => "openai-responses",
        "chat_completions" => "openai-completions",
        _ => return None,
    };
    if route["baseURL"] != profile.base_url
        || route["apiKeyEnv"] != credential_ref(profile)
        || route["api"] != api
    {
        return None;
    }
    let mut changed = false;
    for model in route.get_mut("models")?.as_array_mut()? {
        let id = model["id"].as_str()?;
        let Some(levels) = defaults.get(id).and_then(|edit| edit.efforts.as_ref()) else {
            continue;
        };
        let saved = profile.models.iter().find(|entry| entry.id == id);
        if id != profile.model && saved.is_none() {
            continue;
        }
        let desired = declared_efforts(levels.iter().map(String::as_str));
        if let Some(current) = model.get("reasoningEfforts") {
            if current == &desired || saved.and_then(model_efforts).as_ref() != Some(current) {
                continue;
            }
        }
        model["reasoningEfforts"] = desired;
        changed = true;
    }
    changed.then(|| json!({"id":"llm-pi-ai", "config":config}))
}

/// At most this many models are declared on the route; the selected and
/// earlier ones always are.
const MAX_MODELS: usize = 200;

/// DSH's `llm-pi-ai` (`input`) and `llm-deepseek` (`inputModalities`) schemas
/// accept only `text` and `image`; strip audio/pdf so config validation succeeds.
fn dsh_input_modalities(raw: &[String]) -> Vec<String> {
    let mut has_text = false;
    let mut has_image = false;
    for kind in raw {
        if kind.eq_ignore_ascii_case("text") {
            has_text = true;
        } else if kind.eq_ignore_ascii_case("image") {
            has_image = true;
        }
    }
    if has_image {
        vec!["text".into(), "image".into()]
    } else if has_text {
        vec!["text".into()]
    } else {
        Vec::new()
    }
}

/// One OpenAI-compatible model as DSH's pi-ai provider declares it. Each fact
/// comes from what the upstream declared, then Codex's catalog, then what an
/// earlier write had. The output cap is left to the route (see `changes`):
/// a declared maximum would become every request's `max_tokens`.
fn compatible_model(
    id: &str,
    configured_window: Option<i64>,
    declared: Option<&DiscoveredModel>,
    meta: Option<&super::model_meta::ModelMeta>,
    previous: Option<&Value>,
) -> Value {
    let window = configured_window
        .or_else(|| declared.and_then(|m| m.context_window))
        .or_else(|| meta.and_then(|meta| meta.context_window))
        .or_else(|| previous.and_then(|entry| entry["contextWindow"].as_i64()));
    let name = declared
        .map(|m| m.name.trim())
        .filter(|name| !name.is_empty())
        .unwrap_or(id);
    let mut model = json!({"id": id, "name": name});
    if let Some(window) = window {
        model["contextWindow"] = json!(window);
    }
    let previous = previous.filter(|_| declared.is_none());
    if let Some(efforts) = declared.and_then(model_efforts) {
        model["reasoningEfforts"] = efforts;
    }
    if model.get("reasoningEfforts").is_none() {
        let efforts = meta
            .map(|meta| dsh_efforts(meta.efforts.iter().map(String::as_str)))
            .unwrap_or_default();
        if !efforts.is_empty() {
            model["reasoningEfforts"] = Value::Object(efforts);
        } else if let Some(previous) = previous
            .map(|entry| &entry["reasoningEfforts"])
            .filter(|v| !v.is_null())
        {
            model["reasoningEfforts"] = previous.clone();
        }
    }
    let input = declared
        .map(|m| dsh_input_modalities(&m.input))
        .filter(|input| !input.is_empty())
        .or_else(|| {
            meta.map(|meta| dsh_input_modalities(&meta.input))
                .filter(|input| !input.is_empty())
        });
    match input {
        Some(input) => model["input"] = json!(input),
        None => {
            if let Some(input) = previous
                .map(|entry| &entry["input"])
                .filter(|v| v.is_array())
            {
                let filtered = dsh_input_modalities(
                    &input
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                );
                if !filtered.is_empty() {
                    model["input"] = json!(filtered);
                }
            }
        }
    }
    model
}

/// Gateways also fail mid-stream with errors DSH does not classify (for
/// example `upstream_http2_stream_error`). Retry those with backoff before
/// the turn fails, as DSH already does for its known transient codes.
fn retry_policy() -> Value {
    json!({
        "mode": "normal",
        "maxRetries": 6,
        "retryableCodes": ["EMPTY_RESPONSE", "RATE_LIMIT", "SERVER", "TIMEOUT", "TRANSPORT", "PI_AI_ERROR"],
        "backoff": {"initialDelayMs": 1000, "maxDelayMs": 20000, "jitterRatio": 0.2},
    })
}

fn set_entry(rows: &mut Vec<Yaml>, id: &str, config: Value) -> Result<()> {
    let row = rows.iter_mut().rev().find(|row| {
        row.get("id").and_then(Yaml::as_str) == Some(id) && row.get("insert").is_none()
    });
    if let Some(row) = row {
        let map = row
            .as_mapping_mut()
            .ok_or_else(|| anyhow!("Invalid DSH patch entry"))?;
        let key = Yaml::String("config".into());
        let current = map.entry(key).or_insert(Yaml::Mapping(Default::default()));
        let current = current
            .as_mapping_mut()
            .ok_or_else(|| anyhow!("Invalid DSH provider configuration"))?;
        let incoming: Yaml = serde_yaml::to_value(config)?;
        for (key, value) in incoming.as_mapping().unwrap() {
            // Preserve other providers in the same pi-ai entry.
            if key.as_str() == Some("providers") {
                let providers = current
                    .entry(key.clone())
                    .or_insert(Yaml::Mapping(Default::default()));
                let providers = providers
                    .as_mapping_mut()
                    .ok_or_else(|| anyhow!("Invalid DSH provider map"))?;
                for (key, value) in value.as_mapping().unwrap() {
                    providers.insert(key.clone(), value.clone());
                }
            } else {
                current.insert(key.clone(), value.clone());
            }
        }
    } else {
        rows.push(serde_yaml::to_value(json!({"id":id,"config":config}))?);
    }
    Ok(())
}
pub fn changes(p: &Profile, root: &Path) -> Result<Vec<(PathBuf, String)>> {
    changes_with_profiles(p, &[], root)
}

/// Reconstruct missing isolated routes from saved profiles when applying a
/// connection. Never copy the legacy union: its models may belong to several
/// endpoints. All edits share the activation backup/conflict/rollback boundary.
pub(super) fn changes_with_profiles(
    p: &Profile,
    profiles: &[Profile],
    root: &Path,
) -> Result<Vec<(PathBuf, String)>> {
    let paths = paths(p, root)?;
    let mut credentials = yaml_doc(&paths[0], "version: 1\nrefs: {}\n")?;
    let mut out = Vec::new();
    for patch_path in &paths[1..] {
        let mut patch = yaml_doc(patch_path, "[]\n")?;
        let rows = patch
            .as_sequence_mut()
            .ok_or_else(|| anyhow!("DSH profile patch must be a YAML sequence"))?;
        for previous in profiles {
            if previous.id == p.id
                || previous.harness != "deepseek"
                || previous.api_type == "anthropic"
                || previous.api_key.is_empty()
                || profile_name(previous)? != profile_name(p)?
            {
                continue;
            }
            let provider = provider_id(previous);
            let exists = rows.iter().any(|row| {
                row["id"].as_str() == Some("llm-pi-ai")
                    && row
                        .get("config")
                        .and_then(|c| c.get("providers"))
                        .and_then(|p| p.get(provider.as_str()))
                        .is_some()
            });
            if !exists {
                project(previous, &mut credentials, rows)?;
            }
        }
        project(p, &mut credentials, rows)?;
        out.push((patch_path.clone(), serde_yaml::to_string(&patch)?));
    }
    let mut result = vec![(paths[0].clone(), serde_yaml::to_string(&credentials)?)];
    result.extend(out);
    Ok(result)
}

fn project(p: &Profile, credentials: &mut Yaml, rows: &mut Vec<Yaml>) -> Result<()> {
    let key_ref = credential_ref(p);
    let map = credentials
        .as_mapping_mut()
        .ok_or_else(|| anyhow!("Invalid DSH credentials document"))?;
    map.entry(Yaml::String("version".into()))
        .or_insert(Yaml::Number(1.into()));
    let refs = map
        .entry(Yaml::String("refs".into()))
        .or_insert(Yaml::Mapping(Default::default()));
    refs.as_mapping_mut()
        .ok_or_else(|| anyhow!("Invalid DSH credential references"))?
        .insert(
            Yaml::String(key_ref.clone()),
            Yaml::String(p.api_key.clone()),
        );
    let provider = if p.api_type == "anthropic" {
        let declared_selected = p
            .models
            .iter()
            .find(|m| m.id == p.model || m.aliases.iter().any(|a| a == &p.model));
        let meta_selected = super::model_meta::lookup(&p.model);
        let prev_selected = previous_models(rows, "llm-deepseek", &["models"])?
            .into_iter()
            .find(|entry| entry["id"].as_str() == Some(p.model.as_str()));
        let mut entry = json!({"id":p.model,"contextWindow":p.context_window});
        let input = declared_selected
            .map(|m| dsh_input_modalities(&m.input))
            .filter(|input| !input.is_empty())
            .or_else(|| {
                meta_selected
                    .as_ref()
                    .map(|meta| dsh_input_modalities(&meta.input))
                    .filter(|input| !input.is_empty())
            })
            .or_else(|| {
                let raw = prev_selected
                    .as_ref()
                    .and_then(|prev| prev["inputModalities"].as_array())?;
                let filtered = dsh_input_modalities(
                    &raw.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect::<Vec<_>>(),
                );
                (!filtered.is_empty()).then_some(filtered)
            });
        if let Some(input) = input {
            entry["inputModalities"] = json!(input);
        }
        let models = models_with(rows, "llm-deepseek", &["models"], entry)?;
        set_entry(
            rows,
            "llm-deepseek",
            json!({"baseURL":p.base_url,"apiKeyEnv":key_ref,"models":models}),
        )?;
        "deepseek-official".to_owned()
    } else {
        let provider = provider_id(p);
        // The form's untouched default window is not a fact about the model.
        let configured = (p.context_window != super::context_window()).then_some(p.context_window);
        let declared = |id: &str| {
            p.models
                .iter()
                .find(|m| m.id == id || m.aliases.iter().any(|a| a == id))
        };
        let existing = previous_models(rows, "llm-pi-ai", &["providers", &provider, "models"])?;
        let previous_selected = existing
            .iter()
            .find(|entry| entry["id"].as_str() == Some(p.model.as_str()));
        let meta = super::model_meta::lookup(&p.model);
        let selected = declared(&p.model);
        let mut models = vec![compatible_model(
            &p.model,
            configured,
            selected,
            meta.as_ref(),
            previous_selected,
        )];
        for previous in existing.into_iter().filter(|_| !p.curated) {
            let Some(id) = previous["id"].as_str().filter(|id| *id != p.model) else {
                continue;
            };
            let meta = super::model_meta::lookup(id);
            models.push(compatible_model(
                id,
                None,
                declared(id),
                meta.as_ref(),
                Some(&previous),
            ));
        }
        // Everything else the upstream serves, so a thread can switch models.
        for model in &p.models {
            if models.len() >= MAX_MODELS {
                break;
            }
            if models.iter().all(|entry| entry["id"] != model.id.as_str()) {
                let meta = super::model_meta::lookup(&model.id);
                models.push(compatible_model(
                    &model.id,
                    None,
                    Some(model),
                    meta.as_ref(),
                    None,
                ));
            }
        }
        if models[0].get("contextWindow").is_none() {
            models[0]["contextWindow"] = json!(p.context_window);
        }
        let mut route = json!({
            "displayName":p.name, "baseURL":p.base_url,"apiKeyEnv":key_ref,
            "api":if p.api_type == "responses" {"openai-responses"} else {"openai-completions"},
            "models":models,
            "headers":p.settings_config.get("headers").cloned().unwrap_or(json!({})),
            "retryPolicy": retry_policy(),
        });
        // DSH would send its 32k default as `max_output_tokens`. Like Codex,
        // send none on the Responses API so the model's own limit applies.
        if p.api_type == "responses" {
            route["compat"] = json!({"supportsMaxOutputTokens": false});
        }
        // `reasoning` is route-wide in DSH. A default learned for the selected
        // model would also be sent after switching to a sibling that may not
        // support it. Leave the endpoint default until the thread selects one.
        set_entry(rows, "llm-pi-ai", json!({"providers":{&provider: route}}))?;
        provider
    };
    for id in ["acp", "agent-default-model"] {
        set_entry(rows, id, json!({"provider":provider,"model":p.model}))?;
    }
    Ok(())
}

/// Both patch files an activation may have written.
pub(super) fn patch_paths(root: &Path) -> [PathBuf; 2] {
    ["web", "acp"].map(|name| root.join("profiles").join(name).join("cordis.patch.yml"))
}

pub(super) struct Removed {
    pub text: String,
    /// Model and provider ids the patch no longer has.
    pub models: BTreeSet<String>,
    pub providers: BTreeSet<String>,
}

/// A patch without the routes of these profiles: their pi-ai providers, and the
/// official entry when it uses one of their keys (back to `official`, the
/// native values). None when nothing of theirs is there.
pub(super) fn without_profiles(
    text: &str,
    profiles: &[&Profile],
    official: &Value,
) -> Result<Option<Removed>> {
    let mut patch: Yaml = serde_yaml::from_str(text)
        .map_err(|_| anyhow!("Existing DSH YAML is invalid; repair it first"))?;
    let rows = patch
        .as_sequence_mut()
        .ok_or_else(|| anyhow!("DSH profile patch must be a YAML sequence"))?;
    let providers: Vec<_> = profiles.iter().map(|p| provider_id(p)).collect();
    let refs: Vec<_> = profiles.iter().map(|p| credential_ref(p)).collect();
    let ids = |entry: Option<&Yaml>| -> Vec<String> {
        entry
            .and_then(Yaml::as_sequence)
            .into_iter()
            .flatten()
            .filter_map(|model| model.get("id")?.as_str().map(str::to_owned))
            .collect()
    };
    let mut models = BTreeSet::new();
    let mut gone = BTreeSet::new();
    let mut changed = false;
    for row in rows.iter_mut() {
        let id = row.get("id").and_then(Yaml::as_str).map(str::to_owned);
        let Some(config) = row.get_mut("config").and_then(Yaml::as_mapping_mut) else {
            continue;
        };
        match id.as_deref() {
            Some("llm-pi-ai") => {
                let Some(map) = config.get_mut("providers").and_then(Yaml::as_mapping_mut) else {
                    continue;
                };
                for provider in &providers {
                    if let Some(route) = map.remove(provider.as_str()) {
                        models.extend(ids(route.get("models")));
                        gone.insert(provider.clone());
                    }
                }
            }
            Some("llm-deepseek")
                if config
                    .get("apiKeyEnv")
                    .and_then(Yaml::as_str)
                    .is_some_and(|key| refs.iter().any(|own| own == key)) =>
            {
                models.extend(ids(config.get("models")));
                for key in ["baseURL", "apiKeyEnv", "models"] {
                    match official.get(key).filter(|value| !value.is_null()) {
                        Some(value) => {
                            config.insert(key.into(), serde_yaml::to_value(value)?);
                        }
                        None => {
                            config.remove(key);
                        }
                    }
                }
                gone.insert("deepseek-official".to_owned());
            }
            _ => {}
        }
    }
    for row in rows.iter_mut() {
        if !matches!(
            row.get("id").and_then(Yaml::as_str),
            Some("acp" | "agent-default-model")
        ) {
            continue;
        }
        let Some(config) = row.get_mut("config").and_then(Yaml::as_mapping_mut) else {
            continue;
        };
        let default = config.get("provider").and_then(Yaml::as_str);
        if default.is_some_and(|provider| {
            gone.contains(provider) || providers.iter().any(|own| own == provider)
        }) {
            config.remove("provider");
            config.remove("model");
            changed = true;
        }
    }
    if !changed && gone.is_empty() {
        return Ok(None);
    }
    Ok(Some(Removed {
        text: serde_yaml::to_string(&patch)?,
        models,
        providers: gone,
    }))
}

/// The credentials file without these profiles' keys, or None when unchanged.
pub(super) fn without_credentials(text: &str, profiles: &[&Profile]) -> Result<Option<String>> {
    let mut credentials: Yaml = serde_yaml::from_str(text)
        .map_err(|_| anyhow!("Existing DSH YAML is invalid; repair it first"))?;
    let Some(refs) = credentials.get_mut("refs").and_then(Yaml::as_mapping_mut) else {
        return Ok(None);
    };
    let before = refs.len();
    for profile in profiles {
        refs.remove(credential_ref(profile).as_str());
    }
    let changed = refs.len() != before;
    Ok(changed
        .then(|| serde_yaml::to_string(&credentials))
        .transpose()?)
}

pub fn capture(root: &Path) -> Result<Value> {
    let patch_path = live_patch_path(root);
    let profile = patch_path
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or(DEFAULT_PROFILE);
    let patch = yaml_doc(&patch_path, "[]\n")?;
    let rows = patch
        .as_sequence()
        .ok_or_else(|| anyhow!("DSH profile patch must be a sequence"))?;
    let config = |id: &str| {
        rows.iter()
            .rev()
            .find(|row| row.get("id").and_then(Yaml::as_str) == Some(id))
            .and_then(|row| row.get("config"))
    };
    let selected = config("acp")
        .or_else(|| config("agent-default-model"))
        .and_then(|v| v.get("provider"))
        .and_then(Yaml::as_str)
        .unwrap_or("deepseek-official");
    let mut fragment = json!({"profile": profile});
    if selected != "deepseek-official" {
        if let Some(headers) = config("llm-pi-ai")
            .and_then(|v| v.get("providers"))
            .and_then(|v| v.get(selected))
            .and_then(|v| v.get("headers"))
        {
            fragment["headers"] = serde_json::to_value(headers)?;
        }
    }
    Ok(fragment)
}

pub fn import_live(root: &Path, name: &str) -> Result<Profile> {
    let patch = yaml_doc(&live_patch_path(root), "[]\n")?;
    let rows = patch
        .as_sequence()
        .ok_or_else(|| anyhow!("DSH profile patch must be a sequence"))?;
    let config = |id: &str| {
        rows.iter()
            .rev()
            .find(|row| row.get("id").and_then(Yaml::as_str) == Some(id))
            .and_then(|row| row.get("config"))
    };
    let selected = config("acp")
        .or_else(|| config("agent-default-model"))
        .and_then(|v| v.get("provider"))
        .and_then(Yaml::as_str)
        .unwrap_or("deepseek-official");
    let official = selected == "deepseek-official";
    let endpoint = if official {
        config("llm-deepseek")
    } else {
        config("llm-pi-ai")
            .and_then(|v| v.get("providers"))
            .and_then(|v| v.get(selected))
    };
    if !official && endpoint.is_none() {
        bail!("The current DSH provider is not an OpenAI compatible pi-ai route");
    }
    if !official
        && !matches!(
            endpoint.and_then(|v| v.get("api")).and_then(Yaml::as_str),
            Some("openai-responses" | "openai-completions")
        )
    {
        bail!("Import supports DSH official and explicit OpenAI-compatible routes");
    }
    if !official
        && endpoint
            .and_then(|v| v.get("baseURL"))
            .and_then(Yaml::as_str)
            .is_none()
    {
        bail!("The DSH provider needs an explicit base URL for import");
    }
    let model = config("acp")
        .and_then(|v| v.get("model"))
        .and_then(Yaml::as_str)
        .unwrap_or("deepseek-v4-flash");
    let window = endpoint
        .and_then(|v| v.get("models"))
        .and_then(Yaml::as_sequence)
        .and_then(|models| {
            models
                .iter()
                .find(|v| v.get("id").and_then(Yaml::as_str) == Some(model))
        })
        .and_then(|v| v.get("contextWindow"))
        .and_then(Yaml::as_i64)
        .unwrap_or(context_window());
    let credentials = yaml_doc(&root.join(".credentials.yaml"), "version: 1\nrefs: {}\n")?;
    let key_ref = endpoint
        .and_then(|v| v.get("apiKeyEnv"))
        .and_then(Yaml::as_str)
        .unwrap_or(if official {
            "DEEPSEEK_API_KEY"
        } else {
            KEY_REF
        });
    let key = credentials
        .get("refs")
        .and_then(|v| v.get(key_ref))
        .and_then(Yaml::as_str)
        .ok_or_else(|| anyhow!("No API key is stored in the DSH credentials file"))?;
    Ok(Profile {
        curated: false,
        id: String::new(),
        name: name.into(),
        harness: "deepseek".into(),
        base_url: endpoint
            .and_then(|v| v.get("baseURL"))
            .and_then(Yaml::as_str)
            .unwrap_or("https://api.deepseek.com/anthropic")
            .into(),
        api_key: key.into(),
        auth_type: api_key_auth(),
        model: model.into(),
        api_type: if official {
            "anthropic"
        } else if endpoint.and_then(|v| v.get("api")).and_then(Yaml::as_str)
            == Some("openai-responses")
        {
            "responses"
        } else {
            "chat_completions"
        }
        .into(),
        context_window: window,
        settings_config: capture(root)?,
        sort_index: 0,
        revision: None,
        live_revision: None,
        models: Vec::new(),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn applying_rebuilds_missing_routes_from_saved_profiles_without_copying_legacy_union() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("dsh");
        let store = temp.path().join("store");
        let path = root.join("profiles/web/cordis.patch.yml");
        let mut first = super::super::tests::fixture("deepseek");
        first.api_type = "responses".into();
        first.model = "a".into();
        first.name = "Upstream 1".into();
        first.models =
            serde_json::from_value(json!([{"id":"a","name":"A"},{"id":"b","name":"B"}])).unwrap();
        let mut second = first.clone();
        second.id = uuid::Uuid::new_v4().to_string();
        second.name = "Upstream 2".into();
        second.base_url = "https://second.example/v1".into();
        second.model = "f".into();
        second.models =
            serde_json::from_value(json!([{"id":"f","name":"F"},{"id":"g","name":"G"}])).unwrap();
        let legacy = json!({"displayName":"Upstream 2","baseURL":second.base_url,"apiKeyEnv":"OLD_KEY",
            "models":[{"id":"a"},{"id":"b"},{"id":"f"},{"id":"g"}]});
        let original = serde_yaml::to_string(
            &json!([{"id":"llm-pi-ai","config":{"providers":{"remote-codex":legacy}}}]),
        )
        .unwrap();
        for p in [&first, &second] {
            upsert(&store, p.clone()).unwrap();
            activate_at(&store, p, &root).unwrap();
        }
        // Model a pre-isolation installation with both applied profiles saved.
        private_write(&path, original.as_bytes()).unwrap();
        let mut never_applied = first.clone();
        never_applied.id = uuid::Uuid::new_v4().to_string();
        never_applied.name = "Saved only".into();
        upsert(&store, never_applied.clone()).unwrap();
        let backup = activate_at(&store, &second, &root).unwrap();
        let rows = yaml_doc(&path, "").unwrap();
        let pi = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|r| r["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        let providers = &pi["config"]["providers"];
        assert!(providers.get(provider_id(&never_applied)).is_none());
        assert_eq!(
            serde_json::to_value(&providers["remote-codex"]).unwrap(),
            legacy
        );
        for (p, ids) in [(&first, vec!["a", "b"]), (&second, vec!["f", "g"])] {
            let route = &providers[provider_id(p)];
            assert_eq!(route["displayName"].as_str(), Some(p.name.as_str()));
            assert_eq!(route["baseURL"].as_str(), Some(p.base_url.as_str()));
            assert_eq!(
                route["models"]
                    .as_sequence()
                    .unwrap()
                    .iter()
                    .map(|m| m["id"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                ids
            );
        }
        // Reapplying is idempotent; all reconstruction is in the same backup.
        let latest = activate_at(&store, &second, &root).unwrap();
        assert_eq!(yaml_doc(&path, "").unwrap(), rows);
        super::super::restore(&store, &latest).unwrap();
        super::super::restore(&store, &backup).unwrap();
        assert_eq!(read(&path).unwrap().unwrap(), original);
    }

    #[test]
    fn compatible_connections_keep_separate_routes_and_do_not_retarget_legacy_threads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("dsh");
        let store = temp.path().join("store");
        let path = root.join("profiles/web/cordis.patch.yml");
        let legacy = json!({"displayName":"Legacy", "baseURL":"https://legacy.example/v1",
            "apiKeyEnv":"LEGACY_KEY", "models":[{"id":"old-model"}]});
        private_write(
            &path,
            serde_yaml::to_string(
                &json!([{"id":"llm-pi-ai","config":{"providers":{"remote-codex":legacy}}}]),
            )
            .unwrap()
            .as_bytes(),
        )
        .unwrap();
        let mut first = super::super::tests::fixture("deepseek");
        first.api_type = "responses".into();
        first.model = "gpt-example".into();
        first.name = "OpenAI channel".into();
        first.base_url = "https://openai.example/v1".into();
        let mut second = super::super::tests::fixture("deepseek");
        second.api_type = "chat_completions".into();
        second.model = "gemini-example".into();
        second.name = "Gemini channel".into();
        second.base_url = "https://gemini.example/v1".into();
        for profile in [&first, &second] {
            upsert(&store, profile.clone()).unwrap();
            activate_at(&store, profile, &root).unwrap();
        }
        let rows = yaml_doc(&path, "").unwrap();
        let pi = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|r| r["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        let providers = &pi["config"]["providers"];
        assert_eq!(
            serde_json::to_value(&providers["remote-codex"]).unwrap(),
            legacy
        );
        for profile in [&first, &second] {
            let route = &providers[provider_id(profile)];
            assert_eq!(route["displayName"].as_str(), Some(profile.name.as_str()));
            assert_eq!(route["baseURL"].as_str(), Some(profile.base_url.as_str()));
            assert_eq!(
                route["apiKeyEnv"].as_str(),
                Some(credential_ref(profile).as_str())
            );
            assert_eq!(route["models"].as_sequence().unwrap().len(), 1);
            assert_eq!(
                route["models"][0]["id"].as_str(),
                Some(profile.model.as_str())
            );
        }
    }

    #[test]
    fn shared_names_reach_native_models_while_endpoint_limits_and_efforts_remain_authoritative() {
        let catalog = json!({"models":{"gemini-4-argon":{
            "displayName":"Gemini 4 Argon", "contextWindowTokens":9999999,
            "reasoningEfforts":[{"reasoningEffort":"low","description":"Low"},{"reasoningEffort":"high","description":"High"}],
            "defaultReasoningEffort":"high"
        }}});
        let mut models: Vec<DiscoveredModel> = serde_json::from_value(json!([
            {"id":"gemini-4-argon","name":"gemini-4-argon","contextWindow":234567,"maxOutputTokens":12345},
            {"id":"gemini-4-argon-high","name":"gemini-4-argon-high"}
        ])).unwrap();
        super::super::discovery::enrich_models(&mut models, "gemini-4-argon", &catalog);
        let native = compatible_model(&models[0].id, None, Some(&models[0]), None, None);
        assert_eq!(native["name"], "Gemini 4 Argon");
        assert_eq!(native["contextWindow"], 234567);
        assert_eq!(
            native["reasoningEfforts"],
            json!({"low":"low","high":"high"})
        );
        assert!(native.get("maxTokens").is_none());
        assert_eq!(models[0].max_output_tokens, Some(12345));
        let variant = compatible_model(&models[1].id, None, Some(&models[1]), None, None);
        assert_eq!(variant["id"], "gemini-4-argon-high");
        assert_eq!(variant["reasoningEfforts"], false);
        assert!(variant.get("contextWindow").is_none());
        models[0].name = "Endpoint name".into();
        models[0].reasoning = Some(super::super::discovery::ReasoningCapabilities {
            efforts: vec![],
            default: None,
        });
        super::super::discovery::enrich_models(&mut models, "gemini-4-argon", &catalog);
        assert_eq!(models[0].name, "Gemini 4 Argon");
        assert!(models[0].reasoning.as_ref().unwrap().efforts.is_empty());
    }
    #[test]
    fn dsh_home_environment_is_isolated_and_live_import_tracks_the_selected_protocol() {
        const FLAG: &str = "POCKYMOE_UPSTREAM_DSH_TEST_CHILD";
        if std::env::var_os(FLAG).is_some() {
            let root = PathBuf::from(std::env::var_os("DSH_HOME").unwrap());
            assert_eq!(home("deepseek"), root);
            let store = root.join("store");
            let mut p = super::super::tests::fixture("deepseek");
            p.api_type = "responses".into();
            p.settings_config = json!({"profile":"web","headers":{"X-Test":"private-header"}});
            upsert(&store, p.clone()).unwrap();
            activate(&store, &p.id).unwrap();
            let imported = import_live(&root, "Live DSH").unwrap();
            assert_eq!(imported.api_type, "responses");
            assert_eq!(imported.api_key, p.api_key);
            assert_eq!(
                capture(&root).unwrap()["headers"]["X-Test"],
                "private-header"
            );
            let mut editor = super::super::inspect_profile(&store, &p.id).unwrap();
            editor.as_object_mut().unwrap().remove("hasApiKey");
            let mut editor: Profile = serde_json::from_value(editor).unwrap();
            editor.name = "Edited DSH".into();
            save_and_apply(&store, editor).unwrap();
            assert_eq!(
                capture(&root).unwrap()["headers"]["X-Test"],
                "private-header"
            );
            let path = root.join("profiles/web/cordis.patch.yml");
            let mut doc = yaml_doc(&path, "").unwrap();
            let rows = doc.as_sequence_mut().unwrap();
            for row in rows.iter_mut() {
                if row["id"].as_str() == Some("llm-pi-ai") {
                    let providers = row["config"]["providers"].as_mapping_mut().unwrap();
                    let entry = providers.remove(Yaml::String(provider_id(&p))).unwrap();
                    providers.insert(Yaml::String("existing-gateway".into()), entry);
                }
                if row["id"].as_str() == Some("acp") {
                    row["config"]["provider"] = Yaml::String("existing-gateway".into());
                }
            }
            private_write(&path, serde_yaml::to_string(&doc).unwrap().as_bytes()).unwrap();
            let imported = import_live(&root, "Existing gateway").unwrap();
            assert_eq!(imported.base_url, p.base_url);
            assert_eq!(imported.api_key, p.api_key);
            assert_eq!(
                imported.settings_config["headers"]["X-Test"],
                "private-header"
            );
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("dsh-home");
        let output=std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact","upstreams::dsh::tests::dsh_home_environment_is_isolated_and_live_import_tracks_the_selected_protocol"])
            .env(FLAG,"1").env("DSH_HOME",&root).env("HOME",temp.path()).env("CODEX_HOME",temp.path().join("codex")).env("CLAUDE_CONFIG_DIR",temp.path().join("claude")).output().unwrap();
        assert!(
            output.status.success(),
            "Isolated DSH child test failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn compatible_models_carry_real_facts_and_no_output_cap() {
        let meta = super::super::model_meta::ModelMeta {
            context_window: Some(272000),
            efforts: vec!["low".into(), "xhigh".into(), "max".into(), "ultra".into()],
            default_effort: Some("low".into()),
            input: vec!["text".into(), "image".into()],
        };
        let model = compatible_model("gpt-6-astra", None, None, Some(&meta), None);
        assert_eq!(
            model,
            json!({"id":"gpt-6-astra","name":"gpt-6-astra","contextWindow":272000,
                "reasoningEfforts":{"low":"low","xhigh":"xhigh","max":"max"},
                "input":["text","image"]})
        );
        // An explicit window wins; an earlier entry keeps what it had.
        let previous = json!({"id":"old","contextWindow":128000,"maxTokens":4096,"reasoningEfforts":{"high":"high"}});
        assert_eq!(
            compatible_model("x", Some(64000), None, Some(&meta), None)["contextWindow"],
            64000
        );
        let kept = compatible_model("old", None, None, None, Some(&previous));
        assert_eq!(
            kept,
            json!({"id":"old","name":"old","contextWindow":128000,"reasoningEfforts":{"high":"high"}})
        );
        let previous = json!({"input":["text","image"],"reasoningEfforts":{"max":"max"}});
        let cleared = compatible_model(
            "old",
            None,
            Some(&DiscoveredModel::default()),
            None,
            Some(&previous),
        );
        assert!(cleared.get("reasoningEfforts").is_none());
        assert!(cleared.get("input").is_none());
        assert_eq!(
            retry_policy()["retryableCodes"]
                .as_array()
                .unwrap()
                .last()
                .unwrap(),
            "PI_AI_ERROR"
        );
    }

    #[test]
    fn declared_upstream_facts_win_and_every_served_model_is_declared() {
        let declared: Vec<DiscoveredModel> = serde_json::from_value(json!([
            {"id":"qwen-local","name":"Qwen Local","contextWindow":200192,"maxOutputTokens":8192,
             "input":["text","image"],"reasoning":{"efforts":[
                {"reasoningEffort":"none","description":"None"},{"reasoningEffort":"low","description":"Low"},
                {"reasoningEffort":"xhigh","description":"Extra high"},{"reasoningEffort":"ultra","description":"Ultra"}],
                "default":"xhigh"}},
            {"id":"plain","name":"plain","reasoning":{"efforts":[],"default":null}},
            {"id":"unknown","name":"Unknown facts"}
        ]))
        .unwrap();
        let codex = super::super::model_meta::ModelMeta {
            context_window: Some(272000),
            efforts: vec!["high".into()],
            default_effort: Some("high".into()),
            input: vec!["text".into()],
        };
        assert_eq!(
            compatible_model("qwen-local", None, Some(&declared[0]), Some(&codex), None),
            json!({"id":"qwen-local","name":"Qwen Local","contextWindow":200192,
                "reasoningEfforts":{"off":"none","low":"low","xhigh":"xhigh"},"input":["text","image"]})
        );
        assert_eq!(
            compatible_model("plain", None, Some(&declared[1]), Some(&codex), None)
                ["reasoningEfforts"],
            json!(false)
        );
        // Unknown upstream facts still fall back to Codex's catalog.
        assert_eq!(
            compatible_model("unknown", None, Some(&declared[2]), Some(&codex), None),
            json!({"id":"unknown","name":"Unknown facts","contextWindow":272000,
                "reasoningEfforts":{"high":"high"},"input":["text"]})
        );

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("isolated-dsh-home");
        let store = temp.path().join("store");
        let mut p = super::super::tests::fixture("deepseek");
        p.api_type = "chat_completions".into();
        p.model = "unknown".into();
        p.models = declared;
        upsert(&store, p.clone()).unwrap();
        activate_at(&store, &p, &root).unwrap();
        let rows = yaml_doc(&root.join("profiles/web/cordis.patch.yml"), "").unwrap();
        let pi = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|v| v["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        let route = serde_json::to_value(&pi["config"]["providers"][provider_id(&p)]).unwrap();
        let ids: Vec<_> = route["models"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["unknown", "qwen-local", "plain"]);
        assert_eq!(route["api"], "openai-completions");
        assert_eq!(route["models"][1]["contextWindow"], 200192);
        assert!(route["models"][1].get("maxTokens").is_none());
    }

    #[test]
    fn switching_the_model_keeps_earlier_models_for_existing_threads() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("isolated-dsh-home");
        let store = temp.path().join("store");
        let mut p = super::super::tests::fixture("deepseek");
        p.api_type = "responses".into();
        p.model = "first".into();
        upsert(&store, p.clone()).unwrap();
        activate_at(&store, &p, &root).unwrap();
        p.model = "second".into();
        upsert(&store, p.clone()).unwrap();
        activate_at(&store, &p, &root).unwrap();
        let rows = yaml_doc(&root.join("profiles/web/cordis.patch.yml"), "").unwrap();
        let rows = rows.as_sequence().unwrap();
        let pi = rows
            .iter()
            .find(|v| v["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        let ids: Vec<_> = pi["config"]["providers"][provider_id(&p)]["models"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids, ["second", "first"]);
        let route = &pi["config"]["providers"][provider_id(&p)];
        // Responses routes send no output cap (the model's own limit applies)
        // and retry unclassified gateway failures with backoff.
        assert_eq!(
            route["compat"]["supportsMaxOutputTokens"].as_bool(),
            Some(false)
        );
        assert_eq!(route["retryPolicy"]["mode"].as_str(), Some("normal"));
        assert!(route["models"][0].get("maxTokens").is_none());
        let acp = rows
            .iter()
            .find(|v| v["id"].as_str() == Some("acp"))
            .unwrap();
        assert_eq!(acp["config"]["model"].as_str(), Some("second"));
    }

    #[test]
    fn dsh_official_and_openai_upstreams_preserve_other_routes_and_restore_private_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("isolated-dsh-home");
        let store = temp.path().join("store");
        let credentials =
            "version: 1\nrefs:\n  DEEPSEEK_API_KEY: original\n  OTHER_TOOL_KEY: preserve\n";
        let patch = "- id: unrelated\n  disabled: true\n- id: llm-pi-ai\n  config:\n    providers:\n      personal: {apiKeyEnv: OTHER_TOOL_KEY}\n";
        private_write(&root.join(".credentials.yaml"), credentials.as_bytes()).unwrap();
        private_write(
            &root.join("profiles/web/cordis.patch.yml"),
            patch.as_bytes(),
        )
        .unwrap();
        let mut official = super::super::tests::fixture("deepseek");
        official.api_type = "anthropic".into();
        official.api_key = "synthetic-official-key".into();
        official.base_url = "https://api.deepseek.com/anthropic".into();
        let mut compatible = super::super::tests::fixture("deepseek");
        compatible.api_type = "chat_completions".into();
        compatible.api_key = "synthetic-compatible-key".into();
        for p in [&official, &compatible] {
            upsert(&store, p.clone()).unwrap();
            activate_at(&store, p, &root).unwrap();
        }
        let refs = yaml_doc(&root.join(".credentials.yaml"), "").unwrap();
        assert_eq!(refs["refs"]["OTHER_TOOL_KEY"].as_str(), Some("preserve"));
        assert_eq!(
            refs["refs"][credential_ref(&official)].as_str(),
            Some(official.api_key.as_str())
        );
        assert_eq!(
            refs["refs"][credential_ref(&compatible)].as_str(),
            Some(compatible.api_key.as_str())
        );
        let rows = yaml_doc(&root.join("profiles/web/cordis.patch.yml"), "").unwrap();
        assert!(rows
            .as_sequence()
            .unwrap()
            .iter()
            .any(|v| v["id"].as_str() == Some("unrelated")));
        let pi = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|v| v["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        assert!(pi["config"]["providers"].get("personal").is_some());
        assert_eq!(
            pi["config"]["providers"][provider_id(&compatible)]["baseURL"].as_str(),
            Some(compatible.base_url.as_str())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for path in paths(&compatible, &root).unwrap() {
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
        }
        remove(&store, &compatible.id).unwrap();
        assert_eq!(
            read(&root.join(".credentials.yaml")).unwrap().unwrap(),
            credentials
        );
        assert_eq!(
            read(&root.join("profiles/web/cordis.patch.yml"))
                .unwrap()
                .unwrap(),
            patch
        );
    }

    #[test]
    fn dsh_projection_writes_filtered_vision_modalities_for_both_pi_ai_and_deepseek_anthropic() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("dsh");
        let store = temp.path().join("store");

        // 1. OpenAI-compatible route (`llm-pi-ai` `input`): accepts text+image and strips audio/pdf.
        let mut compat = super::super::tests::fixture("deepseek");
        compat.api_type = "chat_completions".into();
        compat.model = "deepseek-v4-1-flash-1017".into();
        compat.models = serde_json::from_value(json!([
            {"id": "deepseek-v4-1-flash-1017", "name": "DeepSeek V4.1 Flash 1017", "input": ["text", "image", "audio", "pdf"]},
            {"id": "plain-text", "name": "Plain", "input": ["text"]}
        ]))
        .unwrap();
        upsert(&store, compat.clone()).unwrap();
        activate_at(&store, &compat, &root).unwrap();

        let rows = yaml_doc(&root.join("profiles/web/cordis.patch.yml"), "").unwrap();
        let pi = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|v| v["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        let models = pi["config"]["providers"][provider_id(&compat)]["models"]
            .as_sequence()
            .unwrap();
        let flash = models
            .iter()
            .find(|m| m["id"].as_str() == Some("deepseek-v4-1-flash-1017"))
            .unwrap();
        assert_eq!(
            serde_json::to_value(&flash["input"]).unwrap(),
            json!(["text", "image"])
        );
        let plain = models
            .iter()
            .find(|m| m["id"].as_str() == Some("plain-text"))
            .unwrap();
        assert_eq!(
            serde_json::to_value(&plain["input"]).unwrap(),
            json!(["text"])
        );

        // 2. Anthropic route (`llm-deepseek` `inputModalities`): writes ["text", "image"].
        let mut anthropic = super::super::tests::fixture("deepseek");
        anthropic.id = uuid::Uuid::new_v4().to_string();
        anthropic.api_type = "anthropic".into();
        anthropic.base_url = "https://api.deepseek.com/anthropic".into();
        anthropic.model = "deepseek-v4-1-flash-1017".into();
        anthropic.models = serde_json::from_value(json!([
            {"id": "deepseek-v4-1-flash-1017", "name": "DeepSeek V4.1 Flash 1017", "input": ["text", "image", "pdf"]}
        ]))
        .unwrap();
        upsert(&store, anthropic.clone()).unwrap();
        activate_at(&store, &anthropic, &root).unwrap();

        let rows = yaml_doc(&root.join("profiles/web/cordis.patch.yml"), "").unwrap();
        let ds = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|v| v["id"].as_str() == Some("llm-deepseek"))
            .unwrap();
        let ds_models = ds["config"]["models"].as_sequence().unwrap();
        let ds_flash = ds_models
            .iter()
            .find(|m| m["id"].as_str() == Some("deepseek-v4-1-flash-1017"))
            .unwrap();
        assert_eq!(
            serde_json::to_value(&ds_flash["inputModalities"]).unwrap(),
            json!(["text", "image"])
        );
    }
}
