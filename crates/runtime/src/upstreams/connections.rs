//! Shared device-local API connections. Saving never writes harness configuration.
use super::*;
use anyhow::ensure;

const MASK: &str = "[stored privately]";
// Reasoning models may spend output tokens before emitting even a short OK.
// A probe still asks for a tiny response, but must leave room for that work.
pub const CONNECTION_PROBE_MAX_TOKENS: usize = 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Connection {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "api_key_auth")]
    pub auth_type: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub revision: String,
    // Provider-owned fragments only, retained on migration and never sent in catalog metadata.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harness_configs: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_harness: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context_windows: BTreeMap<String, i64>,
    /// Owner-declared input capabilities per model ID (e.g. `{"my-vlm": ["text", "image"]}`).
    /// Overrides upstream discovery and the shared catalog; absent falls back to them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_inputs: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_policies: BTreeMap<String, policy::ModelPolicy>,
    /// What the upstream declared about itself when last inspected. Owned by
    /// the Supervisor: clients cannot supply it, and it is not synchronized.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<Catalog>,
}
/// Upstream metadata gathered from the endpoint, not entered by the user.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub checked_at: String,
    /// Wire formats the endpoint serves with this credential, in `PROTOCOLS` order.
    #[serde(default)]
    pub protocols: Vec<String>,
    #[serde(default)]
    pub models: Vec<DiscoveredModel>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}
impl Catalog {
    pub fn model(&self, id: &str) -> Option<&DiscoveredModel> {
        self.models.iter().find(|m| m.id == id).or_else(|| {
            self.models
                .iter()
                .find(|m| m.aliases.iter().any(|a| a == id))
        })
    }
}
pub const PROTOCOLS: [&str; 4] = ["openai_chat", "openai_responses", "anthropic", "gemini"];
/// Credentials for the Plane plugin (docs/plane.md): the Plane REST API (key in
/// `X-API-Key`) and the Plane-Slack bridge's event feed (bearer token). They
/// speak no model format: no harness, model discovery or agent access uses them.
pub const PLANE_PROTOCOLS: [&str; 2] = ["plane_api", "plane_feed"];
pub fn is_model_protocol(protocol: &str) -> bool {
    PROTOCOLS.contains(&protocol)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
    pub connection_id: String,
    pub profile_id: String,
    pub model: String,
    pub revision: String,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connections {
    #[serde(default)]
    connections: Vec<Connection>,
    #[serde(default)]
    bindings: BTreeMap<String, Binding>,
    #[serde(default)]
    migrated: Vec<String>,
    #[serde(default)]
    applied: BTreeMap<String, Binding>,
    #[serde(default)]
    backup_bindings: BTreeMap<String, Option<Binding>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    routes: BTreeMap<String, Connection>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    thread_sources: BTreeMap<String, BTreeMap<String, String>>,
    /// Connections the owner lets this device's agents call (`agent_proxy`).
    /// Kept beside the connections, not in them: it is this device's decision,
    /// is never synchronized, and older versions can still read the file.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    agent_access: BTreeSet<String>,
}
impl Connections {
    fn prune_routes(&mut self) {
        let used: BTreeSet<_> = self
            .bindings
            .values()
            .chain(self.backup_bindings.values().flatten())
            .map(|binding| &binding.sources)
            .chain(self.thread_sources.values())
            .flatten()
            .map(|(id, revision)| format!("{id}/{revision}"))
            .collect();
        self.routes.retain(|key, _| used.contains(key));
    }
    fn summary(&self, c: &Connection) -> Value {
        let mut summary = c.summary();
        summary["agentAccess"] = json!(self.agent_access.contains(&c.id));
        summary
    }
}
fn read(dir: &Path) -> Result<Connections> {
    match std::fs::read(dir.join("connections.json")) {
        Ok(data) => serde_json::from_slice(&data).context("Unable to read saved connections"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Connections::default()),
        Err(e) => Err(e.into()),
    }
}
fn write(dir: &Path, store: &Connections) -> Result<()> {
    private_write(
        &dir.join("connections.json"),
        &serde_json::to_vec_pretty(store)?,
    )
}
impl Connection {
    pub fn summary(&self) -> Value {
        json!({"id":self.id,"name":self.name,"protocol":self.protocol,"baseUrl":self.base_url,
            "authType":self.auth_type,"model":self.model,"headers":self.headers.keys().map(|k|(k,MASK)).collect::<BTreeMap<_,_>>(),
            "hasApiKey":!self.api_key.is_empty(),"revision":self.revision,"local":true,"sources":[],"legacyHarness":self.legacy_harness,
            "modelInputs":self.model_inputs,"modelPolicies":self.model_policies,"catalog":self.catalog,
            "dshDefaults":policy::dsh_defaults(self)})
    }
    pub fn metadata(&self) -> Value {
        json!({"id":self.id,"name":self.name,"protocol":self.protocol,"revision":self.revision})
    }
    pub fn validate(&self) -> Result<()> {
        ensure_protocol(&self.protocol)?;
        for (harness, rules) in &self.model_policies {
            ensure!(
                is_model_protocol(&self.protocol),
                "A model connection is required"
            );
            rules.validate(harness)?;
        }
        if !is_model_protocol(&self.protocol) {
            return self.validate_plane();
        }
        if self.name.trim().is_empty()
            || self.name.len() > 120
            || self.name.chars().any(char::is_control)
        {
            bail!("A connection name is required (maximum 120 bytes)");
        }
        if self.model.len() > 200 || self.model.chars().any(char::is_control) {
            bail!("Invalid model identifier");
        }
        if self.api_key.trim().is_empty()
            || self.api_key.len() > 8192
            || self.api_key.chars().any(char::is_control)
        {
            bail!("Provide a valid API key");
        }
        if !["api_key", "bearer"].contains(&self.auth_type.as_str()) {
            bail!("Invalid authentication type");
        }
        let u = url::Url::parse(&self.base_url).map_err(|_| anyhow!("Invalid upstream URL"))?;
        if u.scheme() != "https"
            && !(u.scheme() == "http"
                && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
        {
            bail!("Use HTTPS for upstreams (HTTP is allowed for local services)");
        }
        if u.host_str().is_none()
            || !u.username().is_empty()
            || u.password().is_some()
            || u.query().is_some()
            || u.fragment().is_some()
        {
            bail!("Upstream URL must not contain credentials, query parameters or fragments");
        }
        if self.headers.len() > 32 {
            bail!("Too many custom headers");
        }
        for (k, v) in &self.headers {
            let key = k.to_ascii_lowercase();
            if k.len() > 128
                || v.len() > 8192
                || v.chars().any(char::is_control)
                || reqwest::header::HeaderName::from_bytes(k.as_bytes()).is_err()
                || matches!(
                    key.as_str(),
                    "authorization"
                        | "x-api-key"
                        | "x-goog-api-key"
                        | "host"
                        | "content-length"
                        | "connection"
                        | "transfer-encoding"
                        | "cookie"
                        | "proxy-authorization"
                )
                || key.starts_with("x-rcd-")
            {
                bail!("Invalid or reserved custom header");
            }
        }
        if self
            .context_windows
            .values()
            .any(|v| *v < 1 || *v > 100_000_000)
        {
            bail!("Invalid context window");
        }
        if self.model_inputs.len() > 200 {
            bail!("Too many model capability overrides");
        }
        for (model_id, modalities) in &self.model_inputs {
            if model_id.trim().is_empty()
                || model_id.len() > 200
                || model_id.chars().any(char::is_control)
            {
                bail!("Invalid model identifier in modelInputs");
            }
            if modalities.is_empty()
                || modalities.len() > 8
                || !modalities.iter().all(|m| {
                    pockymoe_protocol::pricing::INPUT_MODALITIES
                        .contains(&m.trim().to_ascii_lowercase().as_str())
                })
            {
                bail!("Invalid input modalities in modelInputs");
            }
        }
        for (h, cfg) in &self.harness_configs {
            let mut p = self.profile(h, "validation", "model")?;
            p.settings_config = cfg.clone();
            provider_config::validate_config(&p)?;
        }
        Ok(())
    }
    fn validate_plane(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.len() > 120
            || self.name.chars().any(char::is_control)
        {
            bail!("A connection name is required (maximum 120 bytes)");
        }
        if self.api_key.trim().is_empty()
            || self.api_key.len() > 4096
            || self
                .api_key
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            bail!("Provide a valid key: one line, no spaces");
        }
        ensure!(
            self.model.is_empty()
                && self.headers.is_empty()
                && self.harness_configs.is_empty()
                && self.context_windows.is_empty()
                && self.model_inputs.is_empty(),
            "Plane connections have no model or custom headers"
        );
        crate::plugins::plane::source::validate_origin(
            &self.base_url,
            self.protocol == "plane_api",
        )?;
        Ok(())
    }
    /// The saved protocol, then the other formats the upstream was seen to serve.
    pub fn protocols(&self) -> Vec<&str> {
        let mut out = vec![self.protocol.as_str()];
        for p in self.catalog.iter().flat_map(|c| &c.protocols) {
            if !out.contains(&p.as_str()) {
                out.push(p);
            }
        }
        out
    }
    /// The wire format a harness uses with this connection: the saved protocol
    /// when the harness speaks it, otherwise another format the upstream serves.
    pub fn protocol_for(&self, harness: &str) -> Option<&str> {
        let protocols = self.protocols();
        // DSH reads Responses too, but keeps its Chat Completions or Messages route
        // whenever the upstream serves one: Responses only for a Responses-only upstream.
        protocols
            .iter()
            .copied()
            .find(|p| speaks(harness, p) && !(harness == "deepseek" && *p == "openai_responses"))
            .or_else(|| protocols.into_iter().find(|p| speaks(harness, p)))
    }
    pub fn compatible(&self, harness: &str) -> bool {
        self.protocol_for(harness).is_some()
    }
    pub fn validate_application(&self, harness: &str) -> Result<()> {
        ensure!(
            self.compatible(harness),
            "Connection protocol is incompatible with the selected harness"
        );
        ensure!(
            harness != "grok" || self.headers.is_empty(),
            "Grok does not support custom HTTP headers; use this connection with another consumer"
        );
        Ok(())
    }
    pub fn profile(&self, harness: &str, id: &str, model: &str) -> Result<Profile> {
        // Native fragments from another harness must never be projected into this one.
        if !["codex", "claude", "gemini", "grok", "deepseek"].contains(&harness) {
            bail!("Unknown harness");
        }
        let mut cfg = self
            .harness_configs
            .get(harness)
            .cloned()
            .unwrap_or_else(|| json!({}));
        // Remove the migrated header representation before projecting the canonical map.
        if let Some(env) = cfg.get_mut("env").and_then(Value::as_object_mut) {
            env.remove("ANTHROPIC_CUSTOM_HEADERS");
            env.remove("GEMINI_CLI_CUSTOM_HEADERS");
        }
        if let Some(provider) = cfg.get_mut("provider").and_then(Value::as_object_mut) {
            provider.remove("http_headers");
        }
        if let Some(object) = cfg.as_object_mut() {
            object.remove("headers");
        }
        if !self.headers.is_empty() {
            match harness {
                "claude" | "gemini" => {
                    if cfg.get("env").is_none() {
                        cfg["env"] = json!({});
                    }
                    cfg["env"][if harness == "claude" {
                        "ANTHROPIC_CUSTOM_HEADERS"
                    } else {
                        "GEMINI_CLI_CUSTOM_HEADERS"
                    }] = json!(self
                        .headers
                        .iter()
                        .map(|(k, v)| format!("{k}: {v}"))
                        .collect::<Vec<_>>()
                        .join("\n"));
                }
                "deepseek" => cfg["headers"] = json!(self.headers),
                "codex" => {
                    if cfg.get("provider").is_none() {
                        cfg["provider"] = json!({});
                    }
                    cfg["provider"]["http_headers"] = json!(self.headers);
                }
                _ => {}
            }
        }
        Ok(Profile {
            curated: false,
            id: id.into(),
            name: self.name.clone(),
            harness: harness.into(),
            base_url: self.base_url.clone(),
            api_key: self.api_key.clone(),
            auth_type: self.auth_type.clone(),
            model: if model.is_empty() {
                self.model.clone()
            } else {
                model.into()
            },
            api_type: match self.protocol_for(harness).unwrap_or(&self.protocol) {
                "openai_chat" => "chat_completions",
                "anthropic" => "anthropic",
                _ => "responses",
            }
            .into(),
            // What the upstream declares for the model wins over a window
            // carried over from an imported native configuration.
            context_window: self
                .catalog
                .as_ref()
                .and_then(|c| c.model(if model.is_empty() { &self.model } else { model }))
                .and_then(|m| m.context_window)
                .or_else(|| self.context_windows.get(harness).copied())
                .unwrap_or_else(context_window),
            settings_config: cfg,
            sort_index: 0,
            revision: None,
            live_revision: None,
            // DSH declares every model natively, with its facts.
            models: match (harness, &self.catalog) {
                ("deepseek", Some(c)) => c.models.clone(),
                _ => Vec::new(),
            },
        })
    }
    pub fn discovery_profile(&self) -> Result<Profile> {
        self.validate()?;
        self.profile(
            match self.protocol.as_str() {
                "anthropic" => "claude",
                "gemini" => "gemini",
                "openai_chat" => "deepseek",
                _ => "codex",
            },
            "",
            if self.model.is_empty() {
                "discovery"
            } else {
                &self.model
            },
        )
    }
}
/// Native adapters' wire formats; see docs/upstream-connections.md.
fn speaks(harness: &str, protocol: &str) -> bool {
    matches!(
        (protocol, harness),
        ("openai_responses", "codex" | "grok")
            | ("openai_responses", "deepseek")
            | ("openai_chat", "grok" | "deepseek")
            | ("anthropic", "claude" | "deepseek")
            | ("gemini", "gemini")
    )
}
fn ensure_protocol(p: &str) -> Result<()> {
    if !PROTOCOLS.contains(&p) && !PLANE_PROTOCOLS.contains(&p) {
        bail!("Unsupported connection protocol");
    }
    Ok(())
}
fn from_profile(p: &Profile) -> Connection {
    let mut config = p.settings_config.clone();
    provider_config::strip_basic_auth(&mut config);
    Connection {
        id: p.id.clone(),
        name: p.name.clone(),
        protocol: match p.harness.as_str() {
            "claude" => "anthropic",
            "gemini" => "gemini",
            _ => match p.api_type.as_str() {
                "chat_completions" => "openai_chat",
                "anthropic" => "anthropic",
                _ => "openai_responses",
            },
        }
        .into(),
        base_url: p.base_url.clone(),
        api_key: p.api_key.clone(),
        auth_type: p.auth_type.clone(),
        model: p.model.clone(),
        headers: provider_config::headers(p).into_iter().collect(),
        revision: uuid::Uuid::new_v4().to_string(),
        harness_configs: BTreeMap::from([(p.harness.clone(), config)]),
        legacy_harness: Some(p.harness.clone()),
        context_windows: BTreeMap::from([(p.harness.clone(), p.context_window)]),
        model_inputs: BTreeMap::new(),
        model_policies: BTreeMap::new(),
        catalog: None,
    }
}
/// Caller serializes mutations with Supervisor.upstream_gate. Never touches native files.
pub fn migrate(dir: &Path) -> Result<()> {
    removal::recover(dir)?;
    let mut store = read(dir)?;
    let old = load(dir)?;
    let mut changed = false;
    for p in old.profiles {
        if store.migrated.contains(&p.id) {
            continue;
        }
        let c = from_profile(&p);
        if !store.connections.iter().any(|v| v.id == c.id) {
            if old.active.get(&p.harness) == Some(&p.id) {
                store
                    .bindings
                    .entry(p.harness.clone())
                    .or_insert_with(|| Binding {
                        sources: BTreeMap::new(),
                        connection_id: c.id.clone(),
                        profile_id: p.id.clone(),
                        model: p.model.clone(),
                        revision: c.revision.clone(),
                    });
            }
            store.connections.push(c);
        }
        store.migrated.push(p.id);
        changed = true;
    }
    if changed {
        write(dir, &store)?;
    }
    Ok(())
}
pub fn list(dir: &Path) -> Result<Value> {
    let s = read(dir)?;
    Ok(
        json!({"connections":s.connections.iter().map(|c| s.summary(c)).collect::<Vec<_>>(),"bindings":effective_bindings(dir,&s)?,"threadSources":s.thread_sources}),
    )
}
/// The id of the first saved model connection in a `list` result.
pub fn first_model_connection(list: &Value) -> Option<String> {
    list["connections"]
        .as_array()?
        .iter()
        .find(|c| c["protocol"].as_str().is_some_and(is_model_protocol))?["id"]
        .as_str()
        .map(str::to_owned)
}
pub fn metadata(dir: &Path) -> Result<Value> {
    Ok(json!(read(dir)?
        .connections
        .iter()
        .map(Connection::metadata)
        .collect::<Vec<_>>()))
}
/// Every saved connection, with its credentials (device-local use only).
pub fn with_all(dir: &Path) -> Result<Vec<Connection>> {
    Ok(read(dir)?.connections)
}
pub fn get(dir: &Path, id: &str) -> Result<Connection> {
    read(dir)?
        .connections
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| anyhow!("Connection not found"))
}
pub fn prepare(dir: &Path, mut c: Connection) -> Result<Connection> {
    if !c.id.is_empty() {
        uuid::Uuid::parse_str(&c.id).map_err(|_| anyhow!("Invalid connection ID"))?;
        let old = get(dir, &c.id)?;
        if c.revision != old.revision {
            bail!("Connection edit conflict: reload before saving");
        }
        if c.base_url == old.base_url && c.protocol == old.protocol {
            if c.api_key.is_empty() {
                c.api_key = old.api_key.clone();
            }
            for (k, v) in &mut c.headers {
                if v == MASK {
                    *v = old
                        .headers
                        .get(k)
                        .cloned()
                        .ok_or_else(|| anyhow!("Enter the custom header value"))?;
                }
            }
        }
        // API clients cannot overwrite hidden native fragments.
        c.harness_configs = old.harness_configs.clone();
        c.legacy_harness = old.legacy_harness.clone();
        c.context_windows = old.context_windows.clone();
        // Metadata describes one endpoint as one credential sees it.
        c.catalog = old.catalog.clone().filter(|_| same_endpoint(&c, &old));
    } else if !c.harness_configs.is_empty()
        || c.legacy_harness.is_some()
        || !c.context_windows.is_empty()
    {
        bail!("Native fragments cannot be supplied when adding a connection");
    }
    if c.headers.values().any(|v| v == MASK) {
        bail!("Enter custom header values for the new endpoint");
    }
    if c.id.is_empty() {
        c.catalog = None;
    }
    c.validate()?;
    c.model_inputs = c
        .model_inputs
        .into_iter()
        .map(|(model_id, modalities)| {
            let normalized = pockymoe_protocol::pricing::normalize_input_modalities(
                modalities.iter().map(String::as_str),
            );
            (model_id.trim().to_string(), normalized)
        })
        .collect();
    Ok(c)
}

/// Overlay owner-declared model input overrides on top of discovered/catalog
/// facts so explicit choices always win.
pub(crate) fn apply_model_inputs(
    models: &mut Vec<DiscoveredModel>,
    overrides: &BTreeMap<String, Vec<String>>,
) {
    for (id, raw_input) in overrides {
        let normalized = pockymoe_protocol::pricing::normalize_input_modalities(
            raw_input.iter().map(String::as_str),
        );
        if normalized.is_empty() {
            continue;
        }
        if let Some(existing) = models
            .iter_mut()
            .find(|m| m.id == *id || m.aliases.iter().any(|a| a == id))
        {
            existing.input = normalized;
        } else {
            models.push(DiscoveredModel {
                id: id.clone(),
                name: id.clone(),
                input: normalized,
                ..Default::default()
            });
        }
    }
}

/// Update one model's owner-declared input modalities on a saved connection,
/// preserving its revision if nothing actually changed.
pub fn set_model_input(
    dir: &Path,
    id: &str,
    model: &str,
    input: Option<Vec<String>>,
) -> Result<Connection> {
    let model = model.trim();
    ensure!(
        !model.is_empty() && model.len() <= 200 && !model.chars().any(char::is_control),
        "Invalid model identifier"
    );
    let mut s = read(dir)?;
    let c = s
        .connections
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow!("Connection not found"))?;
    let next = input.map(|raw| {
        pockymoe_protocol::pricing::normalize_input_modalities(raw.iter().map(String::as_str))
    });
    let changed = match next {
        Some(modalities) => {
            ensure!(!modalities.is_empty(), "Invalid input modalities");
            c.model_inputs.get(model) != Some(&modalities) && {
                c.model_inputs.insert(model.to_string(), modalities);
                true
            }
        }
        None => c.model_inputs.remove(model).is_some(),
    };
    c.validate()?;
    if changed {
        c.revision = uuid::Uuid::new_v4().to_string();
        let saved = c.clone();
        write(dir, &s)?;
        return Ok(saved);
    }
    Ok(c.clone())
}
fn same_endpoint(a: &Connection, b: &Connection) -> bool {
    a.base_url == b.base_url
        && a.protocol == b.protocol
        && a.api_key == b.api_key
        && a.auth_type == b.auth_type
        && a.headers == b.headers
}
/// Records freshly gathered metadata unless the connection changed meanwhile.
pub fn set_catalog(dir: &Path, id: &str, revision: &str, catalog: Catalog) -> Result<Value> {
    let mut s = read(dir)?;
    let c = s
        .connections
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow!("Connection not found"))?;
    if c.revision != revision {
        bail!("Connection edit conflict: reload before saving");
    }
    c.catalog = Some(catalog);
    let c = c.clone();
    write(dir, &s)?;
    Ok(s.summary(&c))
}
pub fn upsert(dir: &Path, c: Connection) -> Result<Value> {
    let mut c = prepare(dir, c)?;
    let mut s = read(dir)?;
    if c.id.is_empty() {
        c.id = uuid::Uuid::new_v4().to_string();
    }
    c.revision = uuid::Uuid::new_v4().to_string();
    s.connections.retain(|v| v.id != c.id);
    s.connections.push(c.clone());
    write(dir, &s)?;
    Ok(s.summary(&c))
}
/// Everything on this device that refers to one connection.
pub(super) struct Uses {
    pub name: String,
    pub revision: String,
    /// Harnesses whose default is this connection.
    pub defaults: BTreeSet<String>,
    /// Harnesses whose default groups this connection with another primary one.
    pub groups: BTreeSet<String>,
    /// Harnesses that offer it as an extra source for single threads.
    pub thread_sources: BTreeSet<String>,
    /// Native profiles generated from it, including earlier applications.
    pub consumers: BTreeSet<String>,
    /// Backups that would bring it back when restored.
    pub backups: BTreeSet<String>,
}
pub(super) fn uses(dir: &Path, id: &str) -> Result<Uses> {
    let s = read(dir)?;
    let connection = s
        .connections
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| anyhow!("Connection not found"))?;
    let old = load(dir)?;
    let bindings = effective_bindings(dir, &s)?;
    let harnesses = |keep: &dyn Fn(&Binding) -> bool| -> BTreeSet<String> {
        bindings
            .iter()
            .filter(|(_, binding)| keep(binding))
            .map(|(harness, _)| harness.clone())
            .collect()
    };
    let consumers: BTreeSet<String> = old
        .profiles
        .iter()
        .filter(|p| {
            p.id == id
                || s.applied
                    .get(&p.id)
                    .is_some_and(|binding| binding.connection_id == id)
        })
        .map(|p| p.id.clone())
        .collect();
    let refers =
        |binding: &Binding| binding.connection_id == id || binding.sources.contains_key(id);
    let backups = old
        .backups
        .iter()
        .filter(|backup| {
            backup
                .active
                .as_ref()
                .is_some_and(|active| consumers.contains(active))
                || s.backup_bindings
                    .get(&backup.id)
                    .and_then(Option::as_ref)
                    .is_some_and(refers)
        })
        .map(|backup| backup.id.clone())
        .collect();
    Ok(Uses {
        name: connection.name.clone(),
        revision: connection.revision.clone(),
        defaults: harnesses(&|binding| binding.connection_id == id),
        groups: harnesses(&|binding| {
            binding.connection_id != id && binding.sources.contains_key(id)
        }),
        thread_sources: s
            .thread_sources
            .iter()
            .filter(|(_, sources)| sources.contains_key(id))
            .map(|(harness, _)| harness.clone())
            .collect(),
        consumers,
        backups,
    })
}
/// `connections.json` once the connection and everything in `uses` is gone.
pub(super) fn without_connection(dir: &Path, id: &str, uses: &Uses) -> Result<String> {
    let mut s = read(dir)?;
    s.connections.retain(|c| c.id != id);
    s.agent_access.remove(id);
    s.bindings.retain(|_, binding| binding.connection_id != id);
    s.applied.retain(|_, binding| binding.connection_id != id);
    for binding in s.bindings.values_mut().chain(s.applied.values_mut()) {
        binding.sources.remove(id);
    }
    s.backup_bindings
        .retain(|backup, _| !uses.backups.contains(backup));
    for sources in s.thread_sources.values_mut() {
        sources.remove(id);
    }
    s.prune_routes();
    Ok(serde_json::to_string_pretty(&s)?)
}
/// The connection behind each DSH provider Pockymoe wrote.
pub fn dsh_providers(dir: &Path) -> Result<BTreeMap<String, String>> {
    let s = read(dir)?;
    let old = load(dir)?;
    let active = old.active.get("deepseek");
    Ok(old
        .profiles
        .iter()
        .filter(|p| p.harness == "deepseek")
        // The official entry has one endpoint: the active profile's.
        .filter(|p| p.api_type != "anthropic" || active == Some(&p.id))
        .filter_map(|p| {
            let connection = match s.applied.get(&p.id) {
                Some(binding) => &binding.connection_id,
                None => &s.connections.iter().find(|c| c.id == p.id)?.id,
            };
            Some((selected_provider(p), connection.clone()))
        })
        .collect())
}
/// The extra thread sources of `harness`, by connection id and revision.
pub fn thread_sources_of(dir: &Path, harness: &str) -> Result<BTreeMap<String, String>> {
    Ok(read(dir)?
        .thread_sources
        .remove(harness)
        .unwrap_or_default())
}
/// Lets this device's agents call the connection, or stops them.
pub fn set_agent_access(dir: &Path, id: &str, enabled: bool) -> Result<Value> {
    let mut s = read(dir)?;
    let c = s
        .connections
        .iter()
        .find(|c| c.id == id)
        .cloned()
        .ok_or_else(|| anyhow!("Connection not found"))?;
    ensure!(
        !enabled || is_model_protocol(&c.protocol),
        "This connection is not a model API; agents cannot call it"
    );
    if enabled {
        s.agent_access.insert(c.id.clone());
    } else {
        s.agent_access.remove(&c.id);
    }
    write(dir, &s)?;
    Ok(s.summary(&c))
}
/// Every saved model connection with whether agents may call it. Plane
/// connections are not model APIs and never reach the model proxy.
pub fn with_agent_access(dir: &Path) -> Result<Vec<(Connection, bool)>> {
    let s = read(dir)?;
    Ok(s.connections
        .iter()
        .filter(|c| is_model_protocol(&c.protocol))
        .map(|c| (c.clone(), s.agent_access.contains(&c.id)))
        .collect())
}
/// Forgets a connection nothing on this device uses. `removal` also handles
/// the ones in use.
pub fn remove(dir: &Path, id: &str) -> Result<()> {
    let mut s = read(dir)?;
    if s.thread_sources
        .values()
        .any(|sources| sources.contains_key(id))
        || effective_bindings(dir, &s)?
            .values()
            .any(|v| v.connection_id == id || v.sources.contains_key(id))
    {
        bail!("Connection is in use by a harness");
    }
    s.connections.retain(|c| c.id != id);
    s.agent_access.remove(id);
    write(dir, &s)
}
pub fn binding(dir: &Path, harness: &str) -> Result<Option<Binding>> {
    Ok(effective_bindings(dir, &read(dir)?)?.remove(harness))
}

pub fn set_thread_sources(
    dir: &Path,
    harness: &str,
    previous: &BTreeMap<String, String>,
    sources: BTreeMap<String, String>,
) -> Result<()> {
    ensure!(
        matches!(harness, "codex" | "claude") && sources.len() <= 17,
        "Unsupported thread sources"
    );
    let mut store = read(dir)?;
    ensure!(
        store
            .thread_sources
            .get(harness)
            .cloned()
            .unwrap_or_default()
            == *previous,
        "Thread sources edit conflict: reload before saving"
    );
    for (id, revision) in &sources {
        let key = format!("{id}/{revision}");
        if previous.get(id) == Some(revision) && store.routes.contains_key(&key) {
            continue;
        }
        let connection = store
            .connections
            .iter()
            .find(|connection| connection.id == *id && connection.revision == *revision)
            .context("Connection edit conflict: reload before saving")?;
        connection.validate_application(harness)?;
        thread_sources::selection(connection, harness)?;
        store.routes.insert(key, connection.clone());
    }
    store.thread_sources.insert(harness.into(), sources);
    store.prune_routes();
    write(dir, &store)
}

pub(crate) fn has_thread_sources(dir: &Path, harness: &str) -> bool {
    read(dir).is_ok_and(|store| {
        store
            .thread_sources
            .get(harness)
            .is_some_and(|sources| !sources.is_empty())
    })
}

pub(super) fn thread_connections(dir: &Path, harness: &str) -> Result<Vec<Connection>> {
    let mut store = read(dir)?;
    store
        .thread_sources
        .get(harness)
        .into_iter()
        .flatten()
        .map(|(id, revision)| {
            store
                .routes
                .remove(&format!("{id}/{revision}"))
                .context("Missing thread source revision")
        })
        .collect()
}

pub(super) fn thread_connection(dir: &Path, harness: &str, id: &str) -> Result<Connection> {
    let mut store = read(dir)?;
    let revision = store
        .thread_sources
        .get(harness)
        .and_then(|sources| sources.get(id))
        .context("Thread source unavailable; choose another upstream")?;
    store
        .routes
        .remove(&format!("{id}/{revision}"))
        .context("Missing thread source revision")
}

pub fn source_names(dir: &Path, harness: &str) -> Result<BTreeMap<String, String>> {
    let store = read(dir)?;
    let mut names = BTreeMap::new();
    for (prefix, sources) in [
        ("", store.thread_sources.get(harness)),
        (
            "group:",
            store.bindings.get(harness).map(|binding| &binding.sources),
        ),
    ] {
        for (id, revision) in sources.into_iter().flatten() {
            if let Some(source) = store.routes.get(&format!("{id}/{revision}")) {
                names.insert(format!("{prefix}{id}"), source.name.clone());
            }
        }
    }
    Ok(names)
}
pub(crate) fn dsh_launch_patch(dir: &Path, root: &Path) -> Option<Value> {
    let store = read(dir).ok()?;
    let binding = store.bindings.get("deepseek")?;
    let connection = store.connections.iter().find(|connection| {
        connection.id == binding.connection_id && connection.revision == binding.revision
    })?;
    let profile = active_profile(dir, "deepseek").ok()??;
    if profile.id != binding.profile_id || profile.base_url != connection.base_url {
        return None;
    }
    super::dsh::legacy_effort_patch(root, &profile, connection)
}

pub fn applied_route(dir: &Path, profile: &Profile, model: &str) -> Result<Connection> {
    ensure!(
        profile.curated && profile.models.iter().any(|entry| entry.id == model),
        "Model not selected"
    );
    let store = read(dir)?;
    let binding = store
        .bindings
        .get(&profile.harness)
        .filter(|binding| binding.profile_id == profile.id)
        .context("No active group")?;
    let (source, _) = policy::route(model).context("Missing source")?;
    let revision = binding.sources.get(source).context("Unknown source")?;
    store
        .routes
        .get(&format!("{source}/{revision}"))
        .cloned()
        .context("Missing source revision")
}
fn set_binding(
    dir: &Path,
    harness: &str,
    binding: Binding,
    backup: &str,
    previous: Option<Binding>,
) -> Result<()> {
    let mut s = read(dir)?;
    if !s.migrated.contains(&binding.profile_id) {
        s.migrated.push(binding.profile_id.clone());
    }
    for (id, revision) in &binding.sources {
        let mut source = s
            .connections
            .iter()
            .find(|source| source.id == *id && source.revision == *revision)
            .context("Connection edit conflict")?
            .clone();
        source.harness_configs.clear();
        source.model_inputs.clear();
        source.model_policies.clear();
        if let Some(catalog) = source.catalog.as_mut() {
            catalog.models.clear();
        }
        s.routes.entry(format!("{id}/{revision}")).or_insert(source);
    }
    s.applied
        .insert(binding.profile_id.clone(), binding.clone());
    s.bindings.insert(harness.into(), binding);
    s.backup_bindings.insert(backup.into(), previous);
    s.prune_routes();
    write(dir, &s)
}
// Native backups retain an active profile ID, which can be reused across revisions.
// Keep the exact prior application alongside each backup instead of inferring it
// from that profile's latest saved contents.
pub(super) fn restore_binding(dir: &Path, backup: &str, harness: &str) -> Result<()> {
    let mut s = read(dir)?;
    let Some(previous) = s.backup_bindings.remove(backup) else {
        return Ok(());
    };
    if let Some(previous) = previous {
        s.applied
            .insert(previous.profile_id.clone(), previous.clone());
        s.bindings.insert(harness.into(), previous);
    } else {
        s.bindings.remove(harness);
    }
    s.prune_routes();
    write(dir, &s)
}
pub fn import(dir: &Path, c: Connection, expected: Option<&str>) -> Result<Value> {
    c.validate()?;
    uuid::Uuid::parse_str(&c.id)?;
    uuid::Uuid::parse_str(&c.revision)?;
    let mut s = read(dir)?;
    if let Some(old) = s.connections.iter().find(|v| v.id == c.id) {
        if old.revision == c.revision {
            return Ok(s.summary(old));
        }
        if expected != Some(old.revision.as_str()) {
            bail!("Connection sync conflict: reload and explicitly update this device");
        }
    } else if expected.is_some() {
        bail!("Connection sync conflict: local copy was removed");
    }
    s.connections.retain(|v| v.id != c.id);
    s.connections.push(c.clone());
    write(dir, &s)?;
    Ok(s.summary(&c))
}

/// Transport for direct text clients such as Content Quality; no harness activation.
/// Request body for one completion; images follow the user text.
pub(super) fn completion_body(
    protocol: &str,
    model: &str,
    system: &str,
    user: &str,
    images: &[CompletionImage],
    max_tokens: usize,
) -> Result<Value> {
    let data_url = |i: &CompletionImage| format!("data:{};base64,{}", i.media_type, i.data);
    let mut body = match protocol {
        "openai_chat" => {
            let content = if images.is_empty() {
                json!(user)
            } else {
                let mut parts = vec![json!({"type":"text","text":user})];
                parts.extend(
                    images
                        .iter()
                        .map(|i| json!({"type":"image_url","image_url":{"url":data_url(i)}})),
                );
                json!(parts)
            };
            json!({"model":model,"stream":false,"temperature":0.2,"max_tokens":max_tokens,"messages":[{"role":"system","content":system},{"role":"user","content":content}]})
        }
        "openai_responses" => {
            let input = if images.is_empty() {
                json!(user)
            } else {
                let mut parts = vec![json!({"type":"input_text","text":user})];
                parts.extend(
                    images
                        .iter()
                        .map(|i| json!({"type":"input_image","image_url":data_url(i)})),
                );
                json!([{"role":"user","content":parts}])
            };
            json!({"model":model,"stream":false,"instructions":system,"input":input,"max_output_tokens":max_tokens})
        }
        "anthropic" => {
            let content = if images.is_empty() {
                json!(user)
            } else {
                let mut parts: Vec<Value> = images
                    .iter()
                    .map(|i| json!({"type":"image","source":{"type":"base64","media_type":i.media_type,"data":i.data}}))
                    .collect();
                parts.push(json!({"type":"text","text":user}));
                json!(parts)
            };
            json!({"model":model,"max_tokens":max_tokens,"system":system,"messages":[{"role":"user","content":content}]})
        }
        "gemini" => {
            let mut parts = vec![json!({"text":user})];
            parts.extend(
                images
                    .iter()
                    .map(|i| json!({"inline_data":{"mime_type":i.media_type,"data":i.data}})),
            );
            json!({"systemInstruction":{"parts":[{"text":system}]},"contents":[{"role":"user","parts":parts}],"generationConfig":{"maxOutputTokens":max_tokens,"temperature":0.2}})
        }
        _ => bail!("Unsupported connection protocol"),
    };
    // No system prompt means none is sent: some upstreams reject an empty one.
    if system.trim().is_empty() {
        let fields = body.as_object_mut().unwrap();
        match protocol {
            "openai_chat" => {
                if let Some(messages) = fields["messages"].as_array_mut() {
                    messages.retain(|message| message["role"] != "system");
                }
            }
            "openai_responses" => {
                fields.remove("instructions");
            }
            "anthropic" => {
                fields.remove("system");
            }
            _ => {
                fields.remove("systemInstruction");
            }
        }
    }
    Ok(body)
}

/// An image attached to a completion: MIME type and base64 bytes.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompletionImage {
    pub media_type: String,
    pub data: String,
}

pub const MAX_COMPLETION_IMAGES: usize = 4;
/// Base64 length of one image (about 5 MiB of bytes).
pub const MAX_COMPLETION_IMAGE_BASE64: usize = 7 * 1024 * 1024;

pub async fn complete(
    c: &Connection,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: usize,
) -> Result<String> {
    complete_with_images(c, model, system, user, &[], max_tokens).await
}

/// `complete` with images after the user text, in each protocol's own shape.
pub async fn complete_with_images(
    c: &Connection,
    model: &str,
    system: &str,
    user: &str,
    images: &[CompletionImage],
    max_tokens: usize,
) -> Result<String> {
    c.validate()?;
    if images.len() > MAX_COMPLETION_IMAGES {
        bail!("At most {MAX_COMPLETION_IMAGES} images");
    }
    for image in images {
        if !matches!(
            image.media_type.as_str(),
            "image/jpeg" | "image/png" | "image/webp" | "image/gif"
        ) || image.data.is_empty()
            || image.data.len() > MAX_COMPLETION_IMAGE_BASE64
            || !image
                .data
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            bail!("Images must be base64 JPEG, PNG, WebP or GIF up to 5 MiB");
        }
    }
    let model = if model.is_empty() {
        c.model.as_str()
    } else {
        model
    };
    if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
        bail!("Configure a valid model");
    }
    if system.contains(&c.api_key) || user.contains(&c.api_key) {
        bail!("Source contains the upstream credential");
    }
    let body = completion_body(&c.protocol, model, system, user, images, max_tokens)?;
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(90))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| anyhow!("Cannot initialize upstream client"))?;
    let url = endpoint(&c.base_url, &c.protocol, model)?;
    let req = authorize(client.post(url).json(&body), c, &c.protocol);
    let mut response = req
        .send()
        .await
        .map_err(|_| anyhow!("Upstream request failed"))?;
    if !response.status().is_success() {
        bail!("Upstream returned HTTP {}", response.status().as_u16());
    }
    let limit = 512 * 1024;
    if response.content_length().unwrap_or(0) > limit as u64 {
        bail!("Upstream response exceeds size limit");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| anyhow!("Cannot read upstream response"))?
    {
        if bytes.len() + chunk.len() > limit {
            bail!("Upstream response exceeds size limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    let v: Value =
        serde_json::from_slice(&bytes).map_err(|_| anyhow!("Invalid upstream response"))?;
    let text = response_text(&c.protocol, &v)?;
    if text.trim().is_empty() || text.len() > 128 * 1024 || text.contains(&c.api_key) {
        bail!("Upstream returned invalid or sensitive text");
    }
    Ok(text)
}

/// The answer in one non-streaming response of `protocol`.
pub(super) fn response_text(protocol: &str, v: &Value) -> Result<String> {
    Ok(match protocol {
        "openai_chat" => {
            if v["choices"][0]["finish_reason"]
                .as_str()
                .is_some_and(|s| s != "stop")
            {
                bail!("Upstream response was incomplete");
            }
            v["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or("")
                .into()
        }
        "openai_responses" => {
            if v["status"] != "completed" {
                bail!("Upstream response was incomplete");
            }
            v["output"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["type"] == "message")
                .flat_map(|row| row["content"].as_array().into_iter().flatten())
                .filter(|row| row["type"] == "output_text")
                .filter_map(|row| row["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        }
        "anthropic" => {
            if v["stop_reason"] != "end_turn" {
                bail!("Upstream response was incomplete");
            }
            v["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["type"] == "text")
                .filter_map(|row| row["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        }
        "gemini" => {
            let candidate = &v["candidates"][0];
            if candidate["finishReason"] != "STOP" {
                bail!("Upstream response was incomplete");
            }
            candidate["content"]["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|row| row["thought"] != true)
                .filter_map(|row| row["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        }
        _ => bail!("Unsupported connection protocol"),
    })
}

/// Where one request in `protocol`'s wire format goes for this base URL.
pub(super) fn endpoint(base_url: &str, protocol: &str, model: &str) -> Result<String> {
    let base = base_url.trim_end_matches('/');
    Ok(match protocol {
        "openai_chat" => format!(
            "{base}{}",
            if base.ends_with("/chat/completions") {
                ""
            } else {
                "/chat/completions"
            }
        ),
        "openai_responses" => format!(
            "{base}{}",
            if base.ends_with("/responses") {
                ""
            } else {
                "/responses"
            }
        ),
        "anthropic" => format!(
            "{base}/{}messages",
            if base.ends_with("/v1") { "" } else { "v1/" }
        ),
        "gemini" => {
            let mut u = url::Url::parse(&format!(
                "{base}/{v}models/",
                v = if base.ends_with("/v1") || base.ends_with("/v1beta") {
                    ""
                } else {
                    "v1beta/"
                }
            ))?;
            u.path_segments_mut()
                .map_err(|_| anyhow!("Invalid upstream URL"))?
                .pop_if_empty()
                .push(&format!(
                    "{}:generateContent",
                    model.strip_prefix("models/").unwrap_or(model)
                ));
            u.to_string()
        }
        _ => bail!("Unsupported connection protocol"),
    })
}
/// The headers that authenticate one request in `protocol`'s wire format,
/// then the connection's own custom headers.
pub(super) fn auth_headers(c: &Connection, protocol: &str) -> Vec<(String, String)> {
    let bearer = || ("authorization".to_string(), format!("Bearer {}", c.api_key));
    let mut headers = match protocol {
        "gemini" => vec![("x-goog-api-key".to_string(), c.api_key.clone())],
        "anthropic" => vec![
            ("anthropic-version".to_string(), "2023-06-01".to_string()),
            if c.auth_type == "bearer" {
                bearer()
            } else {
                ("x-api-key".to_string(), c.api_key.clone())
            },
        ],
        _ => vec![bearer()],
    };
    headers.extend(c.headers.iter().map(|(k, v)| (k.clone(), v.clone())));
    headers
}
pub(super) fn authorize(
    req: reqwest::RequestBuilder,
    c: &Connection,
    protocol: &str,
) -> reqwest::RequestBuilder {
    auth_headers(c, protocol)
        .into_iter()
        .fold(req, |req, (k, v)| req.header(k, v))
}

/// The wire formats the endpoint serves with this credential. An empty body
/// reaches each format's route without generating anything: an existing route
/// rejects the body (400/422), a missing one answers 404 and a credential the
/// route does not accept answers 401/403. Gemini routes need a model id.
pub async fn probe_protocols(c: &Connection, model: &str) -> Vec<String> {
    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return Vec::new();
    };
    let checks = PROTOCOLS.map(|protocol| {
        let client = &client;
        async move {
            if protocol == "gemini" && model.is_empty() {
                return None;
            }
            let url = endpoint(&c.base_url, protocol, model).ok()?;
            let req = authorize(client.post(url).json(&json!({})), c, protocol);
            let status = req.send().await.ok()?.status().as_u16();
            matches!(status, 200..=299 | 400 | 409 | 413 | 415 | 422 | 429).then_some(protocol)
        }
    });
    futures_util::future::join_all(checks)
        .await
        .into_iter()
        .flatten()
        .map(String::from)
        .collect()
}

/// Gathers what the upstream declares: its models with their facts, and the
/// wire formats it serves. Never writes anything.
pub async fn inspect(c: &Connection) -> Result<Catalog> {
    ensure!(
        is_model_protocol(&c.protocol),
        "This connection has no models"
    );
    let discovered = discover_models(&c.discovery_profile()?).await;
    let (models, truncated) = match &discovered {
        Ok(v) => (
            serde_json::from_value::<Vec<DiscoveredModel>>(v["models"].clone())?,
            v["truncated"] == true,
        ),
        Err(_) => (Vec::new(), false),
    };
    let model = if c.model.is_empty() {
        models.first().map(|m| m.id.as_str()).unwrap_or("")
    } else {
        &c.model
    };
    let protocols = probe_protocols(c, model).await;
    if protocols.is_empty() {
        discovered?;
        bail!("Upstream did not answer in any supported format");
    }
    Ok(Catalog {
        checked_at: chrono::Utc::now().to_rfc3339(),
        protocols,
        models,
        truncated,
    })
}

/// Legacy editors still save provider-owned configuration, without applying it.
pub fn refresh_legacy(dir: &Path, id: &str) -> Result<()> {
    migrate(dir)?;
    let p = super::profile(dir, id)?;
    let mut s = read(dir)?;
    if let Some(c) = s.connections.iter_mut().find(|c| c.id == id) {
        let mut fresh = from_profile(&p);
        fresh.model_policies = c.model_policies.clone();
        fresh.model_inputs = c.model_inputs.clone();
        fresh.catalog = c.catalog.take().filter(|_| same_endpoint(&fresh, c));
        *c = fresh;
        write(dir, &s)?;
    }
    Ok(())
}

fn effective_bindings(dir: &Path, s: &Connections) -> Result<BTreeMap<String, Binding>> {
    let old = load(dir)?;
    let mut out = BTreeMap::new();
    for (h, id) in old.active {
        let Some(p) = old.profiles.iter().find(|p| p.id == id) else {
            continue;
        };
        let binding = s
            .bindings
            .get(&h)
            .filter(|b| b.profile_id == id)
            .cloned()
            .or_else(|| s.applied.get(&id).cloned())
            .or_else(|| {
                s.connections.iter().find(|c| c.id == id).map(|c| Binding {
                    sources: BTreeMap::new(),
                    connection_id: c.id.clone(),
                    profile_id: id.clone(),
                    model: p.model.clone(),
                    revision: c.revision.clone(),
                })
            });
        if let Some(b) = binding {
            out.insert(h, b);
        }
    }
    Ok(out)
}
pub fn apply(dir: &Path, c: &Connection, harness: &str, model: &str) -> Result<Value> {
    apply_at(dir, c, harness, model, &home(harness))
}
pub fn apply_at(
    dir: &Path,
    c: &Connection,
    harness: &str,
    model: &str,
    root: &Path,
) -> Result<Value> {
    apply_at_with_catalog(dir, c, harness, model, root, &Value::Null)
}

/// Project shared presentation/capability hints into DSH's native model
/// definitions. The saved endpoint discovery remains an upstream-only record.
pub fn apply_at_with_catalog(
    dir: &Path,
    c: &Connection,
    harness: &str,
    model: &str,
    root: &Path,
    catalog: &Value,
) -> Result<Value> {
    apply_selection(dir, c, harness, model, root, catalog, None)
}

pub fn apply_selection(
    dir: &Path,
    c: &Connection,
    harness: &str,
    model: &str,
    root: &Path,
    catalog: &Value,
    group: Option<policy::Group>,
) -> Result<Value> {
    c.validate_application(harness)?;
    let original = load(dir)?;
    let connections_before = read(dir)?;
    let previous_binding = effective_bindings(dir, &connections_before)?.remove(harness);
    // Reuse a consumer profile so native backfill stays with its connection.
    let previous = original.profiles.iter().find(|p| {
        p.harness == harness
            && (connections_before
                .applied
                .get(&p.id)
                .is_some_and(|b| b.connection_id == c.id)
                || p.id == c.id)
    });
    let id = previous
        .map(|p| p.id.clone())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let mut effective = c.clone();
    let mut expected = None;
    if let Some(old) = previous {
        let mut config = old.settings_config.clone();
        if original.active.get(harness) == Some(&old.id) {
            let before = live_revision(old, root)?;
            config = provider_config::capture(harness, root)?;
            if before != live_revision(old, root)? {
                bail!(write_engine::CONFLICT);
            }
            expected = Some(before);
        }
        provider_config::strip_basic_auth(&mut config);
        if old.curated {
            policy::remove_managed_settings(harness, &mut config, &old.settings_config);
        }
        effective.harness_configs.insert(harness.into(), config);
        effective
            .context_windows
            .insert(harness.into(), old.context_window);
    }
    let rules = c.model_policies.get(harness);
    let model = if model.trim().is_empty() {
        rules
            .map(|rules| rules.default_model.as_str())
            .unwrap_or(model)
    } else {
        model
    };
    let mut p = effective.profile(harness, &id, model)?;
    let sources = policy::project(&mut p, c, root, catalog, group)?;
    if harness == "deepseek" {
        if !p.curated {
            super::discovery::enrich_models(&mut p.models, &p.model, catalog);
            apply_model_inputs(&mut p.models, &effective.model_inputs);
        }
        let defaults = policy::dsh_defaults(c);
        for model in &mut p.models {
            if let Some(edit) = defaults.get(&model.id) {
                edit.apply_capabilities(model);
            }
        }
    }
    p.live_revision = expected;
    if let Some(old) = previous {
        p.sort_index = old.sort_index;
    }
    validate(&p, true)?;
    upsert_at(dir, p.clone(), root)?;
    let replaced = previous
        .filter(|old| original.active.get(harness) == Some(&old.id))
        .cloned();
    let backup = match activate_with_snapshot(dir, &p, root, replaced) {
        Ok(b) => b,
        Err(e) => {
            save(dir, &original)?;
            return Err(e);
        }
    };
    let binding = Binding {
        sources,
        connection_id: c.id.clone(),
        profile_id: id.clone(),
        model: policy::wire_id(&p.model).to_owned(),
        revision: c.revision.clone(),
    };
    if let Err(e) = set_binding(dir, harness, binding, &backup, previous_binding) {
        super::restore(dir, &backup)?;
        save(dir, &original)?;
        write(dir, &connections_before)?;
        return Err(e);
    }
    Ok(json!({"ok":true,"profileId":id,"backupId":backup}))
}

// Serialized alongside native configuration and profile state by one rollback-
// protected write plan. Historical applied rows remain available for reuse.
pub(super) fn without_binding(dir: &Path, harness: &str) -> Result<String> {
    let mut s = read(dir)?;
    s.bindings.remove(harness);
    s.prune_routes();
    Ok(serde_json::to_string_pretty(&s)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(protocol: &str) -> Connection {
        Connection {
            id: String::new(),
            name: "Shared upstream".into(),
            protocol: protocol.into(),
            base_url: "https://example.invalid/v1".into(),
            api_key: "test-fixture-secret-123".into(),
            auth_type: "api_key".into(),
            model: "fixture-model".into(),
            headers: BTreeMap::new(),
            revision: String::new(),
            harness_configs: BTreeMap::new(),
            legacy_harness: None,
            context_windows: BTreeMap::new(),
            model_inputs: BTreeMap::new(),
            model_policies: BTreeMap::new(),
            catalog: None,
        }
    }
    fn saved(dir: &Path, protocol: &str) -> Connection {
        let v = upsert(dir, fixture(protocol)).unwrap();
        get(dir, v["id"].as_str().unwrap()).unwrap()
    }
    #[tokio::test]
    async fn thread_sources_pin_revisions_and_revoke_each_process_without_applying() {
        let temp = tempfile::tempdir().unwrap();
        let mut config = crate::config::RuntimeConfig::from_env().unwrap();
        config.database_url = temp.path().join("test.sqlite");
        config.workspace_root = temp.path().into();
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let dir = directory(&config.database_url);
        let db = crate::Database::open(&config.database_url).unwrap();
        let supervisor = crate::Supervisor::new(config, db, vec![]);
        supervisor.configure_cli("http://127.0.0.1:1234".into());
        let registry = &supervisor.interaction.model_routes;
        let mut first = saved(&dir, "openai_responses");
        let second = saved(&dir, "openai_responses");
        let sources = BTreeMap::from([
            (first.id.clone(), first.revision.clone()),
            (second.id.clone(), second.revision.clone()),
        ]);
        let empty = BTreeMap::new();
        assert!(set_thread_sources(&dir, "claude", &empty, sources.clone()).is_err());
        assert!(set_thread_sources(&dir, "deepseek", &empty, sources.clone()).is_err());
        set_thread_sources(&dir, "codex", &empty, sources.clone()).unwrap();
        assert!(set_thread_sources(&dir, "codex", &empty, empty.clone()).is_err());
        assert!(remove(&dir, &first.id).is_err());
        let summary = list(&dir).unwrap();
        assert_eq!(summary["bindings"], json!({}));
        assert!(!summary.to_string().contains(&first.api_key));
        let mut models = Vec::new();
        thread_sources::append_models(&dir, "codex", &json!({}), &mut models).unwrap();
        assert_eq!(models.len(), 2);
        assert_ne!(models[0].model, models[1].model);
        let selected = format!("pmthread-{}-{}", first.id, first.model);
        assert_eq!(thread_sources::wire(&selected), first.model);
        assert!(thread_sources::resolve(&dir, "codex", &format!("{selected}-forged")).is_err());
        let original = first.api_key.clone();
        first.api_key = "next-fixture-key".into();
        let updated = upsert(&dir, first.clone()).unwrap();
        supervisor
            .with_cli_context("thread", async {
                let open = || {
                    thread_sources::launch(Some(&dir), "codex", Some(&selected))
                        .unwrap()
                        .unwrap()
                };
                let launch = open();
                let another = open();
                assert!(launch.token != another.token);
                let token = launch.token.clone();
                assert!(registry.authorized(&dir, "claude", &token).is_err());
                assert_eq!(
                    registry
                        .authorized(&dir, "codex", &token)
                        .unwrap()
                        .0
                        .api_key,
                    original
                );
                drop(launch);
                assert!(registry.authorized(&dir, "codex", &token).is_err());
                let revised = BTreeMap::from([(
                    first.id.clone(),
                    updated["revision"].as_str().unwrap().to_owned(),
                )]);
                set_thread_sources(&dir, "codex", &sources, revised.clone()).unwrap();
                assert!(registry.authorized(&dir, "codex", &another.token).is_err());
                let new_launch = open();
                assert_eq!(
                    registry
                        .authorized(&dir, "codex", &new_launch.token)
                        .unwrap()
                        .0
                        .api_key,
                    first.api_key
                );
                set_thread_sources(&dir, "codex", &revised, empty.clone()).unwrap();
                assert!(registry
                    .authorized(&dir, "codex", &new_launch.token)
                    .is_err());
                assert!(thread_sources::launch(Some(&dir), "codex", Some(&selected)).is_err());
                registry.retain_sources(&dir, "codex", &empty);
                set_thread_sources(&dir, "codex", &empty, revised.clone()).unwrap();
                assert!(registry
                    .authorized(&dir, "codex", &new_launch.token)
                    .is_err());
                set_thread_sources(&dir, "codex", &revised, empty.clone()).unwrap();
            })
            .await;
        assert!(read(&dir).unwrap().routes.is_empty());
    }
    #[test]
    fn group_pins_credentials_and_restores_the_previous_profile() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let root = dir.join("claude");
        let create = || {
            let mut source = fixture("anthropic");
            source.model_policies.insert(
                "claude".into(),
                serde_json::from_value(
                    json!({"modelIds":["shared"],"defaultModel":"shared","subagentModel":"shared"}),
                )
                .unwrap(),
            );
            let result = upsert(dir, source).unwrap();
            get(dir, result["id"].as_str().unwrap()).unwrap()
        };
        let primary = create();
        let mut member = create();
        let group = |source: Connection| {
            Some(policy::Group {
                base_url: "http://127.0.0.1:1234/api/harness-models/claude".into(),
                members: vec![source],
            })
        };
        let first = apply_selection(
            dir,
            &primary,
            "claude",
            "",
            &root,
            &json!({}),
            group(member.clone()),
        )
        .unwrap();
        let original = active_profile(dir, "claude").unwrap().unwrap();
        assert_eq!(
            original.settings_config["env"]["CLAUDE_CODE_SUBAGENT_MODEL"],
            original.model
        );
        let selected = policy::routed_id(&member.id, "shared");
        assert_ne!(original.model, selected);
        let previous = member.api_key.clone();
        member.api_key = "replacement-secret".into();
        upsert(dir, member.clone()).unwrap();
        assert_eq!(
            applied_route(dir, &original, &selected).unwrap().api_key,
            previous
        );
        assert!(remove(dir, &member.id).is_err());
        let second = apply_selection(
            dir,
            &primary,
            "claude",
            "",
            &root,
            &json!({}),
            group(get(dir, &member.id).unwrap()),
        )
        .unwrap();
        let current = active_profile(dir, "claude").unwrap().unwrap();
        assert_eq!(
            applied_route(dir, &current, &selected).unwrap().api_key,
            member.api_key
        );
        assert_ne!(current.api_key, original.api_key);
        restore(dir, second["backupId"].as_str().unwrap()).unwrap();
        let restored = active_profile(dir, "claude").unwrap().unwrap();
        assert_eq!(restored.api_key, original.api_key);
        assert_eq!(
            applied_route(dir, &restored, &selected).unwrap().api_key,
            previous
        );
        let summary = serde_json::to_string(&binding(dir, "claude").unwrap()).unwrap();
        assert!(!summary.contains(&previous) && !summary.contains(&original.api_key));
        restore(dir, first["backupId"].as_str().unwrap()).unwrap();
        assert!(read(dir).unwrap().routes.is_empty());
    }
    fn catalog(protocols: &[&str]) -> Catalog {
        Catalog {
            checked_at: "2026-10-19T00:00:00Z".into(),
            protocols: protocols.iter().map(|p| p.to_string()).collect(),
            models: serde_json::from_value(json!([
                {"id":"fixture-model","name":"Fixture","contextWindow":200192},
                {"id":"other","name":"other","aliases":["other-alias"],"contextWindow":32768}
            ]))
            .unwrap(),
            truncated: false,
        }
    }
    #[test]
    fn served_formats_extend_harness_compatibility_and_windows_follow_the_model() {
        let mut c = fixture("openai_responses");
        // A Responses-only upstream reaches DSH through its Responses route.
        assert_eq!(c.protocol_for("deepseek"), Some("openai_responses"));
        assert_eq!(c.profile("deepseek", "", "").unwrap().api_type, "responses");
        c.catalog = Some(catalog(&["openai_chat", "openai_responses"]));
        // The saved protocol stays first; DSH prefers a served Chat Completions.
        assert_eq!(c.protocol_for("codex"), Some("openai_responses"));
        assert_eq!(c.protocol_for("grok"), Some("openai_responses"));
        assert_eq!(c.protocol_for("deepseek"), Some("openai_chat"));
        assert!(!c.compatible("claude"));
        let p = c.profile("deepseek", "", "").unwrap();
        assert_eq!(p.api_type, "chat_completions");
        assert_eq!(p.context_window, 200192);
        assert_eq!(p.models.len(), 2);
        // Declared windows beat a carried-over native one; aliases resolve.
        c.context_windows.insert("deepseek".into(), 500_000);
        assert_eq!(
            c.profile("deepseek", "", "other-alias")
                .unwrap()
                .context_window,
            32768
        );
        assert_eq!(
            c.profile("deepseek", "", "unlisted")
                .unwrap()
                .context_window,
            500_000
        );
        assert!(c.profile("codex", "", "").unwrap().models.is_empty());
    }
    #[test]
    fn an_empty_system_prompt_is_not_sent() {
        for (protocol, pointer) in [
            ("openai_responses", "/instructions"),
            ("anthropic", "/system"),
            ("gemini", "/systemInstruction"),
        ] {
            assert!(completion_body(protocol, "m", " ", "hi", &[], 8)
                .unwrap()
                .pointer(pointer)
                .is_none());
            assert!(completion_body(protocol, "m", "Be brief.", "hi", &[], 8)
                .unwrap()
                .pointer(pointer)
                .is_some());
        }
        let roles = |system: &str| {
            completion_body("openai_chat", "m", system, "hi", &[], 8).unwrap()["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["role"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(roles(""), ["user"]);
        assert_eq!(roles("Be brief."), ["system", "user"]);
    }
    #[test]
    fn agent_access_is_a_device_decision_kept_beside_the_connections() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let c = saved(dir, "openai_chat");
        let listed = |dir: &Path| list(dir).unwrap()["connections"][0]["agentAccess"].clone();
        assert_eq!(listed(dir), false);
        assert_eq!(
            set_agent_access(dir, &c.id, true).unwrap()["agentAccess"],
            true
        );
        assert_eq!(listed(dir), true);
        assert!(with_agent_access(dir).unwrap()[0].1);
        // An edit keeps it; a client cannot set it through a draft.
        let draft = json!({"id":c.id,"name":"Renamed","protocol":"openai_chat","baseUrl":c.base_url,
            "revision":c.revision,"agentAccess":true});
        assert!(serde_json::from_value::<Connection>(draft).is_err());
        let mut edit = c.clone();
        edit.name = "Renamed".into();
        edit.api_key.clear();
        assert_eq!(upsert(dir, edit).unwrap()["agentAccess"], true);
        // The connection entries themselves are unchanged, so an older version reads the file.
        let raw: Value =
            serde_json::from_slice(&std::fs::read(dir.join("connections.json")).unwrap()).unwrap();
        assert!(raw["connections"][0].get("agentAccess").is_none());
        assert_eq!(raw["agentAccess"], json!([c.id]));
        assert_eq!(
            set_agent_access(dir, &c.id, false).unwrap()["agentAccess"],
            false
        );
        assert!(raw_without_access(dir));
        assert!(set_agent_access(dir, "missing", true).is_err());
        // Removing a connection forgets its access.
        set_agent_access(dir, &c.id, true).unwrap();
        remove(dir, &c.id).unwrap();
        assert!(raw_without_access(dir));
    }
    fn raw_without_access(dir: &Path) -> bool {
        let raw: Value =
            serde_json::from_slice(&std::fs::read(dir.join("connections.json")).unwrap()).unwrap();
        raw.get("agentAccess").is_none()
    }
    #[test]
    fn metadata_is_server_owned_and_dropped_when_the_endpoint_changes() {
        let temp = tempfile::tempdir().unwrap();
        let mut injected = fixture("openai_chat");
        injected.catalog = Some(catalog(&["openai_chat"]));
        let v = upsert(temp.path(), injected).unwrap();
        assert!(v["catalog"].is_null());
        let id = v["id"].as_str().unwrap().to_string();
        let revision = v["revision"].as_str().unwrap().to_string();
        assert!(set_catalog(temp.path(), &id, "stale", catalog(&["openai_chat"])).is_err());
        let v = set_catalog(temp.path(), &id, &revision, catalog(&["openai_chat"])).unwrap();
        assert_eq!(v["catalog"]["models"][0]["contextWindow"], 200192);
        // Renaming keeps it; a different key or URL needs fresh metadata.
        let mut edit = get(temp.path(), &id).unwrap();
        edit.name = "Renamed".into();
        edit.api_key = String::new();
        edit.catalog = None;
        let v = upsert(temp.path(), edit).unwrap();
        assert_eq!(v["catalog"]["protocols"], json!(["openai_chat"]));
        let mut edit = get(temp.path(), &id).unwrap();
        edit.api_key = "another-fixture-secret".into();
        let v = upsert(temp.path(), edit).unwrap();
        assert!(v["catalog"].is_null());
    }
    #[tokio::test]
    async fn probing_formats_reads_route_answers_without_generating() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut seen = Vec::new();
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                loop {
                    let mut chunk = [0; 4096];
                    let n = stream.read(&mut chunk).unwrap();
                    request.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(end) = text.find("\r\n\r\n") {
                        if request.len() >= end + 4 + 2 {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&request).to_lowercase();
                let path = text.split_whitespace().nth(1).unwrap().to_string();
                assert!(text.ends_with("{}"));
                let status = if path.ends_with("/chat/completions") || path.ends_with("/responses")
                {
                    if text.contains("authorization: bearer test-fixture-secret-123") {
                        "400 Bad Request"
                    } else {
                        "401 Unauthorized"
                    }
                } else {
                    "404 Not Found"
                };
                seen.push(path);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                )
                .unwrap();
            }
            seen.sort();
            seen
        });
        let mut c = fixture("openai_chat");
        c.base_url = format!("http://localhost:{}/v1", address.port());
        assert_eq!(
            probe_protocols(&c, "fixture-model").await,
            ["openai_chat", "openai_responses"]
        );
        assert_eq!(
            server.join().unwrap(),
            [
                "/v1/chat/completions",
                "/v1/messages",
                "/v1/models/fixture-model:generatecontent",
                "/v1/responses"
            ]
        );
    }
    #[test]
    fn save_is_private_and_does_not_apply_or_touch_native_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("native");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("settings.json"), "{\"unrelated\":true}").unwrap();
        let c = saved(temp.path(), "anthropic");
        assert!(super::super::load(temp.path()).unwrap().active.is_empty());
        assert_eq!(
            std::fs::read_to_string(root.join("settings.json")).unwrap(),
            "{\"unrelated\":true}"
        );
        assert!(!list(temp.path()).unwrap().to_string().contains(&c.api_key));
        assert!(!metadata(temp.path())
            .unwrap()
            .to_string()
            .contains("baseUrl"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(temp.path().join("connections.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    #[test]
    fn edits_preserve_private_values_and_require_revision_and_new_endpoint_key() {
        let temp = tempfile::tempdir().unwrap();
        let mut c = fixture("openai_chat");
        c.headers
            .insert("x-provider-token".into(), "private-header".into());
        let v = upsert(temp.path(), c).unwrap();
        let original = get(temp.path(), v["id"].as_str().unwrap()).unwrap();
        let mut edit = original.clone();
        edit.api_key.clear();
        edit.headers.insert("x-provider-token".into(), MASK.into());
        edit.name = "Renamed".into();
        let v = upsert(temp.path(), edit.clone()).unwrap();
        let updated = get(temp.path(), v["id"].as_str().unwrap()).unwrap();
        assert_eq!(updated.api_key, original.api_key);
        assert_eq!(updated.headers["x-provider-token"], "private-header");
        assert_ne!(updated.revision, original.revision);
        assert!(upsert(temp.path(), edit)
            .unwrap_err()
            .to_string()
            .contains("conflict"));
        let mut edit = updated.clone();
        edit.base_url = "https://other.invalid/v1".into();
        edit.api_key.clear();
        assert!(upsert(temp.path(), edit).is_err());
        let mut edit = updated;
        edit.headers
            .insert("Authorization".into(), "disallowed".into());
        assert!(upsert(temp.path(), edit).is_err());
    }
    #[test]
    fn migration_keeps_identity_native_tuning_and_never_resurrects_deleted_copy() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("native");
        let dir = temp.path().join("store");
        let mut p = super::super::tests::fixture("claude");
        p.id = uuid::Uuid::new_v4().to_string();
        p.settings_config = json!({"env":{"ANTHROPIC_DEFAULT_OPUS_MODEL":"tier-opus","ANTHROPIC_CUSTOM_HEADERS":"x-project: original"}});
        p.context_window = 123456;
        super::super::upsert_at(&dir, p.clone(), &root).unwrap();
        migrate(&dir).unwrap();
        let c = get(&dir, &p.id).unwrap();
        let rev = c.revision.clone();
        assert_eq!(c.headers["x-project"], "original");
        assert_eq!(
            c.profile("claude", "", "other-model")
                .unwrap()
                .settings_config["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"],
            "tier-opus"
        );
        assert_eq!(c.profile("claude", "", "m").unwrap().context_window, 123456);
        assert!(!root.exists());
        migrate(&dir).unwrap();
        assert_eq!(get(&dir, &p.id).unwrap().revision, rev);
        remove(&dir, &p.id).unwrap();
        migrate(&dir).unwrap();
        assert!(get(&dir, &p.id).is_err());
    }
    #[test]
    fn sync_is_idempotent_and_conflicts_never_apply_or_overwrite() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let c = saved(a.path(), "gemini");
        import(b.path(), c.clone(), None).unwrap();
        import(b.path(), c.clone(), None).unwrap();
        assert!(binding(b.path(), "gemini").unwrap().is_none());
        assert!(load(b.path()).unwrap().profiles.is_empty());
        let mut changed = c.clone();
        changed.name = "Remote edit".into();
        let v = upsert(a.path(), changed).unwrap();
        let latest = get(a.path(), v["id"].as_str().unwrap()).unwrap();
        assert!(import(b.path(), latest.clone(), None)
            .unwrap_err()
            .to_string()
            .contains("conflict"));
        assert_eq!(get(b.path(), &c.id).unwrap().name, c.name);
        import(b.path(), latest.clone(), Some(&c.revision)).unwrap();
        assert_eq!(get(b.path(), &c.id).unwrap().revision, latest.revision);
        let mut fork = latest;
        fork.name = "Local fork".into();
        upsert(b.path(), fork).unwrap();
        assert!(import(b.path(), c.clone(), Some(&c.revision)).is_err());
    }
    #[test]
    fn explicit_apply_restores_bindings_and_preserves_config_and_failed_apply_rolls_back() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("claude");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(
            root.join("settings.json"),
            "{\"permissions\":{\"allow\":[\"Read\"]}} ",
        )
        .unwrap();
        let first = saved(&dir, "anthropic");
        let v = apply_at(&dir, &first, "claude", "chosen-model", &root).unwrap();
        let native: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("settings.json")).unwrap())
                .unwrap();
        assert_eq!(native["permissions"]["allow"][0], "Read");
        assert_eq!(native["env"]["ANTHROPIC_MODEL"], "chosen-model");
        assert!(remove(&dir, &first.id).is_err());
        let bound = binding(&dir, "claude").unwrap().unwrap();
        assert_eq!(bound.connection_id, first.id);
        assert_eq!(bound.model, "chosen-model");
        let second = saved(&dir, "anthropic");
        let v2 = apply_at(&dir, &second, "claude", "second-model", &root).unwrap();
        assert_eq!(
            binding(&dir, "claude").unwrap().unwrap().connection_id,
            second.id
        );
        super::super::restore(&dir, v2["backupId"].as_str().unwrap()).unwrap();
        assert_eq!(
            binding(&dir, "claude").unwrap().unwrap().connection_id,
            first.id
        );
        assert_eq!(
            list(&dir).unwrap()["bindings"]["claude"]["connectionId"],
            first.id
        );
        super::super::restore(&dir, v["backupId"].as_str().unwrap()).unwrap();
        assert!(binding(&dir, "claude").unwrap().is_none());
        assert_eq!(list(&dir).unwrap()["bindings"], json!({}));
        std::fs::write(root.join("settings.json"), "invalid json").unwrap();
        let before = std::fs::read(dir.join("profiles.json")).unwrap();
        assert!(apply_at(&dir, &second, "claude", "m", &root).is_err());
        assert_eq!(std::fs::read(dir.join("profiles.json")).unwrap(), before);
        assert_eq!(
            std::fs::read_to_string(root.join("settings.json")).unwrap(),
            "invalid json"
        );
    }
    #[test]
    fn switching_reuses_profiles_and_keeps_native_backfill() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("claude");
        let first = saved(&dir, "anthropic");
        let second = saved(&dir, "anthropic");
        let v = apply_at(&dir, &first, "claude", "first-model", &root).unwrap();
        let path = root.join("settings.json");
        let mut native: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        native["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"] = json!("manual-tier");
        std::fs::write(&path, native.to_string()).unwrap();
        apply_at(&dir, &second, "claude", "second-model", &root).unwrap();
        let again = apply_at(&dir, &first, "claude", "first-model", &root).unwrap();
        assert_eq!(v["profileId"], again["profileId"]);
        let native: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(native["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], "manual-tier");
        assert_eq!(load(&dir).unwrap().profiles.len(), 2);
        let mut changed = first;
        changed.headers.insert("x-project".into(), "new".into());
        let edit = upsert(&dir, changed).unwrap();
        let latest = get(&dir, edit["id"].as_str().unwrap()).unwrap();
        apply_at(&dir, &latest, "claude", "updated-model", &root).unwrap();
        let native: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(native["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"], "manual-tier");
        assert_eq!(native["env"]["ANTHROPIC_CUSTOM_HEADERS"], "x-project: new");
    }
    #[test]
    fn dsh_launch_repairs_missing_levels_only_for_the_applied_revision() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("dsh");
        let mut source = fixture("openai_responses");
        let model = "deepseek-v4.1-flash-1214";
        source.model_policies = serde_json::from_value(json!({"codex":{
            "modelIds":[model],"defaultModel":model,
            "overrides":{(model):{"efforts":["low","high","max"]}}
        }}))
        .unwrap();
        let saved = upsert(&dir, source).unwrap();
        let mut source = get(&dir, saved["id"].as_str().unwrap()).unwrap();
        let mut legacy = source.clone();
        legacy.model_policies.clear();
        apply_at(&dir, &legacy, "deepseek", model, &root).unwrap();
        let path = root.join("profiles/web/cordis.patch.yml");
        let profile = active_profile(&dir, "deepseek").unwrap().unwrap();
        let provider = selected_provider(&profile);
        let mut rows: Value =
            serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let index = rows
            .as_array()
            .unwrap()
            .iter()
            .position(|row| row["id"] == "llm-pi-ai")
            .unwrap();
        rows[index]["config"]["providers"]["other"] = json!({"models":[{"id":model}]});
        let before = serde_yaml::to_string(&rows).unwrap();
        std::fs::write(&path, &before).unwrap();
        let patch = dsh_launch_patch(&dir, &root).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(!patch.to_string().contains(&source.api_key));
        let mut expected = rows[index].clone();
        expected["config"]["providers"][&provider]["models"][0]["reasoningEfforts"] =
            json!({"low":"low","high":"high","max":"max"});
        assert_eq!(patch, expected);
        let mut redirected = rows.clone();
        redirected[index]["config"]["providers"][&provider]["baseURL"] =
            json!("https://other.invalid");
        std::fs::write(&path, serde_yaml::to_string(&redirected).unwrap()).unwrap();
        assert!(dsh_launch_patch(&dir, &root).is_none());
        for value in [json!(false), json!({"medium":"medium"})] {
            rows[index]["config"]["providers"][&provider]["models"][0]["reasoningEfforts"] = value;
            std::fs::write(&path, serde_yaml::to_string(&rows).unwrap()).unwrap();
            assert!(dsh_launch_patch(&dir, &root).is_none());
        }
        std::fs::write(&path, before).unwrap();
        let mut direct = source.clone();
        direct.model_policies.insert(
            "deepseek".into(),
            serde_json::from_value(json!({
                "modelIds":[model],"defaultModel":model,"overrides":{(model):{"efforts":["medium"]}}
            }))
            .unwrap(),
        );
        let patch = super::super::dsh::legacy_effort_patch(&root, &profile, &direct).unwrap();
        assert_eq!(
            patch["config"]["providers"][&provider]["models"][0]["reasoningEfforts"],
            json!({"medium":"medium"})
        );
        std::fs::write(root.join("cordis.patch.yml"), "[]").unwrap();
        assert!(dsh_launch_patch(&dir, &root).is_none());
        std::fs::remove_file(root.join("cordis.patch.yml")).unwrap();
        source.name = "Not reapplied".into();
        upsert(&dir, source).unwrap();
        assert!(dsh_launch_patch(&dir, &root).is_none());
    }

    #[test]
    fn dsh_manual_levels_replace_discovered_disablement_and_stale_levels() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("dsh");
        let model = "deepseek-v4.1-flash-1214";
        let mut source = fixture("openai_responses");
        source.model_policies = serde_json::from_value(json!({"codex":{
            "modelIds":[model,"other"],"defaultModel":model,
            "overrides":{(model):{"efforts":["low","high","max"]},"other":{"efforts":["high"]}}
        }}))
        .unwrap();
        let saved = upsert(&dir, source).unwrap();
        let id = saved["id"].as_str().unwrap();
        let mut discovered = catalog(&["openai_chat"]);
        discovered.models = serde_json::from_value(json!([
            {"id":model,"name":model,"reasoning":{"efforts":[]}},
            {"id":"other","name":"other","reasoning":{"efforts":[{"reasoningEffort":"medium","description":"Medium"}]}}
        ]))
        .unwrap();
        set_catalog(&dir, id, &get(&dir, id).unwrap().revision, discovered).unwrap();
        let source = get(&dir, id).unwrap();
        let mut legacy = source.clone();
        legacy.model_policies.clear();
        apply_at(&dir, &legacy, "deepseek", model, &root).unwrap();
        let provider = selected_provider(&active_profile(&dir, "deepseek").unwrap().unwrap());
        let path = root.join("profiles/web/cordis.patch.yml");
        let native = || {
            let rows: Vec<Value> =
                serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            rows.into_iter()
                .find(|row| row["id"] == "llm-pi-ai")
                .unwrap()
        };
        let before = native();
        let mut expected = before.clone();
        let models = &mut expected["config"]["providers"][&provider]["models"];
        assert_eq!(models[0]["reasoningEfforts"], false);
        assert_eq!(models[1]["reasoningEfforts"], json!({"medium":"medium"}));
        models[0]["reasoningEfforts"] = json!({"low":"low","high":"high","max":"max"});
        models[1]["reasoningEfforts"] = json!({"high":"high"});
        assert_eq!(dsh_launch_patch(&dir, &root), Some(expected.clone()));
        assert_eq!(native(), before);
        apply_at(&dir, &source, "deepseek", model, &root).unwrap();
        assert_eq!(native(), expected);
        assert!(dsh_launch_patch(&dir, &root).is_none());
    }

    #[test]
    fn dsh_reapply_inherits_only_unambiguous_model_capabilities() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("dsh");
        let id = "deepseek-v4.1-flash-1214";
        let mut source = fixture("openai_responses");
        source.model_policies = serde_json::from_value(json!({"codex":{
            "defaultModel":id,"modelIds":[id,"private"],"overrides":{
                (id):{"efforts":["low","high","max"],"acceptsImages":true,"contextWindow":1000000},
                "private":{"acceptsImages":true}
            }
        }}))
        .unwrap();
        let saved = upsert(&dir, source).unwrap();
        let mut source = get(&dir, saved["id"].as_str().unwrap()).unwrap();
        source.catalog = Some(catalog(&["openai_chat"]));
        let pricing = json!({"models":{(id):{"input":["text"],"reasoningEfforts":[{"reasoningEffort":"medium","description":"Medium"}]}}});
        let project = |connection: &Connection| {
            apply_at_with_catalog(&dir, connection, "deepseek", id, &root, &pricing).unwrap();
            let rows: Value = serde_yaml::from_str(
                &std::fs::read_to_string(root.join("profiles/web/cordis.patch.yml")).unwrap(),
            )
            .unwrap();
            let pi = rows
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == "llm-pi-ai")
                .unwrap();
            pi["config"]["providers"]
                .as_object()
                .unwrap()
                .values()
                .next()
                .unwrap()["models"]
                .clone()
        };
        let models = project(&source);
        assert_eq!(
            models[0]["reasoningEfforts"],
            json!({"low":"low","high":"high","max":"max"})
        );
        assert_eq!(models[0]["input"], json!(["text", "image"]));
        assert_ne!(models[0]["contextWindow"], 1000000);
        assert_eq!(models.as_array().unwrap().len(), 3);
        assert!(models
            .as_array()
            .unwrap()
            .iter()
            .all(|model| model["id"] != "private"));
        source.model_policies.insert(
            "deepseek".into(),
            serde_json::from_value(json!({
                "modelIds":[id],"defaultModel":id,"overrides":{(id):{"acceptsImages":false}}
            }))
            .unwrap(),
        );
        let curated = project(&source);
        assert_eq!(curated.as_array().unwrap().len(), 1);
        assert_eq!(curated[0]["input"], json!(["text"]));
        assert_eq!(
            curated[0]["reasoningEfforts"],
            models[0]["reasoningEfforts"]
        );
        source.model_policies.insert(
            "grok".into(),
            serde_json::from_value(json!({
                "modelIds":[id],"defaultModel":id,"overrides":{(id):{"efforts":["high"]}}
            }))
            .unwrap(),
        );
        assert_eq!(
            project(&source)[0]["reasoningEfforts"],
            json!({"medium":"medium"})
        );
        source
            .model_policies
            .get_mut("deepseek")
            .unwrap()
            .overrides
            .get_mut(id)
            .unwrap()
            .efforts = Some(vec![]);
        assert_eq!(project(&source)[0]["reasoningEfforts"], false);
    }

    #[test]
    fn dsh_apply_projects_shared_metadata_and_reuses_only_its_own_connection_route() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("dsh");
        let first = saved(&dir, "openai_chat");
        set_catalog(&dir, &first.id, &first.revision, catalog(&["openai_chat"])).unwrap();
        let first = get(&dir, &first.id).unwrap();
        let second = saved(&dir, "openai_responses");
        let shared = json!({"models":{"other":{
            "displayName":"Shared Other", "contextWindowTokens":9999999,
            "reasoningEfforts":[{"reasoningEffort":"low","description":"Low"},{"reasoningEffort":"high","description":"High"}],
            "defaultReasoningEffort":"high"
        }}});
        let a = apply_at_with_catalog(&dir, &first, "deepseek", "other", &root, &shared).unwrap();
        apply_at_with_catalog(&dir, &second, "deepseek", "second-model", &root, &shared).unwrap();
        let b = apply_at_with_catalog(&dir, &first, "deepseek", "other", &root, &shared).unwrap();
        assert_eq!(a["profileId"], b["profileId"]);
        let rows: Value = serde_yaml::from_str(
            &std::fs::read_to_string(root.join("profiles/web/cordis.patch.yml")).unwrap(),
        )
        .unwrap();
        let pi = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == "llm-pi-ai")
            .unwrap();
        let routes = pi["config"]["providers"].as_object().unwrap();
        assert_eq!(routes.len(), 2);
        let route = &routes[&format!("remote-codex-{}", a["profileId"].as_str().unwrap())];
        let model = &route["models"][0];
        assert_eq!(model["name"], "Shared Other");
        assert_eq!(model["contextWindow"], 32768);
        assert_eq!(
            model["reasoningEfforts"],
            json!({"low":"low","high":"high"})
        );
        assert!(route.get("reasoning").is_none());
        // Relay hints never become fake endpoint discovery facts.
        let source = get(&dir, &first.id).unwrap();
        assert_eq!(
            source.catalog.unwrap().model("other").unwrap().name,
            "other"
        );
    }
    #[test]
    fn restoring_reapplied_connection_recovers_the_prior_revision_and_model() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("store");
        let root = temp.path().join("claude");
        let first = saved(&dir, "anthropic");
        let original = apply_at(&dir, &first, "claude", "original-model", &root).unwrap();
        let mut edited = first.clone();
        edited.name = "Edited connection".into();
        upsert(&dir, edited).unwrap();
        let latest = get(&dir, &first.id).unwrap();
        let applied = apply_at(&dir, &latest, "claude", "updated-model", &root).unwrap();
        assert_eq!(original["profileId"], applied["profileId"]);
        super::super::restore(&dir, applied["backupId"].as_str().unwrap()).unwrap();
        let listed = list(&dir).unwrap();
        assert_eq!(listed["bindings"]["claude"]["revision"], first.revision);
        assert_eq!(listed["bindings"]["claude"]["model"], "original-model");
        assert_eq!(listed["connections"][0]["revision"], latest.revision);
        let native: Value =
            serde_json::from_slice(&std::fs::read(root.join("settings.json")).unwrap()).unwrap();
        assert_eq!(native["env"]["ANTHROPIC_MODEL"], "original-model");
    }
    #[tokio::test]
    async fn four_protocols_use_correct_wire_auth_and_extract_only_final_text() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        for (protocol, path, reply) in [
            (
                "openai_chat",
                "/v1/chat/completions",
                json!({"choices":[{"finish_reason":"stop","message":{"content":"Edited text"}}]}),
            ),
            (
                "openai_responses",
                "/v1/responses",
                json!({"status":"completed","output":[{"type":"reasoning","content":[{"type":"output_text","text":"Hidden"}]},{"type":"message","content":[{"type":"output_text","text":"Edited text"}]}]}),
            ),
            (
                "anthropic",
                "/v1/messages",
                json!({"stop_reason":"end_turn","content":[{"type":"thinking","thinking":"Hidden"},{"type":"text","text":"Edited text"}]}),
            ),
            (
                "gemini",
                "/v1/models/fixture-model:generateContent",
                json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"thought":true,"text":"Hidden"},{"text":"Edited text"}]}}]}),
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let expected_path = path.to_string();
            let protocol = protocol.to_string();
            let server_protocol = protocol.clone();
            let server = tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut data = Vec::new();
                let mut buf = [0; 8192];
                loop {
                    let n = sock.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    data.extend_from_slice(&buf[..n]);
                    if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..end]);
                        let len = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|v| v.parse::<usize>().unwrap())
                            })
                            .unwrap();
                        if data.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8(data).unwrap();
                assert!(text.starts_with(&format!("POST {expected_path} ")));
                let head = text.split("\r\n\r\n").next().unwrap().to_ascii_lowercase();
                assert!(head.contains(match server_protocol.as_str() {
                    "anthropic" => "x-api-key: test-fixture-secret-123",
                    "gemini" => "x-goog-api-key: test-fixture-secret-123",
                    _ => "authorization: bearer test-fixture-secret-123",
                }));
                assert!(head.contains("x-project: test-project"));
                let body: Value =
                    serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert!(!body.to_string().contains("test-fixture-secret"));
                let bytes = reply.to_string();
                sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",bytes.len(),bytes).as_bytes()).await.unwrap();
            });
            let mut c = fixture(&protocol);
            c.base_url = format!("http://{addr}/v1");
            c.headers.insert("x-project".into(), "test-project".into());
            assert_eq!(
                complete(&c, "", "System text", "User text", 100)
                    .await
                    .unwrap(),
                "Edited text",
                "{protocol}"
            );
            server.await.unwrap();
        }
    }
    #[test]
    fn protocol_compatibility_tracks_real_harness_adapters() {
        assert!(!fixture("openai_chat").compatible("codex"));
        assert!(fixture("openai_responses").compatible("codex"));
        assert!(fixture("openai_responses").compatible("deepseek"));
        assert!(fixture("anthropic").compatible("deepseek"));
        assert!(!fixture("gemini").compatible("claude"));
        let mut headers = fixture("openai_chat");
        headers.headers.insert("x-project".into(), "test".into());
        assert!(headers.validate_application("grok").is_err());
        assert!(headers.validate_application("deepseek").is_ok());
    }

    #[test]
    fn owner_model_inputs_override_upstream_and_catalog_in_dsh_projection() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("store");
        let dsh_root = temp.path().join("dsh");
        let mut c = fixture("openai_chat");
        c.model = "custom-vision".into();
        c.model_inputs
            .insert("custom-vision".into(), vec!["text".into(), "image".into()]);
        c.model_inputs
            .insert("forced-text".into(), vec!["text".into()]);
        let saved = upsert(&store, c).unwrap();
        let id = saved["id"].as_str().unwrap().to_string();
        let rev = saved["revision"].as_str().unwrap().to_string();
        assert_eq!(
            saved["modelInputs"]["custom-vision"],
            json!(["text", "image"])
        );
        assert_eq!(saved["modelInputs"]["forced-text"], json!(["text"]));

        set_catalog(
            &store,
            &id,
            &rev,
            Catalog {
                checked_at: "2030-01-01T00:00:00Z".into(),
                truncated: false,
                models: serde_json::from_value(json!([
                    {"id": "custom-vision", "name": "Custom Vision"},
                    {"id": "deepseek-v4-1-flash-1017", "name": "Flash 1017"},
                    {"id": "forced-text", "name": "Forced Text", "input": ["text", "image"]}
                ]))
                .unwrap(),
                protocols: vec![],
            },
        )
        .unwrap();

        let catalog = json!({"models": {
            "deepseek-v4-1-flash-1017": {"input": ["text", "image"]}
        }});
        let loaded = get(&store, &id).unwrap();
        apply_at_with_catalog(
            &store,
            &loaded,
            "deepseek",
            "custom-vision",
            &dsh_root,
            &catalog,
        )
        .unwrap();

        let patch =
            std::fs::read_to_string(dsh_root.join("profiles/web/cordis.patch.yml")).unwrap();
        let rows: serde_yaml::Value = serde_yaml::from_str(&patch).unwrap();
        let pi = rows
            .as_sequence()
            .unwrap()
            .iter()
            .find(|v| v["id"].as_str() == Some("llm-pi-ai"))
            .unwrap();
        let (_, provider) = pi["config"]["providers"]
            .as_mapping()
            .unwrap()
            .iter()
            .next()
            .unwrap();
        let models = provider["models"].as_sequence().unwrap();
        let input_of = |model_id: &str| {
            let entry = models
                .iter()
                .find(|m| m["id"].as_str() == Some(model_id))
                .unwrap();
            serde_json::to_value(&entry["input"]).unwrap()
        };
        assert_eq!(input_of("custom-vision"), json!(["text", "image"]));
        assert_eq!(
            input_of("deepseek-v4-1-flash-1017"),
            json!(["text", "image"])
        );
        assert_eq!(input_of("forced-text"), json!(["text"]));

        // set_model_input toggles a single model cleanly.
        let toggled = set_model_input(
            &store,
            &id,
            "forced-text",
            Some(vec!["text".into(), "image".into()]),
        )
        .unwrap();
        assert_eq!(
            toggled.model_inputs.get("forced-text").map(Vec::as_slice),
            Some(&["text".to_string(), "image".to_string()][..])
        );
    }
}

#[cfg(test)]
mod completion_image_tests {
    use super::*;

    fn image() -> CompletionImage {
        CompletionImage {
            media_type: "image/png".into(),
            data: "aGk=".into(),
        }
    }

    #[test]
    fn text_only_bodies_are_unchanged_and_images_use_each_protocol_shape() {
        let plain = completion_body("openai_responses", "m", "s", "u", &[], 9).unwrap();
        assert_eq!(plain["input"], "u");
        let chat = completion_body("openai_chat", "m", "s", "u", &[image()], 9).unwrap();
        assert_eq!(
            chat["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,aGk="
        );
        let responses = completion_body("openai_responses", "m", "s", "u", &[image()], 9).unwrap();
        assert_eq!(responses["input"][0]["content"][0]["text"], "u");
        assert_eq!(responses["input"][0]["content"][1]["type"], "input_image");
        let anthropic = completion_body("anthropic", "m", "s", "u", &[image()], 9).unwrap();
        assert_eq!(
            anthropic["messages"][0]["content"][0]["source"]["data"],
            "aGk="
        );
        assert_eq!(anthropic["messages"][0]["content"][1]["text"], "u");
        let gemini = completion_body("gemini", "m", "s", "u", &[image()], 9).unwrap();
        assert_eq!(
            gemini["contents"][0]["parts"][1]["inline_data"]["mime_type"],
            "image/png"
        );
    }
}
