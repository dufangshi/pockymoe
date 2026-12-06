//! Owner-managed Dokploy connections, budgets, and standalone persistent sandboxes.
use crate::http::{map_err, ApiErr};
use crate::sandbox_friends as friends;
use anyhow::{bail, ensure, Context, Result};
use axum::{
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use pockymoe_protocol::*;
use pockymoe_runtime::{
    environment::{detect, sign_in},
    Supervisor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

fn require(condition: bool, message: &str) -> Result<()> {
    ensure!(condition, "{message}");
    Ok(())
}

static DOKPLOY_JOBS: OnceLock<Mutex<HashMap<PathBuf, DokployJobDto>>> = OnceLock::new();

fn dokploy_jobs() -> &'static Mutex<HashMap<PathBuf, DokployJobDto>> {
    DOKPLOY_JOBS.get_or_init(Mutex::default)
}

fn current_dokploy_job(state: &Supervisor) -> Option<DokployJobDto> {
    dokploy_jobs()
        .lock()
        .unwrap()
        .get(&state.config.database_url)
        .cloned()
}

fn begin_dokploy_job(
    db_key: &PathBuf,
    action: &str,
    command: String,
) -> Result<DokployJobDto, ApiErr> {
    let mut jobs = dokploy_jobs().lock().unwrap();
    if jobs.get(db_key).is_some_and(|job| job.state == "running") {
        return Err(crate::http::err(
            StatusCode::CONFLICT,
            "dokploy_job_running",
            "A Dokploy management job is already running on this device.",
        ));
    }
    let job = DokployJobDto {
        state: "running".into(),
        action: action.into(),
        command,
        logs: String::new(),
        error: None,
        started_at: now_rfc3339(),
        finished_at: None,
    };
    jobs.insert(db_key.clone(), job.clone());
    Ok(job)
}

fn finish_dokploy_job(db_key: &PathBuf, result: Result<String>) {
    let mut jobs = dokploy_jobs().lock().unwrap();
    if let Some(job) = jobs.get_mut(db_key) {
        job.finished_at = Some(now_rfc3339());
        match result {
            Ok(logs) => {
                job.state = "succeeded".into();
                job.logs = logs;
                job.error = None;
            }
            Err(error) => {
                job.state = "failed".into();
                let message = error.to_string();
                if job.logs.is_empty() {
                    job.logs = message.clone();
                }
                job.error = Some(message);
            }
        }
    }
}

fn allowed_root_candidates(state: &Supervisor) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let dev_home = state.workspace_settings().dev_home;
    if !dev_home.trim().is_empty() {
        candidates.push(PathBuf::from(dev_home));
    }
    candidates.push(state.config.workspace_root.clone());
    if let Ok(workspaces) = state.list_workspaces() {
        for ws in workspaces {
            let path = PathBuf::from(&ws.abs_path);
            if let Some(parent) = path.parent() {
                if !detect::default_allowed_roots(&[parent.to_path_buf()]).is_empty() {
                    candidates.push(parent.to_path_buf());
                    continue;
                }
            }
            candidates.push(path);
        }
    }
    candidates
}

fn primary_sandbox_connection<'a>(
    connections: &'a [EnvironmentConnectionDto],
) -> Option<&'a EnvironmentConnectionDto> {
    connections
        .iter()
        .find(|c| c.configured && c.serves(ConnectionPurpose::Sandboxes))
        .or_else(|| connections.iter().find(|c| c.configured))
}

pub(crate) fn require_owner(
    state: &Supervisor,
    principal: Option<&crate::owner_trust::BrowserPrincipal>,
    is_treer: bool,
    headers: &HeaderMap,
) -> Result<(), ApiErr> {
    if is_treer || principal.is_some_and(|p| !p.is_owner()) {
        return Err(crate::http::err(
            StatusCode::FORBIDDEN,
            "owner_required",
            "Only the device owner can manage Dokploy connections and persistent sandboxes.",
        ));
    }
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .or_else(|| {
            headers
                .get("x-pockymoe-token")
                .and_then(|v| v.to_str().ok())
        })
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if let Some(token) = bearer {
        if state.cli_token_thread(token).is_some() {
            return Err(crate::http::err(
                StatusCode::FORBIDDEN,
                "owner_required",
                "Managed agent threads must use the CLI interaction endpoint rather than Settings HTTP endpoints.",
            ));
        }
    }
    Ok(())
}

pub(crate) fn routes() -> Router<Arc<Supervisor>> {
    Router::new()
        .route("/api/environments", get(list))
        .route("/api/environments/dokploy/status", get(dokploy_status))
        .route("/api/environments/dokploy/connect", post(dokploy_connect))
        .route("/api/environments/dokploy/install", post(dokploy_install))
        .route("/api/environments/dokploy/update", post(dokploy_update))
        .route(
            "/api/environments/dokploy/pull-image",
            post(dokploy_pull_image),
        )
        .route("/api/environments/validate-path", post(validate_path))
        .route("/api/environments/sign-in-options", get(sign_in_options))
        .route("/api/environments/connections/{id}", put(connection))
        .route(
            "/api/environments/connections/{id}/allow-root",
            post(allow_root),
        )
        .route(
            "/api/environments/connections/{id}/test",
            post(test_connection),
        )
        .route("/api/environments/budget", put(budget))
        .route(
            "/api/sandboxes",
            get(list_sandboxes).post(create_standalone_sandbox),
        )
        .route("/api/sandboxes/sign-ins", get(sign_in_options))
        .route("/api/sandboxes/budget", put(budget))
        .route("/api/sandboxes/{id}", delete(delete_standalone_sandbox))
        .route("/api/sandboxes/{id}/start", post(start_standalone_sandbox))
        .route("/api/sandboxes/{id}/stop", post(stop_standalone_sandbox))
        .route(
            "/api/sandboxes/{id}/rebuild",
            post(rebuild_standalone_sandbox),
        )
}

async fn list(State(state): State<Arc<Supervisor>>) -> Result<Json<EnvironmentsDto>, ApiErr> {
    let mut snapshot = state.environments.snapshot().await.map_err(map_err)?;
    snapshot.sandboxes = snapshot
        .sandboxes
        .into_iter()
        .map(|dto| friends::decorate(&state, dto))
        .collect();
    Ok(Json(snapshot))
}

async fn dokploy_status(
    State(state): State<Arc<Supervisor>>,
) -> Result<Json<DokployStatusDto>, ApiErr> {
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let docker_host =
        primary_sandbox_connection(&snapshot.connections).and_then(|c| c.docker_host.as_deref());
    let candidates = allowed_root_candidates(&state);
    let status = detect::probe_local_dokploy(
        docker_host,
        &snapshot.connections,
        &candidates,
        current_dokploy_job(&state),
    )
    .await;
    Ok(Json(status))
}

async fn dokploy_connect(
    State(state): State<Arc<Supervisor>>,
    Json(input): Json<ConnectDokployRequest>,
) -> Result<Json<EnvironmentConnectionDto>, ApiErr> {
    require(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer host does not manage local Dokploy",
    )
    .map_err(map_err)?;
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let docker_host =
        primary_sandbox_connection(&snapshot.connections).and_then(|c| c.docker_host.as_deref());
    let candidates = allowed_root_candidates(&state);
    let status = detect::probe_local_dokploy(
        docker_host,
        &snapshot.connections,
        &candidates,
        current_dokploy_job(&state),
    )
    .await;
    let connection = state
        .environments
        .connect_local_dokploy(
            &input,
            status.local_url.as_deref(),
            &status.default_allowed_roots,
            status.default_limits,
        )
        .await
        .map_err(map_err)?;
    Ok(Json(connection))
}

async fn dokploy_install(
    State(state): State<Arc<Supervisor>>,
) -> Result<(StatusCode, Json<DokployJobDto>), ApiErr> {
    require(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer host does not manage local Dokploy",
    )
    .map_err(map_err)?;
    require(
        cfg!(target_os = "linux"),
        "Dokploy installation is supported on Linux only",
    )
    .map_err(map_err)?;
    let db_key = state.config.database_url.clone();
    let job = begin_dokploy_job(&db_key, "install", detect::DOKPLOY_INSTALL_COMMAND.into())?;
    tokio::spawn(async move {
        let result = detect::run_dokploy_install().await;
        finish_dokploy_job(&db_key, result);
    });
    Ok((StatusCode::ACCEPTED, Json(job)))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateDokployInput {
    #[serde(default)]
    target_version: Option<String>,
}

async fn dokploy_update(
    State(state): State<Arc<Supervisor>>,
    input: Option<Json<UpdateDokployInput>>,
) -> Result<(StatusCode, Json<DokployJobDto>), ApiErr> {
    require(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer host does not manage local Dokploy",
    )
    .map_err(map_err)?;
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let docker_host =
        primary_sandbox_connection(&snapshot.connections).and_then(|c| c.docker_host.clone());
    let candidates = allowed_root_candidates(&state);
    let status = detect::probe_local_dokploy(
        docker_host.as_deref(),
        &snapshot.connections,
        &candidates,
        current_dokploy_job(&state),
    )
    .await;
    let service_name = status
        .service_name
        .as_deref()
        .context("local Dokploy Swarm service was not detected; update Dokploy on its host")
        .map_err(map_err)?
        .to_owned();
    let target_version = input
        .and_then(|Json(v)| v.target_version)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or(status.recommended_version);
    let command =
        detect::dokploy_update_command(&service_name, &target_version).map_err(map_err)?;
    let db_key = state.config.database_url.clone();
    let job = begin_dokploy_job(&db_key, "update", command)?;
    tokio::spawn(async move {
        let result =
            detect::run_dokploy_update(docker_host.as_deref(), &service_name, &target_version)
                .await;
        finish_dokploy_job(&db_key, result);
    });
    Ok((StatusCode::ACCEPTED, Json(job)))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PullImageInput {
    #[serde(default)]
    image: Option<String>,
}

async fn dokploy_pull_image(
    State(state): State<Arc<Supervisor>>,
    input: Option<Json<PullImageInput>>,
) -> Result<(StatusCode, Json<DokployJobDto>), ApiErr> {
    require(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer host does not manage local Dokploy",
    )
    .map_err(map_err)?;
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let configured = primary_sandbox_connection(&snapshot.connections);
    let docker_host = configured.and_then(|c| c.docker_host.clone());
    let image = input
        .and_then(|Json(v)| v.image)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            configured
                .map(|c| c.image.trim().to_owned())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(pockymoe_runtime::sandbox::default_sandbox_image);
    let db_key = state.config.database_url.clone();
    let job = begin_dokploy_job(&db_key, "pullImage", format!("docker image pull {image}"))?;
    tokio::spawn(async move {
        let result = detect::run_docker_pull(docker_host.as_deref(), &image).await;
        finish_dokploy_job(&db_key, result);
    });
    Ok((StatusCode::ACCEPTED, Json(job)))
}

async fn validate_path(
    State(state): State<Arc<Supervisor>>,
    Json(input): Json<ValidateEnvironmentPathRequest>,
) -> Result<Json<ValidateEnvironmentPathResponse>, ApiErr> {
    Ok(Json(state.environments.validate_path(
        input.connection_id.as_deref(),
        &input.path,
    )))
}

async fn sign_in_options(
    State(state): State<Arc<Supervisor>>,
) -> Result<Json<Vec<HarnessSignInOptionDto>>, ApiErr> {
    Ok(Json(sign_in::discover_sign_in_options(
        state.config.acp_command.as_deref(),
        state.antigravity_auth.enabled(),
    )))
}

async fn allow_root(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<AllowEnvironmentRootRequest>,
) -> Result<Json<EnvironmentConnectionDto>, ApiErr> {
    Ok(Json(
        state
            .environments
            .allow_root(&id, &input.path)
            .await
            .map_err(map_err)?,
    ))
}

async fn connection(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<UpdateEnvironmentConnectionRequest>,
) -> Result<Json<EnvironmentConnectionDto>, ApiErr> {
    Ok(Json(
        state
            .environments
            .save_connection(&id, &input)
            .await
            .map_err(map_err)?,
    ))
}

async fn test_connection(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<TestEnvironmentConnectionResponse>, ApiErr> {
    Ok(Json(
        state
            .environments
            .test_connection(&id)
            .await
            .map_err(map_err)?,
    ))
}

async fn budget(
    State(state): State<Arc<Supervisor>>,
    Json(input): Json<SandboxBudgetDto>,
) -> Result<Json<SandboxBudgetDto>, ApiErr> {
    Ok(Json(
        state
            .environments
            .sandboxes()
            .save_budget(&input)
            .await
            .map_err(map_err)?,
    ))
}

async fn list_sandboxes(
    State(state): State<Arc<Supervisor>>,
) -> Result<Json<SandboxResourcesDto>, ApiErr> {
    Ok(Json(friends::decorate_all(
        &state,
        state.environments.sandboxes().snapshot().map_err(map_err)?,
    )))
}

async fn create_standalone_sandbox(
    State(state): State<Arc<Supervisor>>,
    Json(input): Json<CreateStandaloneSandboxRequest>,
) -> Result<Json<SandboxResourceDto>, ApiErr> {
    require(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer host does not provision Dokploy sandboxes",
    )
    .map_err(map_err)?;
    Ok(Json(create(&state, &input).await.map_err(map_err)?))
}

/// Create a standalone sandbox; one offered to a friend records the offer
/// too, or is removed again so no sandbox waits for an offer that is not kept.
pub(crate) async fn create(
    state: &Supervisor,
    input: &CreateStandaloneSandboxRequest,
) -> Result<SandboxResourceDto> {
    if let Some(friend) = &input.friend {
        friends::validate(friend)?;
    }
    let sandboxes = state.environments.sandboxes();
    let created = sandboxes.create_standalone(input).await?;
    if let Some(friend) = &input.friend {
        if let Err(error) = friends::insert(state, &created.id, friend) {
            let _ = sandboxes.delete(&created.id).await;
            return Err(error);
        }
    }
    Ok(friends::decorate(state, created))
}

async fn start_standalone_sandbox(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<SandboxResourceDto>, ApiErr> {
    let sandboxes = state.environments.sandboxes();
    sandboxes.standalone(&id).map_err(map_err)?;
    friends::ensure_startable(&state, &id).map_err(friend_err)?;
    let started = sandboxes.start(&id).await.map_err(map_err)?;
    Ok(Json(friends::decorate(&state, started)))
}

/// `sandbox_waiting_for_friend` keeps its status and code.
fn friend_err(error: anyhow::Error) -> ApiErr {
    if error.to_string() != "sandbox_waiting_for_friend" {
        return map_err(error);
    }
    crate::http::err(
        StatusCode::CONFLICT,
        "sandbox_waiting_for_friend",
        "This sandbox starts when the friend accepts it.",
    )
}

async fn stop_standalone_sandbox(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<SandboxResourceDto>, ApiErr> {
    let sandboxes = state.environments.sandboxes();
    sandboxes.standalone(&id).map_err(map_err)?;
    let stopped = sandboxes.stop(&id).await.map_err(map_err)?;
    Ok(Json(friends::decorate(&state, stopped)))
}

async fn rebuild_standalone_sandbox(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    input: Option<Json<RebuildSandboxResourceRequest>>,
) -> Result<Json<SandboxResourceDto>, ApiErr> {
    let req = input.map(|Json(v)| v).unwrap_or_default();
    let sandboxes = state.environments.sandboxes();
    sandboxes.standalone(&id).map_err(map_err)?;
    friends::ensure_startable(&state, &id).map_err(friend_err)?;
    let rebuilt = sandboxes.rebuild(&id, &req).await.map_err(map_err)?;
    Ok(Json(friends::decorate(&state, rebuilt)))
}

async fn delete_standalone_sandbox(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<SandboxResourceDto>, ApiErr> {
    let sandboxes = state.environments.sandboxes();
    sandboxes.standalone(&id).map_err(map_err)?;
    let deleted = sandboxes.delete(&id).await.map_err(map_err)?;
    friends::forget(&state, &id).map_err(map_err)?;
    Ok(Json(deleted))
}

fn decode_route_id(raw: &str) -> Result<String> {
    Ok(percent_encoding::percent_decode_str(raw)
        .decode_utf8()?
        .into_owned())
}

/// Guards owner-only Dokploy/sandbox management routes and binds Linux host
/// guardian context on thread-scoped requests.
pub(crate) async fn execution_scope(
    State(state): State<Arc<Supervisor>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let is_env_mgmt = path.starts_with("/api/environments")
        || path == "/api/sandboxes"
        || path.starts_with("/api/sandboxes/");
    if is_env_mgmt {
        if let Err(error) = require_owner(
            &state,
            request
                .extensions()
                .get::<crate::owner_trust::BrowserPrincipal>(),
            request.extensions().get::<crate::treer::Scope>().is_some(),
            request.headers(),
        ) {
            return error.into_response();
        }
    }
    let segments = path.split('/').collect::<Vec<_>>();
    let selected_thread = if segments.get(2) == Some(&"threads") {
        match segments.get(3).map(|id| decode_route_id(id)).transpose() {
            Ok(id) => id,
            Err(error) => return map_err(error).into_response(),
        }
    } else if segments.get(2) == Some(&"workspaces") {
        url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
            .find(|(key, _)| key == "threadId")
            .map(|(_, value)| value.into_owned())
    } else {
        None
    };
    let host = selected_thread
        .as_deref()
        .map(|id| state.environments.host_process_context(id));
    pockymoe_runtime::execution::host_process::scope(host, next.run(request)).await
}

/// CLI interaction handler for `pockymoe env` / `pockymoe sandbox`.
/// Allowed for owner machine credentials and owner local Host threads only;
/// refused for remote peers, inside container sandbox mode, and Treer hosts.
pub(crate) async fn cli(
    state: &Supervisor,
    input: &Value,
    caller_thread: Option<&str>,
    peer: bool,
) -> Result<Value> {
    ensure!(
        !peer,
        "forbidden: remote peers cannot manage persistent sandboxes on this device"
    );
    ensure!(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer host does not provision Dokploy sandboxes"
    );
    ensure!(
        !crate::sandboxes::sandbox_mode(state),
        "forbidden: sandbox containers cannot provision nested host sandboxes"
    );
    if let Some(thread) = caller_thread {
        // Only the credential names the thread; a request cannot speak for another.
        ensure!(
            input["fromThreadId"]
                .as_str()
                .filter(|s| !s.is_empty())
                .is_none_or(|id| id == thread)
                && input["threadId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .is_none_or(|id| id == thread),
            "forbidden: forged sandbox thread identity"
        );
        state.get_thread(thread)?;
        // A sandbox can mount the owner's sign-ins and directories and enrol to
        // any account, so a thread others can prompt never manages sandboxes.
        ensure!(
            !crate::grants::lineage_has_external_control(state, thread)?,
            "forbidden: only the device owner's own local threads (not shared threads, guest turns or project-member workspaces) may create or control sandboxes"
        );
    }
    let op = input["operation"].as_str().unwrap_or("");
    let sandboxes = state.environments.sandboxes();
    match op {
        "sandboxConnections" => {
            let snapshot = state.environments.snapshot().await?;
            let sign_ins = sign_in::discover_sign_in_options(
                state.config.acp_command.as_deref(),
                state.antigravity_auth.enabled(),
            );
            Ok(json!({
                "connections": snapshot.connections,
                "budget": snapshot.budget,
                "signInOptions": sign_ins,
            }))
        }
        "sandboxCreate" => {
            let mut spec: CreateStandaloneSandboxRequest =
                serde_json::from_value(input["spec"].clone())
                    .context("invalid persistent sandbox specification")?;
            if let Some(start) = input["start"].as_bool() {
                spec.start = start;
            }
            let created = create(state, &spec).await?;
            Ok(json!({ "sandbox": created }))
        }
        "sandboxList" => {
            let snapshot = friends::decorate_all(state, sandboxes.snapshot()?);
            Ok(serde_json::to_value(snapshot)?)
        }
        "sandboxStatus" => {
            let id = input["sandboxId"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(id) = id {
                let sandbox = friends::decorate(state, sandboxes.get(id)?);
                Ok(json!({ "sandbox": sandbox }))
            } else {
                let snapshot = state.environments.snapshot().await?;
                Ok(serde_json::to_value(snapshot)?)
            }
        }
        "sandboxShow" => {
            let id = input["id"]
                .as_str()
                .or_else(|| input["sandboxId"].as_str())
                .context("sandbox id required")?;
            let sandbox = friends::decorate(state, sandboxes.get(id)?);
            Ok(json!({ "sandbox": sandbox }))
        }
        "sandboxStart" => {
            let id = input["sandboxId"].as_str().context("sandbox id required")?;
            sandboxes.standalone(id)?;
            friends::ensure_startable(state, id)
                .context("this sandbox starts when the friend accepts it")?;
            let sandbox = sandboxes.start(id).await?;
            Ok(json!({ "sandbox": sandbox }))
        }
        "sandboxStop" => {
            let id = input["sandboxId"].as_str().context("sandbox id required")?;
            sandboxes.standalone(id)?;
            let sandbox = sandboxes.stop(id).await?;
            Ok(json!({ "sandbox": sandbox }))
        }
        "sandboxRebuild" => {
            let id = input["sandboxId"].as_str().context("sandbox id required")?;
            let image = input["image"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            sandboxes.standalone(id)?;
            friends::ensure_startable(state, id)
                .context("this sandbox starts when the friend accepts it")?;
            let sandbox = sandboxes
                .rebuild(id, &RebuildSandboxResourceRequest { image })
                .await?;
            Ok(json!({ "sandbox": sandbox }))
        }
        "sandboxDelete" => {
            let id = input["sandboxId"].as_str().context("sandbox id required")?;
            sandboxes.standalone(id)?;
            let sandbox = sandboxes.delete(id).await?;
            friends::forget(state, id)?;
            Ok(json!({ "sandbox": sandbox }))
        }
        other => bail!("unsupported sandbox operation: {other}"),
    }
}
