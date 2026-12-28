use crate::http::{map_err, ApiErr, AppState};
use anyhow::{ensure, Context, Result};
use axum::{
    extract::{Query, State},
    Json,
};
use pockymoe_protocol::Provider;
use pockymoe_runtime::Supervisor;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Template {
    name: String,
    #[serde(default)]
    description: String,
    provider: Provider,
    agent_id: String,
    model: String,
    reasoning_effort: Option<String>,
    run_mode: Option<String>,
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
    fn validate(&self) -> Result<()> {
        line(&self.name, "template name", 80)?;
        if !self.description.is_empty() {
            line(&self.description, "description", 240)?;
        }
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
                "run mode requires DSH (--agent deepseek)"
            );
            line(mode, "run mode", 256)?;
        }
        Ok(())
    }

    pub fn apply(self, input: &mut Value) {
        input["provider"] = json!(self.provider);
        input["agentId"] = json!(self.agent_id);
        input["model"] = json!(self.model);
        input["reasoningEffort"] = json!(self.reasoning_effort);
        input["runMode"] = json!(self.run_mode);
    }
}

fn key(name: &str) -> String {
    format!("thread-template:{name}")
}

pub(crate) fn find(state: &Supervisor, name: &str) -> Result<Template> {
    let stored = state.db.get_kv(&key(name))?.with_context(|| {
        format!("template `{name}` not found on this device; use thread templates")
    })?;
    Ok(serde_json::from_str(&stored)?)
}

pub(crate) fn list(state: &Supervisor) -> Result<Value> {
    let names = state
        .db
        .get_kv("model_display_names")?
        .and_then(|stored| serde_json::from_str::<Value>(&stored).ok())
        .unwrap_or_default();
    state.db.with(|conn| {
        let mut query =
            conn.prepare("SELECT value FROM kv WHERE key GLOB 'thread-template:*' ORDER BY key")?;
        let mut templates = Vec::new();
        let mut labels = json!({});
        for row in query.query_map([], |row| row.get::<_, String>(0))? {
            let template = serde_json::from_str::<Template>(&row?)?;
            let model = &template.model;
            let fallback = pockymoe_protocol::pricing::model_id(model);
            labels[model] = json!(names[model]
                .as_str()
                .filter(|name| !name.is_empty() && *name != model)
                .unwrap_or(&fallback));
            templates.push(template);
        }
        Ok(json!({"templates":templates, "modelNames":labels}))
    })
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Change {
    Create {
        template: Template,
    },
    Update {
        previous: Template,
        template: Template,
    },
    Delete {
        previous: Template,
    },
}

pub(crate) fn change(state: &Supervisor, change: Change) -> Result<Value> {
    let (previous, next) = match change {
        Change::Create { template } => (None, Some(template)),
        Change::Update { previous, template } => (Some(previous), Some(template)),
        Change::Delete { previous } => (Some(previous), None),
    };
    if let Some(template) = &next {
        template.validate()?;
    }
    state.db.with(|conn| {
        let tx = conn.unchecked_transaction()?;
        if let Some(previous) = &previous {
            let removed = tx.execute(
                "DELETE FROM kv WHERE key=?1 AND value=?2",
                [key(&previous.name), serde_json::to_string(previous)?],
            )?;
            ensure!(
                removed == 1,
                "conflict: template changed or removed; refresh and retry"
            );
        }
        if let Some(template) = &next {
            let added = tx.execute(
                "INSERT OR IGNORE INTO kv(key,value) VALUES(?1,?2)",
                [key(&template.name), serde_json::to_string(template)?],
            )?;
            ensure!(
                added == 1,
                "conflict: template `{}` already exists",
                template.name
            );
        }
        tx.commit()?;
        Ok(json!({"template":next, "deleted":next.is_none()}))
    })
}

pub(crate) async fn index(State(state): State<AppState>) -> Result<Json<Value>, ApiErr> {
    list(&state).map(Json).map_err(map_err)
}

pub(crate) async fn save(
    State(state): State<AppState>,
    Json(input): Json<Change>,
) -> Result<Json<Value>, ApiErr> {
    change(&state, input).map(Json).map_err(map_err)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation_tests::{cli, setup, thread};

    fn example() -> Value {
        json!({"name":"研究者", "description":"Compare sources", "agentId":"codex", "provider":"codex", "model":"ios-e2e-stream", "reasoningEffort":"high", "runMode":null})
    }

    #[tokio::test]
    async fn template_shared_between_cli_and_settings_never_names_threads_or_copies_tasks() {
        let fixture = setup().await;
        let state = &fixture.state;
        let parent = thread(state, &fixture.open).await;
        let item = example();
        let create = json!({"operation":"templateCreate", "template":item});
        cli(&fixture, Some(&parent), create.clone()).await.unwrap();
        assert!(cli(&fixture, None, create).await.is_err());
        assert_eq!(
            index(State(state.clone())).await.ok().unwrap().0["templates"][0],
            item
        );
        for number in 1..=5 {
            let name = format!("research-{number}");
            let result = cli(
                &fixture,
                Some(&parent),
                json!({"operation":"createConfigured", "template":"研究者", "name":name}),
            )
            .await
            .unwrap();
            assert_eq!(result["name"], name);
            assert_eq!(result["template"], "研究者");
            let child = state
                .get_thread(result["threadId"].as_str().unwrap())
                .unwrap();
            assert_ne!(child.title, "研究者");
            assert_eq!(child.model.as_deref(), Some("ios-e2e-stream"));
            assert_eq!(child.reasoning_effort.as_deref(), Some("high"));
            assert_eq!(child.approval_mode, "yolo");
            assert!(child.agent_role.is_none());
        }
        let mut next = item.clone();
        next["name"] = json!("research");
        let web_change = |previous: Value, template: Value| {
            serde_json::from_value::<Change>(
                json!({"action":"update","previous":previous,"template":template}),
            )
            .unwrap()
        };
        assert!(save(
            State(state.clone()),
            Json(web_change(item.clone(), next.clone())),
        )
        .await
        .is_ok());
        assert!(change(state, web_change(item.clone(), item)).is_err());
        let listed = cli(&fixture, Some(&parent), json!({"operation":"templates"}))
            .await
            .unwrap();
        assert_eq!(listed["templates"], json!([next]));
        cli(
            &fixture,
            Some(&parent),
            json!({"operation":"templateDelete", "name":"research"}),
        )
        .await
        .unwrap();
        assert!(find(state, "research").is_err());
    }

    #[tokio::test]
    async fn template_rejects_invalid_fields_and_conflicting_renames() {
        let fixture = setup().await;
        let state = &fixture.state;
        for (field, value) in [
            ("name", " "),
            ("description", "a\nb"),
            ("reasoningEffort", "high;"),
            ("runMode", "plugin:notes"),
            ("approvalMode", "guarded"),
            ("prompt", "task"),
        ] {
            let mut invalid = example();
            invalid[field] = json!(value);
            assert!(cli(
                &fixture,
                None,
                json!({"operation":"templateCreate","template":invalid})
            )
            .await
            .is_err());
        }
        let other = json!({"name":"notes", "agentId":"deepseek", "provider":"acp", "model":"default", "runMode":"plugin:notes"});
        for template in [example(), other.clone()] {
            cli(
                &fixture,
                None,
                json!({"operation":"templateCreate","template":template}),
            )
            .await
            .unwrap();
        }
        assert!(cli(
            &fixture,
            None,
            json!({"operation":"templateUpdate","name":"研究者","template":other})
        )
        .await
        .is_err());
        assert_eq!(
            list(state).unwrap()["templates"].as_array().unwrap().len(),
            2
        );
        assert!(cli(
            &fixture,
            None,
            json!({"operation":"createConfigured","template":"missing","workspaceId":fixture.open})
        )
        .await
        .is_err());
    }
}
