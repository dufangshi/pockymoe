//! `modelCatalog` of the local CLI (`pockymoe model list`): every model source
//! of a device with what the caller may do with it
//! (docs/upstream-connections.md, "The model catalog"). It is built from the
//! same list as the Web picker and the checks before a thread starts, and it
//! never holds a credential, an upstream address or a connection the caller
//! can neither call nor select.
use crate::{model_admin, peer_link};
use anyhow::{bail, Context, Result};
use pockymoe_protocol::{ModelOptionDto, Provider};
use pockymoe_runtime::{
    interaction::AgentRequester,
    service::model_options::{upstream_model, ModelOrigin},
    upstreams::{
        self,
        connections::{self as saved, Connection},
    },
    Supervisor,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

const SNAPSHOT: &str = "model-catalog:";
/// Remote catalogs kept for when a device is offline.
const SNAPSHOTS: i64 = 64;

fn dir(state: &Supervisor) -> std::path::PathBuf {
    upstreams::directory(&state.config.database_url)
}

/// One harness's list and how far it can be trusted.
struct Harness {
    agent: String,
    /// `live`, `remembered`, `outdated`, `configured`, `notProbed` or `failed`.
    status: &'static str,
    checked_at: Option<String>,
    error: Option<String>,
    options: Vec<(ModelOptionDto, ModelOrigin)>,
}

fn reason(code: &str, agent: Option<&str>, message: impl Into<String>) -> Value {
    let mut reason = json!({"code": code, "message": message.into()});
    if let Some(agent) = agent {
        reason["agent"] = json!(agent);
    }
    reason
}

fn pair(
    state: &Supervisor,
    agent: &str,
    models: Vec<ModelOptionDto>,
) -> Result<Vec<(ModelOptionDto, ModelOrigin)>> {
    let origins = state.model_origins(agent, &models)?;
    Ok(models.into_iter().zip(origins).collect())
}

/// Asks the harness; falls back to its last list when it cannot answer.
async fn ask(
    state: &Supervisor,
    provider: Provider,
    agent: &str,
    cwd: &str,
    personal: bool,
) -> Result<Harness> {
    match state.list_models(provider, Some(agent), Some(cwd)).await {
        Ok(models) => Ok(Harness {
            agent: agent.to_owned(),
            status: "live",
            checked_at: Some(chrono::Utc::now().to_rfc3339()),
            error: None,
            options: pair(state, agent, models)?,
        }),
        Err(error) => {
            // The remembered lists belong to the owner's own sign-ins.
            let mut harness = if personal {
                unknown(agent)
            } else {
                recall(state, agent, Some(cwd))?
            };
            if harness.options.is_empty() {
                harness.status = "failed";
            }
            harness.error = Some(error.to_string());
            Ok(harness)
        }
    }
}

fn unknown(agent: &str) -> Harness {
    Harness {
        agent: agent.to_owned(),
        status: "notProbed",
        checked_at: None,
        error: None,
        options: Vec::new(),
    }
}

/// What is known about a harness without starting it.
fn recall(state: &Supervisor, agent: &str, cwd: Option<&str>) -> Result<Harness> {
    let last = state.last_models(agent, cwd)?;
    let current = state.model_revision(agent)?;
    let (status, checked_at, models) = match last {
        Some(last) if last.revision == current => {
            ("remembered", Some(last.checked_at), last.models)
        }
        // Another connection serves it now: its old ids may no longer exist.
        last => {
            let models = state.configured_models(agent)?;
            let status = match (&last, models.is_empty()) {
                (Some(_), _) => "outdated",
                (None, true) => "notProbed",
                (None, false) => "configured",
            };
            (status, last.map(|last| last.checked_at), models)
        }
    };
    Ok(Harness {
        checked_at,
        status,
        options: pair(state, agent, models)?,
        ..unknown(agent)
    })
}

struct Source {
    row: Value,
    models: BTreeMap<String, Value>,
    /// Keeps the harness's own order.
    order: Vec<String>,
}

impl Source {
    fn new(row: Value) -> Self {
        Self {
            row,
            models: BTreeMap::new(),
            order: Vec::new(),
        }
    }
    fn model(&mut self, id: &str) -> &mut Value {
        if !self.models.contains_key(id) {
            self.order.push(id.to_owned());
        }
        self.models
            .entry(id.to_owned())
            .or_insert_with(|| json!({"modelId": id, "name": id, "selectableBy": []}))
    }
    fn select(&mut self, agent: &str, option: &ModelOptionDto) {
        let id = upstream_model(&option.model);
        // Extra sources are listed as "connection · model".
        let prefix = format!("{} · ", self.row["name"].as_str().unwrap_or_default());
        let name = option
            .display_name
            .strip_prefix(&prefix)
            .unwrap_or(&option.display_name);
        let model = self.model(&id);
        model["name"] = json!(name);
        if let Some(window) = option.context_window {
            model["contextWindow"] = json!(window);
        }
        if !option.input.is_empty() {
            model["input"] = json!(option.input);
        }
        model["selectableBy"].as_array_mut().unwrap().push(json!({
            "agent": agent,
            "selectionId": option.model,
            "isDefault": option.is_default,
            "reasoningEfforts": option.supported_reasoning_efforts.iter().map(|effort| &effort.reasoning_effort).collect::<Vec<_>>(),
            "defaultReasoningEffort": option.default_reasoning_effort,
        }));
    }
    fn selectable(&self) -> bool {
        self.models
            .values()
            .any(|model| model["selectableBy"] != json!([]))
    }
    fn finish(mut self) -> Value {
        let models: Vec<Value> = self
            .order
            .iter()
            .filter_map(|id| self.models.remove(id))
            .collect();
        self.row["models"] = json!(models);
        self.row
    }
}

/// The models a connection is known to serve, whoever can select them.
fn declare(source: &mut Source, c: &Connection, pricing: &Value) {
    let catalog = c.catalog.as_ref().map(|catalog| &catalog.models);
    for entry in catalog.into_iter().flatten() {
        let facts = serde_json::to_value(entry).unwrap_or_default();
        let model = source.model(facts["id"].as_str().unwrap_or_default());
        for key in ["name", "contextWindow", "input"] {
            if !facts[key].is_null() && facts[key] != json!([]) {
                model[key] = facts[key].clone();
            }
        }
    }
    let chosen = c
        .model_policies
        .values()
        .flat_map(|policy| &policy.model_ids);
    for id in std::iter::once(&c.model)
        .chain(chosen)
        .chain(c.model_inputs.keys())
        .filter(|id| !id.is_empty())
    {
        source.model(id);
    }
    for (id, model) in &mut source.models {
        if let Some(input) = c.model_inputs.get(id) {
            model["input"] = json!(input);
        } else if model.get("input").is_none() {
            if let Some(input) = pockymoe_protocol::pricing::model_input_modalities(pricing, id) {
                model["input"] = json!(input);
            }
        }
    }
}

/// Why this harness cannot select the connection's models.
fn not_selectable(c: &Connection, harness: &Harness, used_for: &[&str]) -> Value {
    let agent = harness.agent.as_str();
    let base = agent.strip_prefix("acp:").unwrap_or(agent);
    if !c.compatible(base) {
        return reason(
            "protocol_incompatible",
            Some(agent),
            format!("{agent} does not speak {}", c.protocols().join(" or ")),
        );
    }
    if !used_for.is_empty() {
        return match harness.status {
            "outdated" => reason(
                "outdated",
                Some(agent),
                format!("{agent} changed its connection after its models were last read; ask again with --agent {agent}"),
            ),
            "failed" => reason("harness_failed", Some(agent), format!("{agent} did not list its models")),
            _ => reason(
                "not_probed",
                Some(agent),
                format!("{agent} has not listed its models yet; ask it with --agent {agent}"),
            ),
        };
    }
    if c.model.is_empty() && c.catalog.is_none() && !c.model_policies.contains_key(base) {
        return reason(
            "no_models",
            Some(agent),
            "no model of this connection is known; read its models first",
        );
    }
    if matches!(agent, "codex" | "claude") {
        return reason(
            "not_thread_source",
            Some(agent),
            format!("the owner has not offered this connection to {agent} threads"),
        );
    }
    reason(
        "not_applied",
        Some(agent),
        format!("{agent} does not use this connection"),
    )
}

/// `modelCatalog` on this device.
pub(crate) async fn run(
    state: &Arc<Supervisor>,
    input: &Value,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    let provider: Provider =
        serde_json::from_value(input.get("provider").cloned().unwrap_or(json!("acp")))?;
    let agent = input["agentId"].as_str();
    let thread = match requester {
        AgentRequester::Thread(thread) => Some(thread),
        _ => None,
    };
    let workspace = match input["workspaceId"].as_str() {
        Some(id) => {
            state.ensure_agent_reaches_workspace(requester, id)?;
            Some(state.get_workspace(id)?)
        }
        None => match thread {
            Some(thread) => Some(state.get_workspace(&state.get_thread(thread)?.workspace_id)?),
            None => None,
        },
    };
    let cwd = workspace.as_ref().map_or_else(
        || state.config.workspace_root.to_string_lossy().into_owned(),
        |workspace| workspace.abs_path.clone(),
    );
    let personal = thread.is_some_and(|id| state.ensure_owner_connections_allowed(id).is_err());
    let harnesses = state
        .with_thread_profile(thread, async {
            if let Some(agent) = agent {
                return Ok(vec![ask(state, provider, agent, &cwd, personal).await?]);
            }
            let agents: BTreeSet<String> = upstreams::native::HARNESSES
                .iter()
                .map(|agent| (*agent).to_owned())
                .chain(state.remembered_harnesses()?)
                .collect();
            agents
                .iter()
                .map(|agent| {
                    if personal {
                        Ok(unknown(agent))
                    } else {
                        recall(state, agent, Some(&cwd))
                    }
                })
                .collect()
        })
        .await?;
    let connections = if personal {
        Vec::new()
    } else {
        let _gate = state.upstream_gate.lock().await;
        saved::migrate(&dir(state))?;
        saved::with_agent_access(&dir(state))?
    };
    let mut sources = build(
        state,
        requester,
        agent.is_some(),
        personal,
        &harnesses,
        &connections,
    )?;
    sources.sort_by_key(|source| {
        (
            !source.selectable(),
            source.row["defaultFor"] == json!([]),
            source.row["kind"] != "native",
            source.row["name"].as_str().unwrap_or("").to_lowercase(),
        )
    });
    let mut result = json!({
        "workspaceId": workspace.map(|workspace| workspace.id),
        "agent": agent,
        "harnesses": harnesses.iter().map(|harness| json!({
            "agent": harness.agent,
            "status": harness.status,
            "checkedAt": harness.checked_at,
            "error": harness.error,
        })).collect::<Vec<_>>(),
        "sources": sources.into_iter().map(Source::finish).collect::<Vec<_>>(),
    });
    if personal {
        result["notice"] = json!("This thread runs on a person's own profile; the owner's connections are not available to it.");
    }
    Ok(result)
}

fn build(
    state: &Supervisor,
    requester: AgentRequester<'_>,
    one_agent: bool,
    personal: bool,
    harnesses: &[Harness],
    connections: &[(Connection, bool)],
) -> Result<Vec<Source>> {
    let pricing = state.model_pricing();
    let owner = requester == AgentRequester::Owner;
    let peer = requester == AgentRequester::Peer;
    let root = dir(state);
    let mut uses: BTreeMap<&str, Vec<(&'static str, &str)>> = BTreeMap::new();
    let mut bindings = Vec::new();
    for harness in harnesses {
        let base = harness.agent.strip_prefix("acp:").unwrap_or(&harness.agent);
        let extra = if base == harness.agent {
            saved::thread_sources_of(&root, base)?
        } else {
            BTreeMap::new()
        };
        bindings.push((harness, saved::binding(&root, base)?, extra));
    }
    for (c, _) in connections {
        for (harness, binding, extra) in &bindings {
            let rows = uses.entry(c.id.as_str()).or_default();
            if let Some(binding) = binding {
                if binding.connection_id == c.id {
                    rows.push(("default", &harness.agent));
                } else if binding.sources.contains_key(&c.id) {
                    rows.push(("group", &harness.agent));
                }
            }
            if extra.contains_key(&c.id) {
                rows.push(("threadSource", &harness.agent));
            }
        }
    }
    let mut sources = Vec::new();
    for (c, access) in connections {
        let callable = *access && !peer;
        let used = uses.get(c.id.as_str()).cloned().unwrap_or_default();
        let agents = |kind: &str| -> Vec<&str> {
            used.iter()
                .filter(|(used, _)| *used == kind)
                .map(|(_, agent)| *agent)
                .collect()
        };
        let detailed = owner || callable;
        let mut source = Source::new(json!({
            "kind": "connection", "connectionId": c.id, "name": c.name, "callable": callable,
            "defaultFor": agents("default"),
        }));
        if detailed {
            source.row["groupFor"] = json!(agents("group"));
            source.row["threadSourceFor"] = json!(agents("threadSource"));
            source.row["protocols"] = json!(c.protocols());
            source.row["defaultModel"] = json!(c.model);
            source.row["revision"] = json!(c.revision);
            source.row["checkedAt"] = json!(c.catalog.as_ref().map(|catalog| &catalog.checked_at));
            source.row["modelsKnown"] = json!(c.catalog.is_some());
            source.row["health"] = model_admin::health(state, c);
            declare(&mut source, c, &pricing);
        }
        for harness in harnesses {
            for (option, origin) in &harness.options {
                if *origin == ModelOrigin::Connection(c.id.clone()) && !option.hidden {
                    source.select(&harness.agent, option);
                }
            }
        }
        let selectable = source.selectable();
        if !detailed && !selectable {
            continue;
        }
        let mut reasons = Vec::new();
        if peer {
            reasons.push(reason(
                "other_device",
                None,
                "only this device's own agents can call it directly",
            ));
        } else if !callable {
            reasons.push(reason(
                "not_open_to_agents",
                None,
                "the owner has not let agents call it directly (`pockymoe model allow`)",
            ));
        }
        for harness in harnesses {
            let used_for: Vec<&str> = used
                .iter()
                .filter(|(_, agent)| *agent == harness.agent)
                .map(|(kind, _)| *kind)
                .collect();
            let selected = source.models.values().any(|model| {
                model["selectableBy"].as_array().is_some_and(|rows| {
                    rows.iter()
                        .any(|row| row["agent"] == harness.agent.as_str())
                })
            });
            // The whole-device list only explains what should have worked.
            if detailed && !selected && (one_agent || !used_for.is_empty()) {
                reasons.push(not_selectable(c, harness, &used_for));
            }
        }
        if source.models.is_empty() && !one_agent {
            reasons.push(reason(
                "no_models",
                None,
                "no model of this connection is known; read its models first",
            ));
        }
        source.row["reasons"] = json!(reasons);
        sources.push(source);
    }
    let known: BTreeSet<&str> = connections.iter().map(|(c, _)| c.id.as_str()).collect();
    for harness in harnesses {
        let mut native: BTreeMap<Option<String>, Source> = BTreeMap::new();
        for (option, origin) in &harness.options {
            let provider = match origin {
                ModelOrigin::Native(provider) => provider.clone(),
                ModelOrigin::Connection(id) if known.contains(id.as_str()) => continue,
                // Served by a connection that is gone from the list.
                ModelOrigin::Connection(_) => None,
            };
            if option.hidden {
                continue;
            }
            native
                .entry(provider.clone())
                .or_insert_with(|| {
                    let mut row = json!({
                        "kind": if personal { "profile" } else { "native" },
                        "agent": harness.agent,
                        "name": provider.as_deref().unwrap_or(&harness.agent),
                        "callable": false, "defaultFor": [], "modelsKnown": true,
                        "checkedAt": harness.checked_at, "reasons": [],
                    });
                    if let Some(provider) = &provider {
                        row["provider"] = json!(provider);
                    }
                    Source::new(row)
                })
                .select(&harness.agent, option);
        }
        let bound = bindings
            .iter()
            .any(|(bound, binding, _)| bound.agent == harness.agent && binding.is_some());
        for mut source in native.into_values() {
            let default = source.models.values().any(|model| {
                model["selectableBy"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["isDefault"] == true))
            });
            if !bound && (default || harness.agent != "deepseek") {
                source.row["defaultFor"] = json!([harness.agent]);
            }
            sources.push(source);
        }
    }
    Ok(sources)
}

/// A caller only ever reads back what it was itself answered.
fn snapshot_key(device: &str, caller: Option<&str>, request: &Value) -> String {
    let scope = json!([
        caller,
        request["agentId"],
        request["provider"],
        request["workspaceId"]
    ]);
    format!(
        "{SNAPSHOT}{device}:{}",
        crate::owner_trust::hash(scope.to_string())
    )
}

/// `modelCatalog` of another device. What it last answered is shown while it
/// cannot be reached, marked as a snapshot: its choices may have changed.
/// `caller` is the asking thread, already known not to run on a person's profile.
pub(crate) async fn remote(
    state: &Supervisor,
    device: &str,
    caller: Option<&str>,
    request: &Value,
    offline: impl Fn(&anyhow::Error) -> bool,
) -> Result<Value> {
    let key = snapshot_key(device, caller, request);
    let answer = match peer_link::request_json(state, device, "/api/peer/cli", request).await {
        Ok(answer) => answer,
        Err(error) if offline(&error) => {
            // The device refuses a source others can control; nobody checks a snapshot there.
            if let Some(caller) = caller {
                if crate::grants::lineage_has_external_control(state, caller)? {
                    return Err(error);
                }
            }
            let Some(saved) = state.db.get_kv(&key)? else {
                return Err(error);
            };
            let mut saved: Value = serde_json::from_str(&saved)?;
            saved["snapshot"]["error"] = json!(error.to_string());
            return Ok(saved);
        }
        Err(error) if is_unknown_operation(&error) => older_device(state, device, request).await?,
        Err(error) => return Err(error),
    };
    let mut saved = answer.clone();
    saved["deviceId"] = json!(device);
    saved["snapshot"] = json!({
        "takenAt": chrono::Utc::now().to_rfc3339(),
        "notice": "The device cannot be reached. This is its last answer; models and permissions may have changed.",
    });
    state.db.set_kv(&key, &saved.to_string())?;
    state.db.with(|conn| {
        conn.execute(
            "DELETE FROM kv WHERE key LIKE 'model-catalog:%' AND key NOT IN (SELECT key FROM kv WHERE key LIKE 'model-catalog:%' ORDER BY json_extract(value,'$.snapshot.takenAt') DESC LIMIT ?1)",
            [SNAPSHOTS],
        )?;
        Ok(())
    })?;
    let mut answer = answer;
    answer["deviceId"] = json!(device);
    Ok(answer)
}

fn is_unknown_operation(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<peer_link::PeerError>(),
        Some(peer_link::PeerError::Remote { code, .. }) if code == "peer_operation_forbidden"
    )
}

/// A device without the catalog still lists one harness's models.
async fn older_device(state: &Supervisor, device: &str, request: &Value) -> Result<Value> {
    let Some(agent) = request["agentId"].as_str() else {
        bail!("that device runs an older version that only lists one agent at a time; pass --agent, or update it");
    };
    let mut request = request.clone();
    request["operation"] = json!("models");
    let options: Vec<ModelOptionDto> = serde_json::from_value(
        peer_link::request_json(state, device, "/api/peer/cli", &request).await?,
    )
    .context("that device returned no model list")?;
    let mut source = Source::new(json!({
        "kind": "unknown", "agent": agent, "name": agent, "callable": false, "modelsKnown": true,
        "defaultFor": [], "reasons": [reason("older_device", None, "that device does not report where its models come from")],
    }));
    for option in options.iter().filter(|option| !option.hidden) {
        source.select(agent, option);
    }
    Ok(json!({
        "workspaceId": request["workspaceId"], "agent": agent,
        "harnesses": [{"agent": agent, "status": "live", "checkedAt": chrono::Utc::now().to_rfc3339(), "error": null}],
        "sources": [source.finish()],
    }))
}

#[cfg(test)]
#[path = "model_catalog_tests.rs"]
pub(crate) mod tests;
