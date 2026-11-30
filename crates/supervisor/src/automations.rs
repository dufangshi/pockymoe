use crate::http::{map_err, ApiErr};
use anyhow::Context;
use axum::{
    extract::{Path, Query, State},
    Json,
};
use pockymoe_protocol::{AutomationAction, AutomationDefinition, CommandRunInput};
use pockymoe_runtime::Supervisor;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateInput {
    pub definition: AutomationDefinition,
    pub client_request_id: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RunNowInput {
    pub client_request_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceListQuery {
    pub include_cancelled: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchControlInput {
    pub ids: Vec<String>,
}
#[derive(Deserialize)]
pub struct RunsQuery {
    pub limit: Option<u64>,
}
pub async fn list(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.automation_list(&id).map_err(map_err)?))
}
/// A script action runs shell text on the device: terminal use, which no share
/// or grant allows (`access::terminal_route`). The sender is the verified
/// non-owner identity also used to mark prompts (`message_sender`).
fn refuse_recipient_script(
    s: &Supervisor,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    relay_actor: Option<axum::Extension<crate::message_sender::RelayActor>>,
    definition: &AutomationDefinition,
) -> Result<(), ApiErr> {
    if !matches!(definition.action, AutomationAction::RunScript { .. }) {
        return Ok(());
    }
    let mut extensions = axum::http::Extensions::new();
    if let Some(axum::Extension(principal)) = principal {
        extensions.insert(principal);
    }
    if let Some(axum::Extension(actor)) = relay_actor {
        extensions.insert(actor);
    }
    match crate::message_sender::sender(s, &extensions) {
        Some(_) => Err(crate::http::err(
            axum::http::StatusCode::FORBIDDEN,
            "owner_required",
            "Only the device owner can run scripts on this device.",
        )),
        None => Ok(()),
    }
}
pub async fn create(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    relay_actor: Option<axum::Extension<crate::message_sender::RelayActor>>,
    Json(v): Json<CreateInput>,
) -> Result<Json<Value>, ApiErr> {
    refuse_recipient_script(&s, principal, relay_actor, &v.definition)?;
    Ok(Json(
        s.automation_create(&id, v.definition, v.client_request_id.as_deref())
            .map_err(map_err)?,
    ))
}
pub async fn preview(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    relay_actor: Option<axum::Extension<crate::message_sender::RelayActor>>,
    Json(v): Json<AutomationDefinition>,
) -> Result<Json<Value>, ApiErr> {
    refuse_recipient_script(&s, principal, relay_actor, &v)?;
    Ok(Json(s.automation_preview(&id, v).map_err(map_err)?))
}
pub async fn show(
    State(s): State<Arc<Supervisor>>,
    Path((thread, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.automation_show(&thread, &id).map_err(map_err)?))
}
pub async fn control(
    State(s): State<Arc<Supervisor>>,
    Path((thread, id, op)): Path<(String, String, String)>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        s.automation_control(&thread, &id, &op).map_err(map_err)?,
    ))
}
pub async fn runs(
    State(s): State<Arc<Supervisor>>,
    Path((thread, id)): Path<(String, String)>,
    Query(q): Query<RunsQuery>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        s.automation_runs(&thread, &id, q.limit.unwrap_or(20))
            .map_err(map_err)?,
    ))
}
/// Owner only (`grants::owner_only`): every thread's automations on the device.
pub async fn list_device(
    State(s): State<Arc<Supervisor>>,
    Query(q): Query<DeviceListQuery>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        s.automation_list_device(q.include_cancelled.unwrap_or(false))
            .map_err(map_err)?,
    ))
}
/// Owner only (`grants::owner_only`): cancel up to 200 automations by ID
/// regardless of whether their threads are live, closed, or deleted.
pub async fn batch_cancel(
    State(s): State<Arc<Supervisor>>,
    Json(v): Json<BatchControlInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.automation_batch_cancel(&v.ids).map_err(map_err)?))
}
/// Owner only (`grants::owner_only`): pause up to 200 automations by ID.
pub async fn batch_pause(
    State(s): State<Arc<Supervisor>>,
    Json(v): Json<BatchControlInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.automation_batch_pause(&v.ids).map_err(map_err)?))
}
/// Owner only (`grants::owner_only`): resume up to 200 automations by ID,
/// refusing rows whose thread is deleted or closed per ID.
pub async fn batch_resume(
    State(s): State<Arc<Supervisor>>,
    Json(v): Json<BatchControlInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.automation_batch_resume(&v.ids).map_err(map_err)?))
}
pub async fn run_now(
    State(s): State<Arc<Supervisor>>,
    Path((thread, id)): Path<(String, String)>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    relay_actor: Option<axum::Extension<crate::message_sender::RelayActor>>,
    body: Option<Json<RunNowInput>>,
) -> Result<Json<Value>, ApiErr> {
    let a = s.automation_show(&thread, &id).map_err(map_err)?;
    let definition: AutomationDefinition =
        serde_json::from_value(a["definition"].clone()).map_err(|e| map_err(e.into()))?;
    refuse_recipient_script(&s, principal, relay_actor, &definition)?;
    let input = body.map(|Json(v)| v).unwrap_or_default();
    Ok(Json(
        s.automation_run_now(&thread, &id, input.client_request_id.as_deref())
            .map_err(map_err)?,
    ))
}
pub async fn command_run(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(v): Json<CommandRunInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.command_run(&id, v).await.map_err(map_err)?))
}
pub async fn command_show(
    State(s): State<Arc<Supervisor>>,
    Path((thread, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(s.command_show(&thread, &id).map_err(map_err)?))
}

pub async fn cli(
    s: &Arc<Supervisor>,
    v: &Value,
    requester: pockymoe_runtime::interaction::AgentRequester<'_>,
) -> anyhow::Result<Value> {
    let thread = v["threadId"].as_str().unwrap_or("");
    let id = v["automationId"].as_str().unwrap_or("");
    // Both the thread an automation acts in and the thread it watches.
    s.ensure_agent_reaches_thread(requester, thread)?;
    let trigger = &v["definition"]["trigger"];
    for source in ["sourceThreadId", "rootThreadId"] {
        if let Some(source) = trigger[source].as_str() {
            s.ensure_agent_reaches_thread(requester, source)?;
        }
    }
    Ok(match v["operation"].as_str().unwrap_or("") {
        "automationCreate" => s.automation_create(
            thread,
            serde_json::from_value(v["definition"].clone())?,
            v["clientRequestId"].as_str(),
        )?,
        "automationPreview" => {
            s.automation_preview(thread, serde_json::from_value(v["definition"].clone())?)?
        }
        "automationList" => s.automation_list(thread)?,
        "automationShow" => s.automation_show(thread, id)?,
        "automationRuns" => s.automation_runs(thread, id, v["limit"].as_u64().unwrap_or(20))?,
        "automationPause" => s.automation_control(thread, id, "pause")?,
        "automationResume" => s.automation_control(thread, id, "resume")?,
        "automationCancel" => s.automation_control(thread, id, "cancel")?,
        "automationRun" => s.automation_run_now(thread, id, v["clientRequestId"].as_str())?,
        "commandRun" => {
            let mut input = v["input"].clone();
            if let Some(id) = input
                .get("workingCopyId")
                .and_then(Value::as_str)
                .map(str::to_owned)
            {
                let copy = s.worktree_copy(thread, &id)?;
                input
                    .as_object_mut()
                    .context("command input must be an object")?
                    .remove("workingCopyId");
                input["cwd"] = json!(copy.path);
                s.observe_worktree_location(thread, &copy.path, "controlledCommand", "", "")?;
            }
            s.command_run(thread, serde_json::from_value(input)?)
                .await?
        }
        "commandShow" => s.command_show(thread, v["commandId"].as_str().unwrap_or(""))?,
        _ => json!(null),
    })
}
