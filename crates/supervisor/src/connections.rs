//! Owner-managed API connections and explicitly authorized, encrypted device pulls.
use crate::{
    auth::PeerCaller,
    model_admin,
    owner_trust::{self, BrowserPrincipal, EncryptedOwnerRequest},
};
use anyhow::{anyhow, ensure, Result};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::Response,
    Extension, Json,
};
use pockymoe_runtime::{
    interaction::AgentRequester,
    upstreams::{self, connections as saved, diagnosis::Diagnosis},
    Supervisor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

type Failure = (StatusCode, Json<Value>);
fn failure(e: impl std::fmt::Display) -> Failure {
    let message = e.to_string();
    let lower = message.to_ascii_lowercase();
    let (status, code) = if lower.contains("in use") {
        (StatusCode::CONFLICT, "connection_in_use")
    } else if lower.contains("busy") && lower.contains("harness") {
        (StatusCode::CONFLICT, "harness_busy")
    } else if lower.contains("edit conflict") || lower.contains("native configuration changed") {
        (StatusCode::CONFLICT, "edit_conflict")
    } else if lower.contains("sync conflict") {
        (StatusCode::CONFLICT, "sync_conflict")
    } else if lower.contains("version conflict") {
        (StatusCode::CONFLICT, "revision_mismatch")
    } else if lower.contains("conflict") {
        (StatusCode::CONFLICT, "edit_conflict")
    } else if lower.contains("offline") {
        (StatusCode::SERVICE_UNAVAILABLE, "source_offline")
    } else if lower.contains("peer_access_disabled") || lower.contains("device-to-device access") {
        (StatusCode::FORBIDDEN, "peer_access_disabled")
    } else if lower.contains("transfer_token_invalid") {
        (StatusCode::FORBIDDEN, "transfer_token_invalid")
    } else if lower.contains("bind this device") || lower.contains("peer_target_unverified") {
        (StatusCode::FORBIDDEN, "device_not_certified")
    } else if lower.contains("incompatible") {
        (StatusCode::BAD_REQUEST, "protocol_unsupported")
    } else {
        (StatusCode::BAD_REQUEST, "connection_error")
    };
    (status, Json(json!({"code":code,"message":message})))
}
fn denied() -> Failure {
    (
        StatusCode::FORBIDDEN,
        Json(
            json!({"code":"owner_required","message":"An encrypted account owner request is required."}),
        ),
    )
}
fn dir(s: &Supervisor) -> std::path::PathBuf {
    upstreams::directory(&s.config.database_url)
}
pub(crate) fn snapshot(s: &Supervisor) -> Value {
    let Ok(_g) = s.upstream_gate.try_lock() else {
        return Value::Null;
    };
    if saved::migrate(&dir(s)).is_err() {
        return Value::Null;
    }
    saved::metadata(&dir(s)).unwrap_or(Value::Null)
}
pub(crate) fn announce(s: &Supervisor) {
    if let Ok(rows) = saved::metadata(&dir(s)) {
        crate::peer_link::announce_upstreams(s, rows);
    }
}
pub(crate) async fn no_store(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut r = next.run(req).await;
    r.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        "no-store".parse().unwrap(),
    );
    r
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSources {
    previous: std::collections::BTreeMap<String, String>,
    sources: std::collections::BTreeMap<String, String>,
}

pub async fn thread_sources(
    State(state): State<Arc<Supervisor>>,
    Path(harness): Path<String>,
    Json(input): Json<ThreadSources>,
) -> Result<Json<Value>, Failure> {
    let _guard = state.upstream_gate.lock().await;
    let directory = dir(&state);
    saved::set_thread_sources(&directory, &harness, &input.previous, input.sources.clone())
        .map_err(failure)?;
    state
        .interaction
        .model_routes
        .retain_sources(&directory, &harness, &input.sources);
    Ok(Json(json!({"ok":true})))
}

pub async fn list(State(s): State<Arc<Supervisor>>) -> Result<Json<Value>, Failure> {
    let mut result = {
        let _g = s.upstream_gate.lock().await;
        saved::migrate(&dir(&s)).map_err(failure)?;
        announce(&s);
        let mut result = saved::list(&dir(&s)).map_err(failure)?;
        let roots = upstreams::native::HARNESSES
            .into_iter()
            .map(|h| (h.into(), s.upstream_home(h)))
            .collect();
        result["native"] = upstreams::native::inventory_at(&dir(&s), &roots).map_err(failure)?;
        result
    };
    let identity = crate::peer_link::relay_identity(&s);
    result["deviceId"] = json!(identity.as_ref().map(|i| &i.device_id));
    result["catalogAvailable"] = json!(false);
    result["modelPoliciesSupported"] = json!(true);
    result["agentManagement"] = json!(model_admin::management_enabled(&s));
    result["routeUsage"] = crate::model_proxy::usage(&s);
    result["harnessProtocols"] = json!({"codex":["openai_responses"],"claude":["anthropic"],"gemini":["gemini"],"grok":["openai_responses","openai_chat"],"deepseek":["anthropic","openai_chat","openai_responses"]});
    if s.relay_connected.load(std::sync::atomic::Ordering::SeqCst) {
        match tokio::time::timeout(
            std::time::Duration::from_secs(3),
            crate::peer_link::upstream_directory(&s),
        )
        .await
        {
            Ok(Ok(rows)) => {
                merge_catalog(
                    &mut result,
                    rows,
                    identity.as_ref().map(|i| i.device_id.as_str()),
                );
                result["catalogAvailable"] = json!(true);
            }
            _ => {
                result["catalogError"] =
                    json!("Account connection catalog is temporarily unavailable");
            }
        }
    }
    let pricing = s.model_pricing();
    if let Some(connections) = result["connections"].as_array_mut() {
        for conn in connections {
            if let Some(catalog) = conn.get_mut("catalog") {
                enrich_catalog_view(catalog, &pricing);
            }
        }
    }
    Ok(Json(result))
}
fn merge_catalog(result: &mut Value, rows: Vec<Value>, self_id: Option<&str>) {
    let entries = result["connections"].as_array_mut().unwrap();
    for row in rows {
        if row["deviceId"].as_str() == self_id {
            continue;
        }
        let Some(id) = row["id"].as_str() else {
            continue;
        };
        if !entries.iter().any(|v| v["id"] == id) {
            entries.push(json!({"id":id,"name":row["name"],"protocol":row["protocol"],"revision":row["revision"],"local":false,"sources":[]}));
        }
        let item = entries.iter_mut().find(|v| v["id"] == id).unwrap();
        if item["revision"] != row["revision"] {
            item["conflict"] = json!(true);
        }
        item["sources"].as_array_mut().unwrap().push(json!({"deviceId":row["deviceId"],"name":row["deviceName"],"online":row["online"],"revision":row["revision"]}));
    }
}
// Missing headers or modelInputs preserve saved values on an unchanged connection;
// explicit {} clears them. This lets editors keep secrets out of the browser.
fn draft(s: &Supervisor, mut input: Value) -> Result<saved::Connection, Failure> {
    if input.get("headers").is_none()
        || input.get("modelInputs").is_none()
        || input.get("modelPolicies").is_none()
    {
        if let Some(id) = input["id"].as_str().filter(|id| !id.is_empty()) {
            let old = saved::get(&dir(s), id).map_err(failure)?;
            if input["baseUrl"] == old.base_url && input["protocol"] == old.protocol {
                if input.get("modelPolicies").is_none() {
                    input["modelPolicies"] = json!(old.model_policies);
                }
                if input.get("headers").is_none() {
                    input["headers"] = json!(old.headers);
                }
                if input.get("modelInputs").is_none() {
                    input["modelInputs"] = json!(old.model_inputs);
                }
            }
        }
    }
    serde_json::from_value(input).map_err(|_| failure("Invalid connection draft"))
}
pub async fn save(
    State(s): State<Arc<Supervisor>>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, Failure> {
    let mut value = {
        let _g = s.upstream_gate.lock().await;
        saved::migrate(&dir(&s)).map_err(failure)?;
        let c = draft(&s, input)?;
        let value = saved::upsert(&dir(&s), c).map_err(failure)?;
        announce(&s);
        value
    };
    // A new or re-pointed connection learns what its upstream declares. An
    // unreachable upstream still saves; its metadata stays absent.
    if value["catalog"].is_null()
        && value["protocol"]
            .as_str()
            .is_some_and(saved::is_model_protocol)
    {
        if let Some(id) = value["id"].as_str() {
            if let Ok(Some(mut refreshed)) = refresh_catalog(&s, id).await {
                if let Some(catalog) = refreshed.get_mut("catalog") {
                    enrich_catalog_view(catalog, &s.model_pricing());
                }
                return Ok(Json(refreshed));
            }
        }
    }
    if let Some(catalog) = value.get_mut("catalog") {
        enrich_catalog_view(catalog, &s.model_pricing());
    }
    Ok(Json(value))
}
/// Inspects a saved connection's upstream and records the result. Returns the
/// updated summary, or None when the connection changed meanwhile.
pub(crate) async fn refresh_catalog(s: &Supervisor, id: &str) -> Result<Option<Value>> {
    let c = {
        let _g = s.upstream_gate.lock().await;
        saved::get(&dir(s), id)?
    };
    let catalog = saved::inspect(&c).await?;
    let _g = s.upstream_gate.lock().await;
    Ok(saved::set_catalog(&dir(s), id, &c.revision, catalog).ok())
}
fn enrich_catalog_view(catalog: &mut Value, pricing: &Value) {
    let Some(models) = catalog.get_mut("models").and_then(Value::as_array_mut) else {
        return;
    };
    for model in models {
        let has_input = model
            .get("input")
            .and_then(Value::as_array)
            .is_some_and(|arr| !arr.is_empty());
        let Some(id) = model.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some((key, fixed)) = pockymoe_protocol::pricing::resolve_model(pricing, id) else {
            continue;
        };
        let rates = &pricing["models"][key];
        if !has_input {
            if let Some(input) = pockymoe_protocol::pricing::model_input_modalities(pricing, id) {
                model["input"] = json!(input);
            }
        }
        for field in ["inputUsdPerMillion", "outputUsdPerMillion"] {
            if rates[field].is_number() {
                model[field] = rates[field].clone();
            }
        }
        if model["reasoning"].is_null() && fixed.is_none() && rates["reasoningEfforts"].is_array() {
            model["reasoning"] = json!({"efforts": rates["reasoningEfforts"], "default": rates["defaultReasoningEffort"]});
            model["reasoningSource"] = json!("catalog");
        }
    }
}
fn catalog_view(catalog: &saved::Catalog, pricing: &Value) -> Value {
    let mut view = json!({"models":catalog.models,"truncated":catalog.truncated,
        "protocols":catalog.protocols,"checkedAt":catalog.checked_at});
    enrich_catalog_view(&mut view, pricing);
    view
}
/// What deleting a connection changes, before anything is deleted.
pub async fn removal(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Failure> {
    model_admin::removal_plan(&s, &id, AgentRequester::Owner)
        .await
        .map(Json)
        .map_err(failure)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Remove {
    /// Restore the defaults of everything that uses the connection.
    #[serde(default)]
    force: bool,
    /// The `impact` of the preview the person confirmed.
    impact: Option<String>,
}
pub async fn remove(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Query(input): Query<Remove>,
) -> Result<Json<Value>, Failure> {
    let requester = AgentRequester::Owner;
    match model_admin::delete(&s, &id, input.force, input.impact.as_deref(), requester)
        .await
        .map_err(failure)?
    {
        model_admin::Deletion::Done(result) => Ok(Json(result)),
        model_admin::Deletion::Refused(refusal) => Err((
            StatusCode::CONFLICT,
            Json(
                json!({"code":refusal.code,"message":refusal.message,"details":{"plan":refusal.plan}}),
            ),
        )),
    }
}
pub async fn models(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, Failure> {
    let c = {
        let _g = s.upstream_gate.lock().await;
        saved::get(&dir(&s), &id).map_err(failure)?
    };
    let catalog = saved::inspect(&c).await.map_err(failure)?;
    let view = catalog_view(&catalog, &s.model_pricing());
    let _g = s.upstream_gate.lock().await;
    // An edit made meanwhile keeps its own (absent) metadata.
    let _ = saved::set_catalog(&dir(&s), &id, &c.revision, catalog);
    Ok(Json(view))
}
pub async fn discover(
    State(s): State<Arc<Supervisor>>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, Failure> {
    let c = {
        let _g = s.upstream_gate.lock().await;
        saved::prepare(&dir(&s), draft(&s, input)?).map_err(failure)?
    };
    let catalog = saved::inspect(&c).await.map_err(failure)?;
    Ok(Json(catalog_view(&catalog, &s.model_pricing())))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelInput {
    #[serde(default)]
    model: String,
}
/// A passed test, or a failure that names the stage it stopped at.
fn tested(report: Diagnosis) -> Result<Json<Value>, Failure> {
    if report.ok {
        return Ok(Json(json!(report)));
    }
    Err((
        StatusCode::BAD_REQUEST,
        Json(
            json!({"code":"connection_test_failed","message":report.message,"details":{"diagnosis":report}}),
        ),
    ))
}
async fn probe_plane(c: &saved::Connection) -> Result<Json<Value>, Failure> {
    let start = std::time::Instant::now();
    pockymoe_runtime::plugins::plane::probe_connection(c)
        .await
        .map_err(failure)?;
    Ok(Json(
        json!({"ok":true,"latencyMs":start.elapsed().as_millis()}),
    ))
}
pub async fn test(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<ModelInput>,
) -> Result<Json<Value>, Failure> {
    let c = {
        let _g = s.upstream_gate.lock().await;
        saved::get(&dir(&s), &id).map_err(failure)?
    };
    if !saved::is_model_protocol(&c.protocol) {
        return probe_plane(&c).await;
    }
    tested(model_admin::test(&s, &c, &input.model).await)
}
/// A one-off text completion for the owner's own tools, such as the desktop pet's
/// spoken summaries. The key stays here; only the answer goes back.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompleteInput {
    #[serde(default)]
    model: String,
    system: String,
    user: String,
}
const COMPLETE_MAX_CHARS: usize = 64 * 1024;
pub async fn complete(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<CompleteInput>,
) -> Result<Json<Value>, Failure> {
    if input.user.trim().is_empty()
        || input.system.chars().count() > COMPLETE_MAX_CHARS
        || input.user.chars().count() > COMPLETE_MAX_CHARS
    {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(json!({"code":"invalid_completion","message":"The prompt is empty or too long."})),
        ));
    }
    let c = {
        let _g = s.upstream_gate.lock().await;
        saved::get(&dir(&s), &id).map_err(failure)?
    };
    let text = saved::complete(
        &c,
        &input.model,
        &input.system,
        &input.user,
        saved::CONNECTION_PROBE_MAX_TOKENS,
    )
    .await
    .map_err(failure)?;
    Ok(Json(
        json!({"text":text,"model":if input.model.is_empty(){&c.model}else{&input.model}}),
    ))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentAccessInput {
    enabled: bool,
}
/// Lets this device's agents call the connection through the model proxy
/// (`model_proxy`), or stops them. Never synchronized.
pub async fn agent_access(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<AgentAccessInput>,
) -> Result<Json<Value>, Failure> {
    let _g = s.upstream_gate.lock().await;
    saved::set_agent_access(&dir(&s), &id, input.enabled)
        .map(Json)
        .map_err(failure)
}
pub async fn test_draft(
    State(s): State<Arc<Supervisor>>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, Failure> {
    let c = {
        let _g = s.upstream_gate.lock().await;
        saved::prepare(&dir(&s), draft(&s, input)?).map_err(failure)?
    };
    if !saved::is_model_protocol(&c.protocol) {
        return probe_plane(&c).await;
    }
    tested(upstreams::diagnosis::diagnose(&c, "").await)
}
/// The owner's switch for agents and other devices that manage connections.
pub async fn agent_management(
    State(s): State<Arc<Supervisor>>,
    Json(input): Json<AgentAccessInput>,
) -> Result<Json<Value>, Failure> {
    model_admin::set_management(&s, input.enabled)
        .map(Json)
        .map_err(failure)
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Apply {
    #[serde(default)]
    revision: Option<String>,
    #[serde(default)]
    sources: std::collections::BTreeMap<String, String>,
    harness: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    accepts_images: Option<bool>,
}
pub async fn apply(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<Apply>,
) -> Result<Json<Value>, Failure> {
    // Connections saved before metadata existed learn it before their first
    // apply; an unreachable upstream applies with what is known.
    let known = {
        let _g = s.upstream_gate.lock().await;
        saved::get(&dir(&s), &id)
            .map_err(failure)?
            .catalog
            .is_some()
    };
    if !known {
        let _ = refresh_catalog(&s, &id).await;
    }
    let _g = s.upstream_gate.lock().await;
    let root = dir(&s);
    let mut c = saved::get(&root, &id).map_err(failure)?;
    if input
        .revision
        .as_ref()
        .is_some_and(|revision| revision != &c.revision)
    {
        return Err(failure("Connection edit conflict: reload before applying"));
    }
    c.validate_application(&input.harness).map_err(failure)?;
    let group = if input.sources.is_empty() {
        None
    } else {
        if !matches!(input.harness.as_str(), "codex" | "claude")
            || input.sources.len() > 16
            || !c.model_policies.contains_key(&input.harness)
        {
            return Err(failure("Select models before grouping connections"));
        }
        let mut members = Vec::new();
        for (source, revision) in &input.sources {
            let member = saved::get(&root, source).map_err(failure)?;
            if source == &id
                || member.revision != *revision
                || !member.model_policies.contains_key(&input.harness)
            {
                return Err(failure(
                    "Connection edit conflict: check the selected sources",
                ));
            }
            member
                .validate_application(&input.harness)
                .map_err(failure)?;
            members.push(member);
        }
        let local = s
            .interaction
            .context
            .read()
            .unwrap()
            .as_ref()
            .map(|context| context.url.clone())
            .ok_or_else(|| failure("Local model routing is not available"))?;
        let suffix = if input.harness == "codex" { "/v1" } else { "" };
        Some(upstreams::policy::Group {
            base_url: format!(
                "{}/api/harness-models/{}{suffix}",
                local.trim_end_matches('/'),
                input.harness
            ),
            members,
        })
    };
    let _maintenance = s
        .maintenance_gate
        .clone()
        .try_read_owned()
        .map_err(|_| failure("Harness is busy: apply conflict"))?;
    let _guard = s
        .harness_gate(&input.harness)
        .try_write_owned()
        .map_err(|_| failure("Harness is busy: apply conflict"))?;
    let target_model = if input.model.trim().is_empty() {
        c.model_policies
            .get(&input.harness)
            .map(|policy| policy.default_model.clone())
            .unwrap_or_else(|| c.model.clone())
    } else {
        input.model.trim().to_string()
    };
    if c.model_policies
        .get(&input.harness)
        .is_some_and(|policy| !policy.model_ids.contains(&target_model))
    {
        return Err(failure("Default model is outside the selection"));
    }
    if let Some(accepts) = input.accepts_images {
        if !target_model.is_empty() {
            let input_list = if accepts {
                vec!["text".into(), "image".into()]
            } else {
                vec!["text".into()]
            };
            let prev_rev = c.revision.clone();
            c = saved::set_model_input(&root, &id, &target_model, Some(input_list))
                .map_err(failure)?;
            if c.revision != prev_rev {
                announce(&s);
            }
        }
    }
    let p = c
        .profile(&input.harness, "", &target_model)
        .map_err(failure)?;
    upstreams::validate(&p, true).map_err(failure)?;
    let restarted = s.restart_harness(&input.harness).await.map_err(failure)?;
    let mut result = saved::apply_selection(
        &root,
        &c,
        &input.harness,
        &input.model,
        &s.upstream_home(&input.harness),
        &s.model_pricing(),
        group,
    )
    .map_err(failure)?;
    result["restartedSessions"] = json!(restarted);
    s.invalidate_models(&input.harness).await;
    Ok(Json(result))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeActivate {
    revision: Option<String>,
}
pub async fn activate_native(
    State(s): State<Arc<Supervisor>>,
    Path(harness): Path<String>,
    Json(input): Json<NativeActivate>,
) -> Result<Json<Value>, Failure> {
    let _g = s.upstream_gate.lock().await;
    let _maintenance = s
        .maintenance_gate
        .clone()
        .try_read_owned()
        .map_err(|_| failure("Harness is busy: apply conflict"))?;
    let _guard = s
        .harness_gate(&harness)
        .try_write_owned()
        .map_err(|_| failure("Harness is busy: apply conflict"))?;
    let root = s.upstream_home(&harness);
    upstreams::native::check_at(&dir(&s), &harness, &root, input.revision.as_deref())
        .map_err(failure)?;
    let restarted = s.restart_harness(&harness).await.map_err(failure)?;
    let mut result =
        upstreams::native::activate_at(&dir(&s), &harness, &root, input.revision.as_deref())
            .map_err(failure)?;
    s.invalidate_models(&harness).await;
    result["restartedSessions"] = json!(restarted);
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Authorize {
    target_device_id: String,
    revision: String,
}
pub(crate) fn verified_device(s: &Supervisor) -> Result<String> {
    let cert = owner_trust::device_certificate(s)?.ok_or_else(|| {
        anyhow!("Bind this device to the account before synchronizing credentials")
    })?;
    owner_trust::verify_device_certificate(s, &cert, &cert.device_id, &cert.identity_key)?;
    Ok(cert.device_id)
}
pub async fn authorize(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    encrypted: Option<Extension<EncryptedOwnerRequest>>,
    owner: Option<Extension<BrowserPrincipal>>,
    Json(input): Json<Authorize>,
) -> Result<Json<Value>, Failure> {
    let Some(Extension(owner)) = owner else {
        return Err(denied());
    };
    if encrypted.is_none() || !owner.is_owner() || !owner.valid(&s) {
        return Err(denied());
    }
    let device = verified_device(&s).map_err(failure)?;
    if !s.peer_access_enabled() {
        return Err(failure(
            "Enable device-to-device access on the source device before synchronizing",
        ));
    }
    uuid::Uuid::parse_str(&input.target_device_id).map_err(|_| failure("Invalid target device"))?;
    if device == input.target_device_id {
        return Err(failure("The source and target devices must differ"));
    }
    let _g = s.upstream_gate.lock().await;
    let c = saved::get(&dir(&s), &id).map_err(failure)?;
    if c.revision != input.revision {
        return Err(failure("Connection version conflict: refresh the list"));
    }
    let (token, expires) = store_grant(
        &s,
        &c,
        &input.target_device_id,
        json!({"browserId":owner.browser_id,"accountKeyId":owner.account_key_id}),
    )
    .map_err(failure)?;
    Ok(Json(json!({"token":token,"expiresAt":expires})))
}
/// A grant without a browser, for `pockymoe model sync`. Unless the owner runs
/// it here (`owner_cli`), it stands on this device's own management switch,
/// checked again when the key is read.
pub(crate) fn issue_device_grant(
    s: &Supervisor,
    c: &saved::Connection,
    target: &str,
    owner_cli: bool,
) -> Result<String> {
    verified_device(s)?;
    ensure!(
        s.peer_access_enabled(),
        "Enable device-to-device access on the source device before synchronizing"
    );
    ensure!(
        !owner_trust::device_revoked(s, target)?,
        "forbidden: that device was removed from the account"
    );
    Ok(store_grant(
        s,
        c,
        target,
        json!({"authority":"device","ownerCli":owner_cli}),
    )?
    .0)
}
fn store_grant(
    s: &Supervisor,
    c: &saved::Connection,
    target: &str,
    authority: Value,
) -> Result<(String, i64)> {
    let token = uuid::Uuid::new_v4().to_string() + &uuid::Uuid::new_v4().to_string();
    let expires = owner_trust::now() + 120_000;
    let mut grant = json!({"connectionId":c.id,"revision":c.revision,"targetDeviceId":target,"expiresAt":expires});
    for (key, value) in authority.as_object().into_iter().flatten() {
        grant[key] = value.clone();
    }
    s.db.with(|db|{
        db.execute("DELETE FROM kv WHERE key LIKE 'upstream-transfer:%' AND CAST(json_extract(value,'$.expiresAt') AS INTEGER) < ?1",[owner_trust::now()])?;
        let count:i64=db.query_row("SELECT COUNT(*) FROM kv WHERE key LIKE 'upstream-transfer:%'",[],|r|r.get(0))?;
        ensure!(count<64,"Too many pending credential transfers");
        db.execute("INSERT INTO kv(key,value) VALUES(?1,?2)",rusqlite::params![format!("upstream-transfer:{}",owner_trust::hash(&token)),grant.to_string()])?;Ok(())
    })?;
    Ok((token, expires))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pull {
    token: String,
    revision: String,
}
/// Only a certified peer with a fresh owner-issued, target-scoped capability can export a key.
pub async fn export(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Extension(peer): Extension<PeerCaller>,
    Extension(_): Extension<EncryptedOwnerRequest>,
    Json(input): Json<Pull>,
) -> Result<Json<Value>, Failure> {
    verified_device(&s).map_err(failure)?;
    if !s.peer_access_enabled()
        || owner_trust::device_revoked(&s, &peer.device_id).map_err(failure)?
    {
        return Err(denied());
    }
    if input.token.len() > 256 {
        return Err(denied());
    }
    let _g = s.upstream_gate.lock().await;
    let c = saved::get(&dir(&s), &id).map_err(failure)?;
    consume_grant(&s,&peer.device_id,&id,&c.revision,&input).map_err(|_|(StatusCode::FORBIDDEN,Json(json!({"code":"transfer_token_invalid","message":"Transfer authorization is invalid or expired. Retry synchronization."}))))?;
    // Metadata is what this device saw; the destination inspects for itself,
    // and older destinations do not know the field.
    let mut c = c;
    c.catalog = None;
    Ok(Json(serde_json::to_value(c).map_err(failure)?))
}
fn consume_grant(
    s: &Supervisor,
    target: &str,
    id: &str,
    revision: &str,
    input: &Pull,
) -> Result<()> {
    s.db.with(|db|{
        let tx=db.unchecked_transaction()?;
        let key=format!("upstream-transfer:{}",owner_trust::hash(&input.token));
        let raw:String=tx.query_row("SELECT value FROM kv WHERE key=?1",[&key],|r|r.get(0))?;
        let g:Value=serde_json::from_str(&raw)?;
        ensure!(g["targetDeviceId"]==target && g["connectionId"]==id && g["revision"]==revision && input.revision==revision && g["expiresAt"].as_i64().is_some_and(|t|t>owner_trust::now()),"Invalid transfer authorization");
        if g["authority"]=="device" {
            // The owner may have turned the switch off since.
            let on:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM kv WHERE key=?1 AND value='true')",[model_admin::MANAGEMENT],|r|r.get(0))?;
            ensure!(on || g["ownerCli"]==true,"Owner authority expired");
            tx.execute("DELETE FROM kv WHERE key=?1",[key])?;tx.commit()?;
            return Ok(());
        }
        // Re-evaluate owner authority at consumption, including browser revocation.
        let browser=BrowserPrincipal{browser_id:g["browserId"].as_str().unwrap_or("").into(),account_key_id:g["accountKeyId"].as_str().unwrap_or("").into(),grantee_user_id:None};
        // This function already holds a database transaction; validate against its tables.
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM browser_registrations b JOIN device_owner_trust d ON d.account_key_id=b.account_key_id WHERE b.browser_id=?1 AND b.account_key_id=?2 AND b.role='owner' AND NOT EXISTS(SELECT 1 FROM account_revocations r WHERE r.account_key_id=b.account_key_id AND r.kind='browser' AND r.subject_id=b.browser_id))",rusqlite::params![browser.browser_id,browser.account_key_id],|r|r.get(0))?;
        ensure!(valid,"Owner authority expired");
        tx.execute("DELETE FROM kv WHERE key=?1",[key])?;tx.commit()?;Ok(())
    })
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sync {
    source_device_id: String,
    revision: String,
    token: String,
    expected_revision: Option<String>,
}
pub async fn sync(
    State(s): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<Sync>,
) -> Result<Json<Value>, Failure> {
    pull(
        &s,
        &input.source_device_id,
        &id,
        &input.revision,
        &input.token,
        input.expected_revision.as_deref(),
    )
    .await
    .map(Json)
}
/// Copies one revision of a connection from another device. Saves it; never
/// applies it or opens it to agents.
pub(crate) async fn pull(
    s: &Supervisor,
    source: &str,
    id: &str,
    revision: &str,
    token: &str,
    expected: Option<&str>,
) -> Result<Value, Failure> {
    let self_id = verified_device(s).map_err(failure)?;
    uuid::Uuid::parse_str(id).map_err(|_| failure("Invalid connection ID"))?;
    uuid::Uuid::parse_str(source).map_err(|_| failure("Invalid source device"))?;
    if self_id == source || token.len() > 256 {
        return Err(failure("Invalid credential transfer"));
    }
    let raw = crate::peer_link::request_json(
        s,
        source,
        &format!("/api/peer/connections/{id}/export"),
        &json!({"token":token,"revision":revision}),
    )
    .await
    .map_err(failure)?;
    let c: saved::Connection =
        serde_json::from_value(raw).map_err(|_| failure("Invalid remote connection"))?;
    if c.id != id || c.revision != revision {
        return Err(failure("Connection version conflict: refresh the list"));
    }
    let value = {
        let _g = s.upstream_gate.lock().await;
        let value = saved::import(&dir(s), c, expected).map_err(failure)?;
        announce(s);
        value
    };
    if value["catalog"].is_null() {
        if let Ok(Some(refreshed)) = refresh_catalog(s, id).await {
            return Ok(refreshed);
        }
    }
    Ok(value)
}

#[cfg(test)]
#[path = "connections_tests.rs"]
mod tests;
