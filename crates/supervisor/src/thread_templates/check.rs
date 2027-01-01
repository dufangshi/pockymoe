//! What this device lacks to run a template: its harness, model, reasoning
//! effort and DSH run mode, resolved like thread creation does.
use super::Template;
use anyhow::Result;
use pockymoe_protocol::{ModelOptionDto, Provider};
use pockymoe_runtime::Supervisor;
use serde::Serialize;
use serde_json::{json, Value};
use std::{path::Path, time::Duration};

/// Discovery may have to start a harness; a saved template does not wait longer.
const REPORT_WAIT: Duration = Duration::from_secs(20);
const SHOWN: usize = 20;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Problem {
    /// The template's field, as its JSON names it.
    field: &'static str,
    /// The ID this device does not offer.
    value: String,
    /// `missing`; or `unavailable`, when it is known but cannot run.
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    available: Vec<String>,
}

impl Problem {
    fn new(field: &'static str, value: &str, available: Vec<String>) -> Self {
        Self {
            field,
            value: value.into(),
            state: "missing",
            detail: None,
            available,
        }
    }

    fn unavailable(field: &'static str, value: &str, detail: String) -> Self {
        Self {
            state: "unavailable",
            detail: Some(detail),
            ..Self::new(field, value, Vec::new())
        }
    }

    fn sentence(&self, name: &str) -> String {
        let (kind, flag, fix) = match self.field {
            "agentId" => ("harness", "--agent", "Install or enable it in Settings"),
            "model" => (
                "model",
                "--model",
                "Add the connection or sign-in that offers it",
            ),
            "reasoningEffort" => ("reasoning effort", "--reasoning-effort", ""),
            _ => (
                "DSH run mode",
                "--run-mode",
                "Install the plugin that provides it",
            ),
        };
        let mut text = match &self.detail {
            Some(detail) => format!("the {kind} `{}` cannot run ({detail}).", self.value),
            None => format!("it has no {kind} `{}`.", self.value),
        };
        if !self.available.is_empty() {
            let more = self.available.len().saturating_sub(SHOWN);
            text.push_str(&format!(
                " Available: {}{}.",
                self.available[..self.available.len() - more].join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            ));
        }
        let edit = format!("edit the template (thread template update {name:?} {flag} ID)");
        text.push_str(&if fix.is_empty() {
            format!(" To fix it, {edit}.")
        } else {
            format!(" {fix}, or {edit}.")
        });
        text
    }
}

/// A create request refused because its template cannot run here; carries the
/// problems as the response's `details`.
#[derive(Debug)]
pub(crate) struct TemplateUnavailable {
    message: String,
    pub(crate) details: Value,
}

impl std::fmt::Display for TemplateUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TemplateUnavailable {}

fn message(state: &Supervisor, template: &Template, problems: &[Problem]) -> String {
    let device = crate::peer_link::relay_identity(state)
        .map_or_else(|| "This device".into(), |device| device.device_name);
    let problems: Vec<_> = problems
        .iter()
        .map(|problem| problem.sentence(&template.name))
        .collect();
    format!(
        "{device} cannot run template `{}`: {} Then retry.",
        template.name,
        problems.join(" Also, ")
    )
}

/// The model and effort a template names against the models a thread could use.
fn model_problems(template: &Template, models: &[ModelOptionDto]) -> Vec<Problem> {
    let model = models
        .iter()
        .find(|model| model.model == template.model || model.id == template.model);
    if template.model != "default" && model.is_none() {
        let available = models.iter().map(|model| model.model.clone()).collect();
        return vec![Problem::new("model", &template.model, available)];
    }
    let Some(effort) = &template.reasoning_effort else {
        return vec![];
    };
    // Discovery only knows a model's efforts once a session on it reported
    // them; an empty list is unknown, not "none".
    let known: Vec<_> = model
        .into_iter()
        .flat_map(|model| &model.supported_reasoning_efforts)
        .map(|effort| effort.reasoning_effort.clone())
        .collect();
    if known.is_empty() || known.contains(effort) {
        return vec![];
    }
    vec![Problem::new("reasoningEffort", effort, known)]
}

/// The run mode against the harness's live list, which has each plugin's modes.
pub(super) fn mode_problem(mode: &str, modes: &[Value]) -> Option<Problem> {
    let Some(found) = modes.iter().find(|entry| entry["id"] == mode) else {
        let available = modes
            .iter()
            .filter(|entry| entry["broken"].is_null())
            .filter_map(|entry| entry["id"].as_str().map(str::to_owned))
            .collect();
        return Some(Problem::new("runMode", mode, available));
    };
    let broken = &found["broken"];
    (!broken.is_null()).then(|| {
        let reason = broken
            .as_str()
            .map_or_else(|| broken.to_string(), str::to_owned);
        Problem::unavailable("runMode", mode, reason)
    })
}

/// A harness that is not installed answers discovery with a built-in list, so
/// ask the installation first. `None` when it can run as far as is known.
async fn harness_problem(state: &Supervisor, template: &Template) -> Option<Problem> {
    let id = template.agent_id.as_str();
    if template.provider != Provider::Acp {
        return None;
    }
    let agents = match state.list_agents(template.provider).await {
        Ok(agents) => agents,
        Err(error) => return Some(Problem::unavailable("agentId", id, error.to_string())),
    };
    let missing = |agent: &ModelOptionDto| {
        agent
            .acp_agent
            .as_ref()
            .and_then(|info| info["availability"].as_str())
            .filter(|state| matches!(*state, "adapter_missing" | "base_missing"))
            .map(str::to_owned)
    };
    // Nothing listed is unknown, not "none".
    if agents.is_empty() {
        return None;
    }
    let Some(agent) = agents.iter().find(|a| a.model == id || a.id == id) else {
        let available = agents
            .iter()
            .filter(|agent| missing(agent).is_none())
            .map(|agent| agent.model.clone())
            .collect();
        return Some(Problem::new("agentId", id, available));
    };
    missing(agent).map(|state| {
        let reason = if state == "adapter_missing" {
            "its ACP adapter is not installed"
        } else {
            "it is not installed"
        };
        Problem::unavailable("agentId", id, reason.into())
    })
}

/// `models` is what creation already discovered for this template's harness in
/// `cwd`, as the creating thread's profile sees it.
async fn problems(
    state: &Supervisor,
    creator: Option<&str>,
    cwd: &str,
    template: &Template,
    models: &Result<Vec<ModelOptionDto>>,
) -> Vec<Problem> {
    if let Some(problem) = harness_problem(state, template).await {
        return vec![problem];
    }
    let mut problems = match models {
        Ok(models) => model_problems(template, models),
        Err(error) => {
            return vec![Problem::unavailable(
                "agentId",
                &template.agent_id,
                format!("{error:#}"),
            )]
        }
    };
    if let Some(mode) = &template.run_mode {
        let catalog = state
            .with_thread_profile(
                creator,
                state.harness_catalog(template.provider, Some(&template.agent_id), Some(cwd)),
            )
            .await;
        problems.extend(match catalog {
            Ok(catalog) => mode_problem(
                mode,
                catalog["runModes"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            ),
            Err(error) => Some(Problem::unavailable(
                "runMode",
                mode,
                format!("DSH did not list its modes: {error:#}"),
            )),
        });
    }
    problems
}

/// Refuses a template this device cannot run, before anything of the thread
/// exists. Nothing is substituted: the caller corrects it and retries.
pub(crate) async fn ensure_usable(
    state: &Supervisor,
    creator: Option<&str>,
    cwd: &Path,
    template: &Template,
    models: &Result<Vec<ModelOptionDto>>,
) -> Result<()> {
    let problems = problems(state, creator, &cwd.to_string_lossy(), template, models).await;
    if problems.is_empty() {
        return Ok(());
    }
    Err(TemplateUnavailable {
        message: message(state, template, &problems),
        details: json!({
            "template": template.name,
            "templateId": template.id,
            "revision": template.revision,
            "problems": problems,
        }),
    }
    .into())
}

/// Adds `runnable` (null when discovery did not answer in time) and, if it is
/// false, `problems` and the same message a create would be refused with.
pub(super) async fn report(
    state: &Supervisor,
    viewer: Option<&str>,
    template: &Template,
    reply: &mut Value,
) {
    let cwd = state.config.workspace_root.to_string_lossy().into_owned();
    let found = tokio::time::timeout(REPORT_WAIT, async {
        let models = state
            .with_thread_profile(
                viewer,
                state.list_models(template.provider, Some(&template.agent_id), Some(&cwd)),
            )
            .await;
        problems(state, viewer, &cwd, template, &models).await
    })
    .await;
    match found {
        Err(_) => reply["runnable"] = Value::Null,
        Ok(problems) if problems.is_empty() => reply["runnable"] = json!(true),
        Ok(problems) => {
            reply["runnable"] = json!(false);
            reply["warning"] = json!(message(state, template, &problems));
            reply["problems"] = json!(problems);
        }
    }
}
