//! Managing saved connections from the local CLI (`pockymoe model create`,
//! `update`, `delete`, `sync`, `allow`, `deny`, `test`) and the deletion the
//! Web shares with it (docs/upstream-connections.md, "Managing connections from
//! an agent"). An answer never carries a key or a header value.
use crate::{
    auth::PeerCaller,
    connections,
    http::{map_err, ApiErr},
    owner_trust::EncryptedOwnerRequest,
    peer_api, peer_link, peer_send,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use axum::{extract::State, Extension, Json};
use pockymoe_protocol::ThreadDto;
use pockymoe_runtime::{
    interaction::AgentRequester,
    upstreams::{
        self,
        connections::{self as saved, Connection},
        diagnosis::Diagnosis,
        removal,
    },
    Supervisor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

/// The owner's switch: agents and the owner's other devices may manage this
/// device's connections. Off until the owner turns it on.
pub(crate) const MANAGEMENT: &str = "model-agent-management";
const HEALTH: &str = "model-health:";
const TEXT_GENERATION: &str = "git:textGeneration";
/// Affected sessions named in a deletion's preview.
const NAMED_THREADS: usize = 20;

fn dir(state: &Supervisor) -> std::path::PathBuf {
    upstreams::directory(&state.config.database_url)
}

pub(crate) fn management_enabled(state: &Supervisor) -> bool {
    state
        .db
        .get_kv(MANAGEMENT)
        .ok()
        .flatten()
        .is_some_and(|value| value == "true")
}

pub(crate) fn set_management(state: &Supervisor, enabled: bool) -> Result<Value> {
    state
        .db
        .set_kv(MANAGEMENT, if enabled { "true" } else { "false" })?;
    Ok(json!({"agentManagement": enabled}))
}

/// Being allowed to call a connection never includes changing one: that takes
/// the owner, or a thread only the owner drives once the owner allowed it.
pub(crate) fn ensure_may_manage(state: &Supervisor, requester: AgentRequester<'_>) -> Result<()> {
    let thread = match requester {
        AgentRequester::Owner => return Ok(()),
        AgentRequester::Thread(thread) => thread,
        _ => bail!("forbidden: another device cannot manage this device's connections"),
    };
    state.ensure_owner_connections_allowed(thread)?;
    ensure!(
        !crate::grants::lineage_has_external_control(state, thread)?,
        "forbidden: managing connections is not available to shared threads, guest turns or threads others can control"
    );
    ensure!(
        !crate::sandboxes::sandbox_mode(state),
        "forbidden: managing connections is not available on an org sandbox"
    );
    ensure!(
        management_enabled(state),
        "forbidden: the owner has not let agents manage connections (Settings > Upstreams, or `pockymoe model allow --manage`)"
    );
    Ok(())
}

/// The connection with this id or name, among the ones in `all`.
pub(crate) fn pick(
    all: impl IntoIterator<Item = (Connection, bool)>,
    wanted: &str,
) -> Result<(Connection, bool)> {
    let mut matches = all
        .into_iter()
        .filter(|(c, _)| c.id == wanted || c.name.eq_ignore_ascii_case(wanted));
    let found = matches
        .next()
        .with_context(|| format!("not_found: no saved connection named {wanted}"))?;
    ensure!(
        matches.next().is_none(),
        "conflict: several connections are named {wanted}; use the id"
    );
    Ok(found)
}

async fn find(state: &Supervisor, wanted: &str) -> Result<Connection> {
    let _gate = state.upstream_gate.lock().await;
    saved::migrate(&dir(state))?;
    Ok(pick(saved::with_agent_access(&dir(state))?, wanted)?.0)
}

/// What the last test of this revision found, or null when it was never tested.
pub(crate) fn health(state: &Supervisor, c: &Connection) -> Value {
    state
        .db
        .get_kv(&format!("{HEALTH}{}", c.id))
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(|health| health["revision"] == c.revision)
        .map(|mut health| health["result"].take())
        .unwrap_or(Value::Null)
}

/// Tests a saved connection with one real request and remembers the result.
pub(crate) async fn test(state: &Supervisor, c: &Connection, model: &str) -> Diagnosis {
    let report = upstreams::diagnosis::diagnose(c, model).await;
    let row = json!({"revision": c.revision, "result": report});
    if let Err(error) = state
        .db
        .set_kv(&format!("{HEALTH}{}", c.id), &row.to_string())
    {
        tracing::warn!(%error, "could not remember a connection test");
    }
    report
}

/// A connection for the CLI: names and states, never a value that is private.
fn view(summary: &Value) -> Value {
    json!({
        "connectionId": summary["id"],
        "name": summary["name"],
        "protocol": summary["protocol"],
        "baseUrl": summary["baseUrl"],
        "authType": summary["authType"],
        "defaultModel": summary["model"],
        "hasApiKey": summary["hasApiKey"],
        "headers": summary["headers"].as_object().map(|headers| headers.keys().collect::<Vec<_>>()),
        "revision": summary["revision"],
        "callable": summary["agentAccess"],
        "checkedAt": summary["catalog"]["checkedAt"],
        "modelCount": summary["catalog"]["models"].as_array().map(Vec::len),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Fields {
    name: Option<String>,
    protocol: Option<String>,
    base_url: Option<String>,
    api_key: Option<String>,
    auth_type: Option<String>,
    model: Option<String>,
    headers: Option<BTreeMap<String, String>>,
}

fn fields(input: &Value) -> Result<Fields> {
    // The parser's message could quote a value, so it is not passed on.
    serde_json::from_value(input["fields"].clone())
        .map_err(|_| anyhow!("invalid connection fields"))
}

fn ensure_model_protocol(protocol: &str) -> Result<()> {
    ensure!(
        saved::is_model_protocol(protocol),
        "unknown API format; use {}",
        saved::PROTOCOLS.join(", ")
    );
    Ok(())
}

/// Saves, announces, and reads the models when none are known for the endpoint.
async fn store(state: &Supervisor, c: Connection, refresh: bool) -> Result<Value> {
    let mut summary = {
        let _gate = state.upstream_gate.lock().await;
        let summary = saved::upsert(&dir(state), c)?;
        connections::announce(state);
        summary
    };
    let mut result = json!({});
    if refresh || summary["catalog"].is_null() {
        let id = summary["id"].as_str().unwrap_or_default().to_owned();
        match connections::refresh_catalog(state, &id).await {
            Ok(Some(refreshed)) => summary = refreshed,
            Ok(None) => {}
            Err(error) => result["modelsError"] = json!(error.to_string()),
        }
    }
    result["connection"] = view(&summary);
    Ok(result)
}

async fn create(state: &Supervisor, input: &Value) -> Result<Value> {
    let fields = fields(input)?;
    let protocol = fields.protocol.context("an API format is required")?;
    ensure_model_protocol(&protocol)?;
    let c: Connection = serde_json::from_value(json!({
        "name": fields.name.context("a name is required")?,
        "protocol": protocol,
        "baseUrl": fields.base_url.context("a base URL is required")?,
        "apiKey": fields.api_key.context("an API key is required")?,
        "authType": fields.auth_type.unwrap_or_else(|| "api_key".into()),
        "model": fields.model.unwrap_or_default(),
        "headers": fields.headers.unwrap_or_default(),
    }))
    .map_err(|_| anyhow!("invalid connection fields"))?;
    store(state, c, false).await
}

async fn update(state: &Supervisor, input: &Value, wanted: &str) -> Result<Value> {
    let fields = fields(input)?;
    let old = find(state, wanted).await?;
    if let Some(revision) = input["revision"].as_str() {
        ensure!(
            revision == old.revision,
            "conflict: the connection changed (now revision {}); look at it again before updating",
            old.revision
        );
    }
    let mut c = old.clone();
    if let Some(protocol) = fields.protocol {
        ensure_model_protocol(&protocol)?;
        c.protocol = protocol;
    }
    c.base_url = fields.base_url.unwrap_or(c.base_url);
    c.name = fields.name.unwrap_or(c.name);
    c.auth_type = fields.auth_type.unwrap_or(c.auth_type);
    c.model = fields.model.unwrap_or(c.model);
    let moved = c.base_url != old.base_url || c.protocol != old.protocol;
    // A saved key goes only to the endpoint it was entered for, so nobody can
    // read it by pointing the connection at a server of their own.
    c.api_key = fields.api_key.unwrap_or_default();
    ensure!(
        !moved || !c.api_key.is_empty(),
        "the address or API format changed: enter the API key for it as well"
    );
    match fields.headers {
        Some(headers) => c.headers = headers,
        None => ensure!(
            !moved || old.headers.is_empty(),
            "the address or API format changed: enter the custom headers for it as well, or clear them"
        ),
    }
    let mut result = store(state, c, input["refreshModels"] == true).await?;
    let used_by: Vec<String> = {
        let root = dir(state);
        upstreams::native::HARNESSES
            .iter()
            .filter(|harness| {
                saved::binding(&root, harness)
                    .ok()
                    .flatten()
                    .is_some_and(|b| b.connection_id == old.id || b.sources.contains_key(&old.id))
                    || saved::thread_sources_of(&root, harness)
                        .is_ok_and(|sources| sources.contains_key(&old.id))
            })
            .map(|harness| (*harness).to_owned())
            .collect()
    };
    if !used_by.is_empty() {
        result["stillOnPreviousVersion"] = json!(used_by);
        result["notice"] = json!("These harnesses keep the previous version until the owner applies the connection again.");
    }
    Ok(result)
}

/// A running or idle session that loses its model with the connection.
struct Affected {
    thread: ThreadDto,
    /// It names the connection itself, not only its harness's default.
    pinned: bool,
}

struct Impact {
    plan: removal::Plan,
    plugins: Vec<&'static str>,
    text_generation: bool,
    threads: Vec<Affected>,
    templates: Vec<String>,
}

fn impact(state: &Supervisor, id: &str) -> Result<Impact> {
    let root = dir(state);
    let homes = upstreams::native::HARNESSES
        .into_iter()
        .map(|harness| (harness.to_owned(), state.upstream_home(harness)))
        .collect();
    let plan = removal::plan(&root, id, &homes)?;
    let reset: Vec<&str> = plan.harnesses_reset().collect();
    let uses = |agent: &str, model: Option<&str>| -> Option<bool> {
        let harness = agent.strip_prefix("acp:").unwrap_or(agent);
        let model = model.filter(|model| !model.is_empty() && *model != "default");
        if let Some(model) = model {
            let pinned = if harness == "deepseek" {
                serde_json::from_str::<[String; 2]>(model)
                    .is_ok_and(|[provider, _]| plan.dsh_providers.contains(&provider))
            } else {
                upstreams::thread_sources::route(model)
                    .or_else(|| upstreams::policy::route(model))
                    .is_some_and(|(source, _)| source == id)
            };
            if pinned {
                return Some(true);
            }
            if model.starts_with("pmthread-") {
                return None;
            }
        }
        reset.contains(&harness).then_some(false)
    };
    let mut threads = Vec::new();
    for thread in state.list_threads_unfiltered(None, true)? {
        // A person's profile runs on that person's own sign-ins.
        if thread.closed_at.is_some() || thread.profile_user_id.is_some() {
            continue;
        }
        let agent = thread.agent_key().unwrap_or_else(|| "codex".into());
        if let Some(pinned) = uses(&agent, thread.model.as_deref()) {
            threads.push(Affected { thread, pinned });
        }
    }
    let mut templates = Vec::new();
    for template in crate::thread_templates::list(state)?["templates"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let agent = template["agentId"].as_str().unwrap_or_default();
        if uses(agent, template["model"].as_str()) == Some(true) {
            templates.push(template["name"].as_str().unwrap_or_default().to_owned());
        }
    }
    Ok(Impact {
        plugins: state.plugins_using_connection(id)?,
        text_generation: state
            .db
            .get_kv(TEXT_GENERATION)?
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .is_some_and(|settings| settings["connectionId"] == id),
        plan,
        threads,
        templates,
    })
}

impl Impact {
    /// Old sessions, templates and call permission never keep a connection; a
    /// DSH route does once an open session runs on it.
    fn in_use(&self) -> bool {
        self.plan.in_use()
            || self.text_generation
            || self.threads.iter().any(|affected| affected.pinned)
    }
    /// What the person agreed to. Sessions come and go, so they are not part.
    fn digest(&self) -> String {
        crate::owner_trust::hash(
            json!([
                self.plan.revision,
                self.plan.dependencies,
                self.plugins,
                self.text_generation,
                self.in_use()
            ])
            .to_string(),
        )
    }
    /// Turns that would break while they run.
    fn busy(&self) -> Vec<&ThreadDto> {
        let changed: Vec<&str> = self.gated();
        self.threads
            .iter()
            .filter(|affected| affected.thread.status == "running")
            .filter(|affected| {
                let agent = affected.thread.agent_id.as_deref().unwrap_or("codex");
                affected.pinned || changed.contains(&agent)
            })
            .map(|affected| &affected.thread)
            .collect()
    }
    /// Harnesses whose own configuration changes: they must be idle.
    fn gated(&self) -> Vec<&str> {
        self.plan
            .dependencies
            .iter()
            .filter(|dependency| matches!(dependency.kind, "default" | "group"))
            .map(|dependency| dependency.harness.as_str())
            .collect()
    }
    fn view(&self, state: &Supervisor, requester: AgentRequester<'_>) -> Value {
        let mut named = Vec::new();
        let mut unnamed = 0;
        for affected in &self.threads {
            let thread = &affected.thread;
            if named.len() >= NAMED_THREADS
                || state
                    .ensure_agent_reaches_thread(requester, &thread.id)
                    .is_err()
            {
                unnamed += 1;
                continue;
            }
            named.push(json!({
                "threadId": thread.id,
                "title": thread.agent_name.as_ref().filter(|name| !name.is_empty()).unwrap_or(&thread.title),
                "harness": thread.agent_id,
                "status": thread.status,
                "pinned": affected.pinned,
            }));
        }
        let mut dependencies = json!(self.plan.dependencies);
        for dependency in dependencies.as_array_mut().into_iter().flatten() {
            // A leftover route nobody runs on is only cleaned up.
            dependency["blocking"] = json!(
                dependency["kind"] != "route"
                    || self.threads.iter().any(|affected| affected.pinned)
            );
        }
        if self.text_generation {
            dependencies.as_array_mut().unwrap().push(json!({
                "kind": "setting", "setting": "textGeneration", "action": "chooseAgain", "blocking": true,
            }));
        }
        json!({
            "connectionId": self.plan.connection_id,
            "name": self.plan.name,
            "revision": self.plan.revision,
            "inUse": self.in_use(),
            "dependencies": dependencies,
            "plugins": self.plugins,
            "threads": named,
            "moreThreads": unnamed,
            "templates": self.templates,
            "impact": self.digest(),
        })
    }
}

/// `GET /api/management/connections/{id}/removal`, and the CLI's preview.
pub(crate) async fn removal_plan(
    state: &Supervisor,
    id: &str,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    let _gate = state.upstream_gate.lock().await;
    saved::migrate(&dir(state))?;
    Ok(impact(state, id)?.view(state, requester))
}

/// Why nothing was deleted, with what the caller needs to decide.
pub(crate) struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub plan: Value,
}

pub(crate) enum Deletion {
    Done(Value),
    Refused(Refusal),
}

/// Deletes a connection. With `force`, every harness and source that uses it
/// falls back first; `agreed` is the preview the person confirmed.
pub(crate) async fn delete(
    state: &Supervisor,
    id: &str,
    force: bool,
    agreed: Option<&str>,
    requester: AgentRequester<'_>,
) -> Result<Deletion> {
    let _gate = state.upstream_gate.lock().await;
    let root = dir(state);
    saved::migrate(&root)?;
    let found = impact(state, id)?;
    let refuse = |code, message: String| {
        Ok(Deletion::Refused(Refusal {
            code,
            message,
            plan: found.view(state, requester),
        }))
    };
    if !found.plugins.is_empty() {
        let names = found.plugins.join(", ");
        return refuse(
            "plugin_connection_in_use",
            format!("The {names} plugin uses this connection. Change its connection or disable the plugin before deleting it."),
        );
    }
    if !force && found.in_use() {
        return refuse(
            "connection_in_use",
            "Connection is in use. Review what depends on it, then force the deletion to restore the defaults.".into(),
        );
    }
    if agreed.is_some_and(|agreed| agreed != found.digest()) {
        return refuse(
            "impact_changed",
            "What depends on this connection changed. Review it again before deleting.".into(),
        );
    }
    let busy = found.busy();
    if !busy.is_empty() {
        return refuse(
            "harness_busy",
            format!(
                "{} running session(s) still need this connection. Nothing was changed; wait for them or stop them first.",
                busy.len()
            ),
        );
    }
    let gated = found.gated();
    let mut guards = Vec::new();
    let maintenance = state.maintenance_gate.clone().try_read_owned();
    for harness in &gated {
        match state.harness_gate(harness).try_write_owned() {
            Ok(guard) => guards.push(guard),
            Err(_) => break,
        }
    }
    if maintenance.is_err() || guards.len() != gated.len() {
        return refuse(
            "harness_busy",
            "A harness that uses this connection is busy. Nothing was changed; try again when it is idle.".into(),
        );
    }
    // An idle DSH reads its new files at once; a busy one on its next start.
    let routed = found
        .plan
        .dependencies
        .iter()
        .any(|dependency| dependency.kind == "route");
    let dsh = routed
        .then(|| state.harness_gate("deepseek").try_write_owned().ok())
        .flatten();
    let mut restarted = 0;
    for harness in gated
        .iter()
        .copied()
        .chain(dsh.is_some().then_some("deepseek"))
    {
        restarted += state.restart_harness(harness).await?;
    }
    let homes = upstreams::native::HARNESSES
        .into_iter()
        .map(|harness| (harness.to_owned(), state.upstream_home(harness)))
        .collect();
    let done = removal::execute(&root, id, &homes)?;
    for harness in ["codex", "claude"] {
        state.interaction.model_routes.retain_sources(
            &root,
            harness,
            &saved::thread_sources_of(&root, harness)?,
        );
    }
    for dependency in &done.dependencies {
        state.invalidate_models(&dependency.harness).await;
    }
    connections::announce(state);
    state.db.with(|conn| {
        conn.execute("DELETE FROM kv WHERE key=?1", [format!("{HEALTH}{id}")])?;
        Ok(())
    })?;
    let mut result = found.view(state, requester);
    let fields = result.as_object_mut().unwrap();
    for stale in ["impact", "inUse"] {
        fields.remove(stale);
    }
    result["ok"] = json!(true);
    result["deleted"] = json!(true);
    result["dependencies"] = json!(done.dependencies);
    result["restartedSessions"] = json!(restarted);
    Ok(Deletion::Done(result))
}

/// Runs the management operations of the local CLI.
pub(crate) async fn cli(
    state: &Arc<Supervisor>,
    input: &Value,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    let operation = input["operation"].as_str().unwrap_or("");
    let wanted = || {
        input["connectionId"]
            .as_str()
            .context("connection required")
    };
    if operation == "modelTest" {
        // Whoever may call a connection may pay for one request to it.
        let c = if ensure_may_manage(state, requester).is_ok() {
            find(state, wanted()?).await?
        } else {
            crate::model_proxy::connection(state, requester, wanted()?).await?
        };
        let report = test(state, &c, input["model"].as_str().unwrap_or("")).await;
        let mut result = json!(report);
        result["connectionId"] = json!(c.id);
        result["name"] = json!(c.name);
        return Ok(result);
    }
    if operation == "modelManagement" {
        ensure!(
            requester == AgentRequester::Owner,
            "forbidden: only the computer's owner decides whether agents can manage connections"
        );
        return set_management(
            state,
            input["enabled"].as_bool().context("enabled required")?,
        );
    }
    ensure_may_manage(state, requester)?;
    let result = match operation {
        "modelCreate" => create(state, input).await,
        "modelUpdate" => update(state, input, wanted()?).await,
        "modelDelete" => {
            let c = find(state, wanted()?).await?;
            match delete(state, &c.id, input["force"] == true, None, requester).await? {
                Deletion::Done(result) => Ok(result),
                Deletion::Refused(refusal) => Ok(json!({
                    "deleted": false, "code": refusal.code, "message": refusal.message, "plan": refusal.plan,
                })),
            }
        }
        "modelAccess" => {
            let enabled = input["enabled"].as_bool().context("enabled required")?;
            let c = find(state, wanted()?).await?;
            let _gate = state.upstream_gate.lock().await;
            let summary = saved::set_agent_access(&dir(state), &c.id, enabled)?;
            Ok(json!({"id": c.id, "name": c.name, "agentAccess": summary["agentAccess"]}))
        }
        "modelSync" => sync(state, input, wanted()?, requester).await,
        _ => bail!("unknown model operation"),
    }?;
    if let AgentRequester::Thread(thread) = requester {
        tracing::info!(thread, operation, "an agent managed saved connections");
    }
    Ok(result)
}

fn conflict(local: &str, remote: &str, device: &str) -> Value {
    json!({
        "synced": false, "code": "sync_conflict", "deviceId": device,
        "localRevision": local, "remoteRevision": remote,
        "message": "Both devices have this connection at different revisions. Use --replace to overwrite the target's copy.",
    })
}

/// Copies one connection between two devices of the same owner. The target
/// keeps its defaults, and agents there cannot call the copy until allowed.
async fn sync(
    state: &Supervisor,
    input: &Value,
    wanted: &str,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    let replace = input["replace"] == true;
    let (device, outgoing) = match (input["fromDevice"].as_str(), input["toDevice"].as_str()) {
        (Some(device), None) => (device, false),
        (None, Some(device)) => (device, true),
        _ => bail!("choose one device: --from-device or --to-device"),
    };
    let device = peer_send::remote_device(state, device).await?;
    let own = connections::verified_device(state)?;
    ensure!(own != device, "the source and target devices must differ");
    if !outgoing {
        let offer = ask(
            state,
            &device,
            json!({"action": "authorize", "connection": wanted}),
        )
        .await?;
        let pull = Transfer::read(&offer)?;
        return pull_from(state, &device, pull, replace).await;
    }
    let c = find(state, wanted).await?;
    let token =
        connections::issue_device_grant(state, &c, &device, requester == AgentRequester::Owner)?;
    let mut result = ask(
        state,
        &device,
        json!({"action": "offer", "id": c.id, "revision": c.revision, "token": token, "replace": replace}),
    )
    .await?;
    if result["code"] == "sync_conflict" {
        // Seen from here, the copy over there is the remote one.
        result = conflict(
            &c.revision,
            result["localRevision"].as_str().unwrap_or_default(),
            &device,
        );
    }
    result["deviceId"] = json!(device);
    result["name"] = json!(c.name);
    Ok(result)
}

async fn ask(state: &Supervisor, device: &str, body: Value) -> Result<Value> {
    match peer_link::request_json(state, device, "/api/peer/model-sync", &body).await {
        Err(error)
            if matches!(
                error.downcast_ref::<peer_link::PeerError>(),
                Some(peer_link::PeerError::Remote {
                    status: 404 | 405,
                    ..
                })
            ) =>
        {
            bail!("that device runs an older version; update it, or synchronize from the Web")
        }
        answer => answer,
    }
}

struct Transfer {
    id: String,
    revision: String,
    token: String,
}

impl Transfer {
    fn read(value: &Value) -> Result<Self> {
        let field = |name: &str| {
            value[name]
                .as_str()
                .map(str::to_owned)
                .with_context(|| format!("the device returned no {name}"))
        };
        Ok(Self {
            id: field("id")?,
            revision: field("revision")?,
            token: field("token")?,
        })
    }
}

async fn pull_from(
    state: &Supervisor,
    source: &str,
    transfer: Transfer,
    replace: bool,
) -> Result<Value> {
    let local = {
        let _gate = state.upstream_gate.lock().await;
        saved::migrate(&dir(state))?;
        saved::get(&dir(state), &transfer.id).ok()
    };
    if let Some(local) = &local {
        if local.revision == transfer.revision {
            return Ok(
                json!({"synced": true, "upToDate": true, "deviceId": source, "revision": local.revision, "name": local.name}),
            );
        }
        if !replace {
            return Ok(conflict(&local.revision, &transfer.revision, source));
        }
    }
    let summary = connections::pull(
        state,
        source,
        &transfer.id,
        &transfer.revision,
        &transfer.token,
        local.as_ref().map(|local| local.revision.as_str()),
    )
    .await
    .map_err(|(_, Json(error))| {
        anyhow!(
            "{}",
            error["message"]
                .as_str()
                .unwrap_or("synchronization failed")
                .to_owned()
        )
    })?;
    Ok(json!({
        "synced": true, "upToDate": false, "deviceId": source, "name": summary["name"],
        "revision": summary["revision"], "replaced": local.is_some(), "connection": view(&summary),
    }))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum PeerSync {
    /// The caller wants to copy a connection of this device.
    Authorize { connection: String },
    /// The caller offers one of its connections to this device.
    Offer {
        id: String,
        revision: String,
        token: String,
        #[serde(default)]
        replace: bool,
    },
}

/// `POST /api/peer/model-sync`: another device of the same owner asks without a
/// browser. This device takes part only while its own owner switch is on.
pub(crate) async fn peer_sync(
    State(state): State<Arc<Supervisor>>,
    Extension(peer): Extension<PeerCaller>,
    Extension(_): Extension<EncryptedOwnerRequest>,
    Json(input): Json<PeerSync>,
) -> Result<Json<Value>, ApiErr> {
    peer_api::ensure_peer_access(&state, &peer.device_id, None)?;
    state.ensure_peer_reaches_device().map_err(map_err)?;
    peer.ensure_source_private()?;
    let run = async {
        ensure!(
            management_enabled(&state) && !crate::sandboxes::sandbox_mode(&state),
            "forbidden: that device's owner has not let agents and other devices manage its connections (its Settings > Upstreams, or `pockymoe model allow --manage` there)"
        );
        match input {
            PeerSync::Authorize { connection } => {
                let c = find(&state, &connection).await?;
                let token = connections::issue_device_grant(&state, &c, &peer.device_id, false)?;
                Ok(json!({"id": c.id, "name": c.name, "revision": c.revision, "token": token}))
            }
            PeerSync::Offer {
                id,
                revision,
                token,
                replace,
            } => {
                let transfer = Transfer {
                    id,
                    revision,
                    token,
                };
                pull_from(&state, &peer.device_id, transfer, replace).await
            }
        }
    };
    run.await.map(Json).map_err(map_err)
}

#[cfg(test)]
#[path = "model_admin_tests.rs"]
mod tests;
