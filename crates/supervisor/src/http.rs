use std::path::{Component, Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::body::Bytes;
use axum::extract::multipart::Multipart;
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Query, Request, State, WebSocketUpgrade};
use axum::http::{header, Method, StatusCode};
use axum::http::{HeaderMap, HeaderValue, Uri};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use pockymoe_protocol::{
    now_rfc3339, ApiError, AuthSessionDto, CreateThreadInput, CreateWorkspaceInput,
    ForkThreadInput, HarnessResourceSettingsDto, ImportThreadInput, PlatformCapabilitiesDto,
    Provider, ReleaseThreadInput, ReleaseThreadResultDto, RuntimeConfigDto, SendThreadPromptInput,
    ThreadWorkspaceTreeNodeDto, UpdateWorkspaceSettingsInput, VersionDto, APP_NAME, APP_VERSION,
};
use pockymoe_runtime::files::WorkspaceDownload;
use pockymoe_runtime::{Supervisor, UploadedPromptAttachment};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tower_http::compression::predicate::{Predicate, SizeAbove};
use tower_http::compression::{CompressionLayer, CompressionLevel};
use tower_http::cors::{AllowOrigin, CorsLayer};

pub(crate) type AppState = Arc<Supervisor>;

const MAX_PROMPT_ATTACHMENTS: usize = 10;
const MAX_PROMPT_ATTACHMENT_BYTES: usize = 25 * 1024 * 1024;
const MAX_WORKSPACE_UPLOAD_BYTES: usize = 50 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptAttachmentManifestEntry {
    kind: String,
    original_name: String,
    placeholder: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdatePluginInput {
    enabled: Option<bool>,
    default_enabled: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportTranscriptQuery {
    mode: Option<String>,
    limit: Option<usize>,
    turn_ids: Option<String>,
    profile: Option<String>,
    include_token_and_price: Option<bool>,
    include_command_output: Option<bool>,
    include_absolute_paths: Option<bool>,
}

/// Keep the authorization state and its routes together across reconnects.
/// The listener and tunnel own this pair. Storing it on Supervisor would
/// create a cycle through axum's state and middleware.
#[derive(Clone)]
pub(crate) struct HttpApp {
    state: AppState,
    router: Router,
}

impl HttpApp {
    pub(crate) fn new(state: AppState, port: u16) -> anyhow::Result<Self> {
        let hub = crate::treer::Hub::new(state.clone(), port)?;
        start_services(&state);
        let router = router_with_treer(state.clone(), hub);
        Ok(Self { state, router })
    }

    /// A rebuilt router would bypass this layer, even if all handlers matched.
    #[cfg(test)]
    pub(crate) fn track_requests(&mut self) -> Arc<std::sync::atomic::AtomicUsize> {
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = requests.clone();
        self.router =
            self.router
                .clone()
                .layer(middleware::map_request(move |request: Request| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    async move { request }
                }));
        requests
    }

    pub(crate) fn state(&self) -> &AppState {
        &self.state
    }

    pub(crate) fn router(&self) -> Router {
        self.router.clone()
    }
}

pub fn router(state: AppState) -> Router {
    let port = state.config.port;
    HttpApp::new(state, port)
        .expect("initialize Treer hub")
        .router
}

fn start_services(state: &AppState) {
    if state.set_profile_authority(Arc::new(crate::grants::GrantProfiles)) {
        crate::profiles::start_release_watch(state);
    }
    state.start_interaction_worker();
    crate::mcp::start(state);
    state.start_source_control_worker();
    crate::peer_send::start_outbox_worker(state);
    crate::remote_delegates::start(state);
    if let Err(error) = crate::sandboxes::install_pending(state) {
        tracing::warn!(error = %format!("{error:#}"), "pending sandbox record not installed");
    }
}

pub(crate) fn router_with_treer(state: AppState, hub: Option<Arc<crate::treer::Hub>>) -> Router {
    let router = Router::new()
        .merge(crate::sandboxes::routes())
        .merge(crate::sandbox_friends::routes())
        .merge(crate::source_control::routes())
        .merge(crate::source_control_review::routes())
        .merge(crate::git_state::routes())
        .merge(crate::profile_routes::routes())
        .merge(crate::environments::routes())
        .merge(crate::mcp::routes(&state))
        .merge(crate::treer::routes())
        .merge(crate::notifications::routes())
        .route(
            "/api/transport/bind",
            post(crate::owner_trust::bind_endpoint),
        )
        .route(
            "/api/transport/browser",
            post(crate::owner_trust::browser_endpoint),
        )
        .route(
            "/api/transport/enrollment",
            get(crate::owner_trust::enrollment_endpoint),
        )
        .route(
            "/api/transport/device-certificate",
            put(crate::owner_trust::certificate_endpoint),
        )
        .route(
            "/api/transport/revocations",
            put(crate::owner_trust::revocations_endpoint),
        )
        .route(
            "/api/transport/trust",
            get(crate::owner_trust::trust_endpoint),
        )
        .route("/api/transport/grants", get(crate::grants::list_endpoint))
        .route(
            "/api/transport/profiles",
            get(crate::profiles::list_endpoint),
        )
        .route(
            "/api/transport/profiles/{userId}",
            delete(crate::profiles::delete_endpoint),
        )
        .route(
            "/api/transport/grants/{grantId}",
            put(crate::grants::put_endpoint).delete(crate::grants::delete_endpoint),
        )
        .route(
            "/api/transport/project-attachments",
            get(crate::projects::list_endpoint),
        )
        .route(
            "/api/transport/project-attachments/{attachmentId}",
            put(crate::projects::put_endpoint).delete(crate::projects::delete_endpoint),
        )
        .route(
            "/api/transport/org-devices",
            get(crate::projects::org_devices_list_endpoint),
        )
        .route(
            "/api/transport/org-devices/{orgDeviceId}",
            put(crate::projects::put_org_device_endpoint)
                .delete(crate::projects::delete_org_device_endpoint),
        )
        .route(
            "/api/transport/org-state",
            put(crate::projects::org_state_endpoint),
        )
        .route("/api/cli", post(crate::interaction::command))
        .route(
            "/api/agent-models/{connection}/{*path}",
            axum::routing::any(crate::model_proxy::forward)
                .layer(DefaultBodyLimit::max(crate::model_proxy::MAX_REQUEST_BYTES)),
        )
        .route(
            "/api/threads/{thread}/uploads",
            post(crate::thread_uploads::begin),
        )
        .route(
            "/api/threads/{thread}/uploads/{upload}",
            get(crate::thread_uploads::status)
                .put(crate::thread_uploads::chunk)
                .delete(crate::thread_uploads::cancel),
        )
        .route(
            "/api/threads/{thread}/uploads/{upload}/complete",
            post(crate::thread_uploads::complete),
        )
        .route(
            "/api/threads/{thread}/plugins",
            get(crate::plugins::thread_list),
        )
        .route(
            "/api/threads/{thread}/plugins/{plugin}/settings",
            get(crate::plugins::thread_settings).put(crate::plugins::save_thread_settings),
        )
        .route(
            "/api/threads/{thread}/plugins/{plugin}/actions/{action}",
            post(crate::plugins::action),
        )
        // Owner only (`pockymoe_protocol::access`): a panel can be a shell.
        .route(
            "/api/threads/{thread}/plugins/{plugin}/panels/{panel}/open",
            post(crate::web_panels::open),
        )
        // Other devices of the same owner, through the relay (docs/cross-device-peer.zh.md).
        .route(
            "/api/peer/transport/certificate",
            post(crate::owner_trust::peer_certificate_endpoint),
        )
        .route("/api/peer/cli", post(crate::peer_api::cli))
        .route(
            "/api/peer/files/uploads",
            post(crate::peer_files::upload_begin),
        )
        .route(
            "/api/peer/files/uploads/{id}",
            axum::routing::put(crate::peer_files::upload_chunk),
        )
        .route(
            "/api/peer/files/uploads/{id}/commit",
            post(crate::peer_files::upload_commit),
        )
        .route("/api/peer/files/list", post(crate::peer_files::list))
        .route("/api/peer/files/stat", post(crate::peer_files::stat))
        .route("/api/peer/files/read", get(crate::peer_files::read))
        .route(
            "/api/config/peer-access",
            get(crate::peer_api::access).patch(crate::peer_api::set_access),
        )
        .route(
            "/api/config/agent-isolation",
            get(crate::isolation::get).patch(crate::isolation::set),
        )
        .route(
            "/api/config/agent-isolation/workspaces/{id}",
            axum::routing::put(crate::isolation::set_workspace),
        )
        .route("/healthz", get(healthz))
        .route("/readyz", get(healthz))
        .route("/api/version", get(version))
        .route("/api/device/metrics", get(device_metrics))
        .route("/api/device/processes", get(device_processes))
        .route(
            "/api/harness-resources/settings",
            get(harness_resource_settings).put(put_harness_resource_settings),
        )
        .route("/api/storage", get(storage_overview))
        .route("/api/storage/scan", post(storage_scan))
        .route(
            "/api/storage/settings",
            get(storage_settings).put(put_storage_settings),
        )
        .route("/api/storage/prune", post(storage_prune))
        .route(
            "/api/storage/threads/{id}/clean",
            post(storage_clean_thread),
        )
        .route("/api/storage/compact", post(storage_compact))
        .route(
            "/api/port-mappings",
            get(crate::ports::list).post(crate::ports::create),
        )
        .route("/api/port-mappings/{id}", delete(crate::ports::remove))
        .route(
            "/api/port-mappings/{id}/check",
            post(crate::ports::check_endpoint),
        )
        .route(
            "/api/port-mappings/{id}/share",
            post(crate::ports::share_endpoint),
        )
        .route(
            "/api/port-mappings/{id}/grant",
            post(crate::ports::grant_endpoint),
        )
        .route(
            "/api/port-mappings/{id}/promote",
            post(crate::ports::promote_endpoint),
        )
        .route(
            "/api/port-mappings/{id}/rebind",
            post(crate::ports::rebind_endpoint),
        )
        .route(
            "/api/port-mappings/{id}/lease",
            post(crate::ports::lease_endpoint),
        )
        .route(
            "/api/management/harnesses",
            get(crate::management::harnesses),
        )
        .route("/api/management/jobs", get(crate::management::jobs))
        .route(
            "/api/management/thread-templates",
            get(crate::thread_templates::index).post(crate::thread_templates::save),
        )
        .route(
            "/api/management/thread-templates/options",
            get(crate::thread_templates::options),
        )
        .route(
            "/api/management/vscode-tunnel",
            get(crate::vscode_tunnel::status).post(crate::vscode_tunnel::action),
        )
        .merge(
            axum::Router::new()
                .route(
                    "/api/management/connections",
                    get(crate::connections::list).post(crate::connections::save),
                )
                .route(
                    "/api/management/connections/test",
                    post(crate::connections::test_draft),
                )
                .route(
                    "/api/management/connections/models",
                    post(crate::connections::discover),
                )
                .route(
                    "/api/management/connections/{id}",
                    axum::routing::delete(crate::connections::remove),
                )
                .route(
                    "/api/management/connections/{id}/removal",
                    get(crate::connections::removal),
                )
                .route(
                    "/api/management/connections/agent-management",
                    put(crate::connections::agent_management),
                )
                .route(
                    "/api/management/connections/{id}/models",
                    post(crate::connections::models),
                )
                .route(
                    "/api/management/connections/{id}/test",
                    post(crate::connections::test),
                )
                .route(
                    "/api/management/connections/{id}/complete",
                    post(crate::connections::complete),
                )
                .route(
                    "/api/management/connections/{id}/agent-access",
                    put(crate::connections::agent_access),
                )
                .route(
                    "/api/management/upstreams/native/{harness}/activate",
                    post(crate::connections::activate_native),
                )
                .route(
                    "/api/management/connections/thread-sources/{harness}",
                    put(crate::connections::thread_sources),
                )
                .route(
                    "/api/management/connections/{id}/apply",
                    post(crate::connections::apply),
                )
                .route(
                    "/api/management/connections/{id}/transfer-authorizations",
                    post(crate::connections::authorize),
                )
                .route(
                    "/api/management/connections/{id}/sync",
                    post(crate::connections::sync),
                )
                .route("/api/peer/model-sync", post(crate::model_admin::peer_sync))
                .route(
                    "/api/peer/connections/{id}/export",
                    post(crate::connections::export),
                )
                .route_layer(axum::middleware::from_fn(crate::connections::no_store)),
        )
        .route(
            "/api/management/upstreams",
            get(crate::upstreams::list).post(crate::upstreams::save),
        )
        .route(
            "/api/management/upstreams/{id}",
            post(crate::upstreams::action).delete(crate::upstreams::delete),
        )
        .route(
            "/api/management/upstreams/import",
            post(crate::upstreams::import_config),
        )
        .route(
            "/api/management/upstreams/live",
            post(crate::upstreams::live),
        )
        .route(
            "/api/management/upstreams/models",
            post(crate::upstreams::models),
        )
        .route(
            "/api/management/templates",
            post(crate::upstreams::template),
        )
        .route(
            "/api/management/harnesses/{id}",
            post(crate::management::harness_action),
        )
        .route(
            "/api/management/harnesses/deepseek/console",
            post(crate::dsh_console::open),
        )
        .route(
            "/api/management/harnesses/antigravity/settings",
            axum::routing::patch(crate::management::patch_antigravity_settings),
        )
        .route(
            "/api/management/supervisor",
            get(crate::management::supervisor_status),
        )
        .route(
            "/api/management/supervisor/check",
            post(crate::management::supervisor_check),
        )
        .route(
            "/api/management/supervisor/restart",
            post(crate::management::supervisor_restart),
        )
        .route(
            "/api/management/supervisor/update",
            post(crate::management::supervisor_update),
        )
        .route("/api/config/runtime", get(runtime_config))
        .route(
            "/api/context-inspection/settings",
            get(context_inspection_settings).put(put_context_inspection_settings),
        )
        .route("/api/threads/{id}/context", get(thread_context_inspection))
        .route("/api/threads/{id}/context/steps", get(thread_context_steps))
        .route(
            "/api/agent-runtimes/{provider}/subscription-usage",
            get(subscription_usage),
        )
        .route(
            "/api/config/model-pricing",
            get(model_pricing).patch(patch_model_pricing),
        )
        .route(
            "/api/config/workspace-settings",
            get(workspace_settings).patch(patch_workspace_settings),
        )
        .route("/api/auth/session", get(auth_session))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/logout", post(auth_logout))
        .route(
            "/api/auth/passcode",
            put(auth_set_passcode).delete(auth_remove_passcode),
        )
        .route("/api/agent-runtimes", get(agent_runtimes))
        .route("/api/agent-runtimes/{provider}/status", get(agent_status))
        .route("/api/agent-runtimes/{provider}/models", get(agent_models))
        .route("/api/agent-runtimes/{provider}/harness", get(agent_harness))
        .route("/api/agent-runtimes/{provider}/agents", get(agent_agents))
        .route(
            "/api/agent-runtimes/{provider}/capabilities",
            get(agent_caps),
        )
        .route(
            "/api/agent-runtimes/{provider}/install",
            post(agent_install),
        )
        .route(
            "/api/agent-runtimes/{provider}/restart",
            post(agent_restart),
        )
        .route(
            "/api/workspaces",
            get(list_workspaces).post(create_workspace),
        )
        .route(
            "/api/workspaces/{id}",
            get(get_workspace)
                .patch(patch_workspace)
                .delete(delete_workspace),
        )
        .route(
            "/api/workspaces/{id}/threads",
            get(list_workspace_threads).post(start_workspace_thread),
        )
        .route("/api/workspaces/{id}/favorite", post(favorite_workspace))
        .route("/api/workspaces/{id}/open", post(open_workspace))
        .route(
            "/api/workspaces/{id}/files/capabilities",
            get(crate::file_documents::capabilities),
        )
        .route(
            "/api/workspaces/{id}/files/document",
            get(crate::file_documents::document),
        )
        .route(
            "/api/workspaces/{id}/files/save",
            post(crate::file_documents::save)
                .layer(axum::extract::DefaultBodyLimit::max(400 * 1024)),
        )
        .route(
            "/api/workspaces/{id}/files/operations/{op}",
            get(crate::file_documents::operation),
        )
        .route("/api/workspaces/{id}/files/tree", get(workspace_tree))
        .route("/api/workspaces/{id}/files/preview", get(workspace_preview))
        .route("/api/workspaces/{id}/files/raw", get(workspace_raw))
        .route(
            "/api/workspaces/{id}/files",
            axum::routing::put(workspace_write)
                .post(workspace_create_file)
                .delete(workspace_delete_file),
        )
        .route("/api/threads", get(list_threads))
        .route("/api/thread-activity", get(thread_activity))
        .route("/api/stats/summary", get(stats_summary))
        .route("/api/threads/start", post(start_thread))
        .route(
            "/api/threads/start-worktree",
            post(crate::worktrees::start_in_worktree),
        )
        .route("/api/threads/import", post(import_thread))
        .route("/api/threads/import-candidates", get(import_candidates))
        .route(
            "/api/threads/{id}",
            get(get_thread).patch(rename_thread).delete(delete_thread),
        )
        .route(
            "/api/threads/{id}/automations",
            get(crate::automations::list).post(crate::automations::create),
        )
        .route(
            "/api/threads/{id}/automations/preview",
            post(crate::automations::preview),
        )
        .route(
            "/api/threads/{id}/automations/{automationId}",
            get(crate::automations::show),
        )
        .route(
            "/api/threads/{id}/automations/{automationId}/runs",
            get(crate::automations::runs),
        )
        .route("/api/automations", get(crate::automations::list_device))
        .route(
            "/api/automations/cancel",
            post(crate::automations::batch_cancel),
        )
        .route(
            "/api/automations/pause",
            post(crate::automations::batch_pause),
        )
        .route(
            "/api/automations/resume",
            post(crate::automations::batch_resume),
        )
        .route(
            "/api/threads/{id}/automations/{automationId}/run",
            post(crate::automations::run_now),
        )
        .route(
            "/api/threads/{id}/automations/{automationId}/{operation}",
            post(crate::automations::control),
        )
        .route(
            "/api/threads/{id}/commands",
            post(crate::automations::command_run),
        )
        .route(
            "/api/threads/{id}/commands/{commandId}",
            get(crate::automations::command_show),
        )
        .route("/api/threads/{id}/search", get(thread_search))
        .route(
            "/api/threads/{id}/file-locations/{action}",
            get(crate::linked_files::locations).post(crate::linked_files::update_location),
        )
        .route(
            "/api/threads/{id}/working-context",
            get(crate::worktrees::context),
        )
        .route("/api/threads/{id}/rewind", post(crate::worktrees::rewind))
        .route(
            "/api/threads/{id}/git/{action}",
            get(crate::worktrees::read_git).post(crate::worktrees::write_git),
        )
        .route("/api/threads/{id}/summary", get(thread_summary))
        .route("/api/search", get(device_search))
        .route("/api/workspaces/{id}/search", get(workspace_search))
        .route(
            "/api/threads/{id}/turns/{turnId}/detail",
            get(thread_turn_detail),
        )
        .route(
            "/api/threads/{id}/items/{itemId}/detail",
            get(thread_item_detail),
        )
        .route("/api/threads/{id}/assets/image", get(thread_image))
        .route(
            "/api/threads/{id}/linked-files/{action}",
            get(crate::linked_files::read),
        )
        .route(
            "/api/threads/{id}/files/search",
            get(crate::file_search::search_files),
        )
        .route("/api/threads/{id}/settings", patch(thread_settings))
        .route("/api/threads/{id}/prompt", post(thread_prompt))
        .route("/api/threads/{id}/interrupt", post(thread_interrupt))
        .route("/api/threads/{id}/release", post(thread_release))
        .route("/api/threads/{id}/resume", post(thread_resume))
        .route("/api/threads/{id}/disconnect", post(thread_disconnect))
        .route("/api/threads/{id}/models", get(thread_models))
        .route("/api/threads/{id}/group", get(thread_group))
        .route("/api/threads/{id}/watches", get(thread_watches))
        .route("/api/threads/{id}/project-mail", get(thread_project_mail))
        .route("/api/threads/{id}/subagents", get(thread_subagents))
        .route(
            "/api/threads/{id}/subagents/{agentId}",
            get(thread_subagent_detail),
        )
        .route("/api/threads/{id}/fork-turns", get(thread_fork_turns))
        .route("/api/threads/{id}/capabilities", get(thread_capabilities))
        .route(
            "/api/harness-handoff/settings",
            get(handoff_settings).put(update_handoff_settings),
        )
        .route("/api/threads/{id}/harness/fork", post(thread_harness_fork))
        .route("/api/threads/{id}/harness", post(thread_harness_action))
        .route(
            "/api/threads/{id}/harness/switch",
            post(thread_harness_switch),
        )
        .route(
            "/api/threads/{id}/harness/preview",
            post(thread_harness_preview),
        )
        .route("/api/threads/{id}/fork", post(thread_fork))
        .route(
            "/api/threads/{id}/side-chats",
            get(thread_side_chats).post(create_thread_side_chat),
        )
        .route("/api/threads/{id}/quick-ask", post(thread_quick_ask))
        .route(
            "/api/threads/{id}/quick-asks",
            get(thread_quick_asks)
                .post(thread_quick_ask_create)
                .delete(thread_quick_asks_clear),
        )
        .route(
            "/api/threads/{id}/quick-asks/{conversation}",
            patch(thread_quick_ask_rename).delete(thread_quick_ask_delete),
        )
        .route(
            "/api/threads/{id}/quick-asks/{conversation}/ask",
            post(thread_quick_ask_ask),
        )
        .route(
            "/api/threads/{id}/quick-asks/{conversation}/exchanges/{exchange}/stop",
            post(thread_quick_ask_stop),
        )
        .route(
            "/api/threads/{id}/quick-asks/{conversation}/exchanges/{exchange}/retry",
            post(thread_quick_ask_retry),
        )
        .route("/api/threads/{id}/compact", post(thread_compact))
        .route(
            "/api/threads/{id}/goal",
            get(thread_goal)
                .patch(thread_goal)
                .delete(thread_goal_clear),
        )
        .route("/api/threads/{id}/skills", get(thread_skills))
        .route("/api/threads/{id}/mcp-servers", get(thread_mcp))
        .route("/api/threads/{id}/hooks", get(thread_hooks))
        .route(
            "/api/threads/{id}/requests/{requestId}/respond",
            post(thread_respond),
        )
        .route(
            "/api/threads/{id}/pending-steers/{pendingSteerId}",
            delete(cancel_pending_steer),
        )
        .route(
            "/api/threads/{id}/pending-steers/{pendingSteerId}/steer",
            post(steer_pending_prompt),
        )
        // `paused` in place of an id means every paused message.
        .route(
            "/api/threads/{id}/pending-steers/{pendingSteerId}/resume",
            post(resume_pending_steer),
        )
        .route("/api/threads/{id}/usage-limit", put(set_usage_limit_resume))
        .route("/api/threads/{id}/export-turns", get(export_turns))
        .route("/api/threads/{id}/publications", post(create_publication))
        .route(
            "/api/publications/{token}",
            get(read_publication).delete(revoke_publication),
        )
        .route("/api/threads/{id}/exports/html", get(export_html))
        .route(
            "/api/threads/{id}/shell",
            get(thread_shell).post(create_shell),
        )
        .route("/api/shells/sign-in", post(crate::sign_in_shell::create))
        .route("/api/shells/{id}", patch(update_shell))
        .route("/api/shells/{id}/terminate", post(terminate_shell))
        .route(
            "/api/workspaces/{id}/files/download",
            get(workspace_download),
        )
        .route("/api/workspaces/{id}/files/upload", post(workspace_upload))
        .route("/api/workspaces/{id}/files/move", patch(workspace_move))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/import", post(import_plugin_unsupported))
        .route("/api/plugins/install", post(crate::plugins::install))
        .route("/api/plugins/{id}/update", post(crate::plugins::update))
        .route("/api/plugins/{id}/runs", get(crate::plugins::runs))
        .route(
            "/api/plugins/{id}/actions/{action}",
            post(crate::plugins::device_action),
        )
        .route(
            "/api/plugins/{id}/settings",
            get(crate::plugins::settings).put(crate::plugins::save_settings),
        )
        .route(
            "/api/plugins/{id}",
            get(get_plugin).patch(update_plugin).delete(delete_plugin),
        )
        .route("/ws", get(ws_upgrade));
    let router = if state.config.fake_runtime {
        router.route("/api/e2e/events", post(fixture_event))
    } else {
        router
    };
    let router = router
        .fallback(spa_fallback)
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::environments::execution_scope,
        ))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::auth::require_auth,
        ))
        .route(
            "/api/harness-models/{harness}/{*path}",
            axum::routing::any(crate::model_proxy::harness)
                .layer(DefaultBodyLimit::max(crate::model_proxy::MAX_REQUEST_BYTES)),
        )
        .with_state(state)
        .layer(middleware::from_fn_with_state(hub, crate::treer::gate))
        .layer(compression_layer());
    match webview_cors_layer() {
        Some(layer) => router.layer(layer),
        None => router,
    }
}

/// Text and JSON bodies are compressed for clients that send Accept-Encoding.
/// WebSocket upgrades, SSE, images, archives and ranges stay identity. Relay
/// requests are dispatched in-process without Accept-Encoding and compressed
/// inside the encrypted envelope instead (secure_transport.rs).
pub(crate) fn compression_layer() -> CompressionLayer<impl Predicate> {
    CompressionLayer::new()
        .no_deflate()
        .no_zstd()
        // Brotli's default quality 11 costs ~100 ms per MB; 4 compresses JSON
        // about as well as gzip -6 in a fraction of the time.
        .quality(CompressionLevel::Precise(4))
        .compress_when(SizeAbove::new(1024).and(
            |status: StatusCode,
             _: axum::http::Version,
             headers: &HeaderMap,
             _: &axum::http::Extensions| {
                status != StatusCode::SWITCHING_PROTOCOLS
                    && headers
                        .get(header::CONTENT_TYPE)
                        .and_then(|value| value.to_str().ok())
                        .is_some_and(compressible_content_type)
            },
        ))
}

pub(crate) fn compressible_content_type(content_type: &str) -> bool {
    let essence = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    (essence.starts_with("text/") && essence != "text/event-stream")
        || matches!(
            essence.as_str(),
            "application/json"
                | "application/javascript"
                | "application/xml"
                | "application/manifest+json"
                | "image/svg+xml"
        )
        || essence.ends_with("+json")
        || essence.ends_with("+xml")
}

fn webview_cors_layer() -> Option<CorsLayer> {
    if std::env::var("POCKYMOE_ENABLE_WEBVIEW_CORS").as_deref() != Ok("true") {
        return None;
    }
    let configured = std::env::var("POCKYMOE_WEBVIEW_CORS_ORIGINS")
        .ok()
        .map(|raw| {
            raw.split(',')
                .filter_map(|value| value.trim().parse::<HeaderValue>().ok())
                .collect::<Vec<_>>()
        })
        .filter(|origins| !origins.is_empty());
    let origins = configured.unwrap_or_else(|| {
        [
            "null",
            "capacitor://localhost",
            "ionic://localhost",
            "http://localhost",
            "https://localhost",
            "https://appassets.androidplatform.net",
        ]
        .into_iter()
        .map(HeaderValue::from_static)
        .collect()
    });
    Some(
        CorsLayer::new()
            .allow_origin(AllowOrigin::list(origins))
            .allow_methods([
                Method::GET,
                Method::POST,
                Method::PATCH,
                Method::PUT,
                Method::DELETE,
            ])
            .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
            .max_age(std::time::Duration::from_secs(600)),
    )
}

fn configured_web_dist() -> Option<PathBuf> {
    std::env::var("POCKYMOE_WEB_DIST_DIR")
        .ok()
        .map(PathBuf::from)
        .or_else(|| {
            let candidate = PathBuf::from("apps/supervisor-web/dist");
            candidate.join("index.html").is_file().then_some(candidate)
        })
        // `pockymoe start` from an installed release serves that release's UI.
        .or_else(crate::distribution::installed_web_dist)
}

fn safe_static_path(dist: &FsPath, uri_path: &str) -> Option<PathBuf> {
    let relative = uri_path.trim_start_matches('/');
    let requested = FsPath::new(relative);
    if requested
        .components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return None;
    }
    Some(dist.join(requested))
}

pub(crate) fn static_content_type(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
    {
        "css" => "text/css; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "ico" => "image/x-icon",
        "jpeg" | "jpg" => "image/jpeg",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" | "webmanifest" => "application/json; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

async fn spa_fallback(State(state): State<AppState>, request: Request) -> Response {
    if request.uri().path() == "/api"
        || request.uri().path().starts_with("/api/")
        || request.uri().path() == "/ws"
    {
        return err(StatusCode::NOT_FOUND, "not_found", "Route not found").into_response();
    }
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    if state.config.mode == pockymoe_protocol::Mode::Relay {
        return err(
            StatusCode::NOT_FOUND,
            "not_found",
            "Web UI is served by the Relay, not by the device supervisor",
        )
        .into_response();
    }
    let Some(dist) = configured_web_dist() else {
        return err(
            StatusCode::NOT_FOUND,
            "not_found",
            "Web UI is not installed",
        )
        .into_response();
    };
    let Some(candidate) = safe_static_path(&dist, request.uri().path()) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Invalid asset path").into_response();
    };
    let path = if candidate.is_file() {
        candidate
    } else {
        dist.join("index.html")
    };
    let Ok(mut bytes) = tokio::fs::read(&path).await else {
        return err(
            StatusCode::NOT_FOUND,
            "not_found",
            "Web UI is not installed",
        )
        .into_response();
    };
    if path.file_name().and_then(|value| value.to_str()) == Some("index.html") {
        bytes = spa_index_with_base(&bytes, request.uri().path());
    }
    let cache_control = if path.file_name().and_then(|value| value.to_str()) == Some("index.html") {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    Response::builder()
        .status(StatusCode::OK)
        // The installed Web UI is the app itself: its scripts must run, so it keeps
        // real content types and no sandbox (unlike raw workspace documents).
        .header(header::CONTENT_TYPE, static_content_type(&path))
        .header("referrer-policy", "no-referrer")
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(if request.method() == Method::HEAD {
            Body::empty()
        } else {
            Body::from(bytes)
        })
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

// The proxy removes its mount prefix. A relative base ascends only the route
// segments seen here, leaving that external prefix intact in the browser.
fn spa_index_with_base(bytes: &[u8], request_path: &str) -> Vec<u8> {
    let depth = request_path
        .bytes()
        .filter(|byte| *byte == b'/')
        .count()
        .saturating_sub(1);
    let base = if depth == 0 {
        "./".to_owned()
    } else {
        "../".repeat(depth)
    };
    String::from_utf8_lossy(bytes)
        .replace(
            "<base href=\"./\" data-pockymoe-base />",
            &format!("<base href=\"{base}\" data-pockymoe-base />"),
        )
        .into_bytes()
}

#[cfg(test)]
mod web_base_tests {
    use super::spa_index_with_base;

    #[test]
    fn spa_base_ascends_only_the_stripped_route() {
        let index =
            b"<base href=\"./\" data-pockymoe-base /><script src=\"./assets/app.js\"></script>";
        for (route, base) in [
            ("/", "./"),
            ("/index.html", "./"),
            ("/workspaces", "./"),
            ("/threads/t", "../"),
            ("/threads/t/", "../../"),
            ("/devices/d/threads/t", "../../../"),
        ] {
            let html = String::from_utf8(spa_index_with_base(index, route)).unwrap();
            assert!(
                html.contains(&format!("href=\"{base}\"")),
                "{route}: {html}"
            );
            assert!(html.contains("src=\"./assets/app.js\""));
        }
        assert_eq!(
            spa_index_with_base(b"<base href=\"/injected/\">", "/threads/t"),
            b"<base href=\"/injected/\">"
        );
    }
}

pub(crate) struct ApiErr(StatusCode, ApiError);

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(self.1)).into_response()
    }
}

pub(crate) fn err(status: StatusCode, code: &str, message: impl Into<String>) -> ApiErr {
    ApiErr(status, ApiError::new(code, message))
}

impl ApiErr {
    /// The same refusal with structured `details` beside its code and message.
    pub(crate) fn with_details(mut self, details: Value) -> Self {
        self.1.details = Some(details);
        self
    }
}

pub(crate) fn map_err(e: anyhow::Error) -> ApiErr {
    let message = e.to_string();
    if e.is::<pockymoe_runtime::host_mode::FeatureDisabled>() {
        err(
            StatusCode::FORBIDDEN,
            pockymoe_runtime::host_mode::FEATURE_DISABLED_CODE,
            message,
        )
    } else if let Some(refusal) = e.downcast_ref::<pockymoe_runtime::profiles::ProfileRefusal>() {
        err(
            StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::CONFLICT),
            refusal.code,
            refusal.message.clone(),
        )
    } else if let Some(refusal) = e.downcast_ref::<crate::thread_templates::TemplateUnavailable>() {
        err(StatusCode::BAD_REQUEST, "template_unavailable", message)
            .with_details(refusal.details.clone())
    } else if let Some(reason) = message.strip_prefix("unsupported_auto_approval: ") {
        err(StatusCode::BAD_REQUEST, "unsupported_auto_approval", reason)
    } else if message.contains("database disk image is malformed")
        || message.contains("SQLITE_CORRUPT")
    {
        err(StatusCode::SERVICE_UNAVAILABLE, "harness_storage_corrupt",
            "The agent's local database is damaged. Reconnecting or retrying the prompt cannot repair it. Back up and recover the agent database before resuming this thread.")
    } else if message.contains("already has an active writer") {
        err(StatusCode::CONFLICT, "harness_session_in_use",
            "This Codex thread is open in another app or CLI session. Close that session, then reconnect here. Importing history does not enable simultaneous editing from separate Codex processes.")
    } else if message.starts_with("forbidden: ") {
        err(
            StatusCode::FORBIDDEN,
            "forbidden",
            message.strip_prefix("forbidden: ").unwrap_or(&message),
        )
    } else if message.contains("not found") {
        err(StatusCode::NOT_FOUND, "not_found", message)
    } else if message.contains("Resume / Connect") || message.starts_with("conflict: ") {
        err(
            StatusCode::CONFLICT,
            "conflict",
            message.strip_prefix("conflict: ").unwrap_or(&message),
        )
    } else if message.contains("not installed") || message.contains("not enabled") {
        err(StatusCode::BAD_REQUEST, "harness_unavailable", message)
    } else {
        err(StatusCode::BAD_REQUEST, "bad_request", message)
    }
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    Json(
        json!({"hostMode":state.config.host_mode,"hostCapabilities":state.host_capabilities,"relayStatus":crate::owner_trust::relay_status(&state),"status":"ok", "timestamp":now_rfc3339(), "activeTurnCount":state.active_turn_count(), "runningVersion":APP_VERSION, "capabilities":{"statsSummary":true}, "processId":std::process::id(), "relayConnected":state.relay_connected.load(std::sync::atomic::Ordering::SeqCst)}),
    )
}

async fn version() -> Json<VersionDto> {
    Json(VersionDto {
        name: APP_NAME.into(),
        version: APP_VERSION.into(),
    })
}

async fn device_metrics(State(state): State<AppState>) -> Response {
    match state.device_monitor.snapshot().await {
        Ok(metrics) => {
            // These are local cumulative counters. Sample at request time even
            // when the slower hardware readings came from the monitor cache.
            let mut response = json!(metrics);
            response["backend"] = json!({
                "database": state.db.access_metrics(),
                "sourceControlWorker": state.source_control_worker_metrics(),
            });
            (
                [(axum::http::header::CACHE_CONTROL, "no-store")],
                Json(response),
            )
                .into_response()
        }
        Err(error) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "metrics_unavailable",
            error.to_string(),
        )
        .into_response(),
    }
}

async fn device_processes(State(state): State<AppState>) -> Response {
    match state.harness_processes().await {
        Ok(processes) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(processes),
        )
            .into_response(),
        Err(error) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "processes_unavailable",
            error.to_string(),
        )
        .into_response(),
    }
}

fn settings_storage_error(error: anyhow::Error) -> ApiErr {
    err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "settings_unavailable",
        error.to_string(),
    )
}

async fn harness_resource_settings(
    State(state): State<AppState>,
) -> Result<Json<HarnessResourceSettingsDto>, ApiErr> {
    Ok(Json(
        state
            .harness_resource_settings()
            .map_err(settings_storage_error)?,
    ))
}

#[derive(Deserialize)]
struct StoragePageQuery {
    offset: Option<u64>,
    limit: Option<u64>,
}

/// The device name and the last scan's page (scans run only on request).
async fn storage_overview(
    State(state): State<AppState>,
    Query(query): Query<StoragePageQuery>,
) -> Result<Json<pockymoe_protocol::StorageOverviewDto>, ApiErr> {
    state
        .storage_overview(
            query.offset.unwrap_or(0),
            query
                .limit
                .unwrap_or(pockymoe_runtime::service::STORAGE_PAGE_LIMIT),
        )
        .map(Json)
        .map_err(settings_storage_error)
}

async fn storage_scan(
    State(state): State<AppState>,
) -> Result<Json<pockymoe_protocol::StorageScanDto>, ApiErr> {
    state.storage_scan().await.map(Json).map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage_scan_failed",
            e.to_string(),
        )
    })
}

async fn storage_settings(
    State(state): State<AppState>,
) -> Result<Json<pockymoe_protocol::StorageSettingsDto>, ApiErr> {
    Ok(Json(
        state.storage_settings().map_err(settings_storage_error)?,
    ))
}

/// The body replaces the policy; `retentionDays` (or its old name
/// `commandOutputRetentionDays`) must be present. Missing options keep their
/// defaults.
async fn put_storage_settings(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<pockymoe_protocol::StorageSettingsDto>, ApiErr> {
    let invalid = |message: String| err(StatusCode::BAD_REQUEST, "invalid_settings", message);
    let value: Value = serde_json::from_slice(&body).map_err(|e| invalid(e.to_string()))?;
    if value.get("retentionDays").is_none() && value.get("commandOutputRetentionDays").is_none() {
        return Err(invalid(
            "retentionDays is required (null turns automatic cleanup off)".to_owned(),
        ));
    }
    let settings = serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
    state
        .update_storage_settings(settings)
        .map(Json)
        .map_err(storage_job_error)
}

fn storage_job_error(error: anyhow::Error) -> ApiErr {
    if let Some(busy) = error.downcast_ref::<pockymoe_runtime::service::StorageBusy>() {
        let job = busy.0.action.clone();
        err(
            StatusCode::CONFLICT,
            "storage_busy",
            format!("A {job} job is running"),
        )
    } else if error.is::<pockymoe_runtime::service::InvalidSettings>() {
        err(
            StatusCode::BAD_REQUEST,
            "invalid_settings",
            error.to_string(),
        )
    } else if error.to_string().contains("not found") {
        err(StatusCode::NOT_FOUND, "not_found", error.to_string())
    } else {
        settings_storage_error(error)
    }
}

/// Start a cleanup with the saved settings (409 when no age is set). Returns
/// the background job at once; the storage overview reports its progress.
async fn storage_prune(State(state): State<AppState>) -> Result<Response, ApiErr> {
    let job = state
        .start_storage_prune()
        .map_err(storage_job_error)?
        .ok_or_else(|| {
            err(
                StatusCode::CONFLICT,
                "retention_off",
                "Set a cleanup age first",
            )
        })?;
    Ok((StatusCode::ACCEPTED, Json(job)).into_response())
}

/// Clean up one conversation now with the options in the body.
async fn storage_clean_thread(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, ApiErr> {
    let options: pockymoe_protocol::StorageCleanupDto = serde_json::from_slice(&body)
        .map_err(|e| err(StatusCode::BAD_REQUEST, "invalid_settings", e.to_string()))?;
    let job = state
        .start_thread_cleanup(&id, options)
        .map_err(storage_job_error)?;
    Ok((StatusCode::ACCEPTED, Json(job)).into_response())
}

/// Start compacting the database file in the background.
async fn storage_compact(State(state): State<AppState>) -> Result<Response, ApiErr> {
    let job = state.start_storage_compact().map_err(storage_job_error)?;
    Ok((StatusCode::ACCEPTED, Json(job)).into_response())
}

/// The body replaces the policy, so every key must be present: a missing
/// one must not silently turn a rule off.
async fn put_harness_resource_settings(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<HarnessResourceSettingsDto>, ApiErr> {
    let invalid = |message: String| err(StatusCode::BAD_REQUEST, "invalid_settings", message);
    let value: Value = serde_json::from_slice(&body).map_err(|e| invalid(e.to_string()))?;
    for key in [
        "idleReleaseMinutes",
        "maxLoadedThreads",
        "maxHarnessMemoryBytes",
    ] {
        if value.get(key).is_none() {
            return Err(invalid(format!(
                "{key} is required (null turns the rule off)"
            )));
        }
    }
    let settings: HarnessResourceSettingsDto =
        serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
    state
        .update_harness_resource_settings(settings)
        .map(Json)
        .map_err(|e| {
            if e.is::<pockymoe_runtime::service::InvalidSettings>() {
                invalid(e.to_string())
            } else {
                settings_storage_error(e)
            }
        })
}

async fn runtime_config(
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
) -> Json<Value> {
    let mut config = serde_json::to_value(RuntimeConfigDto {
        app_name: state.config.app_name.clone(),
        app_version: state.config.app_version.clone(),
        mode: state.config.mode,
        host: state.config.host.clone(),
        port: state.config.port,
        workspace_root: state.config.workspace_root.to_string_lossy().into(),
        environment: state.config.environment.clone(),
        platform: Some(std::env::consts::OS.into()),
        architecture: Some(std::env::consts::ARCH.into()),
        capabilities: Some(PlatformCapabilitiesDto {
            terminal: cfg!(unix),
            tmux: which_tmux(),
            managed_signals: cfg!(unix),
            windows_task_scheduler: cfg!(windows),
        }),
    })
    .expect("runtime config is serializable");
    config["hostMode"] = json!(state.config.host_mode);
    config["hostCapabilities"] = json!(state.host_capabilities);
    if let Some(scope) = scope {
        config["hostScope"] = json!({
            "kind": "treerAgent",
            "boundThreadId": scope.thread,
            "hubId": scope.hub.hub_id,
            "allowed": {
                "boundThreads": true,
                "childThreads": true,
                "topLevelThreads": true,
                "workspaceCreation": false,
                "management": false,
                "workspaceFiles": "read"
            }
        });
    }
    Json(config)
}

async fn context_inspection_settings(State(state): State<AppState>) -> Json<Value> {
    Json(state.context_inspection_settings())
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContextInspectionSettings {
    enabled: bool,
}
async fn put_context_inspection_settings(
    State(state): State<AppState>,
    Json(input): Json<ContextInspectionSettings>,
) -> Result<Json<Value>, ApiErr> {
    state
        .update_context_inspection_settings(input.enabled)
        .map(Json)
        .map_err(settings_storage_error)
}
#[derive(Deserialize)]
struct ContextInspectionQuery {
    detail: Option<String>,
    refresh: Option<bool>,
}
async fn thread_context_inspection(
    Path(id): Path<String>,
    Query(query): Query<ContextInspectionQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let detail = query.detail.as_deref().unwrap_or("summary");
    if !matches!(detail, "summary" | "full") {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "invalid_detail",
            "detail must be summary or full",
        ));
    }
    state
        .thread_context_inspection(&id, detail, query.refresh.unwrap_or(false))
        .await
        .map(Json)
        .map_err(map_err)
}

/// One record per model request of the thread, with the thread's totals.
async fn thread_context_steps(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let state = state.clone();
    tokio::task::spawn_blocking(move || state.thread_context_steps(&id))
        .await
        .map_err(|error| map_err(error.into()))?
        .map(Json)
        .map_err(map_err)
}

fn which_tmux() -> bool {
    #[cfg(windows)]
    return false;
    #[cfg(not(windows))]
    std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

async fn workspace_settings(State(state): State<AppState>) -> Json<Value> {
    Json(serde_json::to_value(state.workspace_settings()).unwrap_or(json!({})))
}

async fn patch_workspace_settings(
    State(state): State<AppState>,
    Json(body): Json<UpdateWorkspaceSettingsInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.update_workspace_settings(body).map_err(map_err)?)
            .unwrap_or(json!({})),
    ))
}

async fn auth_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Json<AuthSessionDto> {
    Json(crate::auth::verify_request(&state, &headers, &uri))
}

#[derive(Deserialize)]
struct LoginInput {
    username: Option<String>,
    password: Option<String>,
}

/// Recent failed sign-ins, across all clients: ten within a minute pause sign-in.
fn sign_in_failures() -> &'static std::sync::Mutex<Vec<std::time::Instant>> {
    static FAILURES: std::sync::OnceLock<std::sync::Mutex<Vec<std::time::Instant>>> =
        std::sync::OnceLock::new();
    FAILURES.get_or_init(Default::default)
}

async fn auth_login(
    State(state): State<AppState>,
    Json(body): Json<LoginInput>,
) -> Result<Response, ApiErr> {
    let passcode = crate::auth::local_passcode(&state).is_some();
    if passcode {
        let mut failures = sign_in_failures().lock().unwrap();
        failures.retain(|at| at.elapsed() < std::time::Duration::from_secs(60));
        if failures.len() >= 10 {
            return Err(err(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many wrong passcodes. Wait a minute and try again.",
            ));
        }
    }
    let signed_in = if passcode {
        crate::auth::login_passcode(&state, body.password.as_deref().unwrap_or_default())
    } else {
        crate::auth::login(
            &state.config,
            body.username.as_deref().unwrap_or_default(),
            body.password.as_deref().unwrap_or_default(),
        )
    };
    let Some((token, session)) = signed_in else {
        if passcode {
            sign_in_failures()
                .lock()
                .unwrap()
                .push(std::time::Instant::now());
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            return Err(err(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Wrong passcode.",
            ));
        }
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Invalid username or password.",
        ));
    };
    Ok(signed_in_response(token, session))
}

fn signed_in_response(token: String, session: AuthSessionDto) -> Response {
    let mut response = Json(json!({
        "token": if token.is_empty() { Value::Null } else { json!(token) },
        "session": session,
    }))
    .into_response();
    if !token.is_empty() {
        response.headers_mut().insert(
            header::SET_COOKIE,
            crate::auth::session_cookie(&token)
                .parse()
                .expect("valid session cookie"),
        );
    }
    response
}

#[derive(Deserialize)]
struct PasscodeInput {
    passcode: String,
}

/// Set or change the local-mode passcode; this browser stays signed in.
async fn auth_set_passcode(
    State(state): State<AppState>,
    Json(body): Json<PasscodeInput>,
) -> Result<Response, ApiErr> {
    let (token, session) = crate::auth::set_passcode(&state, Some(&body.passcode))
        .map_err(|error| {
            err(
                StatusCode::BAD_REQUEST,
                "invalid_passcode",
                &error.to_string(),
            )
        })?
        .ok_or_else(|| {
            err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Could not sign in",
            )
        })?;
    Ok(signed_in_response(token, session))
}

async fn auth_remove_passcode(State(state): State<AppState>) -> Result<Response, ApiErr> {
    crate::auth::set_passcode(&state, None).map_err(|error| {
        err(
            StatusCode::BAD_REQUEST,
            "invalid_passcode",
            &error.to_string(),
        )
    })?;
    let mut response = Json(crate::auth::local_session(&state.config)).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        crate::auth::clear_session_cookie()
            .parse()
            .expect("valid cleared session cookie"),
    );
    Ok(response)
}

async fn auth_logout(State(state): State<AppState>) -> Response {
    let mut response = Json(crate::auth::unauthenticated_session(&state)).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        crate::auth::clear_session_cookie()
            .parse()
            .expect("valid cleared session cookie"),
    );
    response
}

async fn agent_runtimes(State(state): State<AppState>) -> Json<Vec<Value>> {
    Json(
        state
            .backends()
            .into_iter()
            .filter_map(|b| serde_json::to_value(b).ok())
            .collect(),
    )
}

fn parse_provider(raw: &str) -> Result<Provider, ApiErr> {
    match raw {
        "codex" => Ok(Provider::Codex),
        "claude" => Ok(Provider::Claude),
        "opencode" => Ok(Provider::Opencode),
        "acp" => Ok(Provider::Acp),
        _ => Err(err(StatusCode::NOT_FOUND, "not_found", "unknown provider")),
    }
}

async fn agent_status(
    Path(provider): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let backend = state
        .backends()
        .into_iter()
        .find(|b| b.provider == provider)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "not_found", "provider missing"))?;
    Ok(Json(serde_json::to_value(backend).unwrap_or(json!({}))))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentQuery {
    agent_id: Option<String>,
    cwd: Option<String>,
}

async fn agent_models(
    Path(provider): Path<String>,
    Query(query): Query<AgentQuery>,
    State(state): State<AppState>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let models = state
        .list_models(provider, query.agent_id.as_deref(), query.cwd.as_deref())
        .await
        .map_err(map_err)?;
    let harness = query
        .agent_id
        .as_deref()
        .unwrap_or(if provider == Provider::Acp {
            "codex"
        } else {
            provider.as_str()
        });
    Ok(model_options(
        &state,
        harness,
        models,
        principal.is_none_or(|user| user.0.is_owner()),
        None,
    ))
}

async fn agent_harness(
    Path(provider): Path<String>,
    Query(query): Query<AgentQuery>,
    State(state): State<AppState>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let mut catalog = state
        .harness_catalog(provider, query.agent_id.as_deref(), query.cwd.as_deref())
        .await
        .map_err(map_err)?;
    // The same list, with the same owner-only sources, as `agent_models`.
    if let Ok(models) = serde_json::from_value::<Vec<_>>(catalog["models"].clone()) {
        let harness = query
            .agent_id
            .as_deref()
            .unwrap_or(if provider == Provider::Acp {
                "codex"
            } else {
                provider.as_str()
            });
        let owner = !principal.is_some_and(|user| !user.0.is_owner());
        catalog["models"] = model_options(&state, harness, models, owner, None).0;
    }
    Ok(Json(catalog))
}

async fn agent_agents(
    Path(provider): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let agents = state.list_agents(provider).await.map_err(map_err)?;
    Ok(Json(serde_json::to_value(agents).unwrap_or(json!([]))))
}

#[derive(Deserialize)]
struct CapabilitiesQuery {
    load: Option<bool>,
}

async fn thread_capabilities(
    Path(id): Path<String>,
    Query(query): Query<CapabilitiesQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let caps = state
        .thread_capabilities(&id, query.load.unwrap_or(true))
        .await
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(caps).unwrap_or(json!({}))))
}

async fn thread_harness_action(
    Path(id): Path<String>,
    State(state): State<AppState>,
    owner: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<axum::Extension<crate::auth::TrustedRelayForward>>,
    Json(action): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let console = action["kind"] == "console";
    let mut result = state
        .thread_harness_action(&id, action)
        .await
        .map_err(map_err)?;
    // Relay browsers reach the console's loopback port through an owner-only,
    // embeddable preview mapping (`embed: true`).
    let port = result["console"]["port"]
        .as_u64()
        .and_then(|port| u16::try_from(port).ok());
    if let (true, Some(port)) = (console, port) {
        let authority = crate::ports::MappingAuthority::for_request(
            forwarded.as_ref().map(|f| &f.0),
            owner.as_ref().map(|p| &p.0),
        );
        crate::dsh_console::attach_preview_mapping(
            &state,
            &id,
            port,
            authority,
            &mut result["console"],
        )
        .await
        .map_err(map_err)?;
    }
    Ok(Json(result))
}

async fn agent_caps(
    Path(provider): Path<String>,
    Query(query): Query<AgentQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let caps = state
        .capabilities(provider, query.agent_id.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(caps).unwrap_or(json!({}))))
}

async fn agent_install(
    Path(provider): Path<String>,
    Query(query): Query<AgentQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let dto = state
        .install(provider, query.agent_id.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(dto).unwrap_or(json!({}))))
}

async fn agent_restart(
    Query(query): Query<AgentQuery>,
    Path(provider): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let provider = parse_provider(&provider)?;
    let id = query
        .agent_id
        .as_deref()
        .unwrap_or(if provider == Provider::Acp {
            "codex"
        } else {
            provider.as_str()
        });
    let _maintenance = state.maintenance_gate.try_read().map_err(|_| {
        err(
            StatusCode::CONFLICT,
            "conflict",
            "Supervisor update in progress",
        )
    })?;
    let _guard = state
        .harness_gate(id)
        .try_write_owned()
        .map_err(|_| err(StatusCode::CONFLICT, "conflict", "Harness is busy"))?;
    state.restart_harness(id).await.map_err(map_err)?;
    let backend = state
        .backends()
        .into_iter()
        .find(|b| b.provider == provider)
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "not_found", "provider missing"))?;
    Ok(Json(serde_json::to_value(backend).unwrap_or(json!({}))))
}

async fn list_workspaces(State(state): State<AppState>) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.list_workspaces().map_err(map_err)?).unwrap(),
    ))
}

async fn create_workspace(
    State(state): State<AppState>,
    Json(body): Json<CreateWorkspaceInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.create_workspace(body).map_err(map_err)?).unwrap(),
    ))
}

async fn get_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.get_workspace(&id).map_err(map_err)?).unwrap(),
    ))
}

#[derive(Deserialize)]
struct LabelBody {
    label: String,
}

async fn patch_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<LabelBody>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.update_workspace(&id, &body.label).map_err(map_err)?).unwrap(),
    ))
}

async fn delete_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    state
        .delete_workspace_releasing(&id)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteBody {
    is_favorite: Option<bool>,
}

async fn favorite_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<FavoriteBody>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(
            state
                .set_favorite(&id, body.is_favorite.unwrap_or(true))
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

async fn open_workspace(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.open_workspace(&id).map_err(map_err)?).unwrap(),
    ))
}

#[derive(Deserialize)]
struct PathQuery {
    path: Option<String>,
}

async fn workspace_tree(
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let rel = query.path.as_deref().unwrap_or(".");
    let nodes = state.workspace_tree(&id, rel).map_err(map_err)?;
    let ws = state.get_workspace(&id).map_err(map_err)?;
    let root = ThreadWorkspaceTreeNodeDto {
        name: std::path::Path::new(rel)
            .file_name()
            .or_else(|| std::path::Path::new(&ws.abs_path).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".into()),
        path: rel.replace('\\', "/"),
        kind: "directory".into(),
        has_children: Some(!nodes.is_empty()),
        children_loaded: Some(true),
        children: Some(nodes),
        ..Default::default()
    };
    Ok(Json(serde_json::to_value(root).unwrap()))
}

async fn workspace_preview(
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let path = query
        .path
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "bad_request", "path is required"))?;
    Ok(Json(
        serde_json::to_value(state.workspace_preview(&id, &path).map_err(map_err)?).unwrap(),
    ))
}

async fn workspace_raw(
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    let path = query
        .path
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "bad_request", "path is required"))?;
    let workspace = state.get_workspace(&id).map_err(map_err)?;
    let path = pockymoe_runtime::files::assert_within(
        std::path::Path::new(&workspace.abs_path),
        std::path::Path::new(&path),
    )
    .map_err(map_err)?;
    let file = tokio::fs::File::open(&path)
        .await
        .map_err(|e| map_err(e.into()))?;
    let metadata = file.metadata().await.map_err(|e| map_err(e.into()))?;
    if !metadata.is_file() {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Path must point to a file",
        ));
    }
    // Workspace files change, so they revalidate on every use; chat markdown
    // images then cost a 304 instead of the whole file on each reload.
    let etag = file_etag(&metadata);
    if if_none_match(&headers, &etag) {
        return Ok(not_modified(&etag, "private, no-cache"));
    }
    Response::builder()
        .status(StatusCode::OK)
        .header(header::ETAG, etag)
        .header(header::CONTENT_LENGTH, metadata.len())
        .header(
            header::CONTENT_TYPE,
            if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("js" | "mjs" | "cjs")
            ) {
                "text/plain; charset=utf-8"
            } else {
                static_content_type(&path)
            },
        )
        // Raw workspace documents are untrusted, even when opened directly in a tab.
        .header(
            "content-security-policy",
            "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:",
        )
        .header("referrer-policy", "no-referrer")
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(stream_file(file, ()))
        .map_err(|error| map_err(error.into()))
}

#[derive(Deserialize)]
struct WriteFileBody {
    path: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateFileBody {
    path: String,
}

async fn workspace_create_file(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<CreateFileBody>,
) -> Result<impl IntoResponse, ApiErr> {
    let path = body.path;
    let returned_path = path.clone();
    pockymoe_runtime::execution::spawn_blocking(move || state.workspace_create_file(&id, &path))
        .await
        .map_err(|e| map_err(e.into()))?
        .map_err(
            |e| match e.downcast_ref::<std::io::Error>().map(std::io::Error::kind) {
                Some(std::io::ErrorKind::AlreadyExists) => err(
                    StatusCode::CONFLICT,
                    "fileAlreadyExists",
                    "A file or folder already exists at this path.",
                ),
                Some(std::io::ErrorKind::PermissionDenied) => err(
                    StatusCode::FORBIDDEN,
                    "permissionDenied",
                    "This directory is not writable.",
                ),
                _ => map_err(e),
            },
        )?;
    Ok((
        StatusCode::CREATED,
        [("cache-control", "private, no-store")],
        Json(json!({"path": returned_path})),
    ))
}

async fn workspace_write(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<WriteFileBody>,
) -> Result<Json<Value>, ApiErr> {
    state
        .workspace_write(&id, &body.path, &body.content)
        .map_err(map_err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn workspace_delete_file(
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiErr> {
    let path = query
        .path
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "bad_request", "path is required"))?;
    let _gate = pockymoe_runtime::file_documents::mutation_guard();
    let ws = state.get_workspace(&id).map_err(map_err)?;
    let abs = pockymoe_runtime::files::assert_mutation_within(
        std::path::Path::new(&ws.abs_path),
        std::path::Path::new(&path),
    )
    .map_err(map_err)?;
    if abs
        == std::path::Path::new(&ws.abs_path)
            .canonicalize()
            .map_err(|e| map_err(e.into()))?
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "The workspace root cannot be deleted",
        ));
    }
    if abs.is_dir() {
        std::fs::remove_dir_all(abs).map_err(|e| map_err(e.into()))?;
    } else {
        std::fs::remove_file(abs).map_err(|e| map_err(e.into()))?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadListQuery {
    workspace_id: Option<String>,
    /// Off by default: a workspace listing shows only the threads a person started.
    /// Pass true to include agent-spawned descendants in the flat list.
    #[serde(default)]
    include_agent_threads: bool,
}

async fn list_threads(
    Query(query): Query<ThreadListQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let mut threads = without_side_chats(
        state
            .list_threads(query.workspace_id.as_deref(), query.include_agent_threads)
            .map_err(map_err)?,
    );
    state.mark_pending_requests(&mut threads).await;
    Ok(Json(serde_json::to_value(threads).unwrap()))
}

/// A side chat is listed under its thread (`/side-chats`), never on its own.
fn without_side_chats(
    mut threads: Vec<pockymoe_protocol::ThreadDto>,
) -> Vec<pockymoe_protocol::ThreadDto> {
    threads.retain(|thread| thread.side_of_thread_id.is_none());
    threads
}

#[derive(Deserialize)]
struct ThreadActivityQuery {
    hours: Option<u32>,
}

/// Turn counts and running time over the last `hours` (default 24, at most a
/// week) per thread, for the thread map. Owner only (grants::owner_only).
async fn thread_activity(
    Query(query): Query<ThreadActivityQuery>,
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    let hours = query.hours.unwrap_or(24).clamp(1, 168);
    let now = chrono::Utc::now();
    let stamp =
        |at: chrono::DateTime<chrono::Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let since = stamp(now - chrono::Duration::hours(i64::from(hours)));
    let mut threads = state
        .thread_activity(&since, &stamp(now), hours as usize)
        .map_err(map_err)?;
    // A Treer Agent UI sees the activity of the threads its tunnel may open only.
    if let Some(scope) = scope {
        threads.retain(|thread| scope.allows(&thread.thread_id));
    }
    Ok(Json(
        json!({ "since": since, "hours": hours, "threads": threads }),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceThreadListQuery {
    #[serde(default)]
    include_agent_threads: bool,
}

/// The threads of one workspace. The path names the workspace, so the relay and
/// a bound device can confine a workspace share to it (`access::access_allows`).
async fn list_workspace_threads(
    Path(id): Path<String>,
    Query(query): Query<WorkspaceThreadListQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    state.get_workspace(&id).map_err(map_err)?;
    let mut threads = without_side_chats(
        state
            .list_threads(Some(&id), query.include_agent_threads)
            .map_err(map_err)?,
    );
    state.mark_pending_requests(&mut threads).await;
    Ok(Json(serde_json::to_value(threads).unwrap()))
}

/// Starts a thread in the workspace the path names; a body naming another
/// workspace is refused rather than followed.
async fn start_workspace_thread(
    Path(id): Path<String>,
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    Json(mut body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    match body.get("workspaceId") {
        None | Some(Value::Null) => body["workspaceId"] = json!(id),
        Some(Value::String(named)) if *named == id => {}
        Some(_) => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "workspaceId must match the workspace in the path",
            ))
        }
    }
    let body: CreateThreadInput = serde_json::from_value(body)
        .map_err(|error| err(StatusCode::BAD_REQUEST, "bad_request", &error.to_string()))?;
    start_thread(State(state), scope, principal, Json(body)).await
}

async fn start_thread(
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    Json(body): Json<CreateThreadInput>,
) -> Result<Json<Value>, ApiErr> {
    if body.model.starts_with("pmthread-")
        && principal.as_ref().is_some_and(|user| !user.0.is_owner())
    {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Only the owner can choose a thread upstream",
        ));
    }
    // A subthread takes its parent's profile, so only the owner names a parent
    // here; a recipient could otherwise start one in someone else's profile.
    if body.parent_thread_id.is_some() && principal.as_ref().is_some_and(|p| !p.0.is_owner()) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Only the device owner can start a subthread here.",
        ));
    }
    let thread = if let Some(scope) = scope {
        scope
            .hub
            .create_browser_thread(&scope, body)
            .await
            .map_err(|e| err(e.status, e.code, e.message))?
    } else {
        // A recipient whose grant gives them their own profile starts their
        // thread in it (docs/device-profiles.md); everyone else in the owner's.
        let profile = match principal.as_ref() {
            Some(p) => crate::profiles::start_profile(&state, &p.0).map_err(map_err)?,
            None => None,
        };
        state
            .create_thread_for_profile(body, profile)
            .await
            .map_err(map_err)?
    };
    Ok(Json(serde_json::to_value(thread).unwrap()))
}

async fn import_thread(
    State(state): State<AppState>,
    Json(body): Json<ImportThreadInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.import_thread(body).await.map_err(map_err)?).unwrap(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportCandidatesQuery {
    provider: Option<String>,
    agent_id: Option<String>,
}

async fn import_candidates(
    Query(query): Query<ImportCandidatesQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let provider = query.provider.as_deref().and_then(Provider::from_name);
    Ok(Json(
        serde_json::to_value(
            state
                .list_import_candidates(provider, query.agent_id.as_deref())
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

#[derive(Deserialize)]
struct DetailQuery {
    limit: Option<u32>,
    #[serde(rename = "beforeTurnId")]
    before_turn_id: Option<String>,
    view: Option<String>,
    compact: Option<String>,
    /// `narration=1` keeps every reply in summary turns (docs/architecture.md).
    narration: Option<String>,
}

/// `compact=1` opts into `history::compact_turn` (docs/architecture.md, History payloads).
/// `tail=N` keeps user prompts plus the latest `N` non-user items so long running
/// turns load quickly and fetch earlier steps on demand.
#[derive(Deserialize)]
struct TurnDetailQuery {
    compact: Option<String>,
    tail: Option<usize>,
}

fn compact_requested(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true"))
}

async fn get_thread(
    Path(id): Path<String>,
    Query(query): Query<DetailQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    if query.limit.is_some_and(|limit| limit == 0 || limit > 100) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "limit must be between 1 and 100",
        ));
    }
    if query
        .before_turn_id
        .as_deref()
        .is_some_and(|turn_id| turn_id.trim().is_empty())
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "beforeTurnId must not be empty",
        ));
    }
    if query
        .view
        .as_deref()
        .is_some_and(|view| !matches!(view, "summary" | "full" | "delivery"))
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "view must be summary, full or delivery",
        ));
    }
    if query.view.as_deref() == Some("delivery") {
        return Ok(Json(state.thread_delivery(&id).await.map_err(map_err)?));
    }
    let summary_only = query.view.as_deref() == Some("summary");
    let mut detail = state
        .get_thread_detail_page_with(
            &id,
            query.limit.or(Some(if summary_only { 3 } else { 10 })),
            query.before_turn_id.as_deref(),
            summary_only,
            compact_requested(query.narration.as_deref()),
        )
        .await
        .map_err(map_err)?;
    if compact_requested(query.compact.as_deref()) {
        detail
            .turns
            .iter_mut()
            .for_each(pockymoe_runtime::history::compact_turn);
    }
    let mut value = serde_json::to_value(detail).unwrap();
    pockymoe_runtime::history::defer_tool_details(&mut value);
    Ok(Json(value))
}

async fn thread_summary(
    Path(id): Path<String>,
    Query(query): Query<pockymoe_protocol::ThreadSummaryQuery>,
    State(state): State<AppState>,
) -> Result<impl IntoResponse, ApiErr> {
    let answer = if query.view.as_deref() == Some("glance") {
        serde_json::to_value(state.thread_glance(&id).map_err(map_err)?)
    } else {
        serde_json::to_value(state.thread_summary(&id, &query).map_err(map_err)?)
    };
    let answer = answer.map_err(|error| map_err(error.into()))?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(answer)))
}

#[derive(Deserialize)]
struct ThreadSearchQuery {
    q: String,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct ConversationSearchQuery {
    q: String,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn device_search(
    Query(query): Query<ConversationSearchQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    conversation_search(state, query, None).await
}

async fn workspace_search(
    Path(id): Path<String>,
    Query(query): Query<ConversationSearchQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    conversation_search(state, query, Some(id)).await
}

async fn conversation_search(
    state: AppState,
    query: ConversationSearchQuery,
    workspace_id: Option<String>,
) -> Result<Json<Value>, ApiErr> {
    let value = tokio::task::spawn_blocking(move || {
        state.search_conversations(
            &query.q,
            workspace_id.as_deref(),
            query.limit.unwrap_or(50),
            query.offset.unwrap_or(0),
        )
    })
    .await
    .map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &e.to_string(),
        )
    })?
    .map_err(map_err)?;
    Ok(Json(value))
}

async fn thread_search(
    Path(id): Path<String>,
    Query(query): Query<ThreadSearchQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    if query.q.trim().is_empty()
        || query.q.chars().count() > 200
        || query.limit.is_some_and(|limit| !(1..=100).contains(&limit))
    {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Search needs 1 to 200 characters and a limit between 1 and 100",
        ));
    }
    let value = tokio::task::spawn_blocking(move || {
        state.search_thread_messages(&id, &query.q, query.limit.unwrap_or(50))
    })
    .await
    .map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            &e.to_string(),
        )
    })?
    .map_err(map_err)?;
    Ok(Json(value))
}

async fn thread_turn_detail(
    Path((id, turn_id)): Path<(String, String)>,
    Query(query): Query<TurnDetailQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let mut turn = state
        .get_thread_turn_detail_tail(&id, &turn_id, query.tail)
        .await
        .map_err(map_err)?;
    if compact_requested(query.compact.as_deref()) {
        pockymoe_runtime::history::compact_turn(&mut turn);
    }
    let mut value = serde_json::to_value(turn).unwrap();
    pockymoe_runtime::history::defer_tool_details(&mut value);
    Ok(Json(value))
}

async fn thread_item_detail(
    Path((id, item_id)): Path<(String, String)>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        state
            .get_history_item_detail(&id, &item_id)
            .map_err(map_err)?,
    ))
}

async fn thread_subagents(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        state.native_subagents(&id, None).await.map_err(map_err)?,
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentHistoryQuery {
    before: Option<i64>,
    item_id: Option<String>,
}

async fn thread_subagent_detail(
    Path((id, agent_id)): Path<(String, String)>,
    Query(query): Query<SubagentHistoryQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        state
            .native_subagent_history(&id, Some(&agent_id), query.before, query.item_id.as_deref())
            .await
            .map_err(map_err)?,
    ))
}

#[derive(Deserialize)]
struct ImageQuery {
    path: String,
    /// `thumbnail` asks for a downscaled preview; anything else is the original.
    variant: Option<String>,
}

/// Thumbnails decode whole photos; bound how many are built at once.
static THUMBNAIL_BUILDS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

async fn thread_image(
    Path(id): Path<String>,
    Query(query): Query<ImageQuery>,
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiErr> {
    let mut image = state.open_thread_image(&id, &query.path).map_err(map_err)?;
    let thumbnail = query.variant.as_deref() == Some("thumbnail");
    let etag = pockymoe_runtime::thread_images::etag(
        &image,
        if thumbnail { "thumbnail" } else { "original" },
    );
    // Upload names carry a random suffix and are never rewritten.
    let cache_control = if image.immutable_name {
        "private, max-age=31536000, immutable"
    } else {
        "private, no-cache"
    };
    if if_none_match(&headers, &etag) {
        return Ok(not_modified(&etag, cache_control));
    }
    let dir = state.thread_thumbnail_cache_dir();
    let _build = if thumbnail && !pockymoe_runtime::thread_images::is_cached(&image, &dir) {
        THUMBNAIL_BUILDS.acquire().await.ok()
    } else {
        None
    };
    let (bytes, mime) = tokio::task::spawn_blocking(move || {
        if thumbnail {
            pockymoe_runtime::thread_images::thumbnail_or_original(&mut image, &dir)
        } else {
            image.read_all().map(|bytes| (bytes, image.mime))
        }
    })
    .await
    .map_err(|error| map_err(error.into()))?
    .map_err(map_err)?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, cache_control),
            (header::ETAG, etag.as_str()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "sandbox; default-src 'none'",
            ),
        ],
        bytes,
    )
        .into_response())
}

/// Weak comparison, as RFC 9110 requires for If-None-Match.
fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    let opaque = |tag: &str| tag.trim().trim_start_matches("W/").to_owned();
    let wanted = opaque(etag);
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|tag| tag.trim() == "*" || opaque(tag) == wanted)
}

fn file_etag(metadata: &std::fs::Metadata) -> String {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!("W/\"{:x}-{modified:x}\"", metadata.len())
}

fn not_modified(etag: &str, cache_control: &'static str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, cache_control)
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::NOT_MODIFIED.into_response())
}

#[derive(Deserialize)]
struct RenameBody {
    title: String,
}

async fn rename_thread(
    Path(id): Path<String>,
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    Json(body): Json<RenameBody>,
) -> Result<Json<Value>, ApiErr> {
    let thread = if let Some(scope) = scope {
        scope
            .hub
            .rename_browser_thread(&scope, &id, &body.title)
            .await
            .map_err(|e| err(e.status, e.code, e.message))?
    } else {
        state.rename_thread(&id, &body.title).map_err(map_err)?
    };
    Ok(Json(serde_json::to_value(thread).unwrap()))
}

async fn delete_thread(
    Path(id): Path<String>,
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
) -> Result<StatusCode, ApiErr> {
    if let Some(scope) = scope {
        scope
            .hub
            .delete_browser_thread(&scope, &id)
            .await
            .map_err(|e| err(e.status, e.code, e.message))?;
    } else {
        state.delete_thread_releasing(&id).await.map_err(map_err)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsBody {
    model: Option<String>,
    reasoning_effort: Option<String>,
    fast_mode: Option<bool>,
    collaboration_mode: Option<String>,
    sandbox_mode: Option<String>,
    approval_mode: Option<String>,
}

async fn thread_settings(
    Path(id): Path<String>,
    State(state): State<AppState>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    Json(body): Json<SettingsBody>,
) -> Result<Json<Value>, ApiErr> {
    if principal.is_some_and(|user| !user.0.is_owner())
        && body.model.is_some()
        && (body
            .model
            .as_deref()
            .is_some_and(|model| model.starts_with("pmthread-"))
            || state
                .get_thread(&id)
                .map_err(map_err)?
                .model
                .as_deref()
                .is_some_and(|model| model.starts_with("pmthread-")))
    {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Only the owner can choose a thread upstream",
        ));
    }
    Ok(Json(
        serde_json::to_value(
            state
                .update_settings(
                    &id,
                    body.model,
                    body.reasoning_effort,
                    body.fast_mode,
                    body.collaboration_mode,
                    body.sandbox_mode,
                    body.approval_mode,
                )
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

async fn thread_prompt(
    Path(id): Path<String>,
    State(state): State<AppState>,
    request: Request,
) -> Result<Json<Value>, ApiErr> {
    let sender = crate::message_sender::sender(&state, request.extensions());
    let content_type = request
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();
    let input = if content_type.contains("multipart") {
        let mut multipart = Multipart::from_request(request, &state)
            .await
            .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?;
        let mut prompt = String::new();
        let mut client_request_id = None;
        let mut model = None;
        let mut reasoning_effort = None;
        let mut collaboration_mode = None;
        let mut attachment_manifest = None;
        let mut files = Vec::new();
        while let Some(field) = multipart
            .next_field()
            .await
            .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?
        {
            let name = field.name().unwrap_or("").to_string();
            let file_name = field.file_name().map(str::to_string);
            let mime = field
                .content_type()
                .unwrap_or("application/octet-stream")
                .to_string();
            let bytes = field
                .bytes()
                .await
                .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?;
            match name.as_str() {
                "prompt" => prompt = String::from_utf8_lossy(&bytes).into_owned(),
                "clientRequestId" => {
                    client_request_id = Some(String::from_utf8_lossy(&bytes).into_owned())
                }
                "model" => model = Some(String::from_utf8_lossy(&bytes).into_owned()),
                "reasoningEffort" | "reasoning_effort" => {
                    reasoning_effort = Some(String::from_utf8_lossy(&bytes).into_owned())
                }
                "collaborationMode" => {
                    collaboration_mode = Some(String::from_utf8_lossy(&bytes).into_owned())
                }
                "attachmentManifest" => {
                    attachment_manifest = Some(String::from_utf8_lossy(&bytes).into_owned())
                }
                _ if file_name.is_some() => {
                    if files.len() >= MAX_PROMPT_ATTACHMENTS {
                        return Err(err(
                            StatusCode::BAD_REQUEST,
                            "bad_request",
                            format!(
                                "A prompt can include at most {MAX_PROMPT_ATTACHMENTS} attachments."
                            ),
                        ));
                    }
                    if bytes.len() > MAX_PROMPT_ATTACHMENT_BYTES {
                        return Err(err(
                            StatusCode::BAD_REQUEST,
                            "bad_request",
                            "Each attachment must be 25 MB or smaller.",
                        ));
                    }
                    files.push((
                        file_name.unwrap_or_else(|| name.clone()),
                        mime,
                        bytes.to_vec(),
                    ));
                }
                _ => {}
            }
        }
        let manifest = if files.is_empty() {
            Vec::new()
        } else {
            let raw = attachment_manifest.ok_or_else(|| {
                err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "attachmentManifest is required when files are uploaded.",
                )
            })?;
            let parsed =
                serde_json::from_str::<Vec<PromptAttachmentManifestEntry>>(&raw).map_err(|_| {
                    err(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "attachmentManifest must be valid JSON.",
                    )
                })?;
            if parsed.len() != files.len() {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "attachmentManifest must describe every uploaded attachment.",
                ));
            }
            parsed
        };
        let attachments = files
            .into_iter()
            .zip(manifest)
            .map(|((file_name, mime_type, bytes), manifest)| {
                let expected_prefix = match manifest.kind.as_str() {
                    "photo" if mime_type.starts_with("image/") => "[PHOTO ",
                    "file" => "[FILE ",
                    "photo" => {
                        return Err(err(
                            StatusCode::BAD_REQUEST,
                            "bad_request",
                            "Photo attachments must use an image MIME type.",
                        ))
                    }
                    _ => {
                        return Err(err(
                            StatusCode::BAD_REQUEST,
                            "bad_request",
                            "Attachment kind must be photo or file.",
                        ))
                    }
                };
                if !manifest.placeholder.starts_with(expected_prefix)
                    || !manifest.placeholder.ends_with(']')
                {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "Attachment placeholder does not match its kind.",
                    ));
                }
                Ok(UploadedPromptAttachment {
                    kind: manifest.kind,
                    original_name: if manifest.original_name.trim().is_empty() {
                        file_name
                    } else {
                        manifest.original_name
                    },
                    placeholder: manifest.placeholder,
                    bytes,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let prompt = state
            .prepare_prompt_attachments(&id, &prompt, attachments)
            .map_err(map_err)?;
        SendThreadPromptInput {
            prompt,
            client_request_id,
            model,
            reasoning_effort,
            collaboration_mode,
            images: Vec::new(),
        }
    } else {
        let bytes = axum::body::to_bytes(request.into_body(), 32 * 1024 * 1024)
            .await
            .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?;
        serde_json::from_slice::<SendThreadPromptInput>(&bytes)
            .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?
    };
    state
        .accept_prompt_from(&id, &input, sender.as_ref())
        .await
        .map_err(map_err)?;
    state.dispatch_inbox(id.clone());
    Ok(Json(
        serde_json::to_value(state.get_thread(&id).map_err(map_err)?).unwrap(),
    ))
}

async fn thread_interrupt(
    Path(id): Path<String>,
    State(state): State<AppState>,
    body: Option<Json<pockymoe_protocol::InterruptTurnInput>>,
) -> Result<Json<Value>, ApiErr> {
    let expected = body.and_then(|Json(input)| input.turn_id);
    state
        .request_interrupt(&id, expected.as_deref())
        .await
        .map_err(map_err)?;
    Ok(Json(
        serde_json::to_value(state.get_thread(&id).map_err(map_err)?).unwrap(),
    ))
}

async fn thread_release(
    Path(id): Path<String>,
    State(state): State<AppState>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    treer_scope: Option<axum::Extension<crate::treer::Scope>>,
    body: Bytes,
) -> Result<Json<ReleaseThreadResultDto>, ApiErr> {
    let input = if body.iter().all(u8::is_ascii_whitespace) {
        ReleaseThreadInput::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?
    };
    // A shared caller may end only threads it could release one by one.
    let shared = principal.map(|p| p.0).filter(|p| !p.is_owner());
    let may_release = |thread: &str| {
        treer_scope.as_ref().is_none_or(|s| s.allows(thread))
            && shared.as_ref().is_none_or(|p| {
                crate::grants::authorize_path(
                    &state,
                    p,
                    "POST",
                    &format!("/api/threads/{thread}/release"),
                )
                .is_ok()
            })
    };
    state
        .release_thread_harness(
            &id,
            input.interrupt,
            (shared.is_some() || treer_scope.is_some())
                .then_some(&may_release as &(dyn Fn(&str) -> bool + Send + Sync)),
        )
        .await
        .map(Json)
        .map_err(|e| {
            if e.is::<pockymoe_runtime::actor::TurnRunning>() {
                err(StatusCode::CONFLICT, "turn_running", e.to_string())
            } else {
                map_err(e)
            }
        })
}

async fn thread_resume(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.resume_thread(&id).await.map_err(map_err)?).unwrap(),
    ))
}

async fn thread_disconnect(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.get_thread_detail(&id, None).await.map_err(map_err)?).unwrap(),
    ))
}

async fn thread_models(
    Path(id): Path<String>,
    State(state): State<AppState>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
) -> Result<Json<Value>, ApiErr> {
    let thread = state.get_thread(&id).map_err(map_err)?;
    let workspace = state.get_workspace(&thread.workspace_id).map_err(map_err)?;
    let mut models = state
        .list_models_for_session(
            thread.provider,
            thread.agent_key().as_deref(),
            thread.provider_session_id.as_deref(),
            Some(&workspace.abs_path),
        )
        .await
        .map_err(map_err)?;
    let owner =
        !principal.is_some_and(|user| !user.0.is_owner()) && thread.profile_user_id.is_none();
    if thread.agent_id.as_deref() == Some("deepseek") {
        pockymoe_runtime::acp::visible_deepseek_models(&mut models, thread.model.as_deref());
    }
    Ok(model_options(
        &state,
        thread
            .agent_key()
            .as_deref()
            .unwrap_or(thread.provider.as_str()),
        models,
        owner,
        thread.model.as_deref(),
    ))
}

fn model_options(
    state: &Supervisor,
    harness: &str,
    mut models: Vec<pockymoe_protocol::ModelOptionDto>,
    owner: bool,
    current: Option<&str>,
) -> Json<Value> {
    use pockymoe_runtime::upstreams;
    if !owner {
        models.retain(|option| {
            !option.model.starts_with("pmthread-") || Some(option.model.as_str()) == current
        });
    }
    let mut result = serde_json::to_value(models).unwrap();
    if owner && matches!(harness, "codex" | "claude") {
        let root = upstreams::directory(&state.config.database_url);
        let names = upstreams::connections::source_names(&root, harness).unwrap_or_default();
        let oauth = upstreams::native::live_oauth(&root, harness, &state.upstream_home(harness));
        let default_name = upstreams::active_profile(&root, harness)
            .ok()
            .flatten()
            .map(|profile| profile.name);
        if names.is_empty() && default_name.is_none() && !oauth {
            return Json(result);
        }
        for option in result.as_array_mut().into_iter().flatten() {
            let model = option["model"].as_str().unwrap_or_default();
            option["upstream"] = if let Some((id, _)) = upstreams::thread_sources::route(model) {
                json!({"id":id,"kind":"connection","name":names.get(id)})
            } else if let Some((id, _)) = upstreams::policy::route(model) {
                let key = format!("group:{id}");
                json!({"id":key,"kind":"group","name":names.get(&key)})
            } else {
                json!({"id":"device","kind":if oauth {"oauth"} else {"device"},"name":default_name.as_ref().filter(|name| !names.values().any(|value| value == *name))})
            };
        }
    }
    Json(result)
}

async fn thread_watches(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(state.thread_watches(&id).await.map_err(map_err)?))
}

/// The thread's project mail for its owner (`owner_only`): what other
/// accounts' threads left in its inbox through a project, read-only, the same
/// exposure as `pockymoe inbox` on the device (docs/orgs-and-projects.md#in-the-inbox).
async fn thread_project_mail(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<impl IntoResponse, ApiErr> {
    let mail = state.project_mail(&id, 50).map_err(map_err)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(mail)))
}

async fn thread_group(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    state.get_thread(&id).map_err(map_err)?;
    let ids = state.db.with(|conn| {
        let mut query = conn.prepare("WITH RECURSIVE family(id,depth) AS (SELECT id,0 FROM threads WHERE id=?1 UNION ALL SELECT t.id,f.depth+1 FROM threads t JOIN family f ON t.parent_thread_id=f.id WHERE f.depth<3) SELECT id FROM family")?;
        let rows = query.query_map([&id], |r|r.get::<_,String>(0))?.collect::<std::result::Result<std::collections::HashSet<_>,_>>()?;
        Ok(rows)
    }).map_err(map_err)?;
    let mut threads = state.list_threads(None, true).map_err(map_err)?;
    threads.retain(|t| ids.contains(&t.id));
    for thread in &mut threads {
        if thread.id == id {
            thread.parent_thread_id = None;
            thread.root_thread_id = None;
        } else {
            thread.root_thread_id = Some(id.clone());
        }
    }
    state.mark_pending_requests(&mut threads).await;
    Ok(Json(serde_json::to_value(threads).unwrap()))
}

async fn thread_fork(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<ForkThreadInput>,
) -> Result<Json<Value>, ApiErr> {
    let (thread, source_turn_id, source_turn_index) = state
        .fork_thread_at(&id, &body.mode, body.turn_id.as_deref())
        .await
        .map_err(map_err)?;
    let detail = state
        .get_thread_detail(&thread.id, None)
        .await
        .map_err(map_err)?;
    Ok(Json(json!({
        "thread": detail,
        "sourceThreadId": id,
        "sourceTurnId": source_turn_id,
        "sourceTurnIndex": source_turn_index
    })))
}

/// A thread's side chats (docs/side-chats.md). Owner only (`grants::owner_only`).
async fn thread_side_chats(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let mut chats = state.list_side_chats(&id).map_err(map_err)?;
    state.mark_pending_requests(&mut chats).await;
    Ok(Json(serde_json::to_value(chats).unwrap()))
}

async fn create_thread_side_chat(
    Path(id): Path<String>,
    State(state): State<AppState>,
    body: Option<Json<pockymoe_runtime::service::SideChatInput>>,
) -> Result<Json<Value>, ApiErr> {
    let input = body.map(|Json(input)| input).unwrap_or_default();
    let created = state.create_side_chat(&id, input).await.map_err(map_err)?;
    Ok(Json(serde_json::to_value(created).unwrap()))
}

/// Experimental quick ask (docs/quick-ask.md). Owner only (`grants::owner_only`).
async fn thread_quick_ask(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<pockymoe_runtime::service::QuickAskInput>,
) -> Result<Json<Value>, ApiErr> {
    let answer = state.quick_ask(&id, input).await.map_err(map_err)?;
    Ok(Json(serde_json::to_value(answer).unwrap()))
}

/// The owner's quick ask conversations beside a thread (docs/quick-ask.md).
/// Owner only (`grants::owner_only`), like every route below.
async fn thread_quick_asks(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let list = state.list_quick_asks(&id).map_err(map_err)?;
    Ok(Json(serde_json::to_value(list).unwrap()))
}

async fn thread_quick_ask_create(
    Path(id): Path<String>,
    State(state): State<AppState>,
    body: Option<Json<pockymoe_runtime::service::QuickAskConversationInput>>,
) -> Result<Json<Value>, ApiErr> {
    let input = body.map(|Json(input)| input).unwrap_or_default();
    let created = state
        .create_quick_ask_conversation(&id, input)
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(created).unwrap()))
}

async fn thread_quick_asks_clear(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiErr> {
    state.delete_quick_asks(&id, None).map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize)]
struct QuickAskRename {
    title: Option<String>,
}

async fn thread_quick_ask_rename(
    Path((id, conversation)): Path<(String, String)>,
    State(state): State<AppState>,
    Json(input): Json<QuickAskRename>,
) -> Result<Json<Value>, ApiErr> {
    let renamed = state
        .rename_quick_ask_conversation(&id, &conversation, input.title.as_deref())
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(renamed).unwrap()))
}

async fn thread_quick_ask_delete(
    Path((id, conversation)): Path<(String, String)>,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiErr> {
    state
        .delete_quick_asks(&id, Some(&conversation))
        .map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn thread_quick_ask_ask(
    Path((id, conversation)): Path<(String, String)>,
    State(state): State<AppState>,
    Json(input): Json<pockymoe_runtime::service::QuickAskQuestion>,
) -> Result<Json<Value>, ApiErr> {
    let exchange = state
        .ask_quick(&id, &conversation, input)
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(exchange).unwrap()))
}

async fn thread_quick_ask_stop(
    Path((id, conversation, exchange)): Path<(String, String, String)>,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiErr> {
    state
        .stop_quick_ask(&id, &conversation, &exchange)
        .map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn thread_quick_ask_retry(
    Path((id, conversation, exchange)): Path<(String, String, String)>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let exchange = state
        .retry_quick_ask(&id, &conversation, &exchange)
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(exchange).unwrap()))
}

async fn thread_fork_turns(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(state.list_fork_turn_options(&id).map_err(map_err)?).unwrap(),
    ))
}

async fn thread_compact(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    // Keep the original thread fields for older clients. The caller can
    // reconcile the same history item even if it missed the socket event.
    let (thread, item) = state.compact_thread(&id).await.map_err(map_err)?;
    let mut result = serde_json::to_value(thread).unwrap();
    result["compactionItem"] = json!(item);
    Ok(Json(result))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GoalBody {
    objective: Option<String>,
    status: Option<String>,
    #[serde(default = "missing_goal_token_budget")]
    token_budget: Value,
}

fn missing_goal_token_budget() -> Value {
    json!({ "missing": true })
}

fn parse_goal_token_budget(value: Value) -> Result<Option<Option<u64>>, ApiErr> {
    match value {
        Value::Object(object) if object.get("missing") == Some(&Value::Bool(true)) => Ok(None),
        Value::Null => Ok(Some(None)),
        Value::Number(number) => number
            .as_u64()
            .filter(|budget| *budget > 0)
            .map(|budget| Some(Some(budget)))
            .ok_or_else(|| {
                err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "tokenBudget must be a positive integer or null.",
                )
            }),
        _ => Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "tokenBudget must be a positive integer or null.",
        )),
    }
}

async fn thread_goal(
    Path(id): Path<String>,
    State(state): State<AppState>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    relay_actor: Option<axum::Extension<crate::message_sender::RelayActor>>,
    body: Option<Json<GoalBody>>,
) -> Result<Json<Value>, ApiErr> {
    let mut extensions = axum::http::Extensions::new();
    if let Some(axum::Extension(principal)) = principal {
        extensions.insert(principal);
    }
    if let Some(axum::Extension(actor)) = relay_actor {
        extensions.insert(actor);
    }
    let sender = crate::message_sender::sender(&state, &extensions);
    let (objective, status, token_budget) = body
        .map(|Json(body)| {
            Ok((
                body.objective,
                body.status,
                parse_goal_token_budget(body.token_budget)?,
            ))
        })
        .transpose()?
        .unwrap_or((None, None, None));
    Ok(Json(
        state
            .submit_thread_goal(&id, objective, status, token_budget, sender)
            .await
            .map_err(map_err)?,
    ))
}

async fn thread_goal_clear(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        state
            .thread_goal(&id, None, None, None, true)
            .await
            .map_err(map_err)?,
    ))
}

async fn thread_skills() -> Json<Value> {
    Json(json!({ "cwd": ".", "skills": [], "errors": [] }))
}

async fn thread_mcp(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(state.thread_mcp_servers(&id).await.map_err(map_err)?))
}

async fn thread_hooks() -> Json<Value> {
    Json(
        json!({ "cwd": ".", "hooks": [], "warnings": [], "errors": [], "globalHooksPath": "", "projectHooksPath": "" }),
    )
}

#[derive(Deserialize)]
struct RespondBody {
    #[serde(default)]
    allow: Option<bool>,
    #[serde(default)]
    answers: Option<Value>,
    /// Refuses, and tells the agent what to do instead.
    #[serde(default)]
    message: Option<String>,
}

async fn thread_respond(
    Path((id, request_id)): Path<(String, String)>,
    State(state): State<AppState>,
    extensions: axum::http::Extensions,
    body: Option<Json<RespondBody>>,
) -> Result<Json<Value>, ApiErr> {
    let sender = crate::message_sender::sender(&state, &extensions);
    if let Some(message) = body
        .as_ref()
        .and_then(|body| body.message.as_deref())
        .filter(|message| !message.trim().is_empty())
    {
        if body.as_ref().and_then(|body| body.allow) != Some(false) {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "message goes with a refusal: send allow=false",
            ));
        }
        return Ok(Json(
            serde_json::to_value(
                state
                    .refuse_request(&id, &request_id, message, sender.as_ref())
                    .await
                    .map_err(map_err)?,
            )
            .unwrap(),
        ));
    }
    let (allow, answer) = match body {
        Some(Json(body)) => (
            body.allow.unwrap_or(true),
            body.answers.map(|answers| answers.to_string()),
        ),
        None => (true, None),
    };
    Ok(Json(
        serde_json::to_value(
            state
                .respond_request(&id, &request_id, allow, answer.as_deref(), sender.as_ref())
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

#[derive(Deserialize)]
struct UsageLimitInput {
    /// Continue the task once the allowance is back.
    resume: bool,
}

async fn set_usage_limit_resume(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<UsageLimitInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(
            state
                .set_limit_resume(&id, input.resume)
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

async fn resume_pending_steer(
    Path((id, pending_steer_id)): Path<(String, String)>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(
            state
                .resume_paused_prompts(&id, &pending_steer_id)
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

async fn cancel_pending_steer(
    Path((id, pending_steer_id)): Path<(String, String)>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(
            if pending_steer_id == pockymoe_runtime::ALL_PAUSED {
                state.clear_paused_prompts(&id).await
            } else {
                state.cancel_pending_steer(&id, &pending_steer_id).await
            }
            .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

async fn steer_pending_prompt(
    Path((id, pending_steer_id)): Path<(String, String)>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(
            state
                .steer_pending_prompt(&id, &pending_steer_id)
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}

async fn create_publication(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<pockymoe_runtime::publications::CreatePublication>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        state
            .create_publication(&id, input)
            .await
            .map_err(map_err)?,
    ))
}

async fn read_publication(
    Path(token): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(state.read_publication(&token).await.map_err(map_err)?))
}

async fn revoke_publication(
    Path(token): Path<String>,
    State(state): State<AppState>,
) -> Result<StatusCode, ApiErr> {
    state.revoke_publication(&token).map_err(map_err)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ExportTurnsQuery {
    view: Option<String>,
}

/// The thread's turns by their prompts: the export picker, or with
/// `view=outline` the conversation's outline (bounded text, every prompt of a
/// turn). One path, so whoever may read the thread may read either.
async fn export_turns(
    Path(id): Path<String>,
    Query(query): Query<ExportTurnsQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    if query.view.as_deref() == Some("outline") {
        let turns = state.turn_outline(&id).await.map_err(map_err)?;
        let total = turns.len();
        return Ok(Json(json!({ "turns": turns, "totalTurnCount": total })));
    }
    let options = state.export_turn_options(&id).map_err(map_err)?;
    let total = options.len();
    let turns: Vec<Value> = options
        .into_iter()
        .map(|turn| {
            json!({
                "turnId": turn.id,
                "turnNumber": turn.number,
                "startedAt": turn.started_at,
                "status": turn.status,
                "userPromptPreview": turn.user_prompt_preview,
            })
        })
        .collect();
    Ok(Json(json!({ "turns": turns, "totalTurnCount": total })))
}

async fn export_html(
    Path(id): Path<String>,
    Query(query): Query<ExportTranscriptQuery>,
    State(state): State<AppState>,
) -> Result<Response, ApiErr> {
    let bad_request = |message: &str| err(StatusCode::BAD_REQUEST, "bad_request", message);
    let mode = query.mode.as_deref().unwrap_or("latest");
    if !matches!(mode, "latest" | "selected") {
        return Err(bad_request("Export mode must be latest or selected."));
    }
    let profile = query.profile.as_deref().unwrap_or("review");
    if !matches!(profile, "review" | "technical") {
        return Err(bad_request("Export profile must be review or technical."));
    }
    let turn_ids = query
        .turn_ids
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect::<Vec<_>>();
    let selection = crate::export::turn_selection(mode, query.limit, &turn_ids)
        .map_err(|error| bad_request(&error.to_string()))?;
    // Only the exported turns are loaded, never the rest of the thread.
    let selected = state
        .get_thread_turns(&id, selection)
        .await
        .map_err(map_err)?;
    if mode == "selected" && selected.turns.len() != turn_ids.len() {
        return Err(bad_request(
            "One or more selected turns could not be found.",
        ));
    }
    let options = crate::export::TranscriptExportOptions {
        profile: profile.into(),
        include_token_and_price: query.include_token_and_price.unwrap_or(true),
        include_command_output: query.include_command_output.unwrap_or(false),
        include_absolute_paths: query.include_absolute_paths.unwrap_or(false),
    };
    let bytes = crate::export::html_transcript(&selected, &options)
        .map_err(map_err)?
        .into_bytes();
    let content_type = "text/html; charset=utf-8";
    let extension = "html";
    let stem = safe_export_stem(&selected.thread.title);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"pockymoe-{stem}.{extension}\""),
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(bytes))
        .map_err(|error| map_err(error.into()))
}

fn safe_export_stem(title: &str) -> String {
    let stem = title
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if stem.is_empty() {
        "thread".into()
    } else {
        stem.chars().take(72).collect()
    }
}

async fn create_shell(
    Path(id): Path<String>,
    State(state): State<AppState>,
    body: Option<Json<ShellCreateBody>>,
) -> Result<Json<Value>, ApiErr> {
    let thread = state.get_thread(&id).map_err(map_err)?;
    let workspace = state.get_workspace(&thread.workspace_id).map_err(map_err)?;
    let body = body.map(|Json(body)| body).unwrap_or_default();
    let cwd = state
        .session_cwd(&thread)
        .unwrap_or_else(|| workspace.abs_path.clone());
    let cols = body.cols.unwrap_or(80);
    let rows = body.rows.unwrap_or(24);
    if cols == 0 || rows == 0 {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Shell rows and columns must be positive.",
        ));
    }
    let (shell_id, shell) = crate::shells::hub()
        .create(&thread.id, &workspace.id, &cwd, cols, rows, body.label)
        .map_err(map_err)?;
    Ok(Json(json!({
        "threadId": thread.id,
        "workspaceId": workspace.id,
        "workspacePathStatus": "present",
        "state": "running",
        "shell": shell,
        "shells": [shell],
        "activeShellId": shell_id
    })))
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellCreateBody {
    cols: Option<u16>,
    rows: Option<u16>,
    label: Option<String>,
}

#[derive(Deserialize)]
struct ShellUpdateBody {
    label: Option<String>,
}

async fn update_shell(
    Path(id): Path<String>,
    Json(body): Json<ShellUpdateBody>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        crate::shells::hub()
            .update_label(&id, body.label)
            .map_err(map_err)?,
    ))
}

async fn terminate_shell(Path(id): Path<String>) -> Result<Json<Value>, ApiErr> {
    Ok(Json(crate::shells::hub().terminate(&id).map_err(map_err)?))
}

async fn workspace_download(
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
    State(state): State<AppState>,
) -> Result<Response, ApiErr> {
    let requested_path = query
        .path
        .ok_or_else(|| err(StatusCode::BAD_REQUEST, "bad_request", "path is required"))?;
    let download = pockymoe_runtime::execution::spawn_blocking(move || {
        state.workspace_download(&id, &requested_path)
    })
    .await
    .map_err(|error| map_err(error.into()))?
    .map_err(map_err)?;
    workspace_download_response(download)
}

pub(crate) fn workspace_download_response(download: WorkspaceDownload) -> Result<Response, ApiErr> {
    match download {
        WorkspaceDownload::File { path, file } => {
            let filename = path
                .file_name()
                .and_then(|value| value.to_str())
                .unwrap_or("workspace-file");
            download_response(
                filename,
                static_content_type(&path),
                file.metadata().map_err(|e| map_err(e.into()))?.len(),
                stream_file(tokio::fs::File::from_std(file), ()),
            )
        }
        WorkspaceDownload::DirectoryArchive { filename, archive } => {
            let content_length = archive
                .as_file()
                .metadata()
                .map_err(|error| map_err(error.into()))?
                .len();
            let file =
                tokio::fs::File::from_std(archive.reopen().map_err(|error| map_err(error.into()))?);
            download_response(
                &filename,
                "application/zip",
                content_length,
                stream_file(file, archive),
            )
        }
    }
}

pub(crate) fn stream_file<G: Send + 'static>(file: tokio::fs::File, guard: G) -> Body {
    Body::from_stream(futures_util::stream::try_unfold(
        (file, guard),
        |(mut file, guard)| async move {
            let mut bytes = vec![0u8; 64 * 1024];
            let read = file.read(&mut bytes).await?;
            if read == 0 {
                Ok::<_, std::io::Error>(None)
            } else {
                bytes.truncate(read);
                Ok(Some((Bytes::from(bytes), (file, guard))))
            }
        },
    ))
}
fn download_response(
    filename: &str,
    content_type: &str,
    content_length: u64,
    body: Body,
) -> Result<Response, ApiErr> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, content_length)
        .header(
            header::CONTENT_DISPOSITION,
            attachment_content_disposition(filename),
        )
        .header(header::CACHE_CONTROL, "private, no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(body)
        .map_err(|error| map_err(error.into()))
}

fn attachment_content_disposition(filename: &str) -> String {
    let fallback = filename
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    let fallback = if fallback.is_empty() {
        "workspace-file".to_string()
    } else {
        fallback
    };
    let encoded = url::form_urlencoded::byte_serialize(filename.as_bytes()).collect::<String>();
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

fn upload_file_name(filename: Option<&str>) -> String {
    filename
        .and_then(|name| FsPath::new(name).file_name())
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .unwrap_or("upload.bin")
        .to_string()
}

async fn workspace_upload(
    Path(id): Path<String>,
    State(state): State<AppState>,
    request: Request,
) -> Result<Json<Value>, ApiErr> {
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if !content_type.contains("multipart/form-data") {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "File upload must use multipart/form-data.",
        ));
    }
    let mut multipart = Multipart::from_request(request, &state)
        .await
        .map_err(|error| err(StatusCode::BAD_REQUEST, "bad_request", error.to_string()))?;
    let mut requested_path = None;
    let mut uploaded_file: Option<(String, Vec<u8>)> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| err(StatusCode::BAD_REQUEST, "bad_request", error.to_string()))?
    {
        let field_name = field.name().unwrap_or_default().to_string();
        let filename = field.file_name().map(str::to_string);
        let bytes = field
            .bytes()
            .await
            .map_err(|error| err(StatusCode::BAD_REQUEST, "bad_request", error.to_string()))?;
        match field_name.as_str() {
            "path" if filename.is_none() => {
                requested_path = Some(String::from_utf8_lossy(&bytes).trim().to_string());
            }
            "file" => {
                if uploaded_file.is_some() {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "Only one file can be uploaded at a time.",
                    ));
                }
                if bytes.len() > MAX_WORKSPACE_UPLOAD_BYTES {
                    return Err(err(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "Workspace uploads must be 50 MB or smaller.",
                    ));
                }
                uploaded_file = Some((upload_file_name(filename.as_deref()), bytes.to_vec()));
            }
            _ if filename.is_some() => {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    format!("Unexpected multipart file field: {field_name}."),
                ));
            }
            _ => {}
        }
    }
    let (filename, bytes) = uploaded_file.ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "A file field is required.",
        )
    })?;
    let path = requested_path
        .filter(|path| !path.is_empty())
        .unwrap_or(filename);
    let (path, size) = state
        .workspace_write_bytes(&id, &path, &bytes)
        .map_err(map_err)?;
    let name = FsPath::new(&path)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("upload.bin");
    Ok(Json(json!({
        "kind": "file",
        "file": { "path": path, "name": name, "size": size }
    })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveBody {
    from_path: String,
    to_path: String,
}

async fn workspace_move(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(body): Json<MoveBody>,
) -> Result<Json<Value>, ApiErr> {
    let _gate = pockymoe_runtime::file_documents::mutation_guard();
    let ws = state.get_workspace(&id).map_err(map_err)?;
    let from = pockymoe_runtime::files::assert_mutation_within(
        std::path::Path::new(&ws.abs_path),
        std::path::Path::new(&body.from_path),
    )
    .map_err(map_err)?;
    let to = pockymoe_runtime::files::assert_mutation_within(
        std::path::Path::new(&ws.abs_path),
        std::path::Path::new(&body.to_path),
    )
    .map_err(map_err)?;
    let root = std::path::Path::new(&ws.abs_path)
        .canonicalize()
        .map_err(|e| map_err(e.into()))?;
    if from == root || to == root {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "The workspace root cannot be renamed",
        ));
    }
    if from == to {
        return Ok(Json(json!({"ok":true})));
    }
    if to.exists() {
        return Err(err(
            StatusCode::CONFLICT,
            "conflict",
            "A file or folder with that name already exists",
        ));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| map_err(e.into()))?;
    }
    std::fs::rename(from, to).map_err(|e| map_err(e.into()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn thread_shell(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let thread = state.get_thread(&id).map_err(map_err)?;
    let workspace = state.get_workspace(&thread.workspace_id).map_err(map_err)?;
    let shells = crate::shells::hub().list_for_thread(&thread.id);
    let active = shells
        .first()
        .and_then(|s| s.get("id").and_then(Value::as_str))
        .map(str::to_string);
    Ok(Json(json!({
        "threadId": thread.id,
        "workspaceId": workspace.id,
        "workspacePathStatus": if std::path::Path::new(&workspace.abs_path).exists() { "present" } else { "missing" },
        "state": if shells.is_empty() { "not_created" } else { "running" },
        "shell": shells.first().cloned(),
        "shells": shells,
        "activeShellId": active
    })))
}

async fn list_plugins(State(state): State<AppState>) -> Json<Value> {
    Json(json!(state.list_plugins()))
}

async fn get_plugin(
    Path(id): Path<String>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(json!(state.get_plugin(&id).map_err(map_err)?)))
}

async fn import_plugin_unsupported() -> ApiErr {
    err(
        StatusCode::NOT_IMPLEMENTED,
        "unsupported",
        "Imported plugins are not supported by the Rust supervisor yet.",
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeletePluginQuery {
    #[serde(default)]
    purge_data: bool,
}

async fn delete_plugin(
    Path(id): Path<String>,
    Query(query): Query<DeletePluginQuery>,
    State(state): State<AppState>,
) -> Result<Json<Value>, ApiErr> {
    let plugin = state.get_plugin(&id).map_err(map_err)?;
    if plugin.source.as_deref() != Some("external") {
        return Err(err(
            StatusCode::CONFLICT,
            "unsupported",
            "Built-in plugins cannot be uninstalled.",
        ));
    }
    state
        .remove_external_plugin(&id, query.purge_data)
        .map_err(map_err)?;
    Ok(Json(json!({ "removed": id })))
}

async fn update_plugin(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<UpdatePluginInput>,
) -> Result<Json<Value>, ApiErr> {
    if let Some(enabled) = input.enabled {
        state.set_plugin_enabled(&id, enabled).map_err(map_err)?;
        if !enabled {
            crate::web_panels::stop_plugin(&state, &id).await;
        }
        if let Ok(module) = state.plugin_module(&id) {
            module.enabled_changed(&state, enabled).await;
        }
    }
    if let Some(enabled) = input.default_enabled {
        state
            .set_plugin_default_enabled(&id, enabled)
            .map_err(map_err)?;
    }
    Ok(Json(json!(state.get_plugin(&id).map_err(map_err)?)))
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| {
        crate::socket::websocket_loop_scoped(socket, state, scope.map(|s| s.0))
    })
}

async fn model_pricing(State(state): State<AppState>) -> Json<Value> {
    let mut catalog = state.model_pricing();
    catalog["localOverrides"] = state.local_model_price_overrides();
    Json(catalog)
}
async fn patch_model_pricing(
    State(state): State<AppState>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    state
        .update_model_pricing(&input)
        .map(Json)
        .map_err(map_err)
}

async fn subscription_usage(
    Path(provider): Path<String>,
    Query(query): Query<AgentQuery>,
    State(state): State<AppState>,
) -> Json<Value> {
    if state.config.fake_runtime {
        return Json(json!({"usage":null}));
    }
    let agent = query.agent_id.as_deref().unwrap_or(if provider == "acp" {
        "codex"
    } else {
        &provider
    });
    Json(json!(state.subscription_usage.read(agent).await))
}

#[cfg(test)]
mod compression_tests {
    use super::*;
    use tower::ServiceExt;

    #[test]
    fn only_text_like_bodies_are_compressible() {
        for compressible in [
            "application/json",
            "application/json; charset=utf-8",
            "text/html",
            "text/plain;charset=utf-8",
            "application/javascript",
            "image/svg+xml",
            "application/problem+json",
        ] {
            assert!(compressible_content_type(compressible), "{compressible}");
        }
        for identity in [
            "text/event-stream",
            "image/png",
            "image/jpeg",
            "image/webp",
            "application/octet-stream",
            "application/zip",
            "application/gzip",
            "video/mp4",
            "font/woff2",
            "",
        ] {
            assert!(!compressible_content_type(identity), "{identity}");
        }
    }

    #[tokio::test]
    async fn the_layer_skips_images_upgrades_and_small_bodies() {
        let app = Router::new()
            .route(
                "/png",
                get(|| async { ([(header::CONTENT_TYPE, "image/png")], vec![7u8; 8192]) }),
            )
            .route(
                "/json",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "application/json")],
                        "[1]".repeat(2048),
                    )
                }),
            )
            .route(
                "/tiny",
                get(|| async { ([(header::CONTENT_TYPE, "application/json")], "[1]") }),
            )
            .route(
                "/sse",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        "data: x\n\n".repeat(500),
                    )
                }),
            )
            .route(
                "/upgrade",
                get(|| async {
                    (
                        StatusCode::SWITCHING_PROTOCOLS,
                        [(header::CONTENT_TYPE, "text/plain")],
                        "x".repeat(4096),
                    )
                }),
            )
            .layer(compression_layer());
        for (path, compressed) in [
            ("/png", false),
            ("/json", true),
            ("/tiny", false),
            ("/sse", false),
            ("/upgrade", false),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(path)
                        .header(header::ACCEPT_ENCODING, "gzip, br")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.headers().get(header::CONTENT_ENCODING).is_some(),
                compressed,
                "{path}"
            );
        }
    }
}

#[cfg(test)]
mod public_link_tests {
    use super::*;
    use aes_gcm::{
        aead::{Aead, KeyInit, Payload},
        Aes256Gcm, Nonce,
    };
    use base64::Engine;
    use tower::ServiceExt;

    #[tokio::test]
    async fn live_publication_http_returns_only_ciphertext_decryptable_by_fragment_key() {
        let (_dir, mut state) = crate::tunnel::tests::state_with_relay_url("http://localhost:8788");
        // The fixture exercises HTTP serialization with local authentication disabled.
        std::sync::Arc::get_mut(&mut state)
            .unwrap()
            .config
            .auth_required = false;
        let workspace = state
            .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap();
        let thread = state
            .create_thread(pockymoe_protocol::CreateThreadInput {
                workspace_id: workspace.id,
                title: Some("Private publication title".into()),
                provider: Some(pockymoe_protocol::Provider::Codex),
                agent_id: Some("codex".into()),
                model: "ios-e2e-stream".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let turn = uuid::Uuid::new_v4().to_string();
        state.db.with(|conn| {
            conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES (?1,?2,'completed',1)", (&turn, &thread.id))?;
            Ok(())
        }).unwrap();
        let fixture: Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/public-link-v2.json"))
                .unwrap();
        let publication = state
            .create_publication(
                &thread.id,
                pockymoe_runtime::publications::CreatePublication {
                    turn_ids: vec![turn],
                    theme: "light".into(),
                    encryption_key: fixture["key"].as_str().unwrap().into(),
                },
            )
            .await
            .unwrap();
        let response = router(state)
            .oneshot(
                axum::http::Request::builder()
                    .uri(format!(
                        "/api/publications/{}",
                        publication["token"].as_str().unwrap()
                    ))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value.as_object().unwrap().len(), 3);
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let iv = b64.decode(value["iv"].as_str().unwrap()).unwrap();
        let ciphertext = b64.decode(value["ciphertext"].as_str().unwrap()).unwrap();
        let key = b64.decode(fixture["key"].as_str().unwrap()).unwrap();
        let plaintext = Aes256Gcm::new_from_slice(&key)
            .unwrap()
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &ciphertext,
                    aad: b"pockymoe-public-link-v1",
                },
            )
            .unwrap();
        let snapshot: Value = serde_json::from_slice(&plaintext).unwrap();
        assert_eq!(snapshot["title"], "Private publication title");
        assert_eq!(snapshot["live"], true);
        assert_eq!(snapshot["theme"], "light");
        assert_eq!(snapshot["turnCount"], 1);
    }
}

#[derive(Deserialize)]
struct StatsQuery {
    origin: Option<String>,
    range: Option<String>,
    tz: Option<String>,
    start: Option<String>,
    end: Option<String>,
}

async fn stats_summary(
    State(state): State<AppState>,
    Query(query): Query<StatsQuery>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    if scope.is_some() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "owner_required",
            "Device statistics require owner access",
        ));
    }
    let range = query.range.unwrap_or_else(|| "today".into());
    let tz = query.tz.unwrap_or_else(|| "UTC".into());
    let start = query.start;
    let end = query.end;
    pockymoe_runtime::stats::validate_query_bounds(&range, &tz, start.as_deref(), end.as_deref())
        .map_err(map_err)?;
    let origin = query.origin.unwrap_or_else(|| "all".into());
    pockymoe_runtime::stats::validate_origin(&origin).map_err(map_err)?;
    tokio::task::spawn_blocking(move || {
        state.stats_summary_with_bounds(&range, &tz, &origin, start.as_deref(), end.as_deref())
    })
    .await
    .map_err(|_| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "stats",
            "Unable to compute statistics",
        )
    })?
    .map(Json)
    .map_err(map_err)
}

async fn fixture_event(
    State(state): State<AppState>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    Json(input): Json<pockymoe_runtime::fake::FixtureEventInput>,
) -> Result<Json<Value>, ApiErr> {
    if scope.is_some() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "owner_required",
            "Fixture controls require owner access",
        ));
    }
    state.fixture_event(input).await.map(Json).map_err(map_err)
}

#[cfg(test)]
mod fixture_tests {
    use super::*;
    use tower::ServiceExt;

    #[tokio::test]
    async fn e2e_fixture_route_does_not_exist_outside_fake_mode() {
        for fake_runtime in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let config = pockymoe_runtime::RuntimeConfig {
                treer_enabled: false,
                host_mode: Default::default(),
                web_origin: None,
                supervisor_restart_strategy: Default::default(),
                mode: pockymoe_protocol::Mode::Local,
                host: "127.0.0.1".into(),
                port: 0,
                workspace_root: dir.path().into(),
                database_url: dir.path().join("test.sqlite"),
                app_name: "test".into(),
                app_version: "test".into(),
                environment: "test".into(),
                auth_required: false,
                admin_username: None,
                admin_password: None,
                session_secret: None,
                relay_server_url: None,
                relay_agent_token: None,
                enabled_providers: vec![],
                acp_command: None,
                acp_startup_timeout_ms: 1000,
                fake_runtime,
            };
            let db = pockymoe_runtime::Database::open(&config.database_url).unwrap();
            let state = Arc::new(Supervisor::new(config, db, vec![]));
            let response = router(state)
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/e2e/events")
                        .header("content-type", "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if fake_runtime {
                    StatusCode::UNPROCESSABLE_ENTITY
                } else {
                    StatusCode::NOT_FOUND
                }
            );
        }
    }
}

async fn thread_harness_switch(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<pockymoe_runtime::service::HarnessSwitchInput>,
) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        serde_json::to_value(
            state
                .switch_thread_harness(&id, input)
                .await
                .map_err(map_err)?,
        )
        .unwrap(),
    ))
}
async fn thread_harness_preview(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let target: pockymoe_runtime::service::HarnessSwitchInput =
        serde_json::from_value(input.get("target").unwrap_or(&input).clone())
            .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?;
    let preview = if input.get("target").is_some() {
        state.preview_harness_fork(&id, &target, input["turnId"].as_str())
    } else {
        state.preview_harness_switch(&id, &target)
    }
    .map_err(map_err)?;
    Ok(Json(serde_json::to_value(preview).unwrap()))
}

async fn handoff_settings(State(state): State<AppState>) -> Result<Json<Value>, ApiErr> {
    Ok(Json(
        json!({"tokenCap":state.handoff_token_cap().map_err(map_err)?}),
    ))
}
async fn update_handoff_settings(
    State(state): State<AppState>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let cap = input["tokenCap"].as_u64().ok_or_else(|| {
        err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "tokenCap is required",
        )
    })?;
    state.set_handoff_token_cap(cap as usize).map_err(map_err)?;
    handoff_settings(State(state)).await
}
async fn thread_harness_fork(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let target = serde_json::from_value(input["target"].clone())
        .map_err(|e| err(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?;
    let thread = state
        .fork_thread_to_harness(&id, input["turnId"].as_str(), target)
        .await
        .map_err(map_err)?;
    Ok(Json(serde_json::to_value(thread).unwrap()))
}
