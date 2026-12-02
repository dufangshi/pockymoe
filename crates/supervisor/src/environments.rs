//! Owner-managed environments and the deliberately narrow in-environment gateway.
use crate::http::{map_err, ApiErr};
use anyhow::{ensure, Context, Result};
use axum::{
    body::Body,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use http_body_util::BodyExt;
use pockymoe_protocol::*;
use pockymoe_runtime::{
    environment::{detect, sign_in},
    execution::{self, ExecutionContext},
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

pub(crate) fn routes() -> Router<Arc<Supervisor>> {
    Router::new()
        .merge(crate::environment_requests::routes())
        .route("/api/environments", get(list).post(create))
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
        .route("/api/environments/{id}/{action}", post(action))
        .route("/api/threads/{id}/environment", get(thread).put(bind))
}
async fn list(State(state): State<Arc<Supervisor>>) -> Result<Json<EnvironmentsDto>, ApiErr> {
    Ok(Json(
        state.environments.reconcile_all().await.map_err(map_err)?,
    ))
}
async fn dokploy_status(
    State(state): State<Arc<Supervisor>>,
) -> Result<Json<DokployStatusDto>, ApiErr> {
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let docker_host = snapshot
        .connections
        .iter()
        .find(|c| c.configured && c.serves(pockymoe_protocol::ConnectionPurpose::Environments))
        .and_then(|c| c.docker_host.as_deref());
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
        "unsupported_host_environment: Treer requires an isolated execution adapter",
    )
    .map_err(map_err)?;
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let docker_host = snapshot
        .connections
        .iter()
        .find(|c| c.configured && c.serves(pockymoe_protocol::ConnectionPurpose::Environments))
        .and_then(|c| c.docker_host.as_deref());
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
        "unsupported_host_environment: Treer requires an isolated execution adapter",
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
        "unsupported_host_environment: Treer requires an isolated execution adapter",
    )
    .map_err(map_err)?;
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let docker_host = snapshot
        .connections
        .iter()
        .find(|c| c.configured && c.serves(pockymoe_protocol::ConnectionPurpose::Environments))
        .and_then(|c| c.docker_host.clone());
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
        "unsupported_host_environment: Treer requires an isolated execution adapter",
    )
    .map_err(map_err)?;
    let snapshot = state.environments.snapshot().await.map_err(map_err)?;
    let configured = snapshot
        .connections
        .iter()
        .find(|c| c.configured && c.serves(pockymoe_protocol::ConnectionPurpose::Environments));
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
        .unwrap_or_else(|| detect::DEFAULT_HARNESS_IMAGE.to_owned());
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
    Json(input): Json<EnvironmentBudgetDto>,
) -> Result<Json<EnvironmentBudgetDto>, ApiErr> {
    Ok(Json(
        state
            .environments
            .save_budget(&input)
            .await
            .map_err(map_err)?,
    ))
}
async fn create(
    State(state): State<Arc<Supervisor>>,
    Json(mut input): Json<CreateEnvironmentRequest>,
) -> Result<Json<EnvironmentDto>, ApiErr> {
    require(
        !state.config.treer_enabled,
        "unsupported_host_environment: Treer requires an isolated execution adapter",
    )
    .map_err(map_err)?;
    let (workspace_id, workspace_path, cwd) = if !input.thread_id.trim().is_empty() {
        let thread = state.get_thread(&input.thread_id).map_err(map_err)?;
        let workspace = state.get_workspace(&thread.workspace_id).map_err(map_err)?;
        let cwd = state
            .session_cwd(&thread)
            .unwrap_or_else(|| workspace.abs_path.clone());
        (Some(workspace.id), workspace.abs_path, cwd)
    } else if let Some(ws_id) = input
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let workspace = state.get_workspace(ws_id).map_err(map_err)?;
        (
            Some(workspace.id),
            workspace.abs_path.clone(),
            workspace.abs_path,
        )
    } else {
        let workspaces = state.list_workspaces().map_err(map_err)?;
        if let Some(workspace) = workspaces.into_iter().next() {
            (
                Some(workspace.id),
                workspace.abs_path.clone(),
                workspace.abs_path,
            )
        } else {
            let root = state.config.workspace_root.to_string_lossy().into_owned();
            (None, root.clone(), root)
        }
    };
    input.workspace_id = workspace_id;
    let env = state
        .environments
        .create_with_options(
            &input,
            std::path::Path::new(&workspace_path),
            std::path::Path::new(&cwd),
            "owner",
        )
        .await
        .map_err(map_err)?;
    if !env.thread_id.is_empty() {
        state.bus.emit(ThreadEventEnvelope {
            event_type: ThreadEventType::ThreadUpdated,
            thread_id: env.thread_id.clone(),
            timestamp: now_rfc3339(),
            payload: json!({
                "reason": "environment_created",
                "environmentId": env.id,
            }),
        });
    }
    Ok(Json(env))
}
async fn action(
    State(state): State<Arc<Supervisor>>,
    Path((id, action)): Path<(String, String)>,
) -> Result<Json<EnvironmentDto>, ApiErr> {
    let action: EnvironmentAction = action
        .parse()
        .map_err(|_| map_err(anyhow::anyhow!("invalid environment action")))?;
    // A lifecycle action marks the record (`stopping`, a new generation) before
    // it talks to Docker and Dokploy. Axum drops a handler when its client goes
    // away (a closed tab, a navigation), which would leave that mark behind with
    // no action offered for it; the action therefore finishes on its own task.
    tokio::spawn(run_action(state, id, action))
        .await
        .map_err(|_| map_err(anyhow::anyhow!("environment action was interrupted")))?
}
pub(crate) async fn run_action_raw(
    state: Arc<Supervisor>,
    id: String,
    action: EnvironmentAction,
) -> Result<EnvironmentDto> {
    let env = state.environments.get(&id)?;
    let mut release = Vec::new();
    if action != EnvironmentAction::Start {
        for thread in state.list_threads(None, true)? {
            if state
                .environments
                .for_thread(&thread.id)?
                .is_some_and(|bound| bound.id == env.id)
            {
                release.push(thread.id);
            }
        }
        execution::revoke_capabilities(&env.id);
    }
    // Lifecycle fencing and container shutdown must not depend on an agent
    // acknowledging cancellation. Cleanup afterwards also runs on provider error.
    let result = state.environments.action(&id, action).await;
    for thread in release {
        crate::shells::hub().terminate_thread(&thread);
        if !matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(10),
                state.release_thread_harness(&thread, true, None),
            )
            .await,
            Ok(Ok(_))
        ) {
            tracing::warn!(thread_id = %thread, "environment harness cleanup remains pending after lifecycle action");
        }
    }
    let env = result?;
    if env.state == "running" {
        ensure_gateway(state.clone(), &env)?;
    }
    Ok(env)
}
async fn run_action(
    state: Arc<Supervisor>,
    id: String,
    action: EnvironmentAction,
) -> Result<Json<EnvironmentDto>, ApiErr> {
    Ok(Json(
        run_action_raw(state, id, action).await.map_err(map_err)?,
    ))
}
async fn thread(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Json<Value>, ApiErr> {
    // The same owner proof the write routes require (`execution_scope`), so the
    // panel can say up front that this browser can only look.
    let owner = crate::environment_requests::require_owner(
        &state,
        principal.as_ref().map(|p| &p.0),
        scope.is_some(),
        &headers,
        &uri,
    )
    .is_ok();
    thread_body(&state, &id, owner)
}
/// A failed approved migration fences the thread until its owner retries or
/// restores Host; reading where it runs must still work so the panel can offer
/// those actions. Everything that executes stays refused by the fence.
fn thread_body(state: &Supervisor, id: &str, owner: bool) -> Result<Json<Value>, ApiErr> {
    state.get_thread(id).map_err(map_err)?;
    let fenced = state.environments.require_fenced_binding(id).is_err();
    if !fenced {
        state.execution_context(id).map_err(map_err)?;
    }
    Ok(Json(json!({
        "environment": state.environments.for_thread(id).map_err(map_err)?,
        "supportedHarnesses": ["codex", "claude", "antigravity", "custom"],
        "limitations": [
            "API broker is the default. Optional Codex/Claude native Linux file login, gh and exact credential mounts require an agent request and separate owner approval. OS keyring/Keychain and SSH forwarding are unsupported",
            "Disk quota for original bind storage is unavailable",
            "Environment capability expires after one hour; reconnect the harness to renew"
        ],
        // Stable keys for the same three facts, so the Web can say them in the reader's language.
        "limitationKeys": ["credentialsByRequest", "noDiskQuota", "capabilityHourly"],
        "ownerAuthorized": owner,
        "fenced": fenced,
    })))
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BindInput {
    environment_id: Option<String>,
    #[serde(default)]
    reset_session: bool,
}
async fn bind(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<BindInput>,
) -> Result<Json<Value>, ApiErr> {
    require(
        input.environment_id.is_none() || !state.config.treer_enabled,
        "unsupported_host_environment: Treer requires an isolated execution adapter",
    )
    .map_err(map_err)?;
    let _transition = state.try_change_execution(&id).map_err(map_err)?;
    require(!state.environments.request_blocks_turn(&id).map_err(map_err)?,"environment_migration_pending: use the request's owner failure recovery before changing its binding").map_err(map_err)?;
    require(input.environment_id.is_some() || !state.environments.requires_explicit_host_recovery(&id).map_err(map_err)?,
        "conflict: use the approved request's Restore Host execution action; it destroys retained computation before clearing the persistent isolation fence").map_err(map_err)?;
    let thread = state.get_thread(&id).map_err(map_err)?;
    let threads = state.list_threads(None, true).map_err(map_err)?;
    for descendant in threads
        .iter()
        .filter(|t| t.id != id && t.closed_at.is_none())
    {
        let mut parent = descendant.parent_thread_id.as_deref();
        for _ in 0..16 {
            let Some(parent_id) = parent else { break };
            require(
                parent_id != id,
                "conflict: close existing child threads before changing execution environment",
            )
            .map_err(map_err)?;
            parent = threads
                .iter()
                .find(|t| t.id == parent_id)
                .and_then(|t| t.parent_thread_id.as_deref());
        }
    }
    require(
        thread.status == "idle" || thread.status == "failed" || thread.status == "interrupted",
        "conflict: stop the active turn before changing environment",
    )
    .map_err(map_err)?;
    require(
        thread
            .parent_thread_id
            .as_deref()
            .map(|p| state.environments.for_thread(p))
            .transpose()
            .map_err(map_err)?
            .flatten()
            .is_none(),
        "inherited_environment_required: child threads cannot change or remove their environment",
    )
    .map_err(map_err)?;
    let mut adopt_unassigned: Option<(String, String)> = None;
    if let Some(environment) = &input.environment_id {
        let env = state.environments.get(environment).map_err(map_err)?;
        if env.thread_id.is_empty() {
            let workspace = state.get_workspace(&thread.workspace_id).map_err(map_err)?;
            let expected = std::path::Path::new(&workspace.abs_path)
                .canonicalize()
                .unwrap_or_else(|_| PathBuf::from(&workspace.abs_path));
            let actual = std::path::Path::new(&env.workspace_path)
                .canonicalize()
                .unwrap_or_else(|_| PathBuf::from(&env.workspace_path));
            require(
                expected == actual,
                "forbidden: environment belongs to another workspace",
            )
            .map_err(map_err)?;
            adopt_unassigned = Some((workspace.abs_path, environment.clone()));
        } else {
            require(
                env.thread_id == id,
                "forbidden: environment belongs to another thread",
            )
            .map_err(map_err)?;
        }
    }
    if thread.provider_session_id.is_some() {
        require(
            input.reset_session,
            "conflict: resetSession is required to release the current native session",
        )
        .map_err(map_err)?;
        state
            .release_thread_harness(&id, false, None)
            .await
            .map_err(map_err)?;
        state
            .db
            .with(|c| {
                c.execute(
                    "UPDATE threads SET provider_session_id=NULL WHERE id=?1",
                    [&id],
                )?;
                Ok(())
            })
            .map_err(map_err)?;
    }
    if let Some(old) = state.environments.for_thread(&id).map_err(map_err)? {
        execution::revoke_capabilities(&old.id);
    }
    // Host terminals have no environment generation to invalidate. End their
    // process and revoke their old CLI identity before acknowledging a switch.
    crate::shells::hub()
        .terminate_thread_checked(&id)
        .map_err(map_err)?;
    state.revoke_cli_thread_token(&id);
    if let Some((workspace_path, environment_id)) = adopt_unassigned {
        state
            .environments
            .adopt_unassigned_environment(&id, &workspace_path, &environment_id)
            .map_err(map_err)?;
    }
    state
        .environments
        .bind_thread(&id, input.environment_id.as_deref())
        .map_err(map_err)?;
    crate::ports::revoke_thread_mappings(&state, &id)
        .await
        .map_err(map_err)?;
    if let Some(context) = state.execution_context(&id).map_err(map_err)? {
        let env = context
            .manager
            .get(&context.environment_id)
            .map_err(map_err)?;
        if env.state == "running" {
            ensure_gateway(state.clone(), &env).map_err(map_err)?;
        }
    }
    // Reaching this handler already passed the owner check in `execution_scope`.
    thread_body(&state, &id, true)
}

#[cfg(unix)]
pub(crate) fn secure_socket(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let directory = std::fs::metadata(path.parent().context("socket directory missing")?)?;
    let socket = std::fs::metadata(path)?;
    if socket.uid() != directory.uid() || socket.gid() != directory.gid() {
        std::os::unix::fs::chown(path, Some(directory.uid()), Some(directory.gid()))?;
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(unix)]
pub(crate) fn ensure_gateway(state: Arc<Supervisor>, env: &EnvironmentDto) -> Result<()> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static SERVERS: OnceLock<
        Mutex<HashMap<(std::path::PathBuf, String, u64), tokio::task::AbortHandle>>,
    > = OnceLock::new();
    let servers = SERVERS.get_or_init(Default::default);
    let mut servers = servers.lock().unwrap();
    let key = (
        state.config.database_url.clone(),
        env.id.clone(),
        env.generation,
    );
    if servers.get(&key).is_some_and(|h| !h.is_finished()) {
        return Ok(());
    }
    let path = state
        .environments
        .bridge_directory(&env.id, env.generation)?
        .join("gateway.sock");
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    use std::os::fd::AsRawFd;
    let parent = std::fs::File::open(path.parent().context("bridge directory missing")?)?;
    // sockaddr_un is short even when the user's data directory is long.
    let listener = tokio::net::UnixListener::bind(format!(
        "/proc/self/fd/{}/gateway.sock",
        parent.as_raw_fd()
    ))?;
    secure_socket(&path)?;
    let gateway = Gateway {
        state,
        environment_id: env.id.clone(),
        generation: env.generation,
        model_slots: Arc::new(tokio::sync::Semaphore::new(4)),
    };
    crate::environments_egress::start(gateway.clone())?;
    let router = Router::new()
        .route("/api/cli", post(gateway_cli))
        .route("/model/{harness}/{*path}", axum::routing::any(model))
        .with_state(gateway);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    servers.retain(|(_, id, generation), handle| {
        if id == &env.id && *generation != env.generation {
            handle.abort();
            false
        } else {
            !handle.is_finished()
        }
    });
    servers.insert(key, handle.abort_handle());
    Ok(())
}
#[cfg(not(unix))]
pub(crate) fn ensure_gateway(_: Arc<Supervisor>, _: &EnvironmentDto) -> Result<()> {
    anyhow::bail!("unsupported_environment_platform")
}

#[derive(Clone)]
pub(crate) struct Gateway {
    pub(crate) state: Arc<Supervisor>,
    pub(crate) environment_id: String,
    pub(crate) generation: u64,
    model_slots: Arc<tokio::sync::Semaphore>,
}
fn authorize(g: &Gateway, headers: &HeaderMap) -> Result<ExecutionContext> {
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .or_else(|| headers.get("x-api-key").and_then(|v| v.to_str().ok()))
        .context("environment capability required")?;
    let thread = execution::validate_capability(token, &g.environment_id, g.generation)?;
    let context = g
        .state
        .execution_context(&thread)?
        .context("thread environment is not bound")?;
    ensure!(
        context.environment_id == g.environment_id && context.generation == g.generation,
        "stale_environment_generation"
    );
    context.checked()?;
    Ok(context)
}
async fn gateway_cli(
    State(g): State<Gateway>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let context = authorize(&g, &headers).map_err(map_err)?;
    require(
        input["fromThreadId"]
            .as_str()
            .is_none_or(|id| id == context.thread_id),
        "forbidden: forged thread identity",
    )
    .map_err(map_err)?;
    let op = input["operation"].as_str().unwrap_or("");
    require(
        matches!(
            op,
            "info"
                | "environmentConnections"
                | "environmentList"
                | "environmentStatus"
                | "environmentRequest"
                | "environmentRequests"
                | "environmentRequestShow"
                | "environmentRequestCancel"
                | "skill"
                | "guide"
                | "list"
                | "show"
                | "status"
                | "send"
                | "resolve"
                | "tree"
                | "wait"
                | "wake"
                | "wakes"
                | "close"
                | "ask"
                | "inboxWait"
                | "inboxWake"
                | "inbox"
                | "inboxRead"
                | "inboxAck"
                | "taskAdd"
                | "taskList"
                | "taskShow"
                | "taskClaim"
                | "taskDone"
                | "taskRelease"
                | "transcript"
                | "create"
                | "previewCreate"
                | "previewList"
                | "previewCheck"
                | "previewStop"
                | "commandRun"
                | "commandShow"
                | "worktreeCreate"
                | "worktreeList"
                | "worktreeCurrent"
                | "worktreeShow"
                | "worktreeUse"
                | "worktreeRemove"
                | "fsList"
                | "fsGet"
        ),
        "unsupported_environment_operation",
    )
    .map_err(map_err)?;
    if op == "commandRun" {
        require(
            input["threadId"].as_str() == Some(context.thread_id.as_str()),
            "forbidden: commands must use the authenticated thread",
        )
        .map_err(map_err)?;
    }
    if op == "create" {
        require(
            input["role"].is_null(),
            "unsupported_environment_role: host home role templates are not projected",
        )
        .map_err(map_err)?;
        let caller = g.state.get_thread(&context.thread_id).map_err(map_err)?;
        require(
            input["workspaceId"]
                .as_str()
                .is_none_or(|w| w == caller.workspace_id),
            "forbidden: child must use the original workspace",
        )
        .map_err(map_err)?;
    }
    if matches!(op, "fsList" | "fsGet") {
        let thread = g.state.get_thread(&context.thread_id).map_err(map_err)?;
        require(
            input["workspaceId"].as_str() == Some(&thread.workspace_id),
            "forbidden: filesystem workspace mismatch",
        )
        .map_err(map_err)?;
        require(
            input["deviceId"]
                .as_str()
                .is_none_or(|id| id == g.state.db.host_id),
            "unsupported_environment_remote_files",
        )
        .map_err(map_err)?;
        context.checked().map_err(map_err)?;
        let root = &context.working_directory;
        let path = input["path"].as_str().unwrap_or(".");
        let value = if op == "fsList" {
            context.request(&json!({"op":"tree","root":root,"path":path}))
        } else {
            let to = input["out"].as_str().map(str::to_owned).unwrap_or_else(|| {
                std::path::Path::new(path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into()
            });
            context.request(&json!({"op":"copyFile","root":root,"path":path,"to":to}))
        }
        .map_err(map_err)?;
        return Ok(Json(value));
    }
    let caller = context.thread_id.clone();
    let response = execution::scope(
        Some(context),
        crate::interaction::run(&g.state, input, Some(caller)),
    )
    .await
    .map_err(map_err)?;
    Ok(Json(response))
}
async fn model(
    State(g): State<Gateway>,
    Path((harness, path)): Path<(String, String)>,
    request: Request,
) -> Result<Response, ApiErr> {
    let context = authorize(&g, request.headers()).map_err(map_err)?;
    let permit = g
        .model_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| map_err(anyhow::anyhow!("environment_model_concurrency_limit")))?;
    require(
        matches!(harness.as_str(), "codex" | "claude"),
        "unsupported_environment_model_provider",
    )
    .map_err(map_err)?;
    let thread = g.state.get_thread(&context.thread_id).map_err(map_err)?;
    let selected = thread
        .agent_id
        .as_deref()
        .unwrap_or(if thread.provider == Provider::Acp {
            "codex"
        } else {
            thread.provider.as_str()
        });
    // Custom ACP commands use the explicitly configured Codex Responses profile;
    // a capability cannot select another harness's credential or billing profile.
    let credential_provider = match selected {
        "claude" => "claude",
        "codex" | "custom" => "codex",
        _ => "unsupported",
    };
    require(
        harness == credential_provider,
        "environment_model_provider_not_authorized",
    )
    .map_err(map_err)?;
    require(
        request.method() == axum::http::Method::POST
            && match harness.as_str() {
                "codex" => matches!(path.as_str(), "responses" | "v1/responses"),
                "claude" => matches!(path.as_str(), "messages" | "v1/messages"),
                _ => false,
            },
        "unsupported_environment_model_endpoint",
    )
    .map_err(map_err)?;
    let protocol_headers = if harness == "claude" {
        claude_protocol_headers(request.headers()).map_err(map_err)?
    } else {
        HeaderMap::new()
    };
    let profile =
        pockymoe_runtime::upstreams::active_profile(&context.upstream_directory, &harness)
            .map_err(map_err)?
            .context("API upstream required")
            .map_err(map_err)?;
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        axum::body::to_bytes(request.into_body(), 32 * 1024 * 1024),
    )
    .await
    .map_err(|_| map_err(anyhow::anyhow!("environment_model_request_timeout")))?
    .map_err(|_| map_err(anyhow::anyhow!("environment_model_request_invalid")))?;
    let payload: Value = serde_json::from_slice(&body).map_err(|e| map_err(e.into()))?;
    let allowed = thread.model.as_deref().unwrap_or(&profile.model);
    require(
        payload["model"].as_str() == Some(allowed),
        "environment_model_not_authorized",
    )
    .map_err(map_err)?;
    let base = profile.base_url.trim_end_matches('/');
    let suffix = path
        .strip_prefix("v1/")
        .filter(|_| base.ends_with("/v1"))
        .unwrap_or(&path);
    let url = format!("{base}/{suffix}");
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(std::time::Duration::from_secs(10))
        .no_proxy()
        .build()
        .map_err(|e| map_err(e.into()))?;
    let mut outbound = client
        .post(url)
        .header("content-type", "application/json")
        .headers(protocol_headers)
        .body(body);
    outbound = if profile.auth_type == "bearer" || harness == "codex" {
        outbound.bearer_auth(&profile.api_key)
    } else {
        outbound.header("x-api-key", &profile.api_key)
    };
    let upstream = tokio::select! {
        result = tokio::time::timeout(std::time::Duration::from_secs(120), outbound.send()) => {
            result.map_err(|_| map_err(anyhow::anyhow!("environment_model_upstream_timeout")))?
                .map_err(|_| map_err(anyhow::anyhow!("environment_model_upstream_unavailable")))?
        },
        _ = async { loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            if context.checked().is_err() { break }
        }} => return Err(map_err(anyhow::anyhow!("environment_model_revoked"))),
    };
    let status = upstream.status();
    let content_type = upstream.headers().get("content-type").cloned();
    let secret = profile.api_key.into_bytes();
    let stream = futures_util::stream::try_unfold(
        (upstream, Vec::<u8>::new(), context, secret, false, permit),
        |(mut stream, mut pending, context, secret, done, permit)| async move {
            if done {
                return Ok::<_, std::io::Error>(None);
            }
            if context.checked().is_err() {
                return Err(std::io::Error::other("environment revoked"));
            }
            let next = tokio::select! {
                chunk = stream.chunk() => chunk,
                _ = async { loop { tokio::time::sleep(std::time::Duration::from_millis(250)).await; if context.checked().is_err() { break } } } => return Err(std::io::Error::other("environment revoked")),
            };
            let ended = match next {
                Ok(Some(bytes)) => {
                    pending.extend_from_slice(&bytes);
                    false
                }
                Err(_) => return Err(std::io::Error::other("upstream stream interrupted")),
                Ok(None) => true,
            };
            // Keep a suffix so credentials echoed across arbitrary stream boundaries
            // are redacted too. Upstream response headers are never forwarded wholesale.
            redact_secret(&mut pending, &secret);
            let count = if ended {
                pending.len()
            } else {
                pending.len().saturating_sub(secret.len().saturating_sub(1))
            };
            let bytes = pending.drain(..count).collect::<Vec<_>>();
            Ok(Some((
                bytes,
                (stream, pending, context, secret, ended, permit),
            )))
        },
    );
    let mut response = Response::builder().status(status);
    if let Some(value) = content_type {
        response = response.header("content-type", value);
    }
    Ok(response
        .header("cache-control", "no-store")
        .body(Body::from_stream(stream))
        .unwrap())
}

fn claude_protocol_headers(incoming: &HeaderMap) -> Result<HeaderMap> {
    let invalid = "unsupported_environment_claude_protocol_headers";
    let mut headers = HeaderMap::new();
    let mut versions = incoming.get_all("anthropic-version").iter();
    if let Some(version) = versions.next() {
        let value = version.to_str().map_err(|_| anyhow::anyhow!(invalid))?;
        require(
            versions.next().is_none()
                && value.len() == 10
                && value.bytes().enumerate().all(|(index, byte)| {
                    if matches!(index, 4 | 7) {
                        byte == b'-'
                    } else {
                        byte.is_ascii_digit()
                    }
                }),
            invalid,
        )?;
        headers.insert("anthropic-version", version.clone());
    } else {
        headers.insert("anthropic-version", "2023-06-01".parse().unwrap());
    }
    // These are protocol selectors, never authentication or arbitrary SDK headers.
    // The upstream validates feature availability; the broker bounds their syntax
    // and retains its own URL, model, authorization and streaming restrictions.
    let mut betas = Vec::new();
    let mut total = 0usize;
    for header in incoming.get_all("anthropic-beta") {
        total = total.saturating_add(header.as_bytes().len());
        require(total <= 2048, invalid)?;
        let value = header.to_str().map_err(|_| anyhow::anyhow!(invalid))?;
        for beta in value.split(',').map(str::trim) {
            require(
                !beta.is_empty()
                    && beta.len() <= 128
                    && beta
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')),
                invalid,
            )?;
            betas.push(beta);
            require(betas.len() <= 32, invalid)?;
        }
    }
    if !betas.is_empty() {
        headers.insert(
            "anthropic-beta",
            betas
                .join(",")
                .parse()
                .map_err(|_| anyhow::anyhow!(invalid))?,
        );
    }
    Ok(headers)
}

pub(crate) fn start(state: Arc<Supervisor>) {
    let weak = Arc::downgrade(&state);
    tokio::spawn(async move {
        loop {
            let Some(state) = weak.upgrade() else { break };
            if let Ok(snapshot) = state.environments.reconcile_all().await {
                for env in snapshot
                    .environments
                    .iter()
                    .filter(|e| e.state == "interrupted")
                {
                    execution::revoke_capabilities(&env.id);
                    if let Ok(threads) = state.list_threads(None, true) {
                        for thread in threads {
                            if state
                                .environments
                                .for_thread(&thread.id)
                                .ok()
                                .flatten()
                                .is_some_and(|bound| bound.id == env.id)
                            {
                                crate::shells::hub().terminate_thread(&thread.id);
                                let _ = tokio::time::timeout(
                                    std::time::Duration::from_secs(5),
                                    state.release_thread_harness(&thread.id, true, None),
                                )
                                .await;
                            }
                        }
                    }
                }
                for env in snapshot
                    .environments
                    .into_iter()
                    .filter(|e| e.state == "running")
                {
                    let _ = ensure_gateway(state.clone(), &env);
                }
            }
            // A sleeping reconciler must not keep a dropped server's database
            // and environment ownership locks alive.
            drop(state);
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
    });
}

/// Only authenticated request routing selects an execution environment. The
/// query's thread is checked against the workspace before it can select a backend.
pub(crate) async fn execution_scope(
    State(state): State<Arc<Supervisor>>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    let segments = path.split('/').collect::<Vec<_>>();
    let binding_route =
        segments.get(2) == Some(&"threads") && segments.get(4) == Some(&"environment");
    // Legacy owner controls must not become an unsigned Host agent's shortcut
    // around the separate environment/credential approval ceremony.
    if request.method() != axum::http::Method::GET
        && (binding_route
            || path.starts_with("/api/environments")
            || path.starts_with("/api/environment-requests"))
    {
        if let Err(error) = crate::environment_requests::require_owner(
            &state,
            request
                .extensions()
                .get::<crate::owner_trust::BrowserPrincipal>(),
            request.extensions().get::<crate::treer::Scope>().is_some(),
            request.headers(),
            request.uri(),
        ) {
            return error.into_response();
        }
    }
    let selected_thread = if !binding_route && segments.get(2) == Some(&"threads") {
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
    // Choose the context only after admission. A request that waited for a
    // binding change must see the new backend, including when it was Host.
    let admission = match selected_thread.as_deref() {
        Some(id) => match state.try_hold_execution(id) {
            Ok(admission) => Some(admission),
            Err(error) => return map_err(error).into_response(),
        },
        None => None,
    };
    // Reading the thread record itself executes nothing. A thread fenced by a
    // failed migration must still open, or its owner cannot reach Retry or
    // Restore Host in the isolation panel; every other route stays refused.
    let record_read = request.method() == axum::http::Method::GET
        && segments.len() == 4
        && segments.get(2) == Some(&"threads");
    let selected = (|| -> Result<Option<ExecutionContext>> {
        if binding_route {
            return Ok(None);
        }
        if segments.get(2) == Some(&"threads") {
            if let Some(id) = selected_thread.as_deref() {
                return state.execution_context(id);
            }
        }
        if segments.get(2) == Some(&"workspaces")
            && segments.get(4).is_some_and(|s| {
                matches!(
                    *s,
                    "files" | "tree" | "preview" | "raw" | "download" | "file-capabilities"
                )
            })
        {
            let workspace = decode_route_id(segments[3])?;
            let supplied =
                url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
                    .find(|(k, _)| k == "threadId")
                    .map(|(_, v)| v.into_owned());
            if let Some(id) = supplied {
                ensure!(
                    state.get_thread(&id)?.workspace_id == workspace,
                    "forbidden: thread workspace mismatch"
                );
                return state.execution_context(&id);
            }
            let ws = state.get_workspace(&workspace)?;
            // An unqualified workspace request cannot silently inspect the host
            // when this working storage has any isolated binding.
            let threads = state.list_threads(Some(&workspace), true)?;
            for thread in threads {
                if state.environments.for_thread(&thread.id)?.is_some() {
                    anyhow::bail!(
                        "environment_thread_required: add threadId for isolated workspace files"
                    )
                }
            }
            let _ = ws;
        }
        Ok(None)
    })();
    let selected = match selected {
        Err(error)
            if record_read
                && error
                    .to_string()
                    .starts_with("environment_migration_pending") =>
        {
            Ok(None)
        }
        other => other,
    };
    let response = match selected {
        Ok(context) => {
            let host = if context.is_none() {
                selected_thread
                    .as_deref()
                    .map(|id| state.environments.host_process_context(id))
            } else {
                None
            };
            execution::host_process::scope(host, execution::scope(context, next.run(request))).await
        }
        Err(error) => (
            StatusCode::CONFLICT,
            Json(json!({"code":"environment_context_required","message":error.to_string()})),
        )
            .into_response(),
    };
    match admission {
        Some(admission) => hold_response(response, admission),
        None => response,
    }
}

fn decode_route_id(raw: &str) -> Result<String> {
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .map(|id| id.into_owned())
        .map_err(|_| anyhow::anyhow!("invalid thread or workspace path identity"))
}

fn hold_response(response: Response, admission: tokio::sync::OwnedRwLockReadGuard<()>) -> Response {
    response.map(|body| {
        Body::new(body.map_frame(move |frame| {
            // Retain the admission while a file body is still being consumed.
            let _admission = &admission;
            frame
        }))
    })
}

fn redact_secret(bytes: &mut Vec<u8>, secret: &[u8]) {
    if secret.is_empty() {
        return;
    }
    let mut from = 0;
    let mut result = Vec::new();
    while let Some(offset) = bytes[from..]
        .windows(secret.len())
        .position(|v| v == secret)
    {
        let at = from + offset;
        result.extend_from_slice(&bytes[from..at]);
        result.extend_from_slice(b"[redacted]");
        from = at + secret.len();
    }
    if from > 0 {
        result.extend_from_slice(&bytes[from..]);
        *bytes = result;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropped_router_releases_supervisor_and_database_ownership() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let config = state.config.clone();
        let weak = Arc::downgrade(&state);
        let router = crate::http::router(state.clone());
        tokio::task::yield_now().await;
        drop(router);
        drop(state);
        assert!(
            weak.upgrade().is_none(),
            "background work retained the Supervisor"
        );
        let db = pockymoe_runtime::Database::open(&config.database_url).unwrap();
        let restarted = Supervisor::new(config, db, vec![]);
        assert!(restarted.environments.snapshot().await.is_ok());
    }

    #[test]
    fn claude_preserves_only_bounded_protocol_selectors() {
        let mut incoming = HeaderMap::new();
        incoming.insert("anthropic-version", "2026-10-21".parse().unwrap());
        incoming.append(
            "anthropic-beta",
            "context-management-2025-06-27, feature-two"
                .parse()
                .unwrap(),
        );
        incoming.append("anthropic-beta", "feature-three".parse().unwrap());
        incoming.insert("authorization", "Bearer ignored".parse().unwrap());
        incoming.insert("x-api-key", "ignored".parse().unwrap());
        incoming.insert("x-target-url", "https://invalid.example".parse().unwrap());
        let headers = claude_protocol_headers(&incoming).unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(headers["anthropic-version"], "2026-10-21");
        assert_eq!(
            headers["anthropic-beta"],
            "context-management-2025-06-27,feature-two,feature-three"
        );
        let defaults = claude_protocol_headers(&HeaderMap::new()).unwrap();
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults["anthropic-version"], "2023-06-01");
    }

    #[test]
    fn claude_rejects_ambiguous_or_unbounded_protocol_headers_without_echoing_them() {
        let mut repeated = HeaderMap::new();
        repeated.append("anthropic-version", "2023-06-01".parse().unwrap());
        repeated.append("anthropic-version", "2026-10-21".parse().unwrap());
        assert!(claude_protocol_headers(&repeated).is_err());
        for (name, value) in [
            ("anthropic-version", "not-a-date".to_owned()),
            ("anthropic-beta", "feature-one,,feature-two".to_owned()),
            ("anthropic-beta", "feature;invalid".to_owned()),
            ("anthropic-beta", "a".repeat(129)),
            ("anthropic-beta", vec!["feature"; 33].join(",")),
            ("anthropic-beta", vec!["a".repeat(128); 17].join(",")),
        ] {
            let mut incoming = HeaderMap::new();
            incoming.insert(name, value.parse().unwrap());
            assert_eq!(
                claude_protocol_headers(&incoming).unwrap_err().to_string(),
                "unsupported_environment_claude_protocol_headers"
            );
        }
    }

    #[test]
    fn redaction_handles_repeats_and_a_key_equal_to_the_marker() {
        let secret = uuid::Uuid::new_v4().to_string().into_bytes();
        let mut bytes = [secret.as_slice(), b" middle ", secret.as_slice()].concat();
        redact_secret(&mut bytes, &secret);
        assert!(!bytes.windows(secret.len()).any(|v| v == secret));
        let mut marker = b"[redacted][redacted]".to_vec();
        redact_secret(&mut marker, b"[redacted]");
        assert_eq!(marker, b"[redacted][redacted]");
    }

    #[tokio::test]
    async fn a_streaming_host_response_blocks_binding_until_it_is_dropped() {
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        let response = hold_response(
            Response::new(Body::from("an already authorized file")),
            gate.clone().read_owned().await,
        );
        assert!(gate.clone().try_write_owned().is_err());
        drop(response);
        assert!(gate.try_write_owned().is_ok());
    }

    #[tokio::test]
    async fn a_thread_fenced_by_a_failed_migration_still_opens_for_owner_recovery() {
        use axum::http::Request;
        use tower::ServiceExt;
        let fixture = crate::isolation_tests::setup().await;
        let id = crate::isolation_tests::thread(&fixture.state, &fixture.open).await;
        let workspace = fixture.state.get_workspace(&fixture.open).unwrap();
        let root = std::path::PathBuf::from(&workspace.abs_path);
        let connection = fixture
            .state
            .environments
            .save_connection(
                "new",
                &UpdateEnvironmentConnectionRequest {
                    name: "Fixture".into(),
                    base_url: "http://127.0.0.1:1".into(),
                    api_key: Some(uuid::Uuid::new_v4().to_string()),
                    dokploy_environment_id: "fixture".into(),
                    image: "fixture:1".into(),
                    storage_node: "local".into(),
                    docker_host: None,
                    allowed_roots: vec![root.parent().unwrap().to_string_lossy().into_owned()],
                    allowed_egress_hosts: vec![],
                    cpu_limit: 1.0,
                    memory_limit_bytes: 536870912,
                    pids_limit: 128,
                    nofile_limit: 1024,
                    purposes: None,
                    dokploy_server_id: None,
                    sandbox_image_repositories: None,
                },
            )
            .await
            .unwrap();
        let manager = &fixture.state.environments;
        let request = manager
            .propose(
                &ProposeEnvironmentRequest {
                    connection_id: connection.id,
                    name: None,
                    limits: None,
                    partial_limits: None,
                    extra_mounts: vec![],
                    sign_in_picks: vec![],
                    egress_hosts: vec![],
                    authentication: Default::default(),
                    credential_mounts: vec![],
                    handoff: "fixture".into(),
                    client_request_id: Some("fenced".into()),
                },
                pockymoe_runtime::environment::EnvironmentRequestContext {
                    thread_id: id.clone(),
                    workspace_id: fixture.open.clone(),
                    workspace_path: root.clone(),
                    working_path: root.clone(),
                    harness: "codex".into(),
                    model: None,
                    reasoning_effort: None,
                },
            )
            .unwrap();
        manager
            .decide_request(&request.id, &request.digest, true)
            .unwrap();
        manager.begin_request(&request.id, "fixture").unwrap();
        manager
            .fail_request(&request.id, "fixture failure")
            .unwrap();
        assert!(manager.require_fenced_binding(&id).is_err());

        let get = |uri: String| {
            let router = crate::http::router(fixture.state.clone());
            async move {
                let response = router
                    .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (
                    status,
                    serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
                )
            }
        };
        // The thread record and where it runs stay readable for the owner's recovery.
        let (status, _) = get(format!("/api/threads/{id}")).await;
        assert_eq!(status, StatusCode::OK);
        let (status, body) = get(format!("/api/threads/{id}/environment")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["fenced"], true);
        assert_eq!(body["environment"], Value::Null);
        // Unsigned loopback is not owner proof: the panel is told before it offers changes.
        assert_eq!(body["ownerAuthorized"], false);
        assert_eq!(body["limitationKeys"].as_array().unwrap().len(), 3);
        // Anything that executes or reads the working copy stays fenced.
        let (status, _) = get(format!(
            "/api/workspaces/{}/files/tree?threadId={id}&path=.",
            fixture.open
        ))
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, _) = get(format!("/api/threads/{id}/git/status")).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn encoded_thread_paths_cannot_skip_execution_admission() {
        use axum::http::Request;
        use tower::ServiceExt;
        let fixture = crate::isolation_tests::setup().await;
        let id = crate::isolation_tests::thread(&fixture.state, &fixture.open).await;
        let encoded = format!("%{:02X}{}", id.as_bytes()[0], &id[1..]);
        let transition = fixture.state.try_change_execution(&id).unwrap();
        let response = crate::http::router(fixture.state.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/threads/{encoded}/shell"))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        drop(response);
        // Also cleans up the idle shell if the regression starts one on Host.
        crate::shells::hub().terminate_thread(&id);
        assert_eq!(status, StatusCode::CONFLICT);
        drop(transition);

        let workspace = &fixture.open;
        let encoded_workspace = format!("%{:02X}{}", workspace.as_bytes()[0], &workspace[1..]);
        let response = crate::http::router(fixture.state.clone())
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/workspaces/{encoded_workspace}/files/tree?threadId={id}&path=."
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn new_environment_write_routes_require_owner_and_allow_unassigned_adoption() {
        use axum::http::Request;
        use tower::ServiceExt;
        let lab = crate::isolation_tests::setup().await;
        let s = &lab.state;
        let thread_open = crate::isolation_tests::thread(s, &lab.open).await;
        let ws_open = s.get_workspace(&lab.open).unwrap();
        let extra_root = tempfile::tempdir().unwrap();

        // Unsigned loopback cannot call any of the new POST write routes.
        for (uri, body) in [
            (
                "/api/environments/validate-path",
                json!({"path": extra_root.path().to_string_lossy()}).to_string(),
            ),
            (
                "/api/environments/connections/local/allow-root",
                json!({"path": extra_root.path().to_string_lossy()}).to_string(),
            ),
            (
                "/api/environments/dokploy/connect",
                json!({"apiKey": "secret"}).to_string(),
            ),
            ("/api/environments/dokploy/install", "{}".into()),
            ("/api/environments/dokploy/update", "{}".into()),
            ("/api/environments/dokploy/pull-image", "{}".into()),
        ] {
            let response = crate::http::router(s.clone())
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "{uri} should require owner authorization"
            );
        }

        // Read-only sign-in options endpoint returns JSON array.
        let response = crate::http::router(s.clone())
            .oneshot(
                Request::builder()
                    .uri("/api/environments/sign-in-options")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let list: Vec<HarnessSignInOptionDto> = serde_json::from_slice(&bytes).unwrap();
        assert!(list.iter().all(|o| !o.id.is_empty()));

        // Create an unassigned environment in `open` workspace and adopt it on thread bind.
        let conn = s
            .environments
            .save_connection(
                "local",
                &UpdateEnvironmentConnectionRequest {
                    name: "Local".into(),
                    base_url: "http://127.0.0.1:1".into(),
                    api_key: Some(uuid::Uuid::new_v4().to_string()),
                    dokploy_environment_id: "env-1".into(),
                    image: "pockymoe-environment-api:2026-11-07".into(),
                    storage_node: "local".into(),
                    docker_host: None,
                    allowed_roots: vec![ws_open.abs_path.clone()],
                    allowed_egress_hosts: vec![],
                    cpu_limit: 1.0,
                    memory_limit_bytes: 512 * 1024 * 1024,
                    pids_limit: 128,
                    nofile_limit: 1024,
                    purposes: None,
                    dokploy_server_id: None,
                    sandbox_image_repositories: None,
                },
            )
            .await
            .unwrap();
        let unassigned = s
            .environments
            .create_with_options(
                &CreateEnvironmentRequest {
                    connection_id: conn.id.clone(),
                    workspace_id: Some(lab.open.clone()),
                    ..Default::default()
                },
                std::path::Path::new(&ws_open.abs_path),
                std::path::Path::new(&ws_open.abs_path),
                "owner",
            )
            .await
            .unwrap();
        assert!(unassigned.thread_id.is_empty());
        s.environments
            .adopt_unassigned_environment(&thread_open, &ws_open.abs_path, &unassigned.id)
            .unwrap();
        let adopted = s.environments.get(&unassigned.id).unwrap();
        assert_eq!(adopted.thread_id, thread_open);
    }
}
