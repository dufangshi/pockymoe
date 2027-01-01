//! Device templates: named run settings and a preset prompt for new threads,
//! shared by the CLI and Settings (docs/thread-interaction.md, "Device templates").
//!
//! Each template is one `kv` record with a stable ID and a revision that changes
//! with its content. `sync` copies templates between the owner's devices and
//! `check` says what this device lacks to run one.
mod check;
mod sync;
#[cfg(test)]
mod tests;

pub(crate) use check::{ensure_usable, TemplateUnavailable};

use crate::http::{map_err, ApiErr, AppState};
use anyhow::{bail, ensure, Context, Result};
use axum::{
    extract::{Query, State},
    Json,
};
use pockymoe_protocol::{now_rfc3339, Provider};
use pockymoe_runtime::{interaction::TemplatePrompt, Supervisor};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const RECORD: &str = "template-record:";
/// Set once the templates of 0.14.60 and older (`thread-template:NAME`) were
/// copied. They stay, so going back to such a version still finds them.
const MIGRATED: &str = "template-records-migrated";
const NAME_LIMIT: usize = 80;
/// Long enough for working instructions; a handoff to another harness carries
/// it besides the conversation.
const PROMPT_LIMIT: usize = 16_000;
/// What an edit may name; everything else about a record is the Supervisor's.
const EDITABLE: [&str; 8] = [
    "name",
    "description",
    "prompt",
    "provider",
    "agentId",
    "model",
    "reasoningEffort",
    "runMode",
];
/// A client that edits by sending back what it read also sends these.
const MANAGED: [&str; 4] = ["id", "revision", "updatedAt", "source"];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Template {
    #[serde(default)]
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) revision: u64,
    pub(crate) name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    prompt: String,
    #[serde(default = "acp")]
    provider: Provider,
    agent_id: String,
    #[serde(default = "default_model")]
    model: String,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    run_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    updated_at: Option<String>,
    /// The template on another device this one is a copy of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<sync::Source>,
}

fn acp() -> Provider {
    Provider::Acp
}

fn default_model() -> String {
    "default".into()
}

pub(crate) fn validate_effort(effort: &str) -> Result<()> {
    ensure!(
        !effort.is_empty()
            && effort.len() <= 32
            && effort
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'),
        "invalid reasoning effort"
    );
    Ok(())
}

fn line(value: &str, field: &str, limit: usize) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.trim() == value
            && value.chars().count() <= limit
            && !value.chars().any(char::is_control)
            && !value.contains(['\u{2028}', '\u{2029}']),
        "invalid {field}; expected one line of up to {limit} characters"
    );
    Ok(())
}

impl Template {
    /// Line ends and the blank space around the preset prompt carry no meaning.
    fn normalized(mut self) -> Self {
        self.prompt = self.prompt.replace("\r\n", "\n").trim().to_owned();
        self
    }

    fn validate(&self) -> Result<()> {
        line(&self.name, "template name", NAME_LIMIT)?;
        if !self.description.is_empty() {
            line(&self.description, "description", 240)?;
        }
        ensure!(
            self.prompt.chars().count() <= PROMPT_LIMIT
                && !self
                    .prompt
                    .chars()
                    .any(|ch| ch.is_control() && ch != '\n' && ch != '\t'),
            "invalid prompt; expected plain text of up to {PROMPT_LIMIT} characters"
        );
        line(&self.agent_id, "agent", 128)?;
        ensure!(
            self.provider == Provider::Acp || self.provider.as_str() == self.agent_id,
            "agent and provider do not match"
        );
        line(&self.model, "model", 2048)?;
        if let Some(effort) = &self.reasoning_effort {
            validate_effort(effort)?;
        }
        if let Some(mode) = &self.run_mode {
            ensure!(
                self.agent_id == "deepseek",
                "run mode requires DSH (agent deepseek); clear the run mode to use another agent"
            );
            line(mode, "run mode", 256)?;
        }
        Ok(())
    }

    /// Applies an edit: only the named fields change, and null clears one.
    fn patched(&self, changes: &Value) -> Result<Self> {
        let changes = changes.as_object().context("changes must be an object")?;
        let mut next = serde_json::to_value(self)?;
        for (field, value) in changes {
            ensure!(
                EDITABLE.contains(&field.as_str()),
                "unknown template field `{field}`"
            );
            next[field] = match (field.as_str(), value) {
                ("name" | "agentId" | "provider", Value::Null) => bail!("{field} cannot be empty"),
                ("description" | "prompt", Value::Null) => json!(""),
                ("model", Value::Null) => json!("default"),
                (_, value) => value.clone(),
            };
        }
        let next = serde_json::from_value::<Self>(next)?.normalized();
        next.validate()?;
        Ok(next)
    }

    /// Everything that decides how a thread runs and how the template reads,
    /// without its name: two copies with the same hash are the same template.
    fn hash(&self) -> String {
        let content = json!([
            self.description,
            self.prompt,
            self.provider,
            self.agent_id,
            self.model,
            self.reasoning_effort,
            self.run_mode
        ]);
        hex(&Sha256::digest(content.to_string()))
    }

    /// Fills a create request with the template's run settings.
    pub(crate) fn apply(&self, input: &mut Value) {
        input["provider"] = json!(self.provider);
        input["agentId"] = json!(self.agent_id);
        input["model"] = json!(self.model);
        input["reasoningEffort"] = json!(self.reasoning_effort);
        input["runMode"] = json!(self.run_mode);
    }

    /// What `AgentOptions` needs so the new thread's first task carries the
    /// preset prompt.
    pub(crate) fn preset(&self) -> TemplatePrompt {
        TemplatePrompt {
            template_id: self.id.clone(),
            name: self.name.clone(),
            revision: self.revision,
            prompt: self.prompt.clone(),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A new template from a request: known fields only, whatever ID it names.
fn incoming(value: &Value) -> Result<Template> {
    for field in value.as_object().context("template required")?.keys() {
        ensure!(
            EDITABLE.contains(&field.as_str()) || MANAGED.contains(&field.as_str()),
            "unknown template field `{field}`"
        );
    }
    let mut template = serde_json::from_value::<Template>(value.clone())?.normalized();
    template.validate()?;
    template.source = None;
    Ok(template)
}

/// The ID a template without one gets: devices that have not updated yet send
/// none, and a later update gives their templates this same ID.
fn legacy_id(name: &str) -> String {
    format!("name:{name}")
}

fn write(conn: &Connection, template: &Template) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
        params![
            format!("{RECORD}{}", template.id),
            serde_json::to_string(template)?
        ],
    )?;
    Ok(())
}

fn values(conn: &Connection, prefix: &str) -> Result<Vec<String>> {
    let mut query = conn.prepare(
        "SELECT value FROM kv WHERE substr(key,1,length(?1))=?1 AND key>=?1 ORDER BY key",
    )?;
    let rows = query.query_map([prefix], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Every template, by name.
fn load(conn: &Connection) -> Result<Vec<Template>> {
    let migrated: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv WHERE key=?1)",
        [MIGRATED],
        |row| row.get(0),
    )?;
    if !migrated {
        for stored in values(conn, "thread-template:")? {
            // One unreadable record must not hide the others.
            let Ok(mut template) = serde_json::from_str::<Template>(&stored) else {
                tracing::warn!("skipped an unreadable thread template");
                continue;
            };
            template.id = legacy_id(&template.name);
            template.revision = 1;
            write(conn, &template)?;
        }
        conn.execute("INSERT INTO kv(key,value) VALUES(?1,'1')", [MIGRATED])?;
    }
    let mut templates = values(conn, RECORD)?
        .iter()
        .map(|stored| Ok(serde_json::from_str(stored)?))
        .collect::<Result<Vec<Template>>>()?;
    templates.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(templates)
}

/// Reads and writes templates as one step.
fn transaction<T>(
    state: &Supervisor,
    work: impl FnOnce(&Connection, Vec<Template>) -> Result<T>,
) -> Result<T> {
    state.db.with(|conn| {
        let tx = conn.unchecked_transaction()?;
        let templates = load(&tx)?;
        let result = work(&tx, templates)?;
        tx.commit()?;
        Ok(result)
    })
}

/// A template by name, or by ID.
fn pick<'a>(templates: &'a [Template], name: &str) -> Result<&'a Template> {
    templates
        .iter()
        .find(|template| template.name == name)
        .or_else(|| templates.iter().find(|template| template.id == name))
        .with_context(|| {
            let names: Vec<_> = templates.iter().map(|t| t.name.as_str()).take(20).collect();
            let names = if names.is_empty() {
                "none are saved".into()
            } else {
                format!("available: {}", names.join(", "))
            };
            format!("template `{name}` not found on this device; {names}")
        })
}

fn ensure_name_free(templates: &[Template], name: &str, except: Option<&str>) -> Result<()> {
    ensure!(
        !templates
            .iter()
            .any(|template| template.name == name && Some(template.id.as_str()) != except),
        "conflict: template `{name}` already exists"
    );
    Ok(())
}

fn ensure_revision(template: &Template, expected: Option<u64>) -> Result<()> {
    ensure!(
        expected.is_none_or(|revision| revision == template.revision),
        "conflict: template `{}` changed: it is at revision {}, not {}; read it again and retry",
        template.name,
        template.revision,
        expected.unwrap_or_default()
    );
    Ok(())
}

/// The template a create request names, at the revision it was read at when the
/// caller pins one (a batch gives every member the same).
pub(crate) fn resolve(state: &Supervisor, name: &str, revision: Option<u64>) -> Result<Template> {
    transaction(state, |_, templates| {
        let template = pick(&templates, name)?;
        ensure_revision(template, revision)?;
        Ok(template.clone())
    })
}

pub(crate) fn list(state: &Supervisor) -> Result<Value> {
    let names = state
        .db
        .get_kv("model_display_names")?
        .and_then(|stored| serde_json::from_str::<Value>(&stored).ok())
        .unwrap_or_default();
    let templates = transaction(state, |_, templates| Ok(templates))?;
    let mut labels = json!({});
    for Template { model, .. } in &templates {
        let fallback = pockymoe_protocol::pricing::model_id(model);
        labels[model] = json!(names[model]
            .as_str()
            .filter(|name| !name.is_empty() && *name != model)
            .unwrap_or(&fallback));
    }
    // `schemaVersion` tells the Web, which updates on its own, that this device
    // stores preset prompts, edits by field and syncs by origin.
    Ok(json!({
        "schemaVersion": 2,
        "deviceId": state.db.host_id,
        "deviceName": crate::peer_link::relay_identity(state).map(|device| device.device_name),
        "templates": templates,
        "modelNames": labels,
    }))
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Change {
    Create {
        template: Value,
    },
    /// `id` with `changes`; or, from a Web page loaded before its update,
    /// `previous` with the whole `template`.
    Update {
        id: Option<String>,
        revision: Option<u64>,
        changes: Option<Value>,
        previous: Option<Value>,
        template: Option<Value>,
    },
    Delete {
        id: Option<String>,
        revision: Option<u64>,
        previous: Option<Value>,
    },
    Sync {
        source: sync::Device,
        template: Value,
        resolve: Option<sync::Resolve>,
    },
}

/// The record a request edits: named with an optional revision, or as the
/// client last read it.
fn edited(
    templates: &[Template],
    id: Option<String>,
    revision: Option<u64>,
    previous: Option<Value>,
) -> Result<Template> {
    if let Some(id) = id {
        let template = pick(templates, &id)?;
        ensure_revision(template, revision)?;
        return Ok(template.clone());
    }
    let previous = previous.context("template id required")?;
    let name = previous["name"].as_str().unwrap_or_default();
    let current = templates.iter().find(|template| template.name == name);
    let unchanged = |template: &&Template| {
        let current = serde_json::to_value(template).unwrap_or_default();
        EDITABLE
            .iter()
            .all(|field| previous.get(field).is_none_or(|old| *old == current[field]))
    };
    current
        .filter(unchanged)
        .cloned()
        .context("conflict: template changed or removed; refresh and retry")
}

pub(crate) fn change(state: &Supervisor, change: Change) -> Result<Value> {
    transaction(state, |conn, templates| {
        let (stored, changes) = match change {
            Change::Create { template } => {
                let mut template = incoming(&template)?;
                ensure_name_free(&templates, &template.name, None)?;
                template.id = uuid::Uuid::new_v4().to_string();
                template.revision = 1;
                template.updated_at = Some(now_rfc3339());
                write(conn, &template)?;
                return Ok(json!({"template":template, "deleted":false}));
            }
            Change::Delete {
                id,
                revision,
                previous,
            } => {
                let stored = edited(&templates, id, revision, previous)?;
                conn.execute(
                    "DELETE FROM kv WHERE key=?1",
                    [format!("{RECORD}{}", stored.id)],
                )?;
                return Ok(json!({"template":null, "deleted":true}));
            }
            Change::Sync {
                source,
                template,
                resolve,
            } => {
                let local = [
                    Some(state.db.host_id.clone()),
                    crate::peer_link::relay_identity(state).map(|device| device.device_id),
                ];
                return sync::apply(conn, &templates, &local, source, &template, resolve);
            }
            Change::Update {
                id,
                revision,
                changes,
                previous,
                template,
            } => {
                let changes = match (changes, template) {
                    (Some(changes), None) => changes,
                    (None, Some(mut template)) => {
                        let fields = template.as_object_mut().context("template required")?;
                        fields.retain(|field, _| !MANAGED.contains(&field.as_str()));
                        template
                    }
                    _ => bail!("template changes required"),
                };
                (edited(&templates, id, revision, previous)?, changes)
            }
        };
        let mut next = stored.patched(&changes)?;
        ensure_name_free(&templates, &next.name, Some(&stored.id))?;
        if next.name != stored.name || next.hash() != stored.hash() {
            next.revision += 1;
            next.updated_at = Some(now_rfc3339());
            write(conn, &next)?;
        }
        Ok(json!({"template":next, "deleted":false}))
    })
}

/// A change, with what this device lacks to run the saved template. The change
/// is kept either way: an unusable copy is there to be corrected.
pub(crate) async fn change_checked(
    state: &Supervisor,
    change: Change,
    viewer: Option<&str>,
) -> Result<Value> {
    let mut reply = self::change(state, change)?;
    if let Ok(template) = serde_json::from_value::<Template>(reply["template"].clone()) {
        check::report(state, viewer, &template, &mut reply).await;
    }
    Ok(reply)
}

/// The CLI's `template*` operations other than listing.
pub(crate) async fn command(
    state: &Supervisor,
    input: &Value,
    viewer: Option<&str>,
) -> Result<Value> {
    let id = || {
        input["name"]
            .as_str()
            .map(str::to_owned)
            .context("template name required")
    };
    let revision = input["revision"].as_u64();
    let value = |field: &str| input.get(field).filter(|value| !value.is_null()).cloned();
    let change = match input["operation"].as_str() {
        Some("templateCreate") => Change::Create {
            template: value("template").context("template required")?,
        },
        Some("templateUpdate") => Change::Update {
            id: Some(id()?),
            revision,
            changes: value("changes"),
            previous: None,
            template: value("template"),
        },
        Some("templateDelete") => Change::Delete {
            id: Some(id()?),
            revision,
            previous: None,
        },
        _ => return sync::pull(state, input, viewer).await,
    };
    change_checked(state, change, viewer).await
}

pub(crate) async fn index(State(state): State<AppState>) -> Result<Json<Value>, ApiErr> {
    list(&state).map(Json).map_err(map_err)
}

pub(crate) async fn save(
    State(state): State<AppState>,
    Json(input): Json<Change>,
) -> Result<Json<Value>, ApiErr> {
    change_checked(&state, input, None)
        .await
        .map(Json)
        .map_err(map_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HarnessQuery {
    agent_id: String,
}

pub(crate) async fn options(
    State(state): State<AppState>,
    Query(query): Query<HarnessQuery>,
) -> Result<Json<Value>, ApiErr> {
    discovery(
        &state,
        Provider::Acp,
        Some(&query.agent_id),
        &state.config.workspace_root.to_string_lossy(),
        true,
    )
    .await
    .map(Json)
    .map_err(map_err)
}

pub(crate) async fn discovery(
    state: &Supervisor,
    provider: Provider,
    agent: Option<&str>,
    cwd: &str,
    full: bool,
) -> Result<Value> {
    let agent = Some(agent.unwrap_or_else(|| match provider {
        Provider::Acp => "codex",
        other => other.as_str(),
    }));
    let mut catalog = state.harness_catalog(provider, agent, Some(cwd)).await?;
    let mut modes = catalog["runModes"].as_array().cloned().unwrap_or_default();
    for mode in &mut modes {
        mode["available"] = json!(mode["broken"].is_null());
    }
    let default = modes
        .iter()
        .find(|mode| mode["isDefault"] == true)
        .map(|mode| &mode["id"]);
    let mut response =
        json!({"provider":provider, "agent":agent, "defaultMode":default, "modes":modes});
    if full {
        let models = if catalog["models"].is_array() {
            catalog["models"].take()
        } else {
            json!(state.list_models(provider, agent, Some(cwd)).await?)
        };
        let capabilities = state.capabilities(provider, agent).await?;
        response["capabilities"] = json!(capabilities.effective_capabilities);
        response["availability"] = json!(capabilities.availability);
        let models_list = models.as_array().context("expected a list of models")?;
        let accepts_image = models_list.iter().any(|model| {
            model["input"]
                .as_array()
                .is_some_and(|kinds| kinds.iter().any(|kind| kind == "image"))
        });
        let known = !models_list.is_empty()
            && models_list.iter().all(|model| {
                model["input"]
                    .as_array()
                    .is_some_and(|kinds| !kinds.is_empty())
            });
        response["supportsImages"] = json!((accepts_image || known).then_some(accepts_image));
        response["models"] = models;
        response["beforeFirstTurnOnly"] = if modes.is_empty() {
            json!([])
        } else {
            json!(["runMode"])
        };
    }
    Ok(response)
}
