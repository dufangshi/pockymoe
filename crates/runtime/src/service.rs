mod answered_requests;
mod attachment_lineage;
mod auto_approval;
pub(crate) mod automation;
mod automation_cron;
mod automation_statistics;
pub(crate) mod child_delete;
mod claude_history;
mod claude_reply_phases;
mod context;
mod generation;
mod handoff;
mod thread_worktree;
pub use thread_worktree::NewThreadWorktree;
mod harness_release;
pub use handoff::{HandoffPreview, HarnessSwitchInput};
pub use quick_ask::{
    QuickAskConversationDto, QuickAskConversationInput, QuickAskExchangeDto, QuickAskInput,
    QuickAskListDto, QuickAskMeta, QuickAskQuestion, QuickAskResult,
};
pub use side_chat::{SideChatCreated, SideChatInput};
mod import_sync;
mod inbox_reminder;
mod live_plan;
pub mod model_options;
pub(crate) mod peer_work;
mod queue_pause;
pub use queue_pause::ALL_PAUSED;
mod quick_ask;
mod reliability;
mod rewind;
mod search;
mod session_resume;
mod side_chat;
pub(crate) mod steer;
mod storage;
pub mod text_generation;
pub(crate) mod thread_delete;
pub(crate) mod thread_summary;
mod turn_selection;
mod update;
mod usage_limit;
use crate::upstreams::thread_sources;
pub(crate) use usage_limit::is_limit as is_usage_limit_error;
mod watches;
mod workspace_delete;
mod workspace_opens;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, ensure, Context, Result};
use pockymoe_protocol::{
    now_rfc3339, truncate_title, AgentBackendDto, AgentCapabilitySnapshotDto, CreateThreadInput,
    CreateWorkspaceInput, ImportThreadCandidateDto, ImportThreadInput, ModelOptionDto, Provider,
    SendThreadPromptInput, ThreadActivityDto, ThreadDetailDto, ThreadDto, ThreadForkTurnOptionDto,
    ThreadGoalDto, ThreadHistoryItemDto, ThreadPendingSteerDto, ThreadTurnDto,
    ThreadWorkspaceFilePreviewDto, ThreadWorkspaceTreeNodeDto, UpdateWorkspaceSettingsInput,
    WorkspaceDto, WorkspaceSettingsDto,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::actor::{
    EventBus, GoalState, ImportSessionMeta, PromptImage, SessionSettings, SharedRuntime,
    StartSessionInput, StartTurnInput,
};
use crate::config::RuntimeConfig;
use crate::db::history_details::{StoredItem, Write as HistoryWrite};
use crate::db::{Database, HistoryRead};
use crate::files;
use crate::history::{summarize_completed_turn, turn_activity, ActivityRow};
use crate::import_id::{
    bind_import_target, parse_session_ref, scoped_session_id, session_ids_match,
};
use crate::local_sessions::{find_local_session, list_local_sessions, LocalSessionHomes};
pub use harness_release::{
    DisplayChange, HarnessViewer, InvalidSettings, PortListener, MAX_VIEWED_THREADS,
};
use pockymoe_protocol::HarnessLoadReason;
pub use storage::{StorageBusy, STORAGE_PAGE_LIMIT};
pub use turn_selection::{ExportTurnOption, NumberedTurn, SelectedTurns, TurnSelection};

fn thread_session_settings(thread: &ThreadDto) -> SessionSettings {
    SessionSettings {
        model: thread.model.clone(),
        effort: thread.reasoning_effort.clone(),
        sandbox_mode: thread.sandbox_mode.clone(),
        collaboration_mode: Some(thread.collaboration_mode.clone()),
        approval_mode: Some(thread.approval_mode.clone()),
        performance_mode: thread.fast_mode.then_some(true),
    }
}

fn is_dsh_unqueued_stack_overflow(error: &anyhow::Error) -> bool {
    let text = error.to_string();
    text.contains("ACP session/prompt failed")
        && text.contains("prompt was not queued")
        && text.contains("Maximum call stack size exceeded")
}

struct GoalSubmission {
    wire_prompt: String,
    goal: GoalState,
    token_budget: Option<Option<u64>>,
    accepted: tokio::sync::oneshot::Sender<()>,
    sender: Option<pockymoe_protocol::MessageSenderDto>,
}

const RESTART_INTERRUPTED_ERROR: &str =
    "Backend completion was not confirmed before the Supervisor connection ended. Reconnect to verify before continuing.";

fn goal_status_is_terminal(status: &str) -> bool {
    matches!(status, "complete" | "terminated")
}

pub(crate) struct LiveTurn {
    pub(crate) turn_id: String,
    cancel: CancellationToken,
}

struct PendingSteerRecord {
    id: String,
    turn_id: String,
    submitted_prompt: String,
    display_prompt: String,
    delivery: String,
}

fn sqlite_table_exists(conn: &Connection, table: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?1",
            params![table],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn upsert_legacy_thread_goal(
    conn: &Connection,
    local_thread_id: &str,
    goal: &ThreadGoalDto,
) -> Result<()> {
    if !sqlite_table_exists(conn, "thread_goals")? {
        return Ok(());
    }
    let Some(local_goal_id) = goal.local_goal_id.as_deref() else {
        return Ok(());
    };
    let provider_session_id = conn
        .query_row(
            "SELECT provider_session_id FROM threads WHERE id=?1",
            params![local_thread_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    let Some(provider_session_id) = provider_session_id else {
        return Ok(());
    };

    if let Some(owner) = conn
        .query_row(
            "SELECT thread_id FROM thread_goals WHERE id=?1",
            params![local_goal_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        if owner != local_thread_id {
            bail!(
                "legacy goal id `{local_goal_id}` belongs to thread `{owner}`, not `{local_thread_id}`"
            );
        }
    }

    // A new current snapshot replaces all older active histories. Keeping the rows and marking
    // them terminated prevents an old goal from resurfacing after rolling back to Node.
    conn.execute(
        "UPDATE thread_goals
         SET status='terminated', completed_at=?1, updated_at=?1
         WHERE thread_id=?2 AND id<>?3
           AND status IN ('active','paused','budgetLimited')",
        params![goal.updated_at, local_thread_id, local_goal_id],
    )?;

    let token_budget = goal.token_budget.map(i64::try_from).transpose()?;
    let tokens_used = i64::try_from(goal.tokens_used)?;
    let time_used_seconds = i64::try_from(goal.time_used_seconds)?;
    let completed_at = if goal_status_is_terminal(&goal.status) {
        goal.completed_at
            .as_deref()
            .or(Some(goal.updated_at.as_str()))
    } else {
        None
    };
    let updated = conn.execute(
        "UPDATE thread_goals
         SET provider_session_id=?1, objective=?2, status=?3, token_budget=?4,
             tokens_used=?5, time_used_seconds=?6, started_at=?7,
             completed_at=?8, updated_at=?9
         WHERE id=?10 AND thread_id=?11",
        params![
            provider_session_id,
            goal.objective,
            goal.status,
            token_budget,
            tokens_used,
            time_used_seconds,
            goal.created_at,
            completed_at,
            goal.updated_at,
            local_goal_id,
            local_thread_id,
        ],
    )?;
    if updated == 0 {
        conn.execute(
            "INSERT INTO thread_goals(
               id,thread_id,provider_session_id,objective,status,token_budget,
               tokens_used,time_used_seconds,started_at,completed_at,created_at,updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                local_goal_id,
                local_thread_id,
                provider_session_id,
                goal.objective,
                goal.status,
                token_budget,
                tokens_used,
                time_used_seconds,
                goal.created_at,
                completed_at,
                goal.created_at,
                goal.updated_at,
            ],
        )?;
    }
    Ok(())
}

fn legacy_turn_metadata_has_display_prompt(conn: &Connection) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM pragma_table_info('thread_turn_metadata') WHERE name='display_prompt'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

#[allow(clippy::too_many_arguments)]
fn upsert_legacy_turn_metadata(
    conn: &Connection,
    thread_id: &str,
    turn_id: &str,
    model: Option<&str>,
    reasoning_effort: Option<&str>,
    display_prompt: Option<&str>,
    created_at: Option<&str>,
    updated_at: &str,
) -> Result<()> {
    if !sqlite_table_exists(conn, "thread_turn_metadata")? {
        return Ok(());
    }
    let existing_id = conn
        .query_row(
            "SELECT id FROM thread_turn_metadata WHERE thread_id=?1 AND turn_id=?2",
            params![thread_id, turn_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let has_display_prompt = legacy_turn_metadata_has_display_prompt(conn)?;
    if let Some(id) = existing_id {
        if has_display_prompt {
            conn.execute(
                "UPDATE thread_turn_metadata
                 SET model=COALESCE(?1,model), reasoning_effort=COALESCE(?2,reasoning_effort),
                     display_prompt=COALESCE(?3,display_prompt), updated_at=?4
                 WHERE id=?5",
                params![model, reasoning_effort, display_prompt, updated_at, id],
            )?;
        } else {
            conn.execute(
                "UPDATE thread_turn_metadata
                 SET model=COALESCE(?1,model), reasoning_effort=COALESCE(?2,reasoning_effort),
                     updated_at=?3 WHERE id=?4",
                params![model, reasoning_effort, updated_at, id],
            )?;
        }
        return Ok(());
    }

    let id = Uuid::new_v4().to_string();
    let created_at = created_at.unwrap_or(updated_at);
    if has_display_prompt {
        conn.execute(
            "INSERT INTO thread_turn_metadata(
               id, thread_id, turn_id, model, reasoning_effort,
               display_prompt, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                id,
                thread_id,
                turn_id,
                model,
                reasoning_effort,
                display_prompt,
                created_at,
                updated_at
            ],
        )?;
    } else {
        conn.execute(
            "INSERT INTO thread_turn_metadata(
               id, thread_id, turn_id, model, reasoning_effort, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                id,
                thread_id,
                turn_id,
                model,
                reasoning_effort,
                created_at,
                updated_at
            ],
        )?;
    }
    Ok(())
}

pub struct PromptAttachmentDir {
    pub root: PathBuf,
    pub dir: PathBuf,
}

impl PromptAttachmentDir {
    /// Creates the directory, and keeps every thread's attachments, which can be
    /// large, away from a `git add` in the workspace.
    pub fn ensure(&self) -> Result<()> {
        let ignore = self.root.join(".temp").join("threads").join(".gitignore");
        crate::files::assert_within(&self.root, &self.dir)
            .map_err(|_| anyhow!("Attachments must stay inside the workspace."))?;
        std::fs::create_dir_all(&self.dir)?;
        if !ignore.exists() {
            std::fs::write(ignore, "*\n")?;
        }
        Ok(())
    }
}

/// The name an attachment is stored under: safe characters, never an existing one.
pub fn prompt_attachment_file_name(name: &str) -> String {
    sanitize_file_name(name)
}

pub struct UploadedPromptAttachment {
    pub kind: String,
    pub original_name: String,
    pub placeholder: String,
    pub bytes: Vec<u8>,
}

pub struct Supervisor {
    pub environments: Arc<crate::environment::EnvironmentManager>,
    pub context_inspection: Arc<crate::context_inspection::InspectionState>,
    pub antigravity_auth: Arc<crate::antigravity_auth::AntigravityAuthState>,
    pub(crate) thread_host: std::sync::OnceLock<Arc<dyn crate::host_hooks::ThreadHost>>,
    /// Answers whether a person profile's grant is live (`profiles`).
    pub(crate) profile_authority: std::sync::OnceLock<Arc<dyn crate::profiles::ProfileAuthority>>,
    automation_gate: tokio::sync::Mutex<()>,
    /// Last availability sweep: wake epoch and time (see `automation_tick`).
    automation_sweep: std::sync::Mutex<Option<(i64, std::time::Instant)>>,
    pub(crate) plugins: crate::plugins::PluginHost,
    pub(crate) external_runs: crate::plugins::external::ExternalRuns,
    upstream_homes: std::collections::BTreeMap<String, PathBuf>,
    /// Where the git-state routes run (`source_control::git_state::GitTools`);
    /// `None` is the Supervisor's own HOME and PATH.
    pub(crate) git_tools: std::sync::RwLock<Option<crate::source_control::git_state::GitTools>>,
    pub(crate) git_state: crate::source_control::git_state::GitStateCell,
    pub(crate) source_control_worker: crate::source_control::SourceControlWorker,
    pub upstream_gate: Arc<tokio::sync::Mutex<()>>,
    pub harness_install_gate: Arc<tokio::sync::Mutex<()>>,
    pub interaction: crate::interaction::InteractionState,
    pub relay_connected: std::sync::atomic::AtomicBool,
    pub started_at: String,
    pub started_instant: std::time::Instant,
    pub config: RuntimeConfig,
    pub host_capabilities: crate::host_mode::HostCapabilities,
    pub db: Database,
    pub bus: EventBus,
    runtimes: HashMap<Provider, SharedRuntime>,
    pub(crate) live: Mutex<HashMap<String, LiveTurn>>,
    pub harness_gates: std::sync::Mutex<HashMap<String, Arc<tokio::sync::RwLock<()>>>>,
    pub supervisor_update_status: std::sync::Mutex<Option<Value>>,
    pub update_lock: Arc<Mutex<()>>,
    pub(crate) update_draining: std::sync::atomic::AtomicBool,
    update_recovering: std::sync::Mutex<HashSet<String>>,
    pub maintenance_gate: Arc<tokio::sync::RwLock<()>>,
    pub management_jobs: std::sync::Mutex<HashMap<String, Value>>,
    /// The owner's VS Code Remote Tunnel (`vscode_tunnel`).
    pub vscode_tunnel: crate::vscode_tunnel::Manager,
    pub(crate) storage: storage::StorageState,
    steer_locks: Mutex<HashMap<String, std::sync::Weak<Mutex<()>>>>,
    pub(crate) local_session_homes: LocalSessionHomes,
    usage_history: crate::usage_history::UsageHistoryCache,
    pub(crate) pricing_cache: crate::pricing::PricingCache,
    generation: generation::GenerationCache,
    /// Per-request context records of each thread (`context_steps`).
    pub context_steps: crate::context_steps::ContextSteps,
    claude_history: claude_history::HistoryCache,
    claude_reply_phases: claude_reply_phases::ReplyPhaseCache,
    pub(crate) native_subagents:
        Arc<std::sync::Mutex<crate::native_subagents::NativeSubagentsCache>>,
    pub subscription_usage: crate::subscription::SubscriptionUsage,
    pub device_monitor: crate::device_metrics::DeviceMonitor,
    pub(crate) harness: harness_release::HarnessState,
    /// When each workspace was last marked opened (`workspace_opens`).
    pub(crate) workspace_opens: workspace_opens::WorkspaceOpens,
    /// Deleted threads whose history remains (`thread_delete`).
    pub(crate) thread_deletions: thread_delete::ThreadDeletions,
    /// The optional local-mode passcode, cached from `kv`.
    pub local_access: std::sync::RwLock<Option<crate::local_access::LocalAccess>>,
    /// Quick ask answers being written (`quick_ask`).
    pub(crate) quick_asks: quick_ask::QuickAskRuns,
}

// A previous skill is stale after its instructions change, even when a
// provider resumes the exact same session after an upgrade.
fn harness_context_marker(session_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let revision = Sha256::digest(pockymoe_protocol::THREAD_INTERACTION_SKILL.as_bytes());
    format!("{revision:x}:{session_id}")
}

fn harness_context_key(thread_id: &str) -> String {
    format!("harness-context:{thread_id}")
}

impl Supervisor {
    pub fn set_thread_host(&self, host: Arc<dyn crate::host_hooks::ThreadHost>) -> Result<()> {
        self.thread_host
            .set(host)
            .map_err(|_| anyhow!("thread host already installed"))
    }

    /// Share a host's registration across listeners for the same Supervisor.
    /// A different host must never take over an existing registration.
    pub fn get_or_init_thread_host<T: crate::host_hooks::ThreadHost + Default>(
        &self,
    ) -> Result<&T> {
        let host = self.thread_host.get_or_init(|| Arc::new(T::default()));
        (host.as_ref() as &dyn std::any::Any)
            .downcast_ref()
            .ok_or_else(|| anyhow!("a different thread host is already installed"))
    }

    async fn host_thread_created(
        &self,
        thread: &ThreadDto,
        origin: crate::host_hooks::ThreadOrigin,
    ) -> Result<()> {
        if let Some(host) = self.thread_host.get() {
            if let Err(error) = host.created(thread, &origin).await {
                self.release_thread_harness(&thread.id, true, None)
                    .await
                    .ok();
                self.clear_thread_cli_identity(&thread.id);
                self.revoke_cli_thread_token(&thread.id);
                self.resume_integration_thread(&thread.id);
                if let Some(path) = &thread.worktree_path {
                    if let Ok(ws) = self.get_workspace(&thread.workspace_id) {
                        let _ = crate::interaction::remove_worktree(
                            Path::new(&ws.abs_path),
                            Path::new(path),
                        );
                    }
                }
                self.delete_thread_record(&thread.id)?;
                return Err(error);
            }
        }
        Ok(())
    }

    pub async fn prepare_thread_prompt(&self, id: &str) -> Result<()> {
        if let Some(host) = self.thread_host.get() {
            let thread = self.get_thread(id)?;
            if thread.closed_at.is_some() {
                host.before_prompt(&thread).await?;
            }
        }
        Ok(())
    }

    pub async fn invalidate_models(&self, id: &str) {
        for runtime in self.runtimes.values() {
            runtime.invalidate_models(id).await;
        }
    }
    pub fn harness_gate(&self, id: &str) -> Arc<tokio::sync::RwLock<()>> {
        self.harness_gates
            .lock()
            .unwrap()
            .entry(id.into())
            .or_default()
            .clone()
    }
    pub async fn harness_has_live_turn(&self, id: &str) -> Result<bool> {
        let live = self.live.lock().await;
        for thread_id in live.keys() {
            let thread = self.get_thread(thread_id)?;
            if Self::thread_harness_id(&thread) == id {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn thread_harness_id(thread: &ThreadDto) -> &str {
        match (thread.agent_id.as_deref(), thread.provider) {
            (Some(agent), _) => agent,
            (None, Provider::Acp) => "codex",
            (None, provider) => provider.as_str(),
        }
    }
    /// The harness's "Sign-in required: …" message from its last ACP check.
    pub fn harness_sign_in_error(&self, id: &str) -> Option<String> {
        self.runtimes
            .values()
            .find_map(|runtime| runtime.sign_in_error(id))
    }
    pub async fn restart_harness(&self, id: &str) -> Result<usize> {
        let mut count = 0;
        for runtime in self.runtimes.values() {
            count += runtime.restart(id).await?;
        }
        Ok(count)
    }

    pub fn new(config: RuntimeConfig, db: Database, runtimes: Vec<SharedRuntime>) -> Self {
        let map = runtimes
            .into_iter()
            .map(|runtime| (runtime.provider(), runtime))
            .collect();
        let local_access = crate::local_access::load(&db).unwrap_or_else(|error| {
            tracing::warn!(%error, "ignoring an unreadable local passcode");
            None
        });
        let antigravity_auth = Arc::new(crate::antigravity_auth::AntigravityAuthState::new(&db));
        let context_inspection = Arc::new(crate::context_inspection::InspectionState::new(
            &db,
            &config.database_url,
        ));
        crate::acp::rpc::discard_context_traces(&context_inspection.root);
        if let Err(error) =
            crate::upstreams::removal::recover(&crate::upstreams::directory(&config.database_url))
        {
            tracing::warn!(%error, "could not finish an interrupted connection deletion");
        }
        let supervisor = Self {
            environments: Arc::new(crate::environment::EnvironmentManager::new(
                &config.database_url,
            )),
            context_inspection,
            antigravity_auth: antigravity_auth.clone(),
            context_steps: crate::context_steps::ContextSteps::new(&config.database_url),
            local_access: std::sync::RwLock::new(local_access),
            quick_asks: Default::default(),
            thread_host: Default::default(),
            profile_authority: Default::default(),
            automation_gate: Default::default(),
            automation_sweep: Default::default(),
            plugins: Default::default(),
            external_runs: Default::default(),
            upstream_homes: Default::default(),
            git_tools: Default::default(),
            git_state: Default::default(),
            source_control_worker: Default::default(),
            upstream_gate: Default::default(),
            harness_install_gate: Default::default(),
            started_at: now_rfc3339(),
            started_instant: std::time::Instant::now(),
            interaction: Default::default(),
            relay_connected: Default::default(),
            host_capabilities: config.host_mode.capabilities(),
            config,
            db,
            bus: EventBus::new(),
            runtimes: map,
            live: Mutex::new(HashMap::new()),
            harness_gates: Default::default(),
            management_jobs: Default::default(),
            vscode_tunnel: Default::default(),
            storage: Default::default(),
            maintenance_gate: Default::default(),
            update_lock: Default::default(),
            supervisor_update_status: Default::default(),
            update_draining: Default::default(),
            update_recovering: Default::default(),
            steer_locks: Mutex::new(HashMap::new()),
            local_session_homes: LocalSessionHomes::from_env(),
            usage_history: Default::default(),
            pricing_cache: Default::default(),
            generation: Default::default(),
            claude_history: Default::default(),
            claude_reply_phases: Default::default(),
            native_subagents: Default::default(),
            subscription_usage: Default::default(),
            device_monitor: Default::default(),
            harness: Default::default(),
            workspace_opens: Default::default(),
            thread_deletions: Default::default(),
        };
        for runtime in supervisor.runtimes.values() {
            runtime.configure_context_inspection(supervisor.context_inspection.clone());
            runtime.configure_antigravity_auth(antigravity_auth.clone());
        }
        supervisor
            .subscription_usage
            .configure_antigravity_auth(antigravity_auth);
        if let Err(error) = supervisor.reconcile_stale_turns(None, false) {
            tracing::warn!(%error, "failed to reconcile stale turns at startup");
        }
        if let Err(error) = supervisor.recover_automation_commands() {
            tracing::warn!(%error, "automation command recovery failed");
        }
        crate::acp::mcp_servers::configure(&supervisor.config.database_url);
        supervisor.load_external_plugins();
        supervisor
    }

    /// Explicit configuration roots for isolated embedders/tests; defaults to
    /// the native harness home resolver without changing process environment.
    pub fn with_upstream_homes(
        mut self,
        homes: std::collections::BTreeMap<String, PathBuf>,
    ) -> Self {
        self.upstream_homes = homes;
        self
    }
    pub fn upstream_home(&self, harness: &str) -> PathBuf {
        self.upstream_homes
            .get(harness)
            .cloned()
            .unwrap_or_else(|| crate::upstreams::home(harness))
    }

    pub fn with_local_session_homes(mut self, homes: LocalSessionHomes) -> Self {
        self.local_session_homes = homes;
        self
    }

    pub fn spawn_live_item_persister(self: &Arc<Self>) {
        // Replace the hook on repeated registration, and avoid keeping the
        // supervisor alive through its own event bus.
        let supervisor = Arc::downgrade(self);
        // Git probes are best effort and can be slow on a filesystem. Keep
        // them off the synchronous persistence/stream-delivery path, with one
        // bounded worker rather than an unbounded task per tool event.
        let (locations, mut pending_locations) =
            tokio::sync::mpsc::channel::<(String, String, Vec<Value>)>(256);
        let observer = supervisor.clone();
        tokio::spawn(async move {
            while let Some((thread, tool, locations)) = pending_locations.recv().await {
                let Some(supervisor) = observer.upgrade() else {
                    break;
                };
                let _ = tokio::task::spawn_blocking(move || {
                    supervisor.observe_worktree_locations(&thread, &tool, &locations);
                })
                .await;
            }
        });
        let archive = supervisor.clone();
        self.bus
            .set_history_archive(Arc::new(move |thread, turn, items| {
                let supervisor = archive
                    .upgrade()
                    .ok_or_else(|| anyhow!("supervisor closed"))?;
                let now = now_rfc3339();
                for batch in items.chunks(32) {
                    let stored = batch
                        .iter()
                        .map(|item| StoredItem::encode(serde_json::to_string(item)?))
                        .collect::<Result<Vec<_>>>()?;
                    supervisor.db.with(|conn| {
                        let tx = conn.unchecked_transaction()?;
                        for (item, encoded) in batch.iter().zip(&stored) {
                            HistoryWrite::Final.save_encoded(
                                &tx,
                                thread,
                                turn,
                                &item.id,
                                encoded,
                                (item.created_at.as_deref().unwrap_or(&now), &now),
                            )?;
                        }
                        tx.commit()?;
                        Ok(())
                    })?;
                }
                Ok(())
            }));
        self.bus.set_persister(Arc::new(move |event| {
            let Some(supervisor) = supervisor.upgrade() else {
                return Ok(());
            };
            match event.event_type.as_str() {
                "thread.turn.completed" => {
                    let Some(turn_id) = event.payload["turnId"].as_str() else {
                        return Ok(());
                    };
                    let status = event.payload["status"].as_str().unwrap_or("recovering");
                    supervisor.persist_turn_result(
                        &event.thread_id,
                        turn_id,
                        status,
                        event.payload["error"].as_str(),
                        &[],
                        &event.timestamp,
                    )
                }
                "thread.request.created" => supervisor
                    .db
                    .with(|conn| crate::relay_notifications::record_request(conn, event)),
                "thread.request.resolved" => {
                    if let Some(id) = event.payload["requestId"].as_str() {
                        supervisor.acknowledge_relay_notification(id)?;
                    }
                    Ok(())
                }
                "runtime.usage.updated" => {
                    let saved = supervisor.persist_usage_event(event);
                    // The per-request list is for the record. Viewers get the
                    // turn's totals in `thread.turn.token.updated`; sending
                    // them hundreds of kilobytes on every report helped no one.
                    if let Some(usage) = event
                        .payload
                        .get_mut("usage")
                        .and_then(Value::as_object_mut)
                    {
                        usage.remove("requests");
                    }
                    saved
                }
                // The harness's own allowance report updates the shared account
                // cache; viewers only learn that it changed (owner-only route).
                "runtime.subscription.updated" => {
                    if let (Some(provider), Some(usage)) = (
                        event.payload["provider"].as_str().map(str::to_owned),
                        event
                            .payload
                            .as_object_mut()
                            .and_then(|p| p.remove("usage")),
                    ) {
                        supervisor.subscription_usage.observe(&provider, &usage);
                    }
                    Ok(())
                }
                "thread.context.delivered" => match event.payload["providerSessionId"].as_str() {
                    Some(session) => supervisor.db.set_kv(
                        &harness_context_key(&event.thread_id),
                        &harness_context_marker(session),
                    ),
                    None => Ok(()),
                },
                // The harness itself left plan mode (an approved plan review);
                // the next turn must not switch it back on.
                "thread.collaboration.updated" => supervisor.db.with(|conn| {
                    if let Some(mode @ ("default" | "plan")) =
                        event.payload["collaborationMode"].as_str()
                    {
                        conn.execute(
                            "UPDATE threads SET collaboration_mode=?1 WHERE id=?2",
                            params![mode, event.thread_id],
                        )?;
                    }
                    Ok(())
                }),
                "thread.harness.ready" => supervisor.db.with(|conn| {
                    if let (Some(turn), Some(instance)) = (
                        event.payload["turnId"].as_str(),
                        event.payload["instanceId"].as_str(),
                    ) {
                        conn.execute(
                            "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
                            params![format!("turn-process:{turn}"), instance],
                        )?;
                    }
                    Ok(())
                }),
                "thread.context.updated" => supervisor.db.with(|conn| {
                    if let Some(context) = event.payload.get("contextUsage").filter(|v| {
                        matches!(
                            v["availability"].as_str(),
                            Some("available" | "unavailable")
                        )
                    }) {
                        // A snapshot this event carries describes a model request;
                        // one merely kept from before (below) does not.
                        if let Some(details) = context.get("details") {
                            let _ = supervisor.context_steps.observe_snapshot(
                                &event.thread_id,
                                details,
                                &event.timestamp,
                            );
                        }
                        let mut context = context.clone();
                        if context["availability"] == "available"
                            && context.get("details").is_none()
                        {
                            let previous: Option<String> = conn
                                .query_row(
                                    "SELECT context_usage_json FROM threads WHERE id=?1",
                                    [&event.thread_id],
                                    |r| r.get(0),
                                )
                                .optional()?
                                .flatten();
                            if let Some(mut details) = previous
                                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                                .and_then(|v| v.get("details").cloned())
                            {
                                if details["usedTokens"] != context["tokensInContextWindow"] {
                                    details["stale"] = json!(true);
                                }
                                context["details"] = details;
                            }
                        }
                        event.payload["contextUsage"] = context.clone();
                        conn.execute(
                            "UPDATE threads SET context_usage_json=?1 WHERE id=?2",
                            params![context.to_string(), event.thread_id],
                        )?;
                    }
                    Ok(())
                }),
                "thread.output.delta" => supervisor.append_history_delta(event),
                "thread.item.started" | "thread.item.completed" => {
                    let Some(turn_id) = event.payload.get("turnId").and_then(Value::as_str) else {
                        return Ok(());
                    };
                    let Some(item) = event.payload.get("item").cloned() else {
                        return Ok(());
                    };
                    let mut item = serde_json::from_value::<ThreadHistoryItemDto>(item)?;
                    if event.event_type == "thread.item.completed" && item.kind == "agentMessage" {
                        item.status.get_or_insert_with(|| "completed".into());
                    }
                    supervisor.upsert_history_item(&event.thread_id, turn_id, &item)?;
                    if event.event_type == "thread.item.completed" {
                        if item.kind == "contextCompaction"
                            && item.status.as_deref() != Some("failed")
                        {
                            supervisor
                                .db
                                .set_kv(&harness_context_key(&event.thread_id), "")?;
                        }
                        // Link only confirmed creation-command output. This is
                        // best effort and never delays or fails harness output.
                        let detail = item.detail_text.as_deref().unwrap_or("");
                        let (command, output) = detail
                            .split_once("\n\nResult:\n")
                            .or_else(|| detail.split_once("\n\nOutput:\n"))
                            .unwrap_or((&item.text, detail));
                        let command = format!("{}\n{command}", item.text);
                        let _ = supervisor.source_auto_link(&event.thread_id, &command, output);
                    }
                    if let Some(evidence) =
                        item.extra.get("workingLocations").and_then(Value::as_array)
                    {
                        let _ = locations.try_send((
                            event.thread_id.clone(),
                            item.id.clone(),
                            evidence.iter().take(8).cloned().collect(),
                        ));
                    }
                    crate::history::defer_tool_details(&mut event.payload);
                    Ok(())
                }
                _ => Ok(()),
            }?;
            supervisor.observe_generation_event(event)
        }));
    }

    fn append_history_delta(
        &self,
        event: &mut pockymoe_protocol::ThreadEventEnvelope,
    ) -> Result<()> {
        let (Some(turn_id), Some(item_id), Some(delta)) = (
            event.payload.get("turnId").and_then(Value::as_str),
            event.payload.get("itemId").and_then(Value::as_str),
            event.payload.get("delta").and_then(Value::as_str),
        ) else {
            return Ok(());
        };
        if delta.is_empty() {
            return Ok(());
        }
        let text = self.db.with(|conn| {
            // Ignore late output once the runtime has saved its complete snapshot;
            // appending it would duplicate text in the final reply.
            let running = conn
                .query_row(
                    "SELECT status='inProgress' FROM thread_turns WHERE thread_id=?1 AND id=?2",
                    params![event.thread_id, turn_id],
                    |row| row.get::<_, bool>(0),
                )
                .optional()?
                .unwrap_or(false);
            if !running {
                return Ok(None);
            }
            let existing = conn
                .query_row(
                    "SELECT item_json, detail_zstd FROM thread_history_items
                     WHERE thread_id=?1 AND turn_id=?2 AND item_id=?3",
                    params![event.thread_id, turn_id, item_id],
                    StoredItem::read,
                )
                .optional()?;
            let mut item = if let Some(stored) = existing {
                serde_json::from_str::<ThreadHistoryItemDto>(&stored.restore()?)?
            } else {
                ThreadHistoryItemDto {
                    id: item_id.into(),
                    created_at: Some(
                        event
                            .payload
                            .get("createdAt")
                            .and_then(Value::as_str)
                            .unwrap_or(&event.timestamp)
                            .into(),
                    ),
                    kind: pockymoe_protocol::ThreadItemKind::AgentMessage,
                    text: String::new(),
                    preview_text: None,
                    detail_text: None,
                    status: Some("running".into()),
                    sequence: event.payload.get("sequence").and_then(Value::as_i64),
                    source_turn_id: Some(turn_id.into()),
                    artifact: None,
                    extra: Default::default(),
                }
            };
            if matches!(
                item.status.as_deref(),
                Some("completed" | "failed" | "interrupted")
            ) {
                return Ok(None);
            }
            item.text.push_str(delta);
            HistoryWrite::Replace.save(
                conn,
                &event.thread_id,
                turn_id,
                &item,
                item.created_at.as_deref().unwrap_or(&event.timestamp),
                &event.timestamp,
            )?;
            Ok(Some(item.text))
        })?;
        if let Some(text) = text {
            // A refresh can read a snapshot before the corresponding websocket
            // event arrives. Sending the saved prefix lets the client merge that
            // event idempotently instead of appending the same delta twice.
            event.payload["text"] = Value::String(text);
        }
        Ok(())
    }

    fn upsert_history_item(
        &self,
        thread_id: &str,
        turn_id: &str,
        item: &ThreadHistoryItemDto,
    ) -> Result<()> {
        let now = item.created_at.clone().unwrap_or_else(now_rfc3339);
        // The stream can carry multi-megabyte snapshots. Keep compression
        // outside the writer lock so unrelated turns can make progress.
        let stored = StoredItem::encode(serde_json::to_string(item)?)?;
        self.db.with(|conn| {
            // A delayed running snapshot can outlive cancellation or recovery
            // just like a delta. Only a final reply may correct a settled turn,
            // and neither may recreate history after a rewind.
            if item.kind == "agentMessage" {
                let terminal = matches!(
                    item.status.as_deref(),
                    Some("completed" | "failed" | "interrupted")
                );
                if !conn
                    .prepare_cached(
                        "SELECT 1 FROM thread_turns WHERE thread_id=?1 AND id=?2
                       AND (status='inProgress' OR ?3)",
                    )?
                    .exists(params![thread_id, turn_id, terminal])?
                {
                    return Ok(());
                }
            }
            HistoryWrite::Event.save_encoded(
                conn,
                thread_id,
                turn_id,
                &item.id,
                &stored,
                (&now, &now),
            )
        })
    }

    pub(crate) fn persist_usage_event(
        &self,
        event: &pockymoe_protocol::ThreadEventEnvelope,
    ) -> Result<()> {
        let Some(turn_id) = event.payload.get("turnId").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(raw) = event.payload.get("usage") else {
            return Ok(());
        };
        let Some(mut usage) = crate::usage::normalize_usage(raw) else {
            return Ok(());
        };
        if let Some(context) = crate::usage::context_usage(raw, &event.timestamp) {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadContextUpdated,
                thread_id: event.thread_id.clone(),
                timestamp: event.timestamp.clone(),
                payload: json!({"contextUsage":context}),
            });
        }
        let catalog = self.model_pricing();
        let payload = self.db.with(|conn| {
            let row = conn.query_row(
                "SELECT model, reasoning_effort, token_usage_json, pricing_model_key, pricing_tier_key FROM thread_turns WHERE thread_id=?1 AND id=?2",
                params![event.thread_id, turn_id],
                |row| Ok((row.get::<_, Option<String>>(0)?,row.get::<_, Option<String>>(1)?,row.get::<_, Option<String>>(2)?,row.get::<_, Option<String>>(3)?,row.get::<_, Option<String>>(4)?)),
            ).optional()?;
            let Some((model, effort, previous, pricing_model, tier)) = row else { return Ok(None); };
            let reported_model = raw
                .get("model")
                .and_then(Value::as_str)
                .filter(|model| !model.is_empty() && *model != "<synthetic>");
            let model = crate::usage::prefer_concrete_model(reported_model, model.as_deref());
            let effort = raw.get("reasoningEffort").and_then(Value::as_str).map(str::to_string).or(effort);
            let pricing_model =
                crate::usage::prefer_concrete_model(reported_model, pricing_model.as_deref());
            let tier = raw.get("pricingTierKey").and_then(Value::as_str).filter(|tier| matches!(*tier,"standard" | "fast")).map(str::to_string).or(tier);
            let previous = previous.and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
            if let Some(speed) = previous.as_ref().and_then(|v| v.get("generationSpeed")) {
                usage["generationSpeed"] = speed.clone();
            }
            // Local Codex rollouts provide the complete turn; do not replace them with
            // codex-acp's final-request-only PromptResponse.usage fallback.
            if previous.as_ref().and_then(|v| v.get("source")).and_then(Value::as_str) == Some("codexRollout")
                && raw.get("source").and_then(Value::as_str) != Some("codexRollout") { return Ok(None); }
            // Claude native assistant records give per-response snapshots during
            // tool work. A late ACP report must not replace that turn total with
            // only the final request's usage or mix accounting sources.
            if previous.as_ref().and_then(|v| v.get("source")).and_then(Value::as_str) == Some("claudeRollout")
                && raw.get("source").and_then(Value::as_str) != Some("claudeRollout") { return Ok(None); }
            if usage["cumulative"] == true {
                let baseline = usage.get("baselineTotal").and_then(crate::usage::Tokens::parse)
                    .or_else(|| previous.as_ref().and_then(|v| v.get("baselineTotal")).and_then(crate::usage::Tokens::parse))
                    .or_else(|| {
                        conn.query_row("SELECT token_usage_json FROM thread_turns WHERE thread_id=?1 AND id<>?2 AND token_usage_json IS NOT NULL ORDER BY ordinal DESC LIMIT 1",params![event.thread_id,turn_id],|row| row.get::<_,String>(0)).ok()
                            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                            .and_then(|v| v.get("cumulativeTotal").and_then(crate::usage::Tokens::parse))
                    }).unwrap_or_default();
                let total = crate::usage::Tokens::parse(&usage["total"]).unwrap_or_default();
                usage["cumulativeTotal"] = json!(total);
                usage["baselineTotal"] = json!(baseline);
                let turn_total = previous.as_ref().and_then(|previous| {
                    let previous_counter = crate::usage::Tokens::parse(&previous["cumulativeTotal"])?;
                    let previous_turn = crate::usage::Tokens::parse(&previous["total"])?;
                    Some(previous_turn.add(&total.cumulative_delta(&previous_counter, crate::usage::Tokens::parse(&usage["last"]).as_ref())))
                }).unwrap_or_else(|| total.cumulative_delta(&baseline, crate::usage::Tokens::parse(&usage["last"]).as_ref()));
                usage["total"] = json!(turn_total);
                if usage.get("parentOutputTokens").is_none() {
                    usage["parentOutputTokens"] = json!(turn_total.output_tokens);
                    usage["parentUncachedInputTokens"] = json!(turn_total
                        .input_tokens
                        .saturating_sub(turn_total.cached_input_tokens));
                }
            }
            if usage["modelContextWindow"].is_null() {
                usage["modelContextWindow"] = previous.as_ref().and_then(|v| v.get("modelContextWindow")).cloned().unwrap_or(Value::Null);
            }
            if let Some(source) = raw.get("source") { usage["source"] = source.clone(); }
            let pricing_model = pricing_model.as_deref().or(model.as_deref());
            let price = crate::usage::estimate_price_with_catalog(&usage, pricing_model, tier.as_deref(), &catalog, Some(&event.timestamp));
            // Accumulate request prices, so crossing the long-context threshold later
            // does not retrospectively change the rates of earlier requests.
            let price = if usage.get("requests").is_some_and(|v| v.is_array()) {
                // Complete native request snapshots already include parent and
                // child prices. Adding a total delta would bill them again.
                price
            } else if let (Some(previous), Some(mut current_price)) = (previous.as_ref(), price.clone()) {
                if let (Some(previous_total), Some(current_total), Some(previous_price)) = (
                    previous.get("total").and_then(crate::usage::Tokens::parse),
                    usage.get("total").and_then(crate::usage::Tokens::parse),
                    previous.get("priceEstimate").filter(|v| v.is_object() && (v["ratesSignature"] == current_price["ratesSignature"] || v.get("ratesSignature").is_none())),
                ) {
                    if current_total.total_tokens >= previous_total.total_tokens {
                        let mut delta_usage = usage.clone();
                        delta_usage["total"] = json!(current_total.subtract(&previous_total));
                        if let Some(delta_price) = crate::usage::estimate_price_with_catalog(&delta_usage, pricing_model, tier.as_deref(), &catalog, Some(&event.timestamp)) {
                            for field in ["inputUsd","cachedInputUsd","cacheWriteInputUsd","outputUsd","totalUsd"] {
                                current_price[field] = json!(previous_price[field].as_f64().unwrap_or(0.0) + delta_price[field].as_f64().unwrap_or(0.0));
                            }
                        }
                    }
                }
                Some(current_price)
            } else { price };
            if let Some(price) = &price { usage["priceEstimate"] = price.clone(); }
            let stored = serde_json::to_string(&usage)?;
            conn.execute("UPDATE thread_turns SET token_usage_json=?1,model=COALESCE(?4,model),reasoning_effort=COALESCE(?5,reasoning_effort),pricing_model_key=COALESCE(?6,pricing_model_key),pricing_tier_key=COALESCE(?7,pricing_tier_key) WHERE thread_id=?2 AND id=?3",params![stored,event.thread_id,turn_id,model,effort,pricing_model,tier])?;
            if sqlite_table_exists(conn,"thread_turn_metadata")? {
                conn.execute("UPDATE thread_turn_metadata SET token_usage_json=?1 WHERE thread_id=?2 AND turn_id=?3",params![stored,event.thread_id,turn_id])?;
            }
            self.generation.remember((event.thread_id.clone(), turn_id.to_string()), &usage, model.clone(), effort.clone());
            Ok(Some(json!({"turnId":turn_id,"model":model,"reasoningEffort":effort,"tokenUsage":crate::usage::public_usage(&usage),"priceEstimate":price})))
        })?;
        if let Some(payload) = payload {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadTurnTokenUpdated,
                thread_id: event.thread_id.clone(),
                timestamp: event.timestamp.clone(),
                payload,
            });
        }
        Ok(())
    }

    pub fn runtime(&self, provider: Provider) -> Result<&SharedRuntime> {
        self.runtimes
            .get(&provider)
            .ok_or_else(|| anyhow!("{} is not enabled", provider.as_str()))
    }

    fn reconcile_stale_turns(
        &self,
        only_thread_id: Option<&str>,
        include_disconnected: bool,
    ) -> Result<usize> {
        let now = now_rfc3339();
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let thread_ids = {
                let mut stmt = tx.prepare(
                    "SELECT t.id FROM threads t
                     WHERE (?1 IS NULL OR t.id=?1)
                       AND (?2=1 OR COALESCE(t.is_connected, 1)=1)
                       AND (
                         t.status IN ('running','recovering') OR EXISTS (
                           SELECT 1 FROM thread_turns tt
                           WHERE tt.thread_id=t.id AND tt.status IN ('inProgress','recovering')
                         )
                       )",
                )?;
                let ids = stmt
                    .query_map(
                        params![only_thread_id, include_disconnected as i64],
                        |row| row.get::<_, String>(0),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                ids
            };
            for thread_id in &thread_ids {
                // Journal only the turns transitioned by this reconciliation;
                // historical interrupted turns must never become new hook events.
                let transitioned = {
                    let mut query = tx.prepare("SELECT id FROM thread_turns WHERE thread_id=?1 AND status IN ('inProgress','recovering')")?;
                    let rows = query.query_map([thread_id], |row| row.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                    rows
                };
                let confirmed = if only_thread_id.is_some() {
                    true
                } else if let [turn] = transitioned.as_slice() {
                    let process: Option<String> = tx.query_row(
                        "SELECT value FROM kv WHERE key=?1", [format!("turn-guardian:{turn}")],
                        |row| row.get(0),
                    ).optional()?;
                    process.is_some_and(|id| self.environments.host_process_context(thread_id)
                        .confirmed_exit(&id).unwrap_or(false))
                } else {
                    false
                };
                let turn_status = if confirmed { "interrupted" } else { "recovering" };
                for turn in &transitioned {
                    if only_thread_id.is_none() {
                        queue_pause::lost(&tx, turn, &now)?;
                    }
                    if confirmed {
                        queue_pause::settle_lost(&tx, thread_id, turn, &now)?;
                    }
                }
                if confirmed {
                    for turn in &transitioned {
                        tx.execute("DELETE FROM kv WHERE key=?1", [format!("turn-guardian:{turn}")])?;
                        tx.execute("DELETE FROM thread_pending_steers WHERE thread_id=?1 AND turn_id=?2 AND delivery='steer'", params![thread_id,turn])?;
                        automation::turn_ended(&tx,thread_id,turn,"interrupted",&now)?;
                        if self.config.relay_server_url.is_some() {
                            crate::relay_notifications::record(&tx, thread_id, turn, "interrupted", &now)?;
                        } else {
                            crate::local_notifications::record(&tx, thread_id, turn, "interrupted", &now)?;
                        }
                    }
                }
                tx.execute(
                    "UPDATE thread_turns
                     SET status=?4, error=CASE WHEN ?4='interrupted' THEN NULL ELSE COALESCE(error, ?1) END,
                         completed_at=CASE WHEN ?4='interrupted' THEN COALESCE(completed_at, ?2) ELSE NULL END
                     WHERE thread_id=?3 AND status IN ('inProgress','recovering')",
                    params![RESTART_INTERRUPTED_ERROR, now, thread_id, turn_status],
                )?;
                tx.execute(
                    "UPDATE threads
                     SET status=?4, last_error=CASE WHEN ?4='interrupted' THEN NULL ELSE ?1 END, updated_at=?2,
                         last_turn_completed_at=CASE WHEN ?4='interrupted' THEN ?2 ELSE last_turn_completed_at END
                     WHERE id=?3",
                    params![RESTART_INTERRUPTED_ERROR, now, thread_id, turn_status],
                )?;
            }
            tx.commit()?;
            Ok(thread_ids.len())
        })
    }

    pub fn backends(&self) -> Vec<AgentBackendDto> {
        let mut list: Vec<_> = self.runtimes.values().map(|r| r.descriptor()).collect();
        list.sort_by_key(|b| match b.provider {
            Provider::Codex => 0,
            Provider::Claude => 1,
            Provider::Opencode => 2,
            Provider::Acp => 3,
        });
        list
    }

    pub fn default_provider(&self) -> Provider {
        self.backends()
            .into_iter()
            .find(|b| b.enabled && b.capabilities.sessions.resume && b.capabilities.turns.start)
            .map(|b| b.provider)
            .unwrap_or(Provider::Codex)
    }

    pub fn workspace_settings(&self) -> WorkspaceSettingsDto {
        let stored = self
            .db
            .get_kv("workspace_settings")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<WorkspaceSettingsDto>(&raw).ok());
        let workspace_root = self.config.workspace_root.to_string_lossy().into_owned();
        WorkspaceSettingsDto {
            workspace_root: workspace_root.clone(),
            dev_home: stored
                .as_ref()
                .map(|settings| settings.dev_home.clone())
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(workspace_root),
            default_backend: stored
                .as_ref()
                .map(|settings| settings.default_backend)
                .unwrap_or_else(|| self.default_provider()),
        }
    }

    pub fn update_workspace_settings(
        &self,
        input: UpdateWorkspaceSettingsInput,
    ) -> Result<WorkspaceSettingsDto> {
        let mut current = self.workspace_settings();
        if let Some(dev_home) = input.dev_home.filter(|value| !value.trim().is_empty()) {
            let path = PathBuf::from(dev_home.trim());
            if !path.is_dir() {
                bail!("dev home must be an existing directory");
            }
            current.dev_home = path.canonicalize()?.to_string_lossy().into();
        }
        if let Some(backend) = input.default_backend {
            current.default_backend = backend;
        }
        current.workspace_root = self.config.workspace_root.to_string_lossy().into();
        self.db
            .set_kv("workspace_settings", &serde_json::to_string(&current)?)?;
        Ok(current)
    }

    pub fn plugin_enabled(&self, plugin_id: &str, default_enabled: bool) -> bool {
        self.db
            .get_kv(&format!("plugin:{plugin_id}:enabled"))
            .ok()
            .flatten()
            .and_then(|value| value.parse::<bool>().ok())
            .unwrap_or(default_enabled)
    }

    pub fn plugin_default_enabled(&self, plugin_id: &str) -> bool {
        self.db
            .get_kv(&format!("plugin:{plugin_id}:defaultEnabled"))
            .ok()
            .flatten()
            .and_then(|value| value.parse::<bool>().ok())
            .unwrap_or(true)
    }

    /// Whether conversations that follow the device have the plugin on. Ones
    /// that the change turns off lose their waiting plugin actions.
    pub fn set_plugin_default_enabled(&self, plugin_id: &str, enabled: bool) -> Result<()> {
        self.get_plugin(plugin_id)?;
        let available = self.plugins.availability(self);
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![format!("plugin:{plugin_id}:defaultEnabled"), enabled.to_string()])?;
            let now = now_rfc3339();
            if !enabled {
                let threads = {
                    let mut q = tx.prepare("SELECT DISTINCT thread_id FROM automations WHERE json_extract(definition_json,'$.action.pluginId')=?1")?;
                    let rows = q.query_map([plugin_id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                    rows
                };
                for thread in threads {
                    let on = self.plugins.thread_settings(&tx, &thread, plugin_id, available.get(plugin_id).copied().unwrap_or(false))?.effective.enabled;
                    if !on {
                        Self::cancel_pending_plugin_actions(&tx, Some(&thread), plugin_id, &now)?;
                    }
                }
            }
            self.plugins.sync_plugin_automations(&tx, plugin_id, &now, &available)?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn set_plugin_enabled(&self, plugin_id: &str, enabled: bool) -> Result<()> {
        let plugin = self.get_plugin(plugin_id)?;
        ensure!(
            !enabled || plugin.available != Some(false),
            "plugin is unavailable"
        );
        let available = self.plugins.availability(self);
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![format!("plugin:{plugin_id}:enabled"), enabled.to_string()])?;
            if !enabled {
                Self::cancel_pending_plugin_actions(&tx, None, plugin_id, &now_rfc3339())?;
            }
            self.plugins.sync_plugin_automations(&tx, plugin_id, &now_rfc3339(), &available)?;
            tx.commit()?;
            Ok(())
        })?;
        // An installed plugin's schedules start at the next tick.
        self.external_runs.forget(plugin_id);
        Ok(())
    }

    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceDto>> {
        let isolated = self.agent_isolation()?.workspaces;
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, host_id, label, abs_path, is_favorite, created_at, last_opened_at FROM workspaces ORDER BY created_at DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                let created_at: String = row.get(5)?;
                Ok(WorkspaceDto {
                    id: row.get(0)?,
                    host_id: row.get(1)?,
                    label: row.get(2)?,
                    abs_path: row.get(3)?,
                    is_favorite: row.get::<_, i64>(4)? != 0,
                    last_opened_at: workspace_opens::recorded_open(&created_at, row.get(6)?),
                    created_at,
                    agent_isolated: false,
                })
            })?;
            Ok(rows
                .filter_map(|r| r.ok())
                .map(|mut workspace| {
                    workspace.agent_isolated = isolated.contains(&workspace.id);
                    workspace
                })
                .collect())
        })
    }

    pub fn get_workspace(&self, id: &str) -> Result<WorkspaceDto> {
        self.list_workspaces()?
            .into_iter()
            .find(|w| w.id == id)
            .ok_or_else(|| anyhow!("workspace not found"))
    }

    pub fn create_workspace(&self, input: CreateWorkspaceInput) -> Result<WorkspaceDto> {
        std::fs::create_dir_all(&self.config.workspace_root)?;
        let settings = self.workspace_settings();
        let dev_home = PathBuf::from(&settings.dev_home);
        std::fs::create_dir_all(&dev_home)?;
        let abs_path = if let Some(git) = input.git_url.filter(|s| !s.is_empty()) {
            let dest = dev_home.join(infer_git_repo_name(&git));
            if dest.exists() {
                bail!("The Git clone target directory already exists.");
            }
            let mut command = std::process::Command::new("git");
            command.args(["clone", "--depth", "1", &git, &dest.to_string_lossy()]);
            crate::child_process::hide_std(&mut command);
            let status = command.status()?;
            if !status.success() {
                bail!("git clone failed");
            }
            dest
        } else {
            let requested = input
                .abs_path
                .ok_or_else(|| anyhow!("absPath is required"))?;
            let requested = requested.trim();
            if requested.is_empty() {
                bail!("absPath is required");
            }
            let target = if is_workspace_name(requested) {
                dev_home.join(requested)
            } else {
                PathBuf::from(requested)
            };
            if !target.exists() {
                let parent = target.parent().filter(|path| !path.as_os_str().is_empty());
                if let Some(parent) = parent {
                    if !parent.exists() {
                        bail!("The parent directory for the workspace path does not exist.");
                    }
                }
                std::fs::create_dir_all(&target)?;
            }
            if !target.is_dir() {
                bail!("workspace path is not a directory");
            }
            target
        };
        let abs_path = abs_path.canonicalize()?;
        let already = self
            .list_workspaces()?
            .into_iter()
            .any(|workspace| PathBuf::from(&workspace.abs_path) == abs_path);
        if already {
            bail!("This workspace has already been added.");
        }
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let label = input
            .label
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                abs_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "workspace".into())
            });
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO workspaces(id, host_id, label, abs_path, is_favorite, created_at, last_opened_at)
                 VALUES (?1,?2,?3,?4,0,?5,NULL)",
                params![id, self.db.host_id, label, abs_path.to_string_lossy().to_string(), now],
            )?;
            Ok(())
        })?;
        self.get_workspace(&id)
    }

    pub fn update_workspace(&self, id: &str, label: &str) -> Result<WorkspaceDto> {
        self.db.with(|conn| {
            let n = conn.execute(
                "UPDATE workspaces SET label=?1 WHERE id=?2",
                params![label, id],
            )?;
            if n == 0 {
                bail!("workspace not found");
            }
            Ok(())
        })?;
        self.get_workspace(id)
    }

    pub fn set_favorite(&self, id: &str, favorite: bool) -> Result<WorkspaceDto> {
        self.db.with(|conn| {
            conn.execute(
                "UPDATE workspaces SET is_favorite=?1 WHERE id=?2",
                params![favorite as i64, id],
            )?;
            Ok(())
        })?;
        self.get_workspace(id)
    }

    pub fn workspace_tree(&self, id: &str, rel: &str) -> Result<Vec<ThreadWorkspaceTreeNodeDto>> {
        let ws = self.get_workspace(id)?;
        files::list_tree(Path::new(&ws.abs_path), rel)
    }

    pub fn workspace_preview(&self, id: &str, rel: &str) -> Result<ThreadWorkspaceFilePreviewDto> {
        let ws = self.get_workspace(id)?;
        files::preview_file(Path::new(&ws.abs_path), rel, 64 * 1024)
    }

    pub fn workspace_read_bytes(&self, id: &str, rel: &str) -> Result<(PathBuf, Vec<u8>)> {
        let workspace = self.get_workspace(id)?;
        let (path, bytes) = files::read_bytes(Path::new(&workspace.abs_path), rel)?;
        if !path.is_file() {
            bail!("Workspace download path must point to a file.");
        }
        Ok((path, bytes))
    }

    pub fn workspace_download(&self, id: &str, rel: &str) -> Result<files::WorkspaceDownload> {
        let workspace = self.get_workspace(id)?;
        files::prepare_download(Path::new(&workspace.abs_path), rel)
    }

    pub fn workspace_write(&self, id: &str, rel: &str, content: &str) -> Result<()> {
        let ws = self.get_workspace(id)?;
        files::write_file(Path::new(&ws.abs_path), rel, content)
    }

    pub fn workspace_create_file(&self, id: &str, rel: &str) -> Result<()> {
        let _gate = crate::file_documents::mutation_guard();
        let workspace = self.get_workspace(id)?;
        files::create_empty_file(Path::new(&workspace.abs_path), rel)
    }

    pub fn workspace_write_bytes(
        &self,
        id: &str,
        rel: &str,
        content: &[u8],
    ) -> Result<(String, u64)> {
        let _gate = crate::file_documents::mutation_guard();
        let workspace = self.get_workspace(id)?;
        let root = PathBuf::from(&workspace.abs_path).canonicalize()?;
        let path = files::assert_within(&root, Path::new(rel))?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, content)?;
        let relative = path
            .strip_prefix(&root)?
            .to_string_lossy()
            .replace('\\', "/");
        Ok((relative, u64::try_from(content.len()).unwrap_or(u64::MAX)))
    }

    /// Turn counts, running time (all time, inside `[since, now]` and per hour of
    /// it) and the latest prompt for every thread with turns. A turn without a
    /// completion time counts up to `now` only while it is in progress and its
    /// thread runs, so a turn left open by a crash or an import adds nothing.
    pub async fn thread_activity(
        &self,
        since: &str,
        now: &str,
        hours: usize,
    ) -> Result<Vec<ThreadActivityDto>> {
        const HOUR: f64 = 3_600_000.0;
        const TOKENS: [&str; 6] = [
            "totalTokens",
            "inputTokens",
            "cachedInputTokens",
            "cacheWriteInputTokens",
            "outputTokens",
            "reasoningOutputTokens",
        ];
        const USD: [&str; 5] = [
            "totalUsd",
            "inputUsd",
            "cachedInputUsd",
            "cacheWriteInputUsd",
            "outputUsd",
        ];
        struct Sum {
            entry: ThreadActivityDto,
            hourly: Vec<f64>,
            total: f64,
            active: f64,
            tokens: [u64; 6],
            usd: [f64; 5],
            priced: bool,
            usage_sum: crate::usage_accounting::UsageSum,
            by_origin: BTreeMap<String, u64>,
        }
        // Keep the expensive history scan off the HTTP worker and the writer.
        // The full reader is bounded and leaves a reader free for short summaries.
        let catalog = self.model_pricing();
        let (since, now) = (since.to_owned(), now.to_owned());
        self.db.read_snapshot(HistoryRead::Full, move |conn| {
            // Turn bounds in milliseconds after `since`; an unknown bound is NULL.
            let mut stmt = conn.prepare(
                "SELECT tt.thread_id,
                        (julianday(tt.started_at) - julianday(?1)) * 86400000,
                        (julianday(MIN(COALESCE(tt.completed_at,
                              CASE WHEN tt.status='inProgress'
                                   AND t.status='running' THEN ?2 END), ?2))
                         - julianday(?1)) * 86400000,
                        tt.token_usage_json, tt.pricing_model_key, tt.model,
                        tt.pricing_tier_key, tt.started_at, tt.origin
                 FROM thread_turns tt JOIN threads t ON t.id = tt.thread_id
                 WHERE tt.history_copy_of IS NULL
                 ORDER BY tt.thread_id",
            )?;
            let mut rows = stmt.query(params![since, now])?;
            let span = hours as f64 * HOUR;
            let mut sums: Vec<Sum> = Vec::new();
            while let Some(row) = rows.next()? {
                let thread_id: String = row.get(0)?;
                if sums
                    .last()
                    .is_none_or(|sum| sum.entry.thread_id != thread_id)
                {
                    sums.push(Sum {
                        entry: ThreadActivityDto {
                            thread_id,
                            by_origin: None,
                            usage_coverage: None,
                            turns: 0,
                            active_ms: 0,
                            total_ms: 0,
                            hourly_ms: Vec::new(),
                            last_prompt: None,
                            token_usage: None,
                            price_estimate: None,
                            price_partial: false,
                        },
                        hourly: vec![0.0; hours],
                        total: 0.0,
                        active: 0.0,
                        tokens: [0; 6],
                        usd: [0.0; 5],
                        priced: false,
                        usage_sum: crate::usage_accounting::UsageSum::empty(),
                        by_origin: BTreeMap::new(),
                    });
                }
                let sum = sums.last_mut().expect("pushed above");
                sum.entry.turns += 1;
                let usage=row.get::<_,Option<String>>(3)?.and_then(|raw|serde_json::from_str::<Value>(&raw).ok());
                let pricing_model=row.get::<_,Option<String>>(4)?;
                let raw_model=row.get::<_,Option<String>>(5)?;
                let model=crate::usage::prefer_concrete_model(pricing_model.as_deref(),raw_model.as_deref());
                let tier=row.get::<_,Option<String>>(6)?;
                let at=row.get::<_,Option<String>>(7)?;
                let origin:String=row.get(8)?;
                *sum.by_origin.entry(origin).or_default()+=1;
                let parts=crate::usage_accounting::components(usage.as_ref(),model.as_deref(),tier.as_deref(),&catalog,at.as_deref());
                sum.usage_sum.add_turn(&parts);
                for part in &parts {
                    if let Some(t)=&part.tokens {
                        for (slot,n) in sum.tokens.iter_mut().zip([t.total_tokens,t.input_tokens,t.cached_input_tokens,t.cache_write_input_tokens,t.output_tokens,t.reasoning_output_tokens]) { *slot=slot.saturating_add(n); }
                    }
                }
                let price=usage.as_ref().and_then(|usage|crate::usage::estimate_price_with_catalog(usage,model.as_deref(),tier.as_deref(),&catalog,at.as_deref()));
                if let Some(price)=price {
                    sum.priced=true;
                    for (slot,key) in sum.usd.iter_mut().zip(USD) { *slot+=price[key].as_f64().unwrap_or(0.0); }
                }
                sum.entry.price_partial=sum.usage_sum.unpriced_tokens>0 || sum.usage_sum.partial_usage_turns>0;
                let (Some(start), Some(end)) =
                    (row.get::<_, Option<f64>>(1)?, row.get::<_, Option<f64>>(2)?)
                else {
                    continue;
                };
                if end <= start {
                    continue;
                }
                sum.total += end - start;
                let (from, to) = (start.max(0.0), end.min(span));
                if to <= from {
                    continue;
                }
                sum.active += to - from;
                let mut at = from;
                while at < to {
                    let hour = ((at / HOUR) as usize).min(hours - 1);
                    let next = ((hour + 1) as f64 * HOUR).min(to);
                    sum.hourly[hour] += next - at;
                    at = next.max(at + 1.0);
                }
            }
            // Seek from each thread's newest ordinal. A window over display_prompt
            // would sort and copy the entire prompt history for a 240-character preview.
            let mut prompts = conn.prepare_cached(
                "SELECT display_prompt FROM thread_turns
                 WHERE thread_id=?1 AND display_prompt IS NOT NULL AND TRIM(display_prompt) != ''
                 ORDER BY ordinal DESC, rowid DESC LIMIT 1",
            )?;
            for sum in &mut sums {
                sum.entry.last_prompt = prompts.query_row([&sum.entry.thread_id], |row| {
                    let text = row.get_ref(0)?.as_str().map_err(|err| rusqlite::Error::FromSqlConversionFailure(
                        0, rusqlite::types::Type::Text, Box::new(err)
                    ))?;
                    Ok(text.split_whitespace().enumerate()
                        .flat_map(|(index, word)| (index > 0).then_some(' ').into_iter().chain(word.chars()))
                        .take(240)
                        .collect())
                }).optional()?;
            }
            Ok(sums
                .into_iter()
                .map(|sum| {
                    let mut entry = sum.entry;
                    entry.by_origin=Some(json!(sum.by_origin));
                    entry.usage_coverage=Some(json!({"source":"persisted","partialUsageTurns":sum.usage_sum.partial_usage_turns,"usageTurns":sum.usage_sum.usage_turns,"missingUsageTurns":sum.usage_sum.turns-sum.usage_sum.usage_turns,"knownRequests":sum.usage_sum.known_requests,"requests":sum.usage_sum.requests,"unpricedTokens":sum.usage_sum.unpriced_tokens}));
                    entry.total_ms = sum.total.round() as u64;
                    entry.active_ms = sum.active.round() as u64;
                    if sum.active > 0.0 {
                        entry.hourly_ms =
                            sum.hourly.into_iter().map(|ms| ms.round() as u64).collect();
                    }
                    if sum.tokens[0] > 0 {
                        entry.token_usage = Some(Value::Object(
                            TOKENS
                                .iter()
                                .zip(sum.tokens)
                                .map(|(key, value)| (key.to_string(), json!(value)))
                                .collect(),
                        ));
                    }
                    if sum.priced {
                        let mut price =
                            serde_json::Map::from_iter([("currency".to_string(), json!("USD"))]);
                        price.extend(
                            USD.iter()
                                .zip(sum.usd)
                                .map(|(key, value)| (key.to_string(), json!(value))),
                        );
                        entry.price_estimate = Some(Value::Object(price));
                    }
                    entry
                })
                .collect())
        }).await
    }

    /// `include_agent_threads` false returns only lineage roots - the threads a person
    /// started - so an agent fan-out cannot flood a workspace listing. Internal callers
    /// pass true because they resolve threads by id/session and must see every row.
    pub fn list_threads(
        &self,
        workspace_id: Option<&str>,
        include_agent_threads: bool,
    ) -> Result<Vec<ThreadDto>> {
        let mut rows = self.list_threads_unfiltered(
            workspace_id,
            include_agent_threads || self.thread_host.get().is_some(),
        )?;
        if let Some(host) = self.thread_host.get() {
            rows.retain(|t| host.visible(&t.id));
            let mut counts = HashMap::<String, i64>::new();
            for thread in &rows {
                if let Some(root) = &thread.root_thread_id {
                    *counts.entry(root.clone()).or_default() += 1;
                }
            }
            for thread in &mut rows {
                thread.descendant_count = counts.get(&thread.id).copied();
            }
            if !include_agent_threads {
                rows.retain(|t| t.parent_thread_id.is_none());
            }
        }
        Ok(rows)
    }

    /// Host reconciliation and rollback need retained rows, including tombstones.
    pub fn list_threads_unfiltered(
        &self,
        workspace_id: Option<&str>,
        include_agent_threads: bool,
    ) -> Result<Vec<ThreadDto>> {
        let mut rows = self.db.with(|conn| {
            let mut sql = String::from(THREAD_LIST);
            if workspace_id.is_some() {
                sql.push_str(" WHERE t.workspace_id=?1");
            }
            if !include_agent_threads {
                sql.push_str(if workspace_id.is_some() {
                    " AND"
                } else {
                    " WHERE"
                });
                sql.push_str(" t.parent_thread_id IS NULL");
            }
            sql.push_str(" ORDER BY t.updated_at DESC");
            let mut stmt = conn.prepare(&sql)?;
            let map_row = |row: &rusqlite::Row| -> rusqlite::Result<ThreadDto> {
                let mut thread = thread_from_row(row);
                thread.active_turn_id = row.get(36)?;
                if thread.active_turn_id.is_some() {
                    thread.status = "running".into();
                } else if let Some(status) = row.get::<_, Option<String>>(37)? {
                    thread.status = status.into();
                }
                Ok(thread)
            };
            let rows = stmt
                .query_map(rusqlite::params_from_iter(workspace_id), map_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        for thread in &mut rows {
            self.apply_loaded_flag(thread);
        }
        Ok(rows)
    }

    pub fn get_thread(&self, id: &str) -> Result<ThreadDto> {
        // One row, not the whole table, in one statement: this is called on
        // nearly every request and by every periodic observer. A thread host
        // decides visibility and counts descendants over its own listing, so
        // that case keeps the list.
        let (mut thread, active, usage) = if self.thread_host.get().is_some() {
            let thread = self
                .list_threads(None, true)?
                .into_iter()
                .find(|t| t.id == id)
                .ok_or_else(|| anyhow!("thread not found"))?;
            (thread, self.active_turn_id(id)?, None)
        } else {
            let (mut thread, active, usage, usage_read) = self
                .db
                .with(|conn| {
                    Ok(conn
                        .query_row(THREAD_ONE, params![id], |row| {
                            Ok((
                                thread_from_row(row),
                                row.get::<_, Option<String>>(36)?,
                                row.get::<_, Option<String>>(37)?,
                                row.get::<_, bool>(38)?,
                            ))
                        })
                        .optional()?)
                })?
                .ok_or_else(|| anyhow!("thread not found"))?;
            self.apply_loaded_flag(&mut thread);
            (thread, active, usage_read.then_some(usage))
        };
        // Imported turn counts usually win over a saved snapshot. A reading
        // taken *after* the last completed turn (e.g. /compact) is newer.
        let prefer_import = thread.source == "local_codex_import"
            && !thread
                .context_usage
                .as_ref()
                .and_then(|usage| usage["updatedAt"].as_str())
                .is_some_and(|time| {
                    thread
                        .last_turn_completed_at
                        .as_deref()
                        .is_none_or(|end| time > end)
                });
        if thread.context_usage.is_none() || prefer_import {
            // Read with the row, unless the stored snapshot exists but does not parse.
            let raw = match usage {
                Some(raw) => raw,
                None => self.db.with(|conn| {
                    Ok(conn.query_row(
                        "SELECT token_usage_json FROM thread_turns WHERE thread_id=?1 AND token_usage_json IS NOT NULL ORDER BY ordinal DESC LIMIT 1",
                        params![id], |row| row.get(0)).optional()?)
                })?,
            };
            let historical_context = raw
                .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                .and_then(|usage| crate::usage::context_usage(&usage, &thread.updated_at));
            thread.context_usage = historical_context.or(thread.context_usage);
        }
        thread.active_turn_id = active;
        if thread.active_turn_id.is_some() {
            thread.status = pockymoe_protocol::ThreadStatus::Running;
        }
        Ok(thread)
    }

    fn active_turn_id(&self, thread_id: &str) -> Result<Option<String>> {
        self.db.with(|conn| {
            let id: Option<String> = conn
                .query_row(
                    "SELECT id FROM thread_turns WHERE thread_id=?1 AND status='inProgress' ORDER BY ordinal DESC LIMIT 1",
                    params![thread_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(id)
        })
    }

    pub async fn create_thread(&self, input: CreateThreadInput) -> Result<ThreadDto> {
        self.create_thread_with(input, crate::interaction::AgentOptions::default())
            .await
    }

    pub async fn create_thread_with(
        &self,
        input: CreateThreadInput,
        options: crate::interaction::AgentOptions,
    ) -> Result<ThreadDto> {
        // A host integration registers a detached thread through its creator too.
        let origin = input
            .parent_thread_id
            .as_ref()
            .or(options.detached_from.as_ref())
            .map(|id| crate::host_hooks::ThreadOrigin::Delegate {
                caller_thread_id: id.clone(),
            })
            .unwrap_or(crate::host_hooks::ThreadOrigin::Local);
        self.create_thread_with_origin(input, options, origin).await
    }

    pub async fn create_thread_with_origin(
        &self,
        input: CreateThreadInput,
        options: crate::interaction::AgentOptions,
        origin: crate::host_hooks::ThreadOrigin,
    ) -> Result<ThreadDto> {
        self.create_thread_inner(input, options, None, origin, None)
            .await
    }

    /// A thread a person starts, pinned to `profile` (their user ID when their
    /// grant gives them their own profile; None for the owner's). The caller
    /// resolves it from the request's verified identity, never from the body
    /// (docs/device-profiles.md).
    pub async fn create_thread_for_profile(
        &self,
        input: CreateThreadInput,
        profile: Option<String>,
    ) -> Result<ThreadDto> {
        self.create_thread_inner(
            input,
            crate::interaction::AgentOptions::default(),
            None,
            crate::host_hooks::ThreadOrigin::Local,
            profile,
        )
        .await
    }

    pub async fn create_thread_with_cli_identity(
        &self,
        input: CreateThreadInput,
        env: Vec<(String, String)>,
    ) -> Result<ThreadDto> {
        ensure!(
            self.thread_host.get().is_some() || input.parent_thread_id.is_none(),
            "identity requires a top-level thread"
        );
        self.create_thread_inner(
            input,
            crate::interaction::AgentOptions::default(),
            Some(env),
            crate::host_hooks::ThreadOrigin::Local,
            None,
        )
        .await
    }

    pub async fn create_attached_thread(
        &self,
        input: CreateThreadInput,
        env: Vec<(String, String)>,
        external_id: String,
    ) -> Result<ThreadDto> {
        self.create_thread_inner(
            input,
            crate::interaction::AgentOptions::default(),
            Some(env),
            crate::host_hooks::ThreadOrigin::Attached { external_id },
            None,
        )
        .await
    }

    async fn create_thread_inner(
        &self,
        input: CreateThreadInput,
        options: crate::interaction::AgentOptions,
        identity: Option<Vec<(String, String)>>,
        origin: crate::host_hooks::ThreadOrigin,
        profile: Option<String>,
    ) -> Result<ThreadDto> {
        let (approval_mode, sandbox_mode) = match input.approval_mode.as_str() {
            "yolo" => ("yolo", "danger-full-access"),
            "guarded" => ("guarded", "workspace-write"),
            crate::auto_review::MODE => (crate::auto_review::MODE, "workspace-write"),
            _ => bail!("approvalMode must be yolo, guarded or auto"),
        };
        let workspace = self.get_workspace(&input.workspace_id)?;
        // Refuse over-cap or misnamed delegates before a harness session or a
        // worktree exists, so a refusal leaves nothing behind.
        let mut lineage = self.resolve_lineage(input.parent_thread_id.as_deref())?;
        // Created for a verified parent on another device: its lineage is there,
        // and the slot and name come from the grant that lineage gave.
        let delegation = crate::interaction::remote::current_delegation()
            .filter(|_| lineage.parent.is_none() && options.detached_from.is_none());
        let admitted = match &delegation {
            Some(delegation) => {
                lineage.depth = delegation.lineage.ancestors.len() as i64;
                Some(delegation.admit(options.name.as_deref())?)
            }
            None => None,
        };
        if let Some(creator) = &options.detached_from {
            ensure!(
                lineage.parent.is_none(),
                "a detached thread has no parent thread"
            );
            self.ensure_detach_allowed(creator)?;
        }
        if let Some(name) = options.name.as_ref().filter(|_| admitted.is_none()) {
            self.ensure_agent_name_free(lineage.root.as_deref(), name)?;
        }
        // A thread runs with its creator's profile: an agent's subthread,
        // delegate or detached thread with the creating thread's, a person's
        // with the one their request resolved (docs/device-profiles.md).
        // The creator's generation too: a thread pinned before its profile was
        // deleted and created again stays with the old, read-only one.
        let (profile, profile_generation) = match input
            .parent_thread_id
            .as_deref()
            .or(options.detached_from.as_deref())
        {
            Some(creator) => {
                let creator = self.get_thread(creator)?;
                (creator.profile_user_id, creator.profile_generation)
            }
            None => {
                let generation = match &profile {
                    Some(user) => self.profile_record(user)?.map(|saved| saved.generation),
                    None => None,
                };
                (profile, generation)
            }
        };
        let provider = input.provider.unwrap_or_else(|| self.default_provider());
        // `acp:codex` picks Codex's ACP adapter; plain `codex` (and no agent,
        // which means Codex) runs natively. The choice is pinned on the thread.
        let (agent_id, harness_protocol) = match input.agent_id.as_deref() {
            Some(key) => {
                let (agent, protocol) = pockymoe_protocol::split_agent_key(key.trim());
                (Some(agent.to_string()), protocol)
            }
            None if provider == Provider::Acp => (Some("codex".to_string()), Some("native")),
            None => (
                None,
                matches!(provider, Provider::Codex | Provider::Claude).then_some("native"),
            ),
        };
        // A person's profile runs only through ACP adapters, whose launch
        // environment it controls: Codex and Claude take their ACP adapter
        // instead of the native runtime (docs/device-profiles.md).
        let (agent_id, harness_protocol) = match (&profile, harness_protocol) {
            (Some(_), Some("native")) => (
                agent_id.or_else(|| Some(provider.as_str().to_string())),
                Some("acp"),
            ),
            (_, protocol) => (agent_id, protocol),
        };
        let runtime_agent = agent_id
            .as_deref()
            .map(|agent| pockymoe_protocol::agent_key(agent, harness_protocol));
        if input.model.starts_with("pmthread-") {
            ensure!(
                profile.is_none() && harness_protocol == Some("native"),
                "Thread sources require a native owner session"
            );
            thread_sources::resolve(
                &crate::upstreams::directory(&self.config.database_url),
                agent_id.as_deref().unwrap_or(provider.as_str()),
                &input.model,
            )?;
        }
        let input = CreateThreadInput { agent_id, ..input };
        let _maintenance = self
            .maintenance_gate
            .try_read()
            .map_err(|_| anyhow!("conflict: Supervisor update in progress"))?;
        let gate = self.harness_gate(input.agent_id.as_deref().unwrap_or(
            if provider == Provider::Acp {
                "codex"
            } else {
                provider.as_str()
            },
        ));
        let _guard = gate
            .try_read()
            .map_err(|_| anyhow!("conflict: Harness maintenance in progress"))?;
        let runtime = self.runtime(provider)?;
        // Before a session, worktree or environment exists, so a refusal
        // leaves nothing behind.
        self.ensure_profile_launch(
            profile.as_deref(),
            Some(profile_generation.unwrap_or(0)),
            provider,
            runtime_agent.as_deref(),
        )?;
        self.mark_profile_used(profile.as_deref());
        let id = match &options.thread_id {
            Some(id) => {
                let id = Uuid::parse_str(id)?.to_string();
                ensure!(
                    self.get_thread(&id).is_err(),
                    "conflict: thread {id} already exists"
                );
                id
            }
            None => Uuid::new_v4().to_string(),
        };
        let _pending_profile = self.stage_thread_profile(&id, profile.as_deref());
        let worktree = match &options.worktree {
            Some(branch) => {
                let slug = options
                    .worktree_name
                    .clone()
                    .or_else(|| options.name.clone())
                    .unwrap_or_else(|| id[..8].to_string());
                Some(crate::interaction::create_worktree_from(
                    Path::new(&workspace.abs_path),
                    &slug,
                    branch.as_deref(),
                    options.worktree_base.as_deref(),
                )?)
            }
            None => None,
        };
        let cwd = worktree
            .as_ref()
            .map(|w| w.path.to_string_lossy().into_owned())
            .unwrap_or_else(|| workspace.abs_path.clone());
        if let Some(env) = identity {
            self.stage_thread_cli_identity(&id, env);
        }
        let started = match self
            .with_load(&id, HarnessLoadReason::Create, async {
                let started = runtime
                    .start_session(StartSessionInput {
                        cwd,
                        agent_id: runtime_agent.clone(),
                        model: input.model.clone(),
                        reasoning_effort: input.reasoning_effort.clone(),
                        approval_mode: approval_mode.into(),
                        sandbox_mode: Some(sandbox_mode.into()),
                    })
                    .await?;
                if let Some(mode) = &options.run_mode {
                    let session = &started.provider_session_id;
                    if let Err(error) = runtime
                        .harness_action(session, json!({"kind":"selectRunMode","id":mode}))
                        .await
                    {
                        let _ = runtime
                            .release_loaded(session, crate::actor::ReleaseScope::Session, None)
                            .await;
                        bail!("Could not select run mode {mode}: {error:#}");
                    }
                }
                Ok::<_, anyhow::Error>(started)
            })
            .await
        {
            Ok(started) => started,
            Err(error) => {
                self.clear_thread_cli_identity(&id);
                if let Some(w) = &worktree {
                    let _ = crate::interaction::remove_worktree(
                        Path::new(&workspace.abs_path),
                        &w.path,
                    );
                }
                return Err(error);
            }
        };
        let now = now_rfc3339();
        let title = input
            .title
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "New thread".into());
        let saved = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO threads(id, workspace_id, provider, agent_id, provider_session_id, source, title, model,
                    reasoning_effort, collaboration_mode, approval_mode, sandbox_mode, status, created_at, updated_at,
                    parent_thread_id, root_thread_id, lineage_depth, agent_name, agent_role, worktree_path, harness_protocol,
                    created_by_thread_id, profile_user_id, profile_generation)
                 VALUES (?1,?2,?3,?4,?5,'supervisor',?6,?7,?8,'default',?9,?10,'idle',?11,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
                params![
                    id,
                    input.workspace_id,
                    provider.as_str(),
                    input.agent_id,
                    (!started.provider_session_id.is_empty()).then_some(started.provider_session_id.clone()),
                    title,
                    started.model.clone().unwrap_or(input.model.clone()),
                    started.reasoning_effort.clone(),
                    approval_mode,
                    sandbox_mode,
                    now,
                    lineage.parent,
                    lineage.root,
                    lineage.depth,
                    options.name,
                    options.role.as_ref().map(|r| &r.name),
                    worktree.as_ref().map(|w| w.path.to_string_lossy().into_owned()),
                    harness_protocol,
                    options.detached_from,
                    profile,
                    profile.as_ref().and(profile_generation),
                ],
            )?;
            if let Some(role) = &options.role {
                crate::interaction::stage_role(&tx, &id, role)?;
            }
            if let Some(template) = &options.template {
                crate::interaction::template_prompt::stage(&tx, &id, template)?;
            }
            if let Some(delegation) = &delegation {
                crate::interaction::remote::record_lineage(
                    &tx,
                    &id,
                    delegation,
                    options.name.as_deref(),
                )?;
            }
            crate::interaction::remote::record_made(&tx, &id)?;
            tx.commit()?;
            Ok(())
        });
        if let Err(error) = saved {
            self.clear_thread_cli_identity(&id);
            let _ = runtime
                .release_loaded(
                    &started.provider_session_id,
                    crate::actor::ReleaseScope::Session,
                    None,
                )
                .await;
            return Err(error);
        }
        if let Some(worktree) = &worktree {
            if let Err(error) = self.register_created_worktree(&id, &worktree.path) {
                tracing::warn!(%error, "could not index created worktree");
            }
        }
        if let Some(admitted) = admitted {
            admitted.keep();
        }
        // Without a reviewer the thread starts by asking first, and says so.
        self.settle_auto_approval(&id).await?;
        let thread = self.get_thread(&id)?;
        self.host_thread_created(&thread, origin).await?;
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: id.clone(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"thread_created"}),
        });
        for parent in [
            thread.parent_thread_id.as_ref(),
            thread.root_thread_id.as_ref(),
        ]
        .into_iter()
        .flatten()
        .collect::<HashSet<_>>()
        {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: parent.clone(),
                timestamp: now_rfc3339(),
                payload: json!({"reason":"children_changed"}),
            });
        }
        Ok(thread)
    }

    /// Where a thread's harness runs: its own worktree when it has one.
    pub fn session_cwd(&self, thread: &ThreadDto) -> Option<String> {
        thread.worktree_path.clone().or_else(|| {
            self.get_workspace(&thread.workspace_id)
                .ok()
                .map(|ws| ws.abs_path)
        })
    }

    pub async fn list_import_candidates(
        &self,
        provider: Option<Provider>,
        agent_id: Option<&str>,
    ) -> Result<Vec<ImportThreadCandidateDto>> {
        let provider = provider.unwrap_or_else(|| self.default_provider());
        if provider == Provider::Acp
            && agent_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .is_none()
        {
            return Ok(Vec::new());
        }
        let agent = agent_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| crate::import_id::default_agent_for_provider(provider))
            .to_string();
        let homes = self.local_session_homes.clone();
        let local_agent = agent.clone();
        let mut sessions =
            tokio::task::spawn_blocking(move || list_local_sessions(&homes, &local_agent)).await?;
        if let Ok(runtime) = self.runtime(provider) {
            match runtime.list_import_sessions(Some(&agent)).await {
                Ok(listed) => sessions.extend(listed),
                Err(err) => tracing::warn!(error = %err, "import candidate listing failed"),
            }
        }
        let existing = self.list_threads(None, true).unwrap_or_default();
        let mut out = Vec::new();
        for session in sessions {
            if session.session_id.trim().is_empty() || !Path::new(&session.cwd).is_absolute() {
                continue;
            }
            if existing
                .iter()
                .any(|thread| import_sync::matches(thread, &agent, &session.session_id))
            {
                continue;
            }
            if out.iter().any(|candidate: &ImportThreadCandidateDto| {
                session_ids_match(&candidate.session_id, &session.session_id)
            }) {
                continue;
            }
            out.push(ImportThreadCandidateDto {
                provider,
                agent_id: Some(session.agent_id.clone()),
                session_id: crate::import_id::raw_session_id(&session.session_id).to_string(),
                cwd: session.cwd,
                title: session.title,
                preview: session.preview,
                created_at: session.created_at,
                updated_at: session.updated_at,
                history_status: "unknown".into(),
            });
        }
        out.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });
        Ok(out)
    }

    pub async fn import_thread(&self, input: ImportThreadInput) -> Result<ThreadDetailDto> {
        let parsed = parse_session_ref(&input.session_id);
        if parsed.raw_id.is_empty() {
            bail!("Session id is required.");
        }
        let selected_provider = input.provider.unwrap_or_else(|| self.default_provider());
        let enabled: Vec<Provider> = self.runtimes.keys().copied().collect();
        let (requested_agent, requested_protocol) = input
            .agent_id
            .as_deref()
            .map(pockymoe_protocol::split_agent_key)
            .map_or((None, None), |(agent, protocol)| (Some(agent), protocol));
        let (provider, agent_id) = bind_import_target(
            selected_provider,
            requested_agent,
            parsed.agent_id.as_deref(),
            &enabled,
        );
        if let Some(existing) = self
            .list_threads(None, true)?
            .into_iter()
            .find(|thread| import_sync::matches(thread, &agent_id, &parsed.raw_id))
        {
            {
                let _harness = self.hold_harness(&existing.id).await;
                self.refresh_import(&existing).await?;
                if existing.source == "local_provider_import"
                    && existing.profile_user_id.is_none()
                    && existing.active_turn_id.is_none()
                    && !matches!(agent_id.as_str(), "claude" | "grok" | "codex")
                {
                    let runtime = self.runtime(existing.provider)?;
                    if !runtime
                        .session_loaded(existing.provider_session_id.as_deref().unwrap_or_default())
                    {
                        if let Some(session) = runtime
                            .resolve_import_session(Some(&agent_id), &parsed.raw_id)
                            .await?
                        {
                            self.persist_imported_turns(&existing.id, &session)?;
                        }
                    }
                }
            }
            return self
                .get_thread_detail_page(&existing.id, Some(3), None, true)
                .await;
        }

        let mut session = self.local_import(&agent_id, &parsed.raw_id).await?;
        if session.is_none() {
            if let Ok(runtime) = self.runtime(provider) {
                session = runtime
                    .resolve_import_session(Some(&agent_id), &parsed.raw_id)
                    .await?;
            }
        }
        let Some(session) = session else {
            bail!("Session not found on this machine.");
        };
        if !Path::new(&session.cwd).is_absolute() {
            bail!("Imported session path must be absolute.");
        }

        let workspace = self.ensure_workspace_at(&session.cwd)?;
        let source = if agent_id == "codex" {
            "local_codex_import"
        } else {
            "local_provider_import"
        };
        let scoped = scoped_session_id(&agent_id, &parsed.raw_id);
        let now = now_rfc3339();
        let thread_id = Uuid::new_v4().to_string();
        let title = truncate_title(&session.title);
        let summary = session.preview.clone();
        let model = session
            .model
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "default".into());
        let catalog = self.model_pricing();
        self.db.with(|conn| {
            let transaction = conn.unchecked_transaction()?;
            transaction.execute(
                "INSERT INTO threads(id, workspace_id, provider, agent_id, provider_session_id, source, title, model,
                    reasoning_effort, collaboration_mode, approval_mode, status, summary_text, created_at, updated_at, is_connected,
                    harness_protocol)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,NULL,'default','yolo','idle',?9,?10,?10,0,?11)",
                params![
                    thread_id,
                    workspace.id,
                    provider.as_str(),
                    agent_id,
                    scoped,
                    source,
                    title,
                    model,
                    summary,
                    now,
                    requested_protocol.filter(|_| pockymoe_protocol::NATIVE_AGENTS.contains(&agent_id.as_str()))
                ],
            )?;
            Self::write_import(&transaction,&thread_id,&session,&catalog,&HashSet::new())?;
            transaction.commit()?;
            Ok(())
        })?;
        self.host_thread_created(
            &self.get_thread(&thread_id)?,
            crate::host_hooks::ThreadOrigin::Local,
        )
        .await?;
        self.get_thread_detail_page(&thread_id, Some(3), None, true)
            .await
    }

    fn ensure_workspace_at(&self, abs_path: &str) -> Result<WorkspaceDto> {
        let path = PathBuf::from(abs_path);
        if !path.is_absolute() {
            bail!("Imported session path must be absolute.");
        }
        let resolved = if path.exists() {
            path.canonicalize()?
        } else {
            path
        };
        if let Some(existing) = self
            .list_workspaces()?
            .into_iter()
            .find(|workspace| PathBuf::from(&workspace.abs_path) == resolved)
        {
            return Ok(existing);
        }
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let label = resolved
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "workspace".into());
        let stored = resolved.to_string_lossy().into_owned();
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO workspaces(id, host_id, label, abs_path, is_favorite, created_at, last_opened_at)
                 VALUES (?1,?2,?3,?4,0,?5,NULL)",
                params![id, self.db.host_id, label, stored, now],
            )?;
            Ok(())
        })?;
        self.get_workspace(&id)
    }

    fn persist_imported_turns(&self, thread_id: &str, session: &ImportSessionMeta) -> Result<()> {
        if session.turns.is_empty() && session.history_branch.is_none() {
            return Ok(());
        }
        let catalog = self.model_pricing();
        self.db.with(|conn| {
            let transaction = conn.unchecked_transaction()?;
            if let Some(retained) = import_sync::prepare(&transaction, thread_id, session)? {
                Self::write_import(&transaction, thread_id, session, &catalog, &retained)?;
                transaction.execute(
                    "UPDATE threads SET updated_at=?2 WHERE id=?1",
                    params![thread_id, now_rfc3339()],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })
    }

    fn write_import(
        transaction: &Connection,
        thread_id: &str,
        session: &ImportSessionMeta,
        catalog: &Value,
        retained: &HashSet<usize>,
    ) -> Result<()> {
        let now = now_rfc3339();
        for (index, turn) in session.turns.iter().enumerate() {
            if retained.contains(&index) {
                continue;
            }
            let mut turn_id = if turn.id.trim().is_empty() {
                format!("imported-{thread_id}-{}", index + 1)
            } else {
                turn.id.clone()
            };
            let copied: bool = transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_turns WHERE id=?1 AND thread_id<>?2)",
                params![turn_id, thread_id],
                |row| row.get(0),
            )?;
            if copied {
                turn_id = format!("imported-{thread_id}-{turn_id}");
            }
            let display_prompt = turn
                .items
                .iter()
                .find(|item| item.kind == "userMessage")
                .map(|item| item.text.as_str());
            let mut usage_val = turn.token_usage.clone();
            let (resolved_model, pricing_model_key, pricing_tier_key) =
                crate::usage::resolve_persisted_turn_pricing(
                    usage_val.as_mut(),
                    turn.model.as_deref(),
                    None,
                    false,
                    None,
                    catalog,
                    turn.started_at.as_deref(),
                );
            let token_usage_json = usage_val.as_ref().map(serde_json::to_string).transpose()?;
            transaction.execute(
                "INSERT INTO thread_turns(
                       id, thread_id, status, error, model, reasoning_effort,
                       token_usage_json, pricing_model_key, pricing_tier_key,
                       display_prompt, started_at, ordinal, completed_at, history_copy_of
                     ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                params![
                    turn_id,
                    thread_id,
                    if turn.status.as_str().trim().is_empty() {
                        "completed".to_string()
                    } else {
                        turn.status.to_string()
                    },
                    turn.error.clone(),
                    resolved_model.as_deref().or(turn.model.as_deref()),
                    turn.reasoning_effort.clone(),
                    token_usage_json,
                    pricing_model_key,
                    pricing_tier_key,
                    display_prompt,
                    turn.started_at.clone(),
                    (index as i64) + 1,
                    turn.completed_at,
                    copied.then_some(&turn.id)
                ],
            )?;
            upsert_legacy_turn_metadata(
                transaction,
                thread_id,
                &turn_id,
                resolved_model.as_deref().or(turn.model.as_deref()),
                turn.reasoning_effort.as_deref(),
                display_prompt,
                turn.started_at.as_deref(),
                &now,
            )?;
            for item in &turn.items {
                let at = item.created_at.as_deref().unwrap_or(&now);
                let mut stored;
                let item = if copied {
                    stored = item.clone();
                    stored.source_turn_id = Some(turn_id.clone());
                    &stored
                } else {
                    item
                };
                HistoryWrite::Replace.save(transaction, thread_id, &turn_id, item, at, at)?;
            }
        }
        transaction.execute(
            "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
            params![
                format!("import:snapshot:{thread_id}"),
                import_sync::digest(session)?
            ],
        )?;
        Ok(())
    }

    pub fn ensure_prompt_allowed(&self, thread: &ThreadDto) -> Result<()> {
        self.ensure_thread_profile(thread)?;
        ensure!(
            !self.integration_thread_paused(&thread.id)
                || (self.thread_host.get().is_some() && thread.closed_at.is_some()),
            "conflict: integration binding is detached"
        );
        self.ensure_not_updating()?;
        if thread.source != "local_codex_import" && thread.source != "local_provider_import" {
            return Ok(());
        }
        let loaded = thread
            .provider_session_id
            .as_deref()
            .and_then(|session| {
                self.runtime(thread.provider)
                    .ok()
                    .map(|runtime| runtime.session_loaded(session))
            })
            .unwrap_or(false);
        if loaded {
            Ok(())
        } else {
            bail!("Resume / Connect this imported session before sending a new prompt.")
        }
    }

    fn apply_loaded_flag(&self, thread: &mut ThreadDto) {
        if thread.source != "local_codex_import" && thread.source != "local_provider_import" {
            return;
        }
        thread.is_loaded = thread
            .provider_session_id
            .as_deref()
            .and_then(|session| {
                self.runtime(thread.provider)
                    .ok()
                    .map(|runtime| runtime.session_loaded(session))
            })
            .unwrap_or(false);
    }

    fn stored_goal(&self, thread_id: &str) -> Result<Option<ThreadGoalDto>> {
        Ok(self
            .db
            .get_kv(&format!("thread_goal:{thread_id}"))?
            .and_then(|raw| serde_json::from_str(&raw).ok()))
    }

    fn save_goal(&self, thread_id: &str, goal: &ThreadGoalDto) -> Result<()> {
        let serialized = serde_json::to_string(goal)?;
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            upsert_legacy_thread_goal(&tx, thread_id, goal)?;
            tx.execute(
                "INSERT INTO kv(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![format!("thread_goal:{thread_id}"), serialized],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    fn delete_stored_goal(&self, thread_id: &str) -> Result<()> {
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            if sqlite_table_exists(&tx, "thread_goals")? {
                let now = now_rfc3339();
                tx.execute(
                    "UPDATE thread_goals
                     SET status='terminated', completed_at=?1, updated_at=?1
                     WHERE thread_id=?2
                       AND status IN ('active','paused','budgetLimited')",
                    params![now, thread_id],
                )?;
            }
            tx.execute(
                "DELETE FROM kv WHERE key=?1",
                params![format!("thread_goal:{thread_id}")],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    fn goal_snapshot(
        &self,
        thread_id: &str,
        runtime_goal: Option<GoalState>,
    ) -> Result<Option<ThreadGoalDto>> {
        let stored = self.stored_goal(thread_id)?;
        let Some(mut runtime_goal) = runtime_goal else {
            return Ok(stored);
        };
        runtime_goal.objective =
            thread_summary::without_recipient_guardrail(&runtime_goal.objective).to_string();
        let now = now_rfc3339();
        let mut goal = if let Some(existing) =
            stored.filter(|goal| goal.objective == runtime_goal.objective)
        {
            existing
        } else {
            ThreadGoalDto {
                thread_id: thread_id.into(),
                local_goal_id: Some(Uuid::new_v4().to_string()),
                objective: runtime_goal.objective.clone(),
                status: runtime_goal.status.clone(),
                token_budget: None,
                tokens_used: runtime_goal.tokens_used.into(),
                time_used_seconds: runtime_goal.time_used_seconds.into(),
                created_at: now.clone(),
                updated_at: now.clone(),
                completed_at: None,
            }
        };
        let changed = goal.status != runtime_goal.status
            || goal.tokens_used != u64::from(runtime_goal.tokens_used)
            || goal.time_used_seconds != u64::from(runtime_goal.time_used_seconds);
        goal.status = runtime_goal.status;
        goal.tokens_used = runtime_goal.tokens_used.into();
        goal.time_used_seconds = runtime_goal.time_used_seconds.into();
        if changed {
            goal.updated_at = now;
        }
        goal.completed_at = goal_status_is_terminal(&goal.status).then(|| goal.updated_at.clone());
        self.save_goal(thread_id, &goal)?;
        Ok(Some(goal))
    }

    fn updated_goal_snapshot(
        &self,
        thread_id: &str,
        mut runtime_goal: GoalState,
        requested_status: Option<&str>,
        token_budget: Option<Option<u64>>,
    ) -> Result<ThreadGoalDto> {
        runtime_goal.objective =
            thread_summary::without_recipient_guardrail(&runtime_goal.objective).to_string();
        let now = now_rfc3339();
        let stored = self.stored_goal(thread_id)?;
        let mut goal = if let Some(existing) =
            stored.filter(|goal| goal.objective == runtime_goal.objective)
        {
            existing
        } else {
            ThreadGoalDto {
                thread_id: thread_id.into(),
                local_goal_id: Some(Uuid::new_v4().to_string()),
                objective: runtime_goal.objective.clone(),
                status: "active".into(),
                token_budget: None,
                tokens_used: 0,
                time_used_seconds: 0,
                created_at: now.clone(),
                updated_at: now.clone(),
                completed_at: None,
            }
        };
        goal.objective = runtime_goal.objective;
        goal.status = requested_status.unwrap_or(&runtime_goal.status).into();
        if let Some(token_budget) = token_budget {
            goal.token_budget = token_budget;
        }
        goal.tokens_used = runtime_goal.tokens_used.into();
        goal.time_used_seconds = runtime_goal.time_used_seconds.into();
        goal.updated_at = now.clone();
        goal.completed_at = goal_status_is_terminal(&goal.status).then_some(now);
        self.save_goal(thread_id, &goal)?;
        Ok(goal)
    }

    /// Delivery checks must not read/serialize command history or scan usage logs.
    pub async fn thread_delivery(&self, id: &str) -> Result<Value> {
        let detail = self.thread_action_detail(id).await?;
        let accepted: Vec<String> = self.db.with(|conn| {
            let mut statement = conn.prepare("SELECT item_id FROM thread_history_items WHERE thread_id=?1 AND item_id LIKE 'steer:%'")?;
            let rows = statement.query_map(params![id], |row| row.get::<_, String>(0))?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        })?;
        let mut response = serde_json::to_value(detail)?;
        response["acceptedSteerIds"] = json!(accepted
            .into_iter()
            .map(|id| id.trim_start_matches("steer:").to_string())
            .collect::<Vec<_>>());
        Ok(response)
    }

    async fn thread_action_detail(&self, id: &str) -> Result<ThreadDetailDto> {
        let thread = self.get_thread(id)?;
        let workspace = self.get_workspace(&thread.workspace_id)?;
        let pending_requests = if let Ok(runtime) = self.runtime(thread.provider) {
            runtime.pending_requests(id).await
        } else {
            vec![]
        };
        let active_subagents = if let (Ok(runtime), Some(session_id)) = (
            self.runtime(thread.provider),
            thread.provider_session_id.as_deref(),
        ) {
            runtime.active_subagents(session_id).await
        } else {
            vec![]
        };
        Ok(ThreadDetailDto {
            live_plan: self.live_plan(&thread)?,
            harness_switches: self.load_harness_switches(id)?,
            thread,
            workspace_path_status: if Path::new(&workspace.abs_path).exists() {
                "present"
            } else {
                "missing"
            }
            .into(),
            workspace,
            // Empty is an incremental response: clients keep already loaded turns.
            turns: vec![],
            total_turn_count: None,
            pending_requests,
            pending_steers: self.load_steers(id)?,
            active_subagents,
            pending_wakes: self.pending_wakes(id)?,
            usage_limit: self.usage_limit(id)?,
            activity_notes: None,
            goal: self
                .stored_goal(id)?
                .and_then(|goal| serde_json::to_value(goal).ok()),
        })
    }

    pub async fn get_thread_detail(&self, id: &str, limit: Option<u32>) -> Result<ThreadDetailDto> {
        self.get_thread_detail_page(id, limit, None, false).await
    }

    pub async fn get_thread_detail_view(
        &self,
        id: &str,
        limit: Option<u32>,
        summary_only: bool,
    ) -> Result<ThreadDetailDto> {
        self.get_thread_detail_page(id, limit, None, summary_only)
            .await
    }

    pub async fn get_thread_detail_page(
        &self,
        id: &str,
        limit: Option<u32>,
        before_turn_id: Option<&str>,
        summary_only: bool,
    ) -> Result<ThreadDetailDto> {
        self.get_thread_detail_page_with(id, limit, before_turn_id, summary_only, false)
            .await
    }

    /// `narration` keeps every reply with text in summary turns, so a transcript
    /// can show the agent's progress between folded runs of work.
    pub async fn get_thread_detail_page_with(
        &self,
        id: &str,
        limit: Option<u32>,
        before_turn_id: Option<&str>,
        summary_only: bool,
        narration: bool,
    ) -> Result<ThreadDetailDto> {
        self.sync_claude_scheduled_history(id).await?;
        if !summary_only {
            self.observe_execution(id).await?;
        }
        let thread = self.get_thread(id)?;
        let workspace = self.get_workspace(&thread.workspace_id)?;
        let (mut turns, total) = if summary_only {
            self.load_turn_summaries(
                id,
                Some(limit.unwrap_or(3)),
                before_turn_id,
                thread.source == "local_codex_import",
                narration,
            )
            .await?
        } else {
            self.load_turns(id, limit, before_turn_id).await?
        };
        self.hydrate_missing_harness_usage(&thread, &mut turns)
            .await?;
        self.hydrate_legacy_claude_reply_phases(&thread, &mut turns)
            .await;
        if !summary_only && thread.source == "local_codex_import" {
            normalize_imported_turns(&mut turns);
        }
        let pending_steers = self.load_steers(id)?;
        let present = Path::new(&workspace.abs_path).exists();
        let runtime = self.runtime(thread.provider).ok().cloned();
        let pending_requests = if let Some(runtime) = &runtime {
            runtime.pending_requests(id).await
        } else {
            vec![]
        };
        let active_subagents = if let (Some(runtime), Some(session_id)) =
            (runtime.as_ref(), thread.provider_session_id.as_deref())
        {
            runtime.active_subagents(session_id).await
        } else {
            vec![]
        };
        let goal = if summary_only && thread.status != "running" {
            None
        } else {
            let runtime_goal = if let (Some(runtime), Some(session)) =
                (runtime.as_ref(), thread.provider_session_id.as_deref())
            {
                runtime.get_goal(session).await.ok().flatten()
            } else {
                None
            };
            self.goal_snapshot(id, runtime_goal)?
                .and_then(|goal| serde_json::to_value(goal).ok())
        };
        let thread = self.get_thread(id)?;
        Ok(ThreadDetailDto {
            live_plan: self.live_plan(&thread)?,
            harness_switches: self.load_harness_switches(id)?,
            thread,
            workspace,
            workspace_path_status: if present { "present" } else { "missing" }.into(),
            turns,
            total_turn_count: Some(total),
            pending_requests,
            pending_steers,
            active_subagents,
            pending_wakes: self.pending_wakes(id)?,
            usage_limit: self.usage_limit(id)?,
            activity_notes: Some(vec![]),
            goal,
        })
    }

    async fn hydrate_missing_harness_usage(
        &self,
        thread: &ThreadDto,
        turns: &mut [ThreadTurnDto],
    ) -> Result<()> {
        let grok = thread.agent_id.as_deref() == Some("grok");
        if (!grok
            && thread.provider != Provider::Codex
            && thread.agent_id.as_deref() != Some("codex"))
            || !turns
                .iter()
                .any(|turn| turn.status != "inProgress" && usage_needs_hydration(turn))
        {
            return Ok(());
        }
        let Some(session_id) = thread.provider_session_id.as_deref() else {
            return Ok(());
        };
        let history = if grok {
            self.usage_history
                .get_grok(&self.local_session_homes.grok_home, session_id)
                .await
        } else {
            self.usage_history
                .get(&self.local_session_homes.codex_home, session_id)
                .await
        };
        let Some(history) = history else {
            return Ok(());
        };
        let timestamp = |value: Option<&str>| {
            value
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| t.timestamp_millis())
        };
        let catalog = self.model_pricing();
        for turn in turns.iter_mut().filter(|turn| {
            turn.status != "inProgress"
                && usage_needs_hydration(turn)
                && turn.agent_id.as_deref().is_none_or(|agent| {
                    Some(agent) == thread.agent_id.as_deref() || agent == thread.provider.as_str()
                })
        }) {
            let source = history
                .iter()
                .find(|source| source.id == turn.id)
                .or_else(|| {
                    let start = timestamp(turn.started_at.as_deref())?;
                    let end = timestamp(turn.completed_at.as_deref())?;
                    let prompt = turn
                        .items
                        .iter()
                        .find(|item| item.kind == "userMessage")
                        .map(|item| item.text.trim());
                    let mut candidates = history.iter().filter(|source| {
                        timestamp(source.started_at.as_deref())
                            .is_some_and(|t| t >= start.saturating_sub(1000) && t <= end)
                            && prompt.is_some_and(|prompt| {
                                source.items.iter().any(|item| {
                                    item.kind == "userMessage"
                                        && usage_prompt_key(&item.text) == usage_prompt_key(prompt)
                                })
                            })
                    });
                    let source = candidates.next()?;
                    candidates.next().is_none().then_some(source)
                });
            let Some(source) = source.filter(|source| source.token_usage.is_some()) else {
                continue;
            };
            let mut usage = source.token_usage.clone().unwrap();
            let (existing_pricing_model, existing_tier): (Option<String>, Option<String>) = self
                .db
                .with(|conn| {
                    Ok(conn
                        .query_row(
                            "SELECT pricing_model_key, pricing_tier_key FROM thread_turns WHERE id=?1 AND thread_id=?2",
                            params![turn.id, thread.id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()?
                        .unwrap_or((None, None)))
                })?;
            let (resolved_model, pricing_model_key, pricing_tier_key) =
                crate::usage::resolve_persisted_turn_pricing(
                    Some(&mut usage),
                    source.model.as_deref().or(turn.model.as_deref()),
                    existing_pricing_model.as_deref(),
                    thread.fast_mode,
                    existing_tier.as_deref(),
                    &catalog,
                    turn.started_at.as_deref(),
                );
            turn.model = resolved_model.or(turn.model.take());
            turn.reasoning_effort = source
                .reasoning_effort
                .clone()
                .or(turn.reasoning_effort.take());
            turn.price_estimate = usage
                .get("priceEstimate")
                .cloned()
                .or_else(|| (!grok).then(|| source.price_estimate.clone()).flatten());
            turn.token_usage = crate::usage::public_usage(&usage);
            self.db.with(|conn| {
                conn.execute(
                    "UPDATE thread_turns SET token_usage_json=?1,model=COALESCE(?2,model),reasoning_effort=COALESCE(?3,reasoning_effort),pricing_model_key=COALESCE(?4,pricing_model_key),pricing_tier_key=COALESCE(pricing_tier_key,?5) WHERE id=?6 AND thread_id=?7 AND (token_usage_json IS NULL OR (json_extract(token_usage_json,'$.total.totalTokens')<json_extract(token_usage_json,'$.last.totalTokens')))",
                    params![
                        serde_json::to_string(&usage)?,
                        turn.model,
                        turn.reasoning_effort,
                        pricing_model_key,
                        pricing_tier_key,
                        turn.id,
                        thread.id
                    ],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }

    async fn load_turns(
        &self,
        thread_id: &str,
        limit: Option<u32>,
        before_turn_id: Option<&str>,
    ) -> Result<(Vec<ThreadTurnDto>, u32)> {
        let catalog = self.model_pricing();
        let thread_id = thread_id.to_owned();
        let before = before_turn_id.map(str::to_owned);
        self.db
            .read_snapshot(HistoryRead::Full, move |conn| {
                let (mut turns, total) = Self::read_turns_meta_page(
                    conn,
                    &catalog,
                    &thread_id,
                    limit,
                    before.as_deref(),
                )?;
                for turn in &mut turns {
                    turn.items = Self::read_items_for_turn(conn, &thread_id, &turn.id)?;
                }
                Ok((turns, total))
            })
            .await
    }

    fn read_items_for_turn(
        conn: &Connection,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<Vec<ThreadHistoryItemDto>> {
        let mut stmt = conn.prepare_cached(
            "SELECT item_json, detail_zstd FROM thread_history_items
                 WHERE thread_id=?1 AND turn_id=?2
                 ORDER BY created_at ASC, rowid ASC",
        )?;
        let mut items = Vec::new();
        for row in stmt.query_map(params![thread_id, turn_id], StoredItem::read)? {
            if let Some(item) = row?.item()? {
                items.push(item);
            }
        }
        peer_work::annotate(conn, thread_id, turn_id, &mut items, true)?;
        Ok(items)
    }

    fn read_turn_tail(
        conn: &Connection,
        thread: &str,
        turn: &mut ThreadTurnDto,
        limit: usize,
    ) -> Result<()> {
        let mut headers = conn.prepare_cached(
            "SELECT rowid, json_extract(item_json, '$.kind') = 'userMessage'
             FROM thread_history_items WHERE thread_id=?1 AND turn_id=?2
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let mut read = conn.prepare_cached(
            "SELECT item_json, detail_zstd FROM thread_history_items WHERE rowid=?1",
        )?;
        let mut rows = headers.query(params![thread, turn.id])?;
        let mut remaining = limit;
        let mut skipped = 0u32;
        while let Some(row) = rows.next()? {
            let prompt = row.get::<_, Option<bool>>(1)?.unwrap_or(false);
            if !prompt && remaining == 0 {
                skipped = skipped.saturating_add(1);
                continue;
            }
            let stored = read.query_row([row.get::<_, i64>(0)?], StoredItem::read)?;
            if let Some(item) = stored.item()? {
                if !prompt {
                    remaining -= 1;
                }
                turn.items.push(item);
            }
        }
        turn.items.reverse();
        turn.earlier_item_count = (skipped > 0).then_some(skipped);
        peer_work::annotate(conn, thread, &turn.id, &mut turn.items, true)
    }

    async fn load_turn_summaries(
        &self,
        thread_id: &str,
        limit: Option<u32>,
        before_turn_id: Option<&str>,
        normalize_imported: bool,
        narration: bool,
    ) -> Result<(Vec<ThreadTurnDto>, u32)> {
        let catalog = self.model_pricing();
        let thread_id = thread_id.to_owned();
        let before = before_turn_id.map(str::to_owned);
        self.db
            .read_snapshot(HistoryRead::Summary, move |conn| {
                let (turns, total_turn_count) = Self::read_turns_meta_page(
                    conn,
                    &catalog,
                    &thread_id,
                    limit,
                    before.as_deref(),
                )?;
                let mut page = Vec::with_capacity(turns.len());
                for mut turn in turns {
                    let running = matches!(turn.status.as_str(), "inProgress" | "recovering");
                    let limit = if normalize_imported {
                        None
                    } else if running {
                        Some(crate::history::RUNNING_TURN_SUMMARY_TAIL_ITEMS)
                    } else if turn.status == "interrupted" {
                        Some(crate::history::TURN_EVENT_TAIL)
                    } else {
                        None
                    };
                    let (items, mut rows) =
                        Self::load_turn_conversation(conn, &thread_id, &turn.id, limit)?;
                    let total_item_count = rows.len();
                    let conversation_item_count = items.len();
                    turn.items = items;
                    if normalize_imported {
                        normalize_imported_turns(std::slice::from_mut(&mut turn));
                    }
                    let removed_item_count =
                        conversation_item_count.saturating_sub(turn.items.len());
                    let bounded = running
                        || (turn.status == "interrupted"
                            && total_item_count > crate::history::TURN_EVENT_TAIL);
                    let mut summarized = if bounded {
                        crate::history::summarize_running_turn(
                            turn,
                            crate::history::RUNNING_TURN_SUMMARY_TAIL_ITEMS,
                        )
                    } else {
                        summarize_completed_turn(turn, narration)
                    };
                    let deferred = total_item_count
                        .saturating_sub(removed_item_count)
                        .saturating_sub(summarized.items.len());
                    if deferred > 0 {
                        summarized.has_deferred_items = Some(true);
                        summarized.deferred_item_count = Some(deferred as u32);
                        if bounded {
                            let visible: HashSet<_> = summarized
                                .items
                                .iter()
                                .map(|item| item.id.as_str())
                                .collect();
                            for row in &mut rows {
                                row.anchor &= visible.contains(row.item_id.as_str());
                            }
                        }
                        if running {
                            rows.retain(|row| {
                                row.kind.as_deref() != Some("fileChange")
                                    || !matches!(
                                        row.status.as_str(),
                                        "running" | "inprogress" | "pending"
                                    )
                            });
                        }
                        summarized.activity = Some(Value::Object(turn_activity(&rows)));
                    }
                    page.push(summarized);
                }
                Ok((page, total_turn_count))
            })
            .await
    }

    fn load_turn_conversation(
        conn: &Connection,
        thread_id: &str,
        turn_id: &str,
        tail: Option<usize>,
    ) -> Result<(Vec<ThreadHistoryItemDto>, Vec<ActivityRow>)> {
        // One ordered pass over the turn: the item total and what a folded
        // summary reports (docs/architecture.md, History payloads).
        let mut stmt = conn.prepare_cached(
            "SELECT item_id, json_extract(item_json, '$.kind'),
               lower(COALESCE(json_extract(item_json, '$.status'), '')),
               json_extract(item_json, '$.origin') IN ('nativeBackgroundWait', 'nativeTaskNotification')
                 OR json_extract(item_json, '$.kind') = 'userMessage'
                 OR (json_extract(item_json, '$.kind') = 'agentMessage' AND length(trim(COALESCE(json_extract(item_json, '$.text'), ''))) > 0),
               CASE WHEN json_extract(item_json, '$.kind') = 'fileChange' THEN json_extract(item_json, '$.text') END,
               COALESCE(json_extract(item_json, '$.changedFiles'), 0),
               COALESCE(json_extract(item_json, '$.addedLines'), 0),
               COALESCE(json_extract(item_json, '$.removedLines'), 0),
               COALESCE(json_extract(item_json, '$.createdAt'), created_at),
               COALESCE(json_extract(item_json, '$.updatedAt'), json_extract(item_json, '$.createdAt'), created_at),
               CASE WHEN json_extract(item_json, '$.kind') IN ('userMessage', 'agentMessage')
                    OR item_id GLOB 'manual-compact:*'
                    OR json_extract(item_json, '$.origin') IN ('nativeBackgroundWait', 'nativeTaskNotification')
                 THEN item_json END
             FROM thread_history_items WHERE thread_id=?1 AND turn_id=?2
             ORDER BY created_at DESC, rowid DESC",
        )?;
        let mut rows = Vec::new();
        let mut items = Vec::new();
        let mut remaining = tail.unwrap_or(usize::MAX);
        let mut cursor = stmt.query(params![thread_id, turn_id])?;
        while let Some(row) = cursor.next()? {
            let kind = row.get::<_, Option<String>>(1)?;
            let prompt = kind.as_deref() == Some("userMessage");
            rows.push(ActivityRow {
                item_id: row.get(0)?,
                kind,
                status: row.get(2)?,
                anchor: row.get::<_, Option<bool>>(3)?.unwrap_or(false),
                paths: row.get(4)?,
                changed_files: row.get(5)?,
                added: row.get(6)?,
                removed: row.get(7)?,
                started_at: row.get(8)?,
                ended_at: row.get(9)?,
            });
            if !prompt && remaining == 0 {
                continue;
            }
            if let rusqlite::types::ValueRef::Text(raw) = row.get_ref(10)? {
                if let Ok(item) = serde_json::from_slice::<ThreadHistoryItemDto>(raw) {
                    if !prompt {
                        remaining -= 1;
                    }
                    items.push(item);
                }
            }
        }
        drop(cursor);
        rows.reverse();
        items.reverse();
        peer_work::annotate(conn, thread_id, turn_id, &mut items, false)?;
        Ok((items, rows))
    }

    fn load_turns_meta(&self, thread_id: &str) -> Result<Vec<ThreadTurnDto>> {
        self.load_turns_meta_page(thread_id, None, None)
            .map(|(turns, _)| turns)
    }

    fn load_turns_meta_page(
        &self,
        thread_id: &str,
        limit: Option<u32>,
        before_turn_id: Option<&str>,
    ) -> Result<(Vec<ThreadTurnDto>, u32)> {
        let catalog = self.model_pricing();
        self.db.with(|conn| {
            Self::read_turns_meta_page(conn, &catalog, thread_id, limit, before_turn_id)
        })
    }

    fn read_turns_meta_page(
        conn: &Connection,
        catalog: &Value,
        thread_id: &str,
        limit: Option<u32>,
        before_turn_id: Option<&str>,
    ) -> Result<(Vec<ThreadTurnDto>, u32)> {
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM thread_turns WHERE thread_id=?1",
            params![thread_id],
            |row| row.get(0),
        )?;
        // A cursor that is no longer a turn of this thread (deleted, or
        // from another thread) must not fall back to the newest page.
        let before_ordinal = before_turn_id
                .map(|turn_id| {
                    conn.query_row(
                        "SELECT ordinal FROM thread_turns WHERE thread_id=?1 AND id=?2",
                        params![thread_id, turn_id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()?
                    .ok_or_else(|| {
                        anyhow!("conflict: beforeTurnId is not a turn of this thread; reload the newest turns")
                    })
                })
                .transpose()?;
        let page_limit = limit
            .map(i64::from)
            .or_else(|| before_turn_id.map(|_| 10))
            .unwrap_or(i64::MAX);
        let mut stmt = conn.prepare(&format!(
            "SELECT {TURN_META_COLUMNS}
                 FROM thread_turns
                 WHERE thread_id=?1 AND (?2 IS NULL OR ordinal < ?2)
                 ORDER BY ordinal DESC, rowid DESC LIMIT ?3"
        ))?;
        let mut turns = stmt
            .query_map(params![thread_id, before_ordinal, page_limit], |row| {
                turn_meta_row(row, catalog)
            })?
            .filter_map(|r| r.ok())
            .collect::<Vec<_>>();
        turns.reverse();
        Ok((turns, u32::try_from(total).unwrap_or(u32::MAX)))
    }

    pub async fn get_thread_turn_detail(&self, id: &str, turn_id: &str) -> Result<ThreadTurnDto> {
        self.get_thread_turn_detail_tail(id, turn_id, None).await
    }

    pub async fn get_thread_turn_detail_tail(
        &self,
        id: &str,
        turn_id: &str,
        tail: Option<usize>,
    ) -> Result<ThreadTurnDto> {
        let catalog = self.model_pricing();
        let thread = self.get_thread(id)?;
        let imported = thread.source == "local_codex_import";
        let tail = tail.filter(|limit| *limit > 0);
        let thread_id = id.to_owned();
        let turn_id = turn_id.to_owned();
        let mut turn = self.db.read_snapshot(HistoryRead::Full, move |conn| {
            let mut turn = conn.query_row(
                &format!("SELECT {TURN_META_COLUMNS} FROM thread_turns WHERE thread_id=?1 AND id=?2 LIMIT 1"),
                params![thread_id, turn_id],
                |row| turn_meta_row(row, &catalog),
            )
            .optional()?
            .ok_or_else(|| anyhow!("turn not found"))?;
            if let Some(limit) = tail.filter(|_| !imported) {
                Self::read_turn_tail(conn, &thread_id, &mut turn, limit)?;
            } else {
                turn.items = Self::read_items_for_turn(conn, &thread_id, &turn_id)?;
            }
            Ok(turn)
        }).await?;
        if imported {
            normalize_imported_turns(std::slice::from_mut(&mut turn));
        }
        self.hydrate_missing_harness_usage(&thread, std::slice::from_mut(&mut turn))
            .await?;
        self.hydrate_legacy_claude_reply_phases(&thread, std::slice::from_mut(&mut turn))
            .await;
        if let Some(max_tail) = tail.filter(|_| imported) {
            turn = crate::history::slice_turn_tail(turn, max_tail);
        }
        turn.has_deferred_items = Some(false);
        turn.deferred_item_count = Some(0);
        Ok(turn)
    }

    pub fn get_history_item_detail(&self, id: &str, item_id: &str) -> Result<serde_json::Value> {
        let stored = self.db.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT item_json, detail_zstd FROM thread_history_items WHERE thread_id=?1 AND item_id=?2 LIMIT 1",
                    params![id, item_id],
                    StoredItem::read,
                )
                .optional()?)
        })?;
        let Some(stored) = stored else {
            bail!("history item not found");
        };
        let mut item: ThreadHistoryItemDto = serde_json::from_str(&stored.restore()?)?;
        crate::history::normalize_legacy_file_change(&mut item);
        Ok(json!({
            "id": item.id,
            "kind": item.kind,
            "title": item.preview_text.unwrap_or_else(|| item.text.clone()),
            "text": item.detail_text.unwrap_or(item.text),
        }))
    }

    /// An image a prompt of the thread names: its own attachment, or one of a
    /// thread its history was copied from (`attachment_lineage.rs`).
    pub fn thread_image(&self, id: &str, rel: &str) -> Result<(Vec<u8>, &'static str)> {
        let mut image = self.open_lineage_image(id, rel)?;
        Ok((image.read_all()?, image.mime))
    }

    /// Validate and open a thread image without reading it, with the same
    /// checks as [`Self::thread_image`].
    pub fn open_thread_image(&self, id: &str, rel: &str) -> Result<files::ThreadImageFile> {
        self.open_lineage_image(id, rel)
    }

    pub fn thread_thumbnail_cache_dir(&self) -> PathBuf {
        crate::thread_images::cache_dir(&self.config.database_url)
    }

    fn load_steers(&self, thread_id: &str) -> Result<Vec<ThreadPendingSteerDto>> {
        self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT s.id, s.client_request_id, s.turn_id, s.display_prompt, s.delivery, s.created_at, k.value,
                 CASE WHEN s.delivery='paused' THEN json_extract(s.payload_json,'$.paused.reason') END
                 FROM thread_pending_steers s LEFT JOIN kv k ON k.key='prompt-sender:'||s.id
                 WHERE s.thread_id=?1 AND s.delivery!='update-resume' ORDER BY s.created_at ASC",
            )?;
            let rows = stmt.query_map(params![thread_id], |row| {
                Ok(ThreadPendingSteerDto {
                    id: row.get(0)?,
                    client_request_id: row.get(1)?,
                    turn_id: row.get(2)?,
                    prompt: row.get(3)?,
                    delivery: row.get(4)?,
                    created_at: row.get(5)?,
                    sender: row
                        .get::<_, Option<String>>(6)?
                        .and_then(|raw| serde_json::from_str(&raw).ok()),
                    paused_reason: row.get(7)?,
                })
            })?;
            Ok(rows.filter_map(|r| r.ok()).collect())
        })
    }

    pub async fn prompt(
        &self,
        thread_id: &str,
        input: SendThreadPromptInput,
    ) -> Result<ThreadDetailDto> {
        self.accept_prompt(thread_id, &input).await?;
        self.drain_steers(thread_id).await?;
        self.thread_action_detail(thread_id).await
    }

    fn ensure_not_updating(&self) -> Result<()> {
        if self
            .update_draining
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            bail!("conflict: Supervisor is updating; running threads will resume automatically");
        }
        Ok(())
    }

    async fn run_turn(
        &self,
        thread: ThreadDto,
        prompt: String,
        model: Option<String>,
        effort: Option<String>,
        images: Vec<PromptImage>,
        pending_steer_id: Option<&str>,
        goal_submission: Option<GoalSubmission>,
    ) -> Result<()> {
        let id = thread.id.clone();
        self.with_cli_context(
            &id,
            self.run_turn_inner(
                thread,
                prompt,
                model,
                effort,
                images,
                pending_steer_id,
                goal_submission,
            ),
        )
        .await
    }

    async fn run_turn_inner(
        &self,
        thread: ThreadDto,
        prompt: String,
        model: Option<String>,
        effort: Option<String>,
        images: Vec<PromptImage>,
        pending_steer_id: Option<&str>,
        goal_submission: Option<GoalSubmission>,
    ) -> Result<()> {
        self.prepare_thread_prompt(&thread.id).await?;
        ensure!(
            !self.integration_thread_paused(&thread.id),
            "conflict: integration binding is detached"
        );
        // Also for prompts queued before the profile was disabled.
        self.ensure_thread_profile(&thread)?;
        self.mark_profile_used(thread.profile_user_id.as_deref());
        // Released only after the turn; the queue drain below takes its own.
        let harness = self.hold_harness(&thread.id).await;
        self.ensure_not_updating()?;
        // A release before the gate may have forgotten an unsaved session.
        let current = self.get_thread(&thread.id)?;
        if current.status == "recovering" {
            bail!("conflict: Reconnect to confirm backend state before starting another turn");
        }
        let thread = current;
        if let Some(requested) = model.as_deref() {
            ensure!(
                thread_sources::source(Some(requested))
                    == thread_sources::source(thread.model.as_deref()),
                "conflict: Change the thread upstream before sending"
            );
        }
        let provider = thread.provider;
        let _maintenance = self
            .maintenance_gate
            .try_read()
            .map_err(|_| anyhow!("conflict: Supervisor update in progress"))?;
        let gate = self.harness_gate(Self::thread_harness_id(&thread));
        let _guard = gate
            .try_read()
            .map_err(|_| anyhow!("conflict: Harness maintenance in progress"))?;
        let runtime = self.runtime(provider)?.clone();
        let mut session_id = self.ensure_thread_session(&thread).await?;
        if !runtime.session_loaded(&session_id) {
            let cwd = self.session_cwd(&thread);
            // Callers that queue or automate the turn say so with their own intent.
            let reason = crate::actor::load_intent()
                .filter(|intent| intent.thread_id == thread.id)
                .map_or(HarnessLoadReason::Turn, |intent| intent.reason);
            session_id = self
                .resume_thread_session(&thread, &session_id, cwd.as_deref(), reason)
                .await?;
            runtime
                .apply_session_settings(
                    session_id.as_str(),
                    SessionSettings {
                        model: thread.model.clone(),
                        effort: thread.reasoning_effort.clone(),
                        sandbox_mode: thread.sandbox_mode.clone(),
                        collaboration_mode: Some(thread.collaboration_mode.clone()),
                        approval_mode: Some(thread.approval_mode.clone()),
                        performance_mode: thread.fast_mode.then_some(true),
                    },
                )
                .await?;
        }
        if let Some(submission) = &goal_submission {
            runtime
                .stage_goal(&session_id, submission.goal.clone())
                .await?;
        }
        let handoff = self.pending_handoff(&thread, &prompt)?;
        let guardian = if crate::execution::host_process::is_enabled() {
            runtime.session_instance_id(&session_id).await
        } else {
            None
        };
        let turn_id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let turn_model = model.clone().or_else(|| thread.model.clone());
        let turn_reasoning_effort = effort.clone().or_else(|| thread.reasoning_effort.clone());
        let title = if thread.title == "New thread" {
            Some(truncate_title(&prompt))
        } else if thread.side_of_thread_id.is_some() && thread.title == side_chat::SIDE_TITLE {
            Some(side_chat::question_title(&prompt))
        } else {
            None
        };
        let mut live_turns = self.live.lock().await;
        self.ensure_not_updating()?;
        if live_turns.contains_key(&thread.id) {
            bail!("conflict: This thread is already running");
        }
        if let (Some(host), Some(title)) = (self.thread_host.get(), title.as_deref()) {
            host.before_rename(&thread, title)?;
        }
        // A share recipient's queued prompt: the model also reads a guardrail.
        let mut recipient: Option<Value> = None;
        // Mail the prompt itself carries (a wake report, a question), which the
        // unread-mail notice must not list a second time.
        let mut carried: Vec<String> = Vec::new();
        let sent = goal_submission
            .as_ref()
            .map_or(prompt.as_str(), |goal| goal.wire_prompt.as_str());
        let template = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let conn = &tx;
            // Before this turn exists: it decides whether an earlier one
            // already delivered the template's preset prompt.
            let template =
                crate::interaction::template_prompt::bind(conn, &thread.id, &turn_id, sent)?;
            let provenance = pending_steer_id.map(|id| thread_summary::prompt_origin(conn,id)).transpose()?.flatten();
            let prompt_sender = pending_steer_id.map(|id| thread_summary::prompt_sender(conn,id)).transpose()?.flatten();
            let turn_origin = if provenance == Some("automation") { "automation" }
                else if matches!(provenance,Some("peer" | "system")) { "agent" }
                else if prompt_sender.is_some() || goal_submission.as_ref().is_some_and(|g|g.sender.is_some()) { "guest" }
                else { "owner" };
            if let Some(id) = pending_steer_id {
                crate::interaction::bind_notification(conn, id, &turn_id)?;
                automation::bind_prompt(conn, id, &turn_id, &now)?;
                if conn.execute("DELETE FROM thread_pending_steers WHERE id=?1 AND thread_id=?2", params![id, thread.id])? != 1 {
                    bail!("conflict: Queued prompt was already consumed or cancelled");
                }
                carried = crate::interaction::take_prompt_mail(conn, id)?;
            }
            let ordinal: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(ordinal),0)+1 FROM thread_turns WHERE thread_id=?1",
                    params![thread.id],
                    |row| row.get(0),
                )?;
            conn.execute(
                "INSERT INTO thread_turns(
                   id, thread_id, status, model, reasoning_effort,
                   display_prompt, started_at, ordinal, pricing_model_key, pricing_tier_key, origin, profile_user_id
                 ) VALUES (?1,?2,'inProgress',?3,?4,?5,?6,?7,?3,?8,?9,?10)",
                params![
                    turn_id,
                    thread.id,
                    turn_model.as_deref().map(crate::usage::model_name),
                    turn_reasoning_effort,
                    prompt,
                    now,
                    ordinal,
                    if thread.fast_mode { "fast" } else { "standard" },
                    turn_origin,
                    thread.profile_user_id
                ],
            )?;
            if let Some(process) = &guardian {
                conn.execute("INSERT INTO kv(key,value) VALUES(?1,?2)", params![format!("turn-guardian:{turn_id}"), process])?;
            }
            let mut user_item = ThreadHistoryItemDto {
                id: format!("{turn_id}:user"),
                created_at: Some(now.clone()),
                kind: pockymoe_protocol::ThreadItemKind::UserMessage,
                text: prompt.clone(),
                preview_text: None,
                detail_text: None,
                status: None,
                sequence: None,
                source_turn_id: Some(turn_id.clone()),
                artifact: None,
                extra: Default::default(),
            };
            let origin = pending_steer_id.map(|pending| thread_summary::prompt_origin(conn, pending)).transpose()?.flatten().unwrap_or("user");
            if let Some(raw)=conn.query_row("SELECT value FROM kv WHERE key=?1",[format!("handoff:pending:{}",thread.id)],|r|r.get::<_,String>(0)).optional()? {
                if let Ok(mut switch)=serde_json::from_str::<Value>(&raw) {if switch.is_object() && switch["recorded"] != true {
                    if let Some(prefix)=&handoff {switch["turns"]=json!(prefix.turns);}
                    user_item.extra.insert("harnessSwitch".into(),switch);
                }}
            }
            user_item.extra.insert("origin".into(), json!(origin));
            // Whose sign-ins the turn ran with, so a reader can tell when the
            // owner drove a person's thread (docs/device-profiles.md).
            if let Some(profile) = &thread.profile_user_id {
                user_item.extra.insert("profileUserId".into(), json!(profile));
            }
            if let Some(sender) = goal_submission.as_ref().and_then(|g| g.sender.as_ref()) {
                user_item.extra.insert("sender".into(), serde_json::to_value(sender)?);
            }
            if let Some(pending) = pending_steer_id {
                if let Some(sender) = thread_summary::prompt_sender(conn, pending)? {
                    recipient = Some(sender.clone());
                    user_item.extra.insert("sender".into(), sender);
                    conn.execute("DELETE FROM kv WHERE key=?1", [thread_summary::prompt_sender_key(pending)])?;
                }
                conn.execute("DELETE FROM kv WHERE key=?1", [crate::interaction::control::sender_key(pending)])?;
            }
            conn.execute(
                "INSERT INTO thread_history_items(id, thread_id, turn_id, item_id, item_json, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?6)",
                params![
                    Uuid::new_v4().to_string(),
                    thread.id,
                    turn_id,
                    user_item.id,
                    serde_json::to_string(&user_item)?,
                    now
                ],
            )?;
            conn.execute(
                "UPDATE threads SET status='running', last_error=NULL, updated_at=?1, last_turn_started_at=?1, title=COALESCE(?2,title), closed_at=NULL,
                 agent_name=CASE WHEN closed_at IS NOT NULL AND EXISTS(SELECT 1 FROM threads o WHERE o.root_thread_id=threads.root_thread_id AND o.agent_name=threads.agent_name AND o.closed_at IS NULL AND o.id<>threads.id) THEN NULL ELSE agent_name END
                 WHERE id=?3",
                params![now, title, thread.id],
            )?;
            // The queue started: whatever kept it from starting is over.
            crate::interaction::coordination::clear_stall(conn, &thread.id)?;
            upsert_legacy_turn_metadata(
                conn,
                &thread.id,
                &turn_id,
                turn_model.as_deref(),
                turn_reasoning_effort.as_deref(),
                Some(&prompt),
                Some(&now),
                &now,
            )?;
            tx.commit()?;
            Ok(template)
        })?;
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread.id.clone(),
            timestamp: now.clone(),
            payload: json!({ "status": "running", "turnId": turn_id, "title": title }),
        });
        let cancel = CancellationToken::new();
        live_turns.insert(
            thread.id.clone(),
            LiveTurn {
                turn_id: turn_id.clone(),
                cancel: cancel.clone(),
            },
        );
        drop(live_turns);
        // A goal's text becomes its objective, and a command must come first.
        let takes_digest = goal_submission.is_none() && !crate::interaction::is_command(&prompt);
        let prompt = if let Some(submission) = goal_submission {
            self.updated_goal_snapshot(
                &thread.id,
                submission.goal,
                Some("active"),
                submission.token_budget,
            )?;
            let _ = submission.accepted.send(());
            // A recipient's goal carries the guardrail in its objective
            // (`submit_thread_goal`), so it reaches every autonomous round.
            submission.wire_prompt
        } else {
            thread_summary::guarded_prompt(recipient.as_ref(), &prompt)
        };
        // A role template applies once, to whichever prompt first starts work.
        let prompt = match crate::interaction::take_role(self, &thread.id) {
            Some(role) => format!("{role}\n\n{prompt}"),
            None => prompt,
        };
        let prompt = match template {
            Some(template) => format!("{template}\n\n{prompt}"),
            None => prompt,
        };
        // Like the role, the delegate contract reaches only the harness: it is
        // not the sender's message, so it never enters the stored prompt.
        let prompt = match self.take_contract(&thread.id) {
            Some(contract) => format!("{contract}\n\n{prompt}"),
            None => prompt,
        };
        // Mail starts no turn by itself and nobody has to poll for it: what is
        // new is part of the next turn's prompt, the one moment the agent is
        // about to think anyway, and says it is passive so the agent does not
        // abandon its work for it.
        let digest = takes_digest
            .then(|| self.claim_mail_digest(&thread.id, &carried))
            .flatten();
        let prompt = match &digest {
            Some(digest) => format!("{}\n\n{prompt}", digest.text),
            None => prompt,
        };
        let prompt = if let Some(handoff) = handoff {
            format!("{}\n\n{}", handoff.text, prompt)
        } else {
            prompt
        };
        let context_delivered = self.harness_context_delivered(&thread.id, &session_id);
        let bus = self.bus.for_turn(&thread.id, &turn_id);
        let start_input = StartTurnInput {
            provider_session_id: session_id.clone(),
            prompt,
            model,
            reasoning_effort: effort,
            sandbox_mode: thread.sandbox_mode.clone(),
            collaboration_mode: Some(thread.collaboration_mode.clone()),
            approval_mode: Some(thread.approval_mode.clone()),
            performance_mode: thread.fast_mode.then_some(true),
            thread_id: thread.id.clone(),
            turn_id: turn_id.clone(),
            hidden: false,
            images,
            title: Some(title.clone().unwrap_or_else(|| thread.title.clone())),
            context_delivered,
        };
        let retry_input = start_input.clone();
        let initial_session_id = start_input.provider_session_id.clone();
        let is_dsh = Self::thread_harness_id(&thread) == "deepseek";
        let result = runtime
            .start_turn(start_input, bus.clone(), cancel.clone())
            .await;
        let result = if is_dsh
            && !cancel.is_cancelled()
            && result
                .as_ref()
                .err()
                .is_some_and(is_dsh_unqueued_stack_overflow)
        {
            tracing::warn!(
                thread_id = %thread.id,
                "DSH rejected an unqueued prompt after exhausting the JavaScript stack; rebuilding the session and retrying once"
            );
            let cwd = self.session_cwd(&thread);
            match self
                .resume_thread_session(
                    &thread,
                    &initial_session_id,
                    cwd.as_deref(),
                    HarnessLoadReason::Turn,
                )
                .await
            {
                Ok(session_id) => {
                    let mut retry_input = retry_input;
                    retry_input.provider_session_id = session_id;
                    runtime
                        .start_turn(retry_input, bus.clone(), cancel.clone())
                        .await
                }
                Err(error) => Err(error),
            }
        } else {
            result
        };
        // The runtime has settled; a later detach/stop must not turn its
        // completed result into an interruption (and change durable
        // notification outcomes that observers already saw).
        let interrupted = cancel.is_cancelled();
        bus.close_turn();
        let mut live = self.live.lock().await;
        let completed_at = now_rfc3339();
        let result_failed = result.is_err();
        let uncertain = result
            .as_ref()
            .err()
            .is_some_and(|err| err.is::<crate::actor::ExecutionUncertain>());
        if let Some(digest) = digest.filter(|_| result_failed && !uncertain && !interrupted) {
            self.release_mail_digest(&thread.id, &digest);
        }
        let persisted = match result {
            Ok(items) => {
                let status = if interrupted {
                    "interrupted"
                } else {
                    "completed"
                };
                self.persist_turn_result(&thread.id, &turn_id, status, None, &items, &completed_at)
            }
            Err(err) => {
                let error = err.to_string();
                self.persist_turn_result(
                    &thread.id,
                    &turn_id,
                    if interrupted {
                        "interrupted"
                    } else if uncertain {
                        "recovering"
                    } else {
                        "failed"
                    },
                    if interrupted {
                        None
                    } else {
                        Some(error.as_str())
                    },
                    &[],
                    &completed_at,
                )
            }
        };
        live.remove(&thread.id);
        drop(live);
        persisted?;
        let thread_status = if interrupted {
            "interrupted"
        } else if uncertain {
            "recovering"
        } else if result_failed {
            "failed"
        } else {
            "idle"
        };
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread.id.clone(),
            timestamp: completed_at.clone(),
            payload: json!({
                "status": thread_status,
                "turnId": turn_id,
                "completedAt": (thread_status != "recovering").then_some(&completed_at)
            }),
        });
        if let Err(error) = self.settle_auto_approval(&thread.id).await {
            tracing::warn!(thread_id = %thread.id, %error, "could not check automatic approval");
        }
        drop(harness);
        self.drain_steers(&thread.id).await?;
        Ok(())
    }

    fn persist_turn_result(
        &self,
        thread_id: &str,
        turn_id: &str,
        status: &str,
        error: Option<&str>,
        items: &[ThreadHistoryItemDto],
        now: &str,
    ) -> Result<()> {
        let available = self.plugins.availability(self);
        let exhausted_until = (status == "failed")
            .then(|| self.get_thread(thread_id).ok())
            .flatten()
            .and_then(|thread| {
                self.subscription_usage
                    .exhausted_until(Self::thread_harness_id(&thread))
            });
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let conn = &tx;
            if status != "recovering" {
                conn.execute("DELETE FROM kv WHERE key=?1", [format!("turn-guardian:{turn_id}")])?;
            }
            conn.execute(
                "UPDATE thread_turns SET status=?1, error=?2, completed_at=CASE WHEN ?1='recovering' THEN NULL ELSE ?3 END WHERE id=?4",
                params![status, error, now, turn_id],
            )?;
            // A failed start may never have delivered the history; keep it pending for retry.
            if matches!(status,"completed"|"interrupted") {handoff::record_seen(conn, thread_id, now)?;}
            for item in items {
                HistoryWrite::Final.save(conn, thread_id, turn_id, item, now, now)?;
            }
            let thread_status = if status == "completed" { "idle" } else { status };
            conn.execute(
                "UPDATE threads SET status=?1, last_error=?2, updated_at=?3,
                 last_turn_completed_at=CASE WHEN ?1='recovering' THEN last_turn_completed_at ELSE ?3 END WHERE id=?4",
                params![thread_status, error, now, thread_id],
            )?;
            let (model, reasoning_effort, display_prompt, started_at): (
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
            ) = conn.query_row(
                "SELECT model, reasoning_effort, display_prompt, started_at
                 FROM thread_turns WHERE id=?1",
                params![turn_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            upsert_legacy_turn_metadata(
                conn,
                thread_id,
                turn_id,
                model.as_deref(),
                reasoning_effort.as_deref(),
                display_prompt.as_deref(),
                started_at.as_deref(),
                now,
            )?;
            conn.execute(
                "DELETE FROM thread_pending_steers
                 WHERE thread_id=?1 AND turn_id=?2 AND delivery='steer'",
                params![thread_id, turn_id],
            )?;
            if status == "recovering" {
                queue_pause::lost(conn, turn_id, now)?;
            } else {
                queue_pause::forget_lost(conn, turn_id)?;
            }
            let limit = status == "failed" && error.is_some_and(usage_limit::is_limit);
            if let Some(reason) = match status {
                "interrupted" => Some(queue_pause::STOPPED),
                "failed" if limit => Some(queue_pause::LIMIT),
                "failed" => Some(queue_pause::FAILED),
                _ => None,
            } {
                queue_pause::pause(conn, thread_id, turn_id, reason, now)?;
            }
            if limit {
                usage_limit::record(conn, thread_id, turn_id, error.unwrap_or_default(), exhausted_until, now)?;
            }
            crate::interaction::finish_notification(conn, thread_id, turn_id, status, now)?;
            if matches!(status, "completed" | "failed" | "interrupted") {
                // Plugin configuration errors must not roll back the agent's completed turn.
                if let Err(error) = self.plugins.sync_turn_automations(conn, thread_id, now, &available, None) {
                    tracing::warn!(%error, "could not configure plugin turn hooks");
                }
            }
            automation::turn_ended(conn, thread_id, turn_id, status, now)?;
            if self.config.relay_server_url.is_some() {
                crate::relay_notifications::record(conn, thread_id, turn_id, status, now)?;
            } else {
                crate::local_notifications::record(conn, thread_id, turn_id, status, now)?;
            }
            tx.commit()?;
            Ok(())
        })?;
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread_id.into(),
            timestamp: now.into(),
            payload: json!({ "status": if status == "completed" { "idle" } else { status }, "turnId": turn_id }),
        });
        Ok(())
    }

    async fn inbox_lock(&self, thread_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.steer_locks.lock().await;
        let key = format!("inbox:{thread_id}");
        let lock = locks
            .get(&key)
            .and_then(std::sync::Weak::upgrade)
            .unwrap_or_else(|| Arc::new(Mutex::new(())));
        locks.insert(key, Arc::downgrade(&lock));
        lock
    }

    pub(crate) async fn drain_steers(&self, thread_id: &str) -> Result<()> {
        let lock = self.inbox_lock(thread_id).await;
        let Ok(_delivery) = lock.try_lock() else {
            return Ok(());
        };
        loop {
            if self
                .update_draining
                .load(std::sync::atomic::Ordering::SeqCst)
                || (self.integration_thread_paused(thread_id)
                    && !(self.thread_host.get().is_some()
                        && self
                            .get_thread(thread_id)
                            .is_ok_and(|t| t.closed_at.is_some())))
                || self.live.lock().await.contains_key(thread_id)
            {
                return Ok(());
            }
            let thread = self.get_thread(thread_id)?;
            if matches!(thread.status.as_str(), "running" | "recovering") {
                return Ok(());
            }
            let next = self.db.with(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT id,submitted_prompt,payload_json,turn_id FROM thread_pending_steers
                 WHERE thread_id=?1 AND delivery='continuation' ORDER BY CASE WHEN id LIKE 'environment-continuation:%' OR id LIKE 'limit-continuation:%' THEN 0 ELSE 1 END,created_at,rowid LIMIT 1",
                        params![thread_id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?,
                                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                            ))
                        },
                    )
                    .optional()?)
            })?;
            let Some((id, prompt, payload, queued_behind)) = next else {
                return Ok(());
            };
            let load_reason = self.db.with(|conn| {
                let automated = conn
                    .query_row(
                        "SELECT 1 FROM automation_runs WHERE pending_id=?1",
                        params![id],
                        |_| Ok(()),
                    )
                    .optional()?
                    .is_some();
                // A prompt submitted while the thread was idle is a turn; one that
                // waited behind a turn, or came from another thread, was queued.
                Ok(if automated {
                    HarnessLoadReason::Automation
                } else if payload.is_some() && queued_behind.is_empty() {
                    HarnessLoadReason::Turn
                } else {
                    HarnessLoadReason::Queue
                })
            })?;
            let allowed = self.db.with(|c| {
                let tx = c.unchecked_transaction()?;
                let allowed = automation::pending_allowed(&tx, &id, &now_rfc3339())?;
                tx.commit()?;
                Ok(allowed)
            })?;
            if !allowed {
                continue;
            }
            // A wake report or `thread ask` delivery whose mail was handled
            // while it waited is dropped or trimmed, never delivered twice.
            let recheck = self.db.with(|c| {
                let tx = c.unchecked_transaction()?;
                let recheck = crate::interaction::recheck_prompt_mail(&tx, &id)?;
                if matches!(recheck, crate::interaction::PromptRecheck::Drop) {
                    tx.execute("DELETE FROM thread_pending_steers WHERE id=?1", [&id])?;
                    tx.execute(
                        "DELETE FROM kv WHERE key IN (?1,?2,?3,?4,?5)",
                        params![
                            format!("cli:prompt-origin:{id}"),
                            format!("cli:notify:pending:{id}"),
                            format!("cli:peer-work:pending:{id}"),
                            thread_summary::prompt_sender_key(&id),
                            crate::interaction::control::sender_key(&id)
                        ],
                    )?;
                }
                tx.commit()?;
                Ok(recheck)
            })?;
            let prompt = match recheck {
                crate::interaction::PromptRecheck::Keep => prompt,
                crate::interaction::PromptRecheck::Rewrite(text) => text,
                crate::interaction::PromptRecheck::Drop => {
                    tracing::info!(thread_id, pending = %id, "queued prompt dropped: its mail was handled");
                    self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                        event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                        thread_id: thread_id.to_string(),
                        timestamp: now_rfc3339(),
                        payload: json!({"reason":"pending_steer_updated"}),
                    });
                    continue;
                }
            };
            let input = payload
                .map(|raw| serde_json::from_str::<SendThreadPromptInput>(&raw))
                .transpose()?;
            let model = input.as_ref().and_then(|i| i.model.clone());
            let effort = input.as_ref().and_then(|i| i.reasoning_effort.clone());
            let images = input
                .map(|i| {
                    i.images
                        .into_iter()
                        .map(|i| PromptImage {
                            mime_type: i.mime_type,
                            data: i.data,
                        })
                        .collect()
                })
                .unwrap_or_default();
            Box::pin(crate::actor::with_load_intent(
                thread_id,
                load_reason,
                self.run_turn(thread, prompt, model, effort, images, Some(&id), None),
            ))
            .await?;
        }
    }

    fn find_pending_steer(
        &self,
        thread_id: &str,
        pending_steer_id: &str,
    ) -> Result<Option<PendingSteerRecord>> {
        self.db.with(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, turn_id, submitted_prompt, delivery, display_prompt
                     FROM thread_pending_steers WHERE thread_id=?1 AND id=?2",
                    params![thread_id, pending_steer_id],
                    |row| {
                        Ok(PendingSteerRecord {
                            id: row.get(0)?,
                            turn_id: row.get(1)?,
                            submitted_prompt: row.get(2)?,
                            delivery: row.get(3)?,
                            display_prompt: row.get(4)?,
                        })
                    },
                )
                .optional()?)
        })
    }

    pub async fn cancel_pending_steer(
        &self,
        thread_id: &str,
        pending_steer_id: &str,
    ) -> Result<ThreadDetailDto> {
        self.get_thread(thread_id)?;
        let removed = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let removed = tx.execute(
                "DELETE FROM thread_pending_steers WHERE thread_id=?1 AND id=?2",
                params![thread_id, pending_steer_id],
            )?;
            if removed > 0 {
                tx.execute(
                    "DELETE FROM kv WHERE key IN (?1,?2,?3,?4,?5)",
                    params![
                        steer::unconfirmed_key(pending_steer_id),
                        format!("cli:notify:pending:{pending_steer_id}"),
                        format!("cli:peer-work:pending:{pending_steer_id}"),
                        thread_summary::prompt_sender_key(pending_steer_id),
                        crate::interaction::control::sender_key(pending_steer_id)
                    ],
                )?;
                crate::interaction::forget_prompt_mail(&tx, pending_steer_id)?;
            }
            tx.commit()?;
            Ok(removed)
        })?;
        if removed == 0 {
            bail!("Pending queued prompt was not found.");
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread_id.into(),
            timestamp: now_rfc3339(),
            payload: json!({ "reason": "pending_steer_updated" }),
        });
        self.thread_action_detail(thread_id).await
    }

    /// One delivery at a time of a queued prompt, or of the answer to a refusal.
    async fn prompt_lock(&self, thread_id: &str, id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.steer_locks.lock().await;
        locks.retain(|_, lock| lock.strong_count() > 0);
        let key = format!("{thread_id}:{id}");
        let lock = locks
            .get(&key)
            .and_then(std::sync::Weak::upgrade)
            .unwrap_or_else(|| Arc::new(Mutex::new(())));
        locks.insert(key, Arc::downgrade(&lock));
        lock
    }

    pub async fn steer_pending_prompt(
        &self,
        thread_id: &str,
        pending_steer_id: &str,
    ) -> Result<ThreadDetailDto> {
        self.steer_pending(thread_id, pending_steer_id, false)
            .await?;
        self.thread_action_detail(thread_id).await
    }

    /// Delivers a pending prompt into the running turn, once. With
    /// `keep_unconfirmed`, a delivery the harness did not confirm is recorded,
    /// and the message is then never sent again (`steer::unconfirmed`).
    pub(crate) async fn steer_pending(
        &self,
        thread_id: &str,
        pending_steer_id: &str,
        keep_unconfirmed: bool,
    ) -> Result<steer::Delivered> {
        let lock = self.prompt_lock(thread_id, pending_steer_id).await;
        let _delivery_guard = lock.lock().await;
        let (delivered, unconfirmed) = self.db.with(|conn| {
            Ok((
                steer::delivered(conn, thread_id, pending_steer_id)?,
                steer::unconfirmed(conn, pending_steer_id)?,
            ))
        })?;
        if let Some(delivered) = delivered {
            return Ok(delivered);
        }
        if let Some(error) = unconfirmed {
            return Err(crate::actor::Unconfirmed(error).into());
        }
        let thread = self.get_thread(thread_id)?;
        let pending = self
            .find_pending_steer(thread_id, pending_steer_id)?
            .ok_or_else(|| anyhow!("Pending queued prompt was not found."))?;
        if !["continuation", "cli-steer", "paused"].contains(&pending.delivery.as_str()) {
            bail!("conflict: This prompt has already been steered.");
        }
        let active_turn_id = thread
            .active_turn_id
            .as_deref()
            .filter(|_| thread.status == "running")
            .ok_or_else(|| {
                anyhow!("conflict: The active turn finished before this prompt could be steered.")
            })?;
        if pending.delivery == "cli-steer"
            && !pending.turn_id.is_empty()
            && pending.turn_id != active_turn_id
        {
            bail!("conflict: The targeted turn ended; this message is held and cannot steer a different turn.");
        }
        let provider_session_id = thread
            .provider_session_id
            .as_deref()
            .ok_or_else(|| anyhow!("thread has no provider session"))?;
        let runtime = self.runtime(thread.provider)?;
        if !runtime
            .session_negotiated_caps(thread.agent_id.as_deref(), provider_session_id)
            .turns
            .steer
        {
            bail!("conflict: This backend does not support steering an active turn.");
        }
        let submitted_at = now_rfc3339();
        let (origin, sender) = self.db.with(|conn| {
            Ok((
                thread_summary::prompt_origin(conn, &pending.id)?,
                thread_summary::prompt_sender(conn, &pending.id)?,
            ))
        })?;
        // An open approval or question holds the turn, so the model reads the
        // message only after it is answered, whatever the harness reports.
        let awaiting_answer = !runtime.pending_requests(thread_id).await.is_empty();
        // The harness and our history cannot commit atomically. If we lose
        // the request (including cancellation) after the write but before
        // saving the receipt, never inject a second copy on a CLI retry.
        const IN_FLIGHT: &str = "Steering began but the delivery receipt was not saved.";
        if keep_unconfirmed {
            self.db
                .with(|conn| steer::record_unconfirmed(conn, &pending.id, IN_FLIGHT))?;
        }
        let outcome = match runtime
            .send_input(
                provider_session_id,
                active_turn_id,
                &thread_summary::guarded_prompt(sender.as_ref(), &pending.submitted_prompt),
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(error) => {
                if keep_unconfirmed {
                    self.db.with(|conn| {
                        if error.is::<crate::actor::Unconfirmed>() {
                            steer::record_unconfirmed(conn, &pending.id, &error.to_string())
                        } else {
                            conn.execute(
                                "DELETE FROM kv WHERE key=?1",
                                [steer::unconfirmed_key(&pending.id)],
                            )?;
                            Ok(())
                        }
                    })?;
                }
                return Err(error);
            }
        };
        let delivered = steer::Delivered {
            turn_id: active_turn_id.into(),
            steering: serde_json::to_value(steer::Steering {
                outcome,
                awaiting_answer,
            })?,
        };

        // The harness acknowledgement does not echo a user-message event.
        // Move the delivered prompt into durable history before removing its
        // temporary queue bubble, including when the turn already completed.
        let now = now_rfc3339();
        let mut item = ThreadHistoryItemDto {
            id: format!("steer:{}", pending.id),
            kind: pockymoe_protocol::ThreadItemKind::UserMessage,
            text: pending.display_prompt.clone(),
            created_at: Some(submitted_at.clone()),
            source_turn_id: Some(active_turn_id.into()),
            preview_text: None,
            detail_text: None,
            status: None,
            sequence: None,
            artifact: None,
            extra: Default::default(),
        };
        item.extra
            .insert("origin".into(), json!(origin.unwrap_or("user")));
        if let Some(sender) = sender {
            item.extra.insert("sender".into(), sender);
        }
        item.extra
            .insert("steering".into(), delivered.steering.clone());
        self.db.with(|conn| {
            let tx=conn.unchecked_transaction()?;
            let conn=&tx;
            conn.execute(
                "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(thread_id,turn_id,item_id) DO NOTHING",
                params![Uuid::new_v4().to_string(), thread_id, active_turn_id, item.id,
                    serde_json::to_string(&item)?, submitted_at, now],
            )?;
            conn.execute("DELETE FROM kv WHERE key=?1", [thread_summary::prompt_sender_key(&pending.id)])?;
            conn.execute("DELETE FROM kv WHERE key=?1", [crate::interaction::control::sender_key(&pending.id)])?;
            conn.execute(
                "UPDATE thread_pending_steers SET delivery='steer',turn_id=?1,updated_at=?2 WHERE thread_id=?3 AND id=?4",
                params![active_turn_id, now, thread_id, pending.id],
            )?;
            if keep_unconfirmed {
                conn.execute("DELETE FROM kv WHERE key=?1", [steer::unconfirmed_key(&pending.id)])?;
            }
            crate::interaction::bind_notification(conn, &pending.id, &active_turn_id)?;
            tx.commit()?;
            Ok(())
        }).map_err(|error| {
            if keep_unconfirmed {
                anyhow::Error::new(crate::actor::Unconfirmed(IN_FLIGHT.into()))
            } else {
                error
            }
        })?;
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread_id.into(),
            timestamp: now,
            payload: json!({
                "reason": "pending_steer_updated",
                "turnId": active_turn_id,
                "previousTurnId": pending.turn_id
            }),
        });
        Ok(delivered)
    }

    pub async fn interrupt(&self, thread_id: &str) -> Result<ThreadDetailDto> {
        self.request_interrupt(thread_id, None).await?;
        self.get_thread_detail_view(thread_id, Some(3), true).await
    }

    pub(crate) fn interruptible_turn_id(&self, thread_id: &str) -> Result<Option<String>> {
        self.db.with(|conn| Ok(conn.query_row(
            "SELECT id FROM thread_turns WHERE thread_id=?1 AND status IN ('inProgress','recovering') ORDER BY ordinal DESC LIMIT 1",
            [thread_id], |row| row.get(0),
        ).optional()?))
    }

    pub async fn request_interrupt(&self, thread_id: &str, expected: Option<&str>) -> Result<()> {
        // Serialize user stops with the update's snapshot and cancellation.
        let live_turns = self.live.lock().await;
        let interrupted_turn_id = self.interruptible_turn_id(thread_id)?;
        if expected.is_some_and(|target| {
            interrupted_turn_id.as_deref() != Some(target)
                || live_turns
                    .get(thread_id)
                    .is_some_and(|live| live.turn_id != target)
        }) {
            return Ok(());
        }
        // An explicit user stop cancels an update's automatic continuation too.
        self.db.with(|conn| {
            conn.execute(
                "DELETE FROM thread_pending_steers WHERE thread_id=?1 AND delivery='update-resume'",
                params![thread_id],
            )?;
            Ok(())
        })?;
        self.pause_thread_prompt_automations(thread_id, "userStop")?;
        if let Some(turn) = &interrupted_turn_id {
            // A delegate's coordinator reads who stopped it (`outcome.by`);
            // `thread stop` records itself first, and the first record wins.
            self.record_interrupt(turn, json!({"by":"owner","at":now_rfc3339()}))?;
        }
        let had_live_turn = {
            if let Some(live) = live_turns.get(thread_id) {
                live.cancel.cancel();
                true
            } else {
                false
            }
        };
        drop(live_turns);
        if !had_live_turn {
            // Before the turn is settled: a pass of the queue in between would
            // send what the person queued behind it.
            if let Some(turn) = &interrupted_turn_id {
                self.db.with(|conn| {
                    queue_pause::pause(conn, thread_id, turn, queue_pause::STOPPED, &now_rfc3339())
                })?;
            }
            if let (Some(turn), Ok(thread)) = (&interrupted_turn_id, self.get_thread(thread_id)) {
                if let Some(session) = thread.provider_session_id {
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        self.runtime(thread.provider)?.interrupt(&session, turn),
                    )
                    .await;
                }
            }

            let live = self.live.lock().await;
            if live.contains_key(thread_id)
                || self.interruptible_turn_id(thread_id)? != interrupted_turn_id
            {
                return Ok(());
            }
            let reconciled = self.reconcile_stale_turns(Some(thread_id), true)?;
            if reconciled > 0 {
                self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                    event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                    thread_id: thread_id.into(),
                    timestamp: now_rfc3339(),
                    payload: json!({ "status": "interrupted", "turnId": interrupted_turn_id, "lastError": null }),
                });
            }
            return Ok(());
        }
        for _ in 0..100 {
            if self.interruptible_turn_id(thread_id)? != interrupted_turn_id {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        // The live turn owns cancellation and queue draining. Do not reconcile
        // a slow cancellation (or its newly started continuation) as stale.
        Ok(())
    }

    pub fn rename_thread(&self, id: &str, title: &str) -> Result<ThreadDto> {
        if let Some(host) = self.thread_host.get() {
            host.before_rename(&self.get_thread(id)?, title)?;
        }
        self.db.with(|conn| {
            conn.execute(
                "UPDATE threads SET title=?1, updated_at=?2 WHERE id=?3",
                params![title, now_rfc3339(), id],
            )?;
            Ok(())
        })?;
        self.get_thread(id)
    }

    pub fn delete_thread(&self, id: &str) -> Result<()> {
        self.host_before_delete(id)?;
        self.delete_thread_record(id)
    }
    pub(crate) fn host_before_delete(&self, id: &str) -> Result<()> {
        if let Some(host) = self.thread_host.get() {
            host.before_delete(&self.get_thread(id)?)?;
        }
        Ok(())
    }
    /// Removes the thread at once and leaves its history to the deletion job (`thread_delete`).
    pub(crate) fn delete_thread_record(&self, id: &str) -> Result<()> {
        self.begin_thread_deletion(id)?;
        self.continue_thread_deletion(id);
        Ok(())
    }

    fn dsh_needs_recovery(thread: &ThreadDto) -> bool {
        Self::thread_harness_id(thread) == "deepseek"
            && thread.status != "running"
            && (matches!(thread.status.as_str(), "recovering" | "failed")
                || thread.last_error.is_some())
    }

    pub async fn update_settings(
        self: &Arc<Self>,
        id: &str,
        model: Option<String>,
        effort: Option<String>,
        fast: Option<bool>,
        collab: Option<String>,
        sandbox: Option<String>,
        approval: Option<String>,
    ) -> Result<ThreadDto> {
        let permission = auto_approval::permission(approval.as_deref(), sandbox.as_deref())?;
        let (approval, sandbox) = permission.map_or((None, None), |(approval, sandbox)| {
            (Some(approval.to_string()), Some(sandbox))
        });
        let initial = self.get_thread(id)?;
        let changing_source = model.is_some()
            && thread_sources::source(initial.model.as_deref())
                != thread_sources::source(model.as_deref());
        if let Some(target) = model
            .as_deref()
            .filter(|name| name.starts_with("pmthread-"))
        {
            ensure!(
                initial.profile_user_id.is_none()
                    && initial.harness_protocol.as_deref() == Some("native"),
                "Thread sources require a native owner session"
            );
            thread_sources::resolve(
                &crate::upstreams::directory(&self.config.database_url),
                Self::thread_harness_id(&initial),
                target,
            )?;
        }
        let source_guard = if changing_source {
            ensure!(
                fast.is_none() && collab.is_none() && approval.is_none() && sandbox.is_none(),
                "Change upstream separately from permissions and modes"
            );
            self.ensure_not_updating()?;
            let guard = self
                .claim(
                    std::slice::from_ref(&initial.id),
                    std::time::Duration::from_secs(2),
                )
                .await
                .context("conflict: Stop the thread before changing upstream")?;
            ensure!(
                !self.live.lock().await.contains_key(id)
                    && !matches!(initial.status.as_str(), "running" | "recovering"),
                "conflict: Stop the thread before changing upstream"
            );
            Some(guard)
        } else {
            None
        };
        let recovery = if model.as_deref().is_some_and(|name| !name.trim().is_empty())
            && Self::dsh_needs_recovery(&initial)
            && !self.live.lock().await.contains_key(id)
        {
            self.ensure_not_updating()?;
            let delivery = self
                .inbox_lock(id)
                .await
                .try_lock_owned()
                .map_err(|_| anyhow!("conflict: A queued message is being delivered."))?;
            let gate = self
                .claim(
                    std::slice::from_ref(&initial.id),
                    std::time::Duration::from_secs(2),
                )
                .await
                .ok_or_else(|| anyhow!("conflict: The session is busy."))?;
            Some((delivery, gate))
        } else {
            None
        };
        let harness = if recovery.is_none() && source_guard.is_none() {
            Some(self.hold_harness(id).await)
        } else {
            None
        };
        let mut thread = self.get_thread(id)?;
        self.ensure_thread_profile(&thread)?;
        ensure!(
            thread.agent_key() == initial.agent_key()
                && thread_sources::source(thread.model.as_deref())
                    == thread_sources::source(initial.model.as_deref()),
            "conflict: Thread changed during switch; retry"
        );
        if changing_source {
            if let Some(session) = thread.provider_session_id.as_deref() {
                let released = self
                    .runtime(thread.provider)?
                    .release_loaded(session, crate::actor::ReleaseScope::Session, None)
                    .await?;
                self.forget_released(&released);
                thread = self.get_thread(id)?;
            }
        }
        let recover = recovery.is_some() && Self::dsh_needs_recovery(&thread);
        let permission_changed = sandbox.is_some();
        if recover && thread.status == "recovering" {
            let session = thread
                .provider_session_id
                .as_deref()
                .ok_or_else(|| anyhow!("thread has no provider session"))?;
            let mut target = thread.clone();
            target.model = model.clone();
            target.reasoning_effort = effort.clone().or(target.reasoning_effort);
            thread.provider_session_id = Some(
                self.resume_thread_session(
                    &target,
                    session,
                    self.session_cwd(&target).as_deref(),
                    HarnessLoadReason::Resume,
                )
                .await?,
            );
        }
        if let Some(session) = thread.provider_session_id.as_deref().filter(|session| {
            !changing_source
                && (thread.harness_protocol.as_deref() != Some("native")
                    || self
                        .runtime(thread.provider)
                        .is_ok_and(|runtime| runtime.session_loaded(session)))
        }) {
            let runtime = self.runtime(thread.provider)?;
            if fast == Some(true)
                && !runtime
                    .session_negotiated_caps(thread.agent_id.as_deref(), session)
                    .controls
                    .performance_mode
            {
                bail!("This backend does not support Fast mode.");
            }
            self.with_cli_context(
                id,
                runtime.apply_session_settings(
                    session,
                    SessionSettings {
                        model: model.clone(),
                        effort: effort.clone(),
                        sandbox_mode: sandbox.clone(),
                        collaboration_mode: collab.clone(),
                        approval_mode: approval.clone(),
                        performance_mode: fast,
                    },
                ),
            )
            .await?;
        }
        if approval.as_deref() == Some(crate::auto_review::MODE) {
            self.choose_auto_approval(&thread).await?;
        }
        self.db.with(|connection| {
            let conn = connection.unchecked_transaction()?;
            if recover {
                // Choosing a model for a failed DSH thread asks for its queue
                // to go on (docs/execution-reliability.md).
                queue_pause::release(&conn, id, None, Some(queue_pause::FAILED), &now_rfc3339())?;
            }
            if let Some(model) = model {
                if recover && thread.model.as_ref() != Some(&model) {
                    conn.execute(
                        "UPDATE thread_pending_steers SET payload_json=json_set(payload_json,'$.model',?1,'$.reasoningEffort',?2)
                         WHERE thread_id=?3 AND delivery IN ('continuation','paused') AND payload_json IS NOT NULL
                           AND json_extract(payload_json,'$.model')=?4
                           AND (json_extract(payload_json,'$.reasoningEffort') IS NULL
                                OR json_extract(payload_json,'$.reasoningEffort')=?5)",
                        params![model,effort.as_ref().or(thread.reasoning_effort.as_ref()),id,thread.model,thread.reasoning_effort],
                    )?;
                }
                conn.execute(
                    "UPDATE threads SET model=?1 WHERE id=?2",
                    params![model, id],
                )?;
            }
            if let Some(effort) = effort {
                conn.execute(
                    "UPDATE threads SET reasoning_effort=?1 WHERE id=?2",
                    params![effort, id],
                )?;
                // The live session took it for its next model call, so the running
                // turn now runs at it too. Usage reports correct the model the same
                // way, but Claude's do not carry the effort.
                if let (false, Some(_), Some(turn)) = (recover, &thread.provider_session_id, &thread.active_turn_id)
                {
                    conn.execute(
                        "UPDATE thread_turns SET reasoning_effort=?1 WHERE thread_id=?2 AND id=?3",
                        params![effort, id, turn],
                    )?;
                }
            }
            if let Some(fast) = fast {
                conn.execute(
                    "UPDATE threads SET fast_mode=?1 WHERE id=?2",
                    params![fast as i64, id],
                )?;
            }
            if let Some(collab) = collab {
                conn.execute(
                    "UPDATE threads SET collaboration_mode=?1 WHERE id=?2",
                    params![collab, id],
                )?;
            }
            if let Some(sandbox) = sandbox {
                conn.execute(
                    "UPDATE threads SET sandbox_mode=?1, approval_mode=?2 WHERE id=?3",
                    params![sandbox, approval, id],
                )?;
            }
            conn.execute(
                "UPDATE threads SET updated_at=?1 WHERE id=?2",
                params![now_rfc3339(), id],
            )?;
            conn.commit()?;
            Ok(())
        })?;
        if recover && thread.status == "recovering" {
            self.settle_reconnected_execution(id).await?;
            ensure!(self.get_thread(id)?.status != "recovering",
                "conflict: Model saved, but DSH has not confirmed an idle session. Reconnect or fork from saved history.");
        }
        if !permission_changed {
            // The new model may not review approvals.
            self.settle_auto_approval(id).await?;
        }
        drop((recovery, harness, source_guard));
        if changing_source {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: id.into(),
                timestamp: now_rfc3339(),
                payload: json!({"reason":"upstream_changed"}),
            });
        }
        if recover {
            self.dispatch_inbox(id.to_owned());
        }
        if permission_changed {
            // Another open page must not keep showing what the thread was allowed before.
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: id.into(),
                timestamp: now_rfc3339(),
                payload: json!({ "reason": "permission_changed" }),
            });
        }
        self.get_thread(id)
    }

    pub fn list_fork_turn_options(&self, id: &str) -> Result<Vec<ThreadForkTurnOptionDto>> {
        self.get_thread(id)?;
        Ok(self
            .load_turns_meta(id)?
            .into_iter()
            .enumerate()
            .map(|(index, turn)| ThreadForkTurnOptionDto {
                turn_id: turn.id,
                turn_index: u32::try_from(index + 1).unwrap_or(u32::MAX),
                started_at: turn.started_at,
                status: turn.status,
            })
            .collect())
    }

    pub async fn fork_thread(&self, id: &str) -> Result<ThreadDto> {
        self.fork_thread_at(id, "latest", None)
            .await
            .map(|(thread, _, _)| thread)
    }

    pub async fn fork_thread_at(
        &self,
        id: &str,
        mode: &str,
        requested_turn_id: Option<&str>,
    ) -> Result<(ThreadDto, Option<String>, Option<u32>)> {
        self.fork_thread_snapshot(id, mode, requested_turn_id, false)
            .await
    }

    /// `while_running`: a side chat forks a running thread at a completed turn
    /// without stopping it (docs/side-chats.md); a harness that cannot read its
    /// session during a turn refuses, and the caller hands history over instead.
    pub(crate) async fn fork_thread_snapshot(
        &self,
        id: &str,
        mode: &str,
        requested_turn_id: Option<&str>,
        while_running: bool,
    ) -> Result<(ThreadDto, Option<String>, Option<u32>)> {
        if !matches!(mode, "latest" | "turn") {
            bail!("mode must be latest or turn");
        }
        let detail = self.get_thread_detail(id, None).await?;
        if detail.thread.status == "running" && !(while_running && mode == "turn") {
            bail!("conflict: Cannot fork a thread while it is still running.");
        }
        let count = if mode == "turn" {
            let requested_turn_id = requested_turn_id
                .filter(|turn_id| !turn_id.trim().is_empty())
                .ok_or_else(|| anyhow!("turnId is required when mode is turn"))?;
            detail
                .turns
                .iter()
                .position(|turn| turn.id == requested_turn_id)
                .ok_or_else(|| anyhow!("The selected fork turn was not found."))?
                + 1
        } else {
            detail.turns.len()
        };
        let selected = detail.turns[..count].last();
        let through = selected.map(|turn| turn.id.clone());
        let index = selected.map(|_| u32::try_from(count).unwrap_or(u32::MAX));
        // Until the fork is saved, its session shares the source's process.
        let _harness = self.hold_harness(&detail.thread.id).await;
        if !while_running
            && Self::thread_harness_id(&detail.thread) == "deepseek"
            && (Self::dsh_needs_recovery(&detail.thread)
                || detail.turns[count.saturating_sub(1)..].iter().any(|turn| {
                    matches!(
                        turn.status.as_str(),
                        "failed" | "recovering" | "interrupted"
                    )
                }))
        {
            self.ensure_thread_profile(&detail.thread)?;
            ensure!(
                !self.live.lock().await.contains_key(id),
                "conflict: Cannot fork an active turn."
            );
            let fork = self.fork_portable_snapshot(&detail, count, None).await?;
            return Ok((fork, through, index));
        }
        let runtime = self.runtime(detail.thread.provider)?;
        let session = if detail.turns.is_empty() {
            self.ensure_thread_session(&self.get_thread(&detail.thread.id)?)
                .await?
        } else {
            detail
                .thread
                .provider_session_id
                .clone()
                .ok_or_else(|| anyhow!("thread has no provider session"))?
        };
        let session = self
            .resume_thread_session(
                &detail.thread,
                &session,
                Some(&detail.workspace.abs_path),
                HarnessLoadReason::Fork,
            )
            .await?;
        let caps = runtime.session_negotiated_caps(detail.thread.agent_id.as_deref(), &session);
        if !caps.branching.fork {
            if let Some(reason) = runtime.fork_unsupported_reason(&session) {
                bail!("{reason}");
            }
            bail!("this harness does not support session/fork");
        }
        let point = selected
            .map(|turn| crate::actor::ForkPoint {
                rollback_count: u32::try_from(detail.turns.len() - count).unwrap_or(u32::MAX),
                reply: fork_reply(&detail.turns, &turn.id),
            })
            .unwrap_or_default();
        let forked = self
            .with_thread_profile(Some(id), runtime.fork_session_at(&session, &point))
            .await?;
        let release_source = forked.release_source;
        let saved = self.persist_forked_thread(&detail, forked.session, count, through, index)?;
        self.host_thread_created(
            &saved.0,
            crate::host_hooks::ThreadOrigin::Fork {
                source_thread_id: detail.thread.id.clone(),
            },
        )
        .await?;
        self.announce_fork_load(&saved.0).await;
        if release_source {
            drop(_harness);
            self.release_fork_source(&detail.thread.id).await;
        }
        Ok(saved)
    }

    /// A Claude or Grok fork is served by its source's process until reloaded.
    /// The source's process holds the fork's only write handle (DSH), so the
    /// fork can load in its own process only once that one is released.
    async fn release_fork_source(&self, source: &str) {
        if let Err(error) = self.release_thread_harness(source, false, None).await {
            tracing::warn!(%error, thread = source, "could not release a fork's source harness");
        }
    }

    async fn announce_fork_load(&self, fork: &ThreadDto) {
        let (Some(session), Ok(runtime)) = (&fork.provider_session_id, self.runtime(fork.provider))
        else {
            return;
        };
        if runtime
            .loaded_sessions()
            .await
            .iter()
            .any(|loaded| session_ids_match(&loaded.session_id, session))
        {
            self.emit_loaded(&fork.id, HarnessLoadReason::Fork);
        }
    }

    fn persist_forked_thread(
        &self,
        detail: &ThreadDetailDto,
        forked: crate::actor::StartSessionResult,
        turn_count: usize,
        selected_turn_id: Option<String>,
        selected_turn_index: Option<u32>,
    ) -> Result<(ThreadDto, Option<String>, Option<u32>)> {
        let new_id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let title = format!("{} / fork", detail.thread.title);
        let catalog = self.model_pricing();
        let copied_turn_count = turn_count.min(detail.turns.len());
        // The fork owns copies of the files its copied prompts name, so they
        // outlive the source and the fork's own checks accept them.
        let renamed =
            self.copy_fork_attachments(detail, &detail.turns[..copied_turn_count], &new_id);
        let rename = |text: &str| attachment_lineage::rewrite_attachment_refs(text, &renamed);
        let saved = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let conn = &tx;
            conn.execute(
                "INSERT INTO threads(id, workspace_id, provider, agent_id, provider_session_id, source, title, model,
                    reasoning_effort, collaboration_mode, approval_mode, status, created_at, updated_at, sandbox_mode, fast_mode,
                    harness_protocol, profile_user_id, profile_generation)
                 VALUES (?1,?2,?3,?4,?5,'supervisor',?6,?7,?8,?11,?9,'idle',?10,?10,?12,?13,?14,?15,?16)",
                params![
                    new_id,
                    detail.thread.workspace_id,
                    detail.thread.provider.as_str(),
                    detail.thread.agent_id,
                    forked.provider_session_id,
                    title,
                    detail.thread.model,
                    detail.thread.reasoning_effort,
                    detail.thread.approval_mode,
                    now,
                    detail.thread.collaboration_mode,
                    detail.thread.sandbox_mode,
                    detail.thread.fast_mode,
                    detail.thread.harness_protocol,
                    // A fork reloads a session that lives in the source's profile.
                    detail.thread.profile_user_id,
                    detail.thread.profile_generation
                ],
            )?;
            let mut copied_turns = HashMap::new();
            for (ordinal, turn) in detail.turns.iter().take(turn_count).enumerate() {
                let new_turn_id = Uuid::new_v4().to_string();
                copied_turns.insert(turn.id.clone(), new_turn_id.clone());
                let display_prompt = turn
                    .items
                    .iter()
                    .find(|item| item.kind == "userMessage")
                    .map(|item| rename(&item.text));
                let display_prompt = display_prompt.as_deref();
                let (source_usage, source_pricing_model, source_pricing_tier): (
                    Option<String>,
                    Option<String>,
                    Option<String>,
                ) = conn
                    .query_row(
                        "SELECT token_usage_json, pricing_model_key, pricing_tier_key FROM thread_turns WHERE id=?1",
                        params![turn.id],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?
                    .unwrap_or((None, None, None));
                let mut usage_val = source_usage
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .or_else(|| turn.token_usage.clone());
                let (resolved_model, pricing_model_key, pricing_tier_key) =
                    crate::usage::resolve_persisted_turn_pricing(
                        usage_val.as_mut(),
                        turn.model.as_deref(),
                        source_pricing_model.as_deref(),
                        detail.thread.fast_mode,
                        source_pricing_tier.as_deref(),
                        &catalog,
                        turn.started_at.as_deref(),
                    );
                let token_usage_json = usage_val.as_ref().map(serde_json::to_string).transpose()?;
                conn.execute(
                    "INSERT INTO thread_turns(
                       id, thread_id, status, error, model, reasoning_effort,
                       token_usage_json, pricing_model_key, pricing_tier_key,
                       display_prompt, started_at, ordinal, completed_at, history_copy_of
                     ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
                    params![
                        new_turn_id,
                        new_id,
                        turn.status.as_str(),
                        turn.error,
                        resolved_model.as_deref().or(turn.model.as_deref()),
                        turn.reasoning_effort,
                        token_usage_json,
                        pricing_model_key,
                        pricing_tier_key,
                        display_prompt,
                        turn.started_at,
                        ordinal as i64 + 1,
                        turn.completed_at,
                        turn.id
                    ],
                )?;
                conn.execute("UPDATE thread_turns SET provider=?2,agent_id=?3,profile_user_id=(SELECT profile_user_id FROM thread_turns WHERE id=?4) WHERE id=?1",params![new_turn_id,turn.provider.map(Provider::as_str),turn.agent_id,turn.id])?;
                upsert_legacy_turn_metadata(
                    conn,
                    &new_id,
                    &new_turn_id,
                    turn.model.as_deref(),
                    turn.reasoning_effort.as_deref(),
                    display_prompt,
                    turn.started_at.as_deref(),
                    &now,
                )?;
                for item in &turn.items {
                    let mut copied = item.clone();
                    copied.source_turn_id = Some(new_turn_id.clone());
                    if copied.kind == "userMessage" && !renamed.is_empty() {
                        copied.text = rename(&copied.text);
                        copied.preview_text = copied.preview_text.as_deref().map(rename);
                        copied.detail_text = copied.detail_text.as_deref().map(rename);
                    }
                    HistoryWrite::Insert.save(conn, &new_id, &new_turn_id, &copied, &now, &now)?;
                }
            }
            handoff::copy_switch_entries(conn, detail, &new_id, &copied_turns, selected_turn_id.as_deref())?;
            crate::interaction::template_prompt::copy_to_fork(conn, &detail.thread.id, &new_id, &copied_turns)?;
            tx.commit()?;
            Ok(())
        });
        if let Err(error) = saved {
            if !renamed.is_empty() {
                self.discard_fork_attachments(&detail.workspace.abs_path, &new_id);
            }
            return Err(error);
        }
        Ok((
            self.get_thread(&new_id)?,
            selected_turn_id,
            selected_turn_index,
        ))
    }

    pub async fn compact_thread(
        &self,
        id: &str,
    ) -> Result<(ThreadDto, Option<ThreadHistoryItemDto>)> {
        let _harness = self.hold_harness(id).await;
        let thread = self.get_thread(id)?;
        self.ensure_thread_profile(&thread)?;
        let session = thread
            .provider_session_id
            .clone()
            .ok_or_else(|| anyhow!("thread has no provider session"))?;
        anyhow::ensure!(
            thread.active_turn_id.is_none(),
            "conflict: The session is busy."
        );
        let turn: Option<String> = self.db.with(|conn| {
            let query =
                "SELECT id FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal DESC LIMIT 1";
            Ok(conn.query_row(query, [id], |row| row.get(0)).optional()?)
        })?;
        let runtime = self.runtime(thread.provider)?;
        runtime
            .compact_session(&session, id, self.bus.clone())
            .await?;
        // Compaction can drop the context; the next turn delivers it again.
        self.db.set_kv(&harness_context_key(id), "")?;
        // Attach to the preceding turn, without creating an extra user prompt,
        // billing record or a turn that can be resumed/forked.
        let item = turn.map(|turn_id| {
            let now = now_rfc3339();
            let item = ThreadHistoryItemDto {
                id: format!("manual-compact:{}", Uuid::new_v4()),
                kind: pockymoe_protocol::ThreadItemKind::ContextCompaction,
                text: "Context compacted".into(),
                status: Some("completed".into()),
                source_turn_id: Some(turn_id.clone()),
                created_at: Some(now.clone()),
                preview_text: None,
                detail_text: None,
                artifact: None,
                sequence: None,
                extra: Default::default(),
            };
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadItemCompleted,
                thread_id: id.into(),
                timestamp: now,
                payload: json!({"turnId":turn_id,"item":item}),
            });
            item
        });
        let agent = thread
            .agent_id
            .as_deref()
            .unwrap_or(thread.provider.as_str());
        if agent == "claude" {
            if let Ok(Some(snapshot)) = runtime.inspect_context(&session, "summary").await {
                crate::context_inspection::emit(
                    &self.context_inspection,
                    &session,
                    id,
                    &self.bus,
                    snapshot,
                );
            }
        }
        let updated = self.get_thread(id)?;
        if updated.context_usage == thread.context_usage && updated.active_turn_id.is_none() {
            // No new measurement. Don't resurrect the previous turn's usage.
            self.context_inspection.invalidate(&session);
            let now = now_rfc3339();
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadContextUpdated,
                thread_id: id.into(), timestamp: now.clone(),
                payload: json!({"contextUsage":{"availability":"unavailable","updatedAt":now,
                    "tokensInContextWindow":null,"modelContextWindow":null,"remainingPercent":null}}),
            });
            return Ok((self.get_thread(id)?, item));
        }
        Ok((updated, item))
    }

    /// Whether this harness session already holds the Pockymoe context.
    /// A restarted or resumed process replays its history, so this survives
    /// processes; a new session ID (new thread session, fork) starts over.
    fn harness_context_delivered(&self, thread_id: &str, session_id: &str) -> bool {
        self.db
            .get_kv(&harness_context_key(thread_id))
            .ok()
            .flatten()
            .is_some_and(|delivered| delivered == harness_context_marker(session_id))
    }

    pub async fn resume_thread(self: &Arc<Self>, id: &str) -> Result<ThreadDetailDto> {
        let state = self.clone();
        let id = id.to_string();
        // Reconnection and accepted work belong to the Supervisor. A browser or
        // relay request timing out must not drop an owned backend operation.
        tokio::spawn(async move {
            state.reconnect_thread(&id).await?;
            let detail = state.get_thread_detail_view(&id, Some(3), true).await?;
            let maintenance_pending = state.db.with(|conn| Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_pending_steers WHERE thread_id=?1 AND delivery='update-resume')",
                [&id], |r| r.get::<_, bool>(0),
            )?))?;
            if maintenance_pending {
                state.spawn_update_recovery_for(Some(&id));
            } else {
                state.dispatch_inbox(id);
            }
            Ok(detail)
        })
        .await?
    }

    async fn reconnect_thread(&self, id: &str) -> Result<()> {
        let harness = self.hold_harness(id).await;
        let thread = self.get_thread(id)?;
        self.refresh_import(&thread).await?;
        let cwd = self.session_cwd(&thread);
        if let Some(session) = &thread.provider_session_id {
            let runtime = self.runtime(thread.provider)?;
            let resume = self.resume_thread_session(
                &thread,
                session,
                cwd.as_deref(),
                HarnessLoadReason::Resume,
            );
            let agent = thread.agent_id.as_deref().unwrap_or_default();
            let session = if thread.source == "local_provider_import"
                && !matches!(agent, "claude" | "grok" | "codex")
                && thread.profile_user_id.is_none()
                && thread.active_turn_id.is_none()
            {
                let capture =
                    crate::acp::replay::Capture::new(crate::import_id::raw_session_id(session));
                let resumed = crate::acp::replay::IMPORT
                    .scope(capture.clone(), resume)
                    .await?;
                self.persist_imported_turns(id, &capture.finish(agent)?)?;
                resumed
            } else {
                resume.await?
            };
            runtime
                .apply_session_settings(
                    &session,
                    SessionSettings {
                        model: thread.model.clone(),
                        effort: thread.reasoning_effort.clone(),
                        sandbox_mode: thread.sandbox_mode.clone(),
                        collaboration_mode: Some(thread.collaboration_mode.clone()),
                        approval_mode: Some(thread.approval_mode.clone()),
                        performance_mode: thread.fast_mode.then_some(true),
                    },
                )
                .await?;
        }
        drop(harness);
        self.settle_reconnected_execution(id).await
    }

    /// Where a thread's attachments go: under the directory its harness runs in,
    /// which is what `./.temp/threads/...` in the prompt is relative to.
    pub fn prompt_attachment_dir(&self, thread_id: &str) -> Result<PromptAttachmentDir> {
        let thread = self.get_thread(thread_id)?;
        let root = PathBuf::from(
            self.session_cwd(&thread)
                .ok_or_else(|| anyhow!("The thread's workspace no longer exists."))?,
        );
        let dir = root.join(".temp").join("threads").join(thread_id);
        Ok(PromptAttachmentDir { root, dir })
    }

    pub fn prepare_prompt_attachments(
        &self,
        thread_id: &str,
        prompt: &str,
        attachments: Vec<UploadedPromptAttachment>,
    ) -> Result<String> {
        if attachments.is_empty() {
            return Ok(prompt.to_string());
        }
        let target = self.prompt_attachment_dir(thread_id)?;
        target.ensure()?;
        let PromptAttachmentDir { root, dir } = &target;
        // Uploads land inside the workspace even when a link inside it points out.
        let inside = |path: &std::path::Path| {
            crate::files::assert_within(root, path)
                .map_err(|_| anyhow!("Attachments must stay inside the workspace."))
        };
        let mut rewritten = prompt.to_string();
        for attachment in attachments {
            if !rewritten.contains(&attachment.placeholder) {
                bail!(
                    "Prompt is missing attachment placeholder {}.",
                    attachment.placeholder
                );
            }
            let safe = sanitize_file_name(&attachment.original_name);
            std::fs::write(inside(&dir.join(&safe))?, &attachment.bytes)?;
            let rel = format!("./.temp/threads/{thread_id}/{safe}");
            let token = if attachment.kind == "photo" {
                format!("[PHOTO {rel}]")
            } else {
                format!("[FILE {rel}]")
            };
            rewritten = rewritten.replace(&attachment.placeholder, &token);
        }
        Ok(rewritten)
    }

    /// Goal set/resume in codex-acp can execute a complete model turn. Admit it
    /// like a prompt, returning after durable history rather than model completion.
    pub async fn submit_thread_goal(
        self: &Arc<Self>,
        id: &str,
        objective: Option<String>,
        status: Option<String>,
        token_budget: Option<Option<u64>>,
        sender: Option<pockymoe_protocol::MessageSenderDto>,
    ) -> Result<Value> {
        if objective.as_deref().is_some_and(|s| s.trim().is_empty()) {
            bail!("objective must not be empty");
        }
        self.ensure_thread_profile(&self.get_thread(id)?)?;
        if token_budget == Some(Some(0)) {
            bail!("tokenBudget must be positive");
        }
        if status.as_deref().is_some_and(|s| {
            !matches!(
                s,
                "active" | "paused" | "budgetLimited" | "complete" | "terminated"
            )
        }) {
            bail!("invalid goal status");
        }
        if objective.is_none() && status.as_deref() != Some("active") {
            return self
                .thread_goal(id, objective, status, token_budget, false)
                .await;
        }
        let harness = self.hold_harness(id).await;
        let thread = self.get_thread(id)?;
        let runtime = self.runtime(thread.provider)?;
        let session = self.ensure_thread_session(&thread).await?;
        let session = if !runtime.session_loaded(&session) {
            let cwd = self.session_cwd(&thread);
            self.resume_thread_session(&thread, &session, cwd.as_deref(), HarnessLoadReason::Turn)
                .await?
        } else {
            session
        };
        let session = session.as_str();
        let argument = objective.as_deref().unwrap_or("resume").trim();
        // A recipient's new objective carries the guardrail inside the command,
        // which must stay first; stored and shown goals drop it again.
        let wire_argument = match (&sender, objective.is_some()) {
            (Some(sender), true) => format!(
                "{} {argument}",
                thread_summary::recipient_guardrail(&serde_json::to_value(sender)?)
            ),
            _ => argument.to_string(),
        };
        let Some(wire_prompt) = runtime.goal_prompt(session, &wire_argument).await? else {
            return self
                .thread_goal(id, objective, status, token_budget, false)
                .await;
        };
        if objective.is_some()
            && (matches!(
                argument.to_ascii_lowercase().as_str(),
                "pause" | "resume" | "clear"
            ) || argument.chars().count() > 4000)
        {
            bail!("Use a descriptive goal objective of at most 4000 characters");
        }
        self.ensure_prompt_allowed(&thread)?;
        if thread.status == "running" {
            bail!("conflict: Pause or interrupt the current turn before starting a goal");
        }
        let objective = objective
            .or_else(|| self.stored_goal(id).ok().flatten().map(|g| g.objective))
            .ok_or_else(|| anyhow!("No goal to resume"))?;
        let (accepted, acknowledgement) = tokio::sync::oneshot::channel();
        let submission = GoalSubmission {
            wire_prompt,
            goal: GoalState {
                objective: objective.clone(),
                status: "active".into(),
                tokens_used: 0,
                time_used_seconds: 0,
            },
            token_budget,
            accepted,
            sender,
        };
        let background = self.clone();
        drop(harness);
        let task = tokio::spawn(async move {
            background
                .run_turn(
                    thread,
                    objective,
                    None,
                    None,
                    Vec::new(),
                    None,
                    Some(submission),
                )
                .await
        });
        match tokio::time::timeout(std::time::Duration::from_secs(20), acknowledgement).await {
            Ok(Ok(())) => Ok(json!({"goal": self.stored_goal(id)?})),
            Ok(Err(_)) => {
                task.await.map_err(|e| anyhow!(e))??;
                bail!("Goal was not accepted")
            }
            Err(_) => {
                // The acknowledgement only waits for preflight, not the model.
                task.abort();
                let _ = task.await;
                bail!("Goal startup timed out; retry after reconnecting the thread")
            }
        }
    }

    pub async fn thread_goal(
        &self,
        id: &str,
        objective: Option<String>,
        status: Option<String>,
        token_budget: Option<Option<u64>>,
        clear: bool,
    ) -> Result<serde_json::Value> {
        let _harness = self.hold_harness(id).await;
        let thread = self.get_thread(id)?;
        self.ensure_thread_profile(&thread)?;
        // None until the first prompt when an unsaved first session was released.
        let session = thread.provider_session_id.clone();
        let runtime = self.runtime(thread.provider)?;
        if clear {
            if let Some(session) = &session {
                runtime
                    .set_goal(session, None, Some("clear".into()))
                    .await?;
            }
            self.delete_stored_goal(id)?;
            return Ok(json!({ "cleared": true, "goalHistory": [] }));
        }
        if objective
            .as_deref()
            .is_some_and(|objective| objective.trim().is_empty())
        {
            bail!("objective must not be empty");
        }
        if status.as_deref().is_some_and(|status| {
            !matches!(
                status,
                "active" | "paused" | "budgetLimited" | "complete" | "terminated"
            )
        }) {
            bail!("invalid goal status");
        }
        if token_budget == Some(Some(0)) {
            bail!("tokenBudget must be positive");
        }

        let stored = self.stored_goal(id)?;
        let updates_goal = objective.is_some() || status.is_some() || token_budget.is_some();
        let runtime_goal = match &session {
            Some(session) if objective.is_some() || status.is_some() => {
                runtime.set_goal(session, objective, status.clone()).await?
            }
            Some(session) => runtime.get_goal(session).await?,
            None if objective.is_some() || status.is_some() => {
                bail!("conflict: Send the thread's first prompt before changing its goal")
            }
            None => None,
        };
        let runtime_goal = runtime_goal.or_else(|| {
            stored.as_ref().map(|goal| GoalState {
                objective: goal.objective.clone(),
                status: goal.status.clone(),
                tokens_used: u32::try_from(goal.tokens_used).unwrap_or(u32::MAX),
                time_used_seconds: u32::try_from(goal.time_used_seconds).unwrap_or(u32::MAX),
            })
        });
        let goal = if let Some(runtime_goal) = runtime_goal {
            if updates_goal {
                Some(self.updated_goal_snapshot(
                    id,
                    runtime_goal,
                    status.as_deref(),
                    token_budget,
                )?)
            } else {
                self.goal_snapshot(id, Some(runtime_goal))?
            }
        } else {
            None
        };
        Ok(json!({ "goal": goal }))
    }

    pub async fn respond_request(
        self: &Arc<Self>,
        id: &str,
        request_id: &str,
        allow: bool,
        answer: Option<&str>,
        sender: Option<&pockymoe_protocol::MessageSenderDto>,
    ) -> Result<ThreadDetailDto> {
        if allow && crate::auto_review::parse_request_id(request_id).is_some() {
            self.allow_refused_action(id, request_id, answer, sender)
                .await?;
        } else {
            self.settle_request(id, request_id, allow, answer, None, sender)
                .await?;
        }
        self.get_thread_detail_view(id, Some(3), true).await
    }

    async fn settle_request(
        &self,
        id: &str,
        request_id: &str,
        allow: bool,
        answer: Option<&str>,
        message: Option<&str>,
        sender: Option<&pockymoe_protocol::MessageSenderDto>,
    ) -> Result<()> {
        let thread = self.get_thread(id)?;
        let runtime = self.runtime(thread.provider)?;
        let Some(request) = runtime
            .pending_requests(id)
            .await
            .into_iter()
            .find(|request| request.id == request_id)
        else {
            bail!(crate::actor::REQUEST_GONE);
        };
        runtime
            .respond_permission(request_id, allow, answer)
            .await?;
        // The harness has the answer; a record that cannot be written must not
        // tell the person that it did not get through.
        if let Err(error) =
            self.record_answered_request(&thread, &request, allow, answer, message, sender)
        {
            tracing::warn!(thread_id = id, %error, "could not record an answered request");
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadRequestResolved,
            thread_id: id.into(),
            timestamp: now_rfc3339(),
            payload: json!({ "requestId": request_id }),
        });
        Ok(())
    }

    /// Refuse a request and say what to do instead. The words are the person's
    /// next message: saved before the refusal goes out, so they are never lost,
    /// then steered into the turn that asked. Where the harness takes no input
    /// mid-turn, or the refusal ended the turn, they start the next one.
    pub async fn refuse_request(
        self: &Arc<Self>,
        id: &str,
        request_id: &str,
        message: &str,
        sender: Option<&pockymoe_protocol::MessageSenderDto>,
    ) -> Result<ThreadDetailDto> {
        let runtime = self.runtime(self.get_thread(id)?.provider)?;
        ensure!(
            runtime
                .pending_requests(id)
                .await
                .iter()
                .any(|request| request.id == request_id),
            crate::actor::REQUEST_GONE
        );
        let saved = self
            .save_prompt(
                id,
                &SendThreadPromptInput {
                    prompt: message.trim().into(),
                    client_request_id: None,
                    model: None,
                    reasoning_effort: None,
                    collaboration_mode: None,
                    images: Vec::new(),
                },
                sender,
            )
            .await?;
        self.keep_after_refusal(&saved)?;
        if let Err(error) = self
            .settle_request(id, request_id, false, None, Some(message.trim()), sender)
            .await
        {
            let _ = self.cancel_pending_steer(id, &saved).await;
            return Err(error);
        }
        if let Err(error) = self.steer_pending_prompt(id, &saved).await {
            tracing::info!(thread_id = id, %error, "a refusal's message waits for the next turn");
        }
        self.dispatch_inbox(id.into());
        self.get_thread_detail_view(id, Some(3), true).await
    }

    /// Marks the running threads of a list that wait for a person.
    pub async fn mark_pending_requests(&self, threads: &mut [ThreadDto]) {
        for thread in threads.iter_mut().filter(|t| t.status == "running") {
            let Ok(runtime) = self.runtime(thread.provider) else {
                continue;
            };
            let requests = runtime.pending_requests(&thread.id).await;
            thread.pending_request = requests
                .iter()
                .min_by(|a, b| a.created_at.cmp(&b.created_at))
                .map(|first| answered_requests::waiting(first, requests.len()));
        }
    }

    pub fn active_turn_count(&self) -> u32 {
        // Health probes need neither thread metadata nor harness session state.
        // Ask the host about visibility only after releasing the database lock.
        let ids = self
            .db
            .with(|conn| {
                let mut query = conn.prepare_cached(RUNNING_THREAD_IDS)?;
                let ids = query
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(ids)
            })
            .unwrap_or_default();
        let host = self.thread_host.get();
        ids.iter()
            .filter(|id| host.is_none_or(|h| h.visible(id)))
            .count() as u32
    }

    pub async fn list_models(
        &self,
        provider: Provider,
        agent_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>> {
        self.list_models_for_session(provider, agent_id, None, cwd)
            .await
    }

    pub async fn list_models_for_session(
        &self,
        provider: Provider,
        agent_id: Option<&str>,
        session_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>> {
        let runtime = self.runtime(provider)?;
        let discovered = match session_id {
            Some(session_id) => runtime.session_models(agent_id, session_id, cwd).await,
            None => runtime.list_models(agent_id, cwd).await,
        };
        let key = agent_id.unwrap_or(if provider == Provider::Acp {
            "codex"
        } else {
            provider.as_str()
        });
        let include_sources = Self::offers_thread_sources(key);
        let models = match discovered {
            Ok(models) => models,
            Err(_)
                if include_sources
                    && crate::upstreams::connections::has_thread_sources(
                        &crate::upstreams::directory(&self.config.database_url),
                        key,
                    ) =>
            {
                Vec::new()
            }
            Err(error) => return Err(error),
        };
        let models = self.prepare_models(provider, agent_id, models, include_sources)?;
        if session_id.is_none() && crate::interaction::launch_profile().is_none() {
            if let Err(error) = self.remember_models(key, cwd, &models) {
                tracing::warn!(%error, agent = key, "could not remember a model list");
            }
        }
        Ok(models)
    }

    fn prepare_models(
        &self,
        provider: Provider,
        agent_id: Option<&str>,
        mut models: Vec<ModelOptionDto>,
        include_sources: bool,
    ) -> Result<Vec<ModelOptionDto>> {
        // Relay-owned LiteLLM metadata supplies stable names and per-model
        // effort choices when a harness only exposes opaque model ids.
        self.enrich_model_options(&mut models);
        let key = agent_id.unwrap_or_else(|| match provider {
            Provider::Acp | Provider::Codex => "codex",
            Provider::Claude => "claude",
            Provider::Opencode => "opencode",
        });
        let harness = key.strip_prefix("acp:").unwrap_or(key);
        if matches!(harness, "codex" | "claude" | "grok" | "gemini" | "deepseek") {
            let root = crate::upstreams::directory(&self.config.database_url);
            if let Some(profile) =
                crate::upstreams::active_profile(&root, harness)?.filter(|p| !p.models.is_empty())
            {
                if harness == "deepseek" {
                    let provider = crate::upstreams::selected_provider(&profile);
                    models.retain_mut(|model| {
                        let Ok([owner, id]) = serde_json::from_str::<[String; 2]>(&model.model)
                        else {
                            return true;
                        };
                        if owner != provider {
                            return true;
                        }
                        if let Some(found) = profile.models.iter().find(|entry| entry.id == id) {
                            model.context_window = found.context_window;
                            if profile.curated {
                                let mut option = found.option(&profile, Some(model));
                                option.model = model.model.clone();
                                option.id = model.id.clone();
                                *model = option;
                            }
                            return true;
                        }
                        !profile.curated
                    });
                } else {
                    models = profile
                        .models
                        .iter()
                        .map(|entry| {
                            let previous = models.iter().find(|model| model.model == entry.id);
                            let mut option = entry.option(&profile, previous);
                            if option.input.is_empty() {
                                option.input = previous
                                    .map(|model| model.input.clone())
                                    .unwrap_or_default();
                            }
                            option
                        })
                        .collect();
                }
            }
        }
        if include_sources {
            thread_sources::append_models(
                &crate::upstreams::directory(&self.config.database_url),
                key,
                &self.model_pricing(),
                &mut models,
            )?;
        }
        let mut names: Value = self
            .db
            .get_kv("model_display_names")?
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(json!({}));
        for model in &models {
            names[&model.id] = json!(model.display_name);
            names[&model.model] = json!(model.display_name);
        }
        self.db.set_kv("model_display_names", &names.to_string())?;
        Ok(models)
    }

    pub async fn list_agents(&self, provider: Provider) -> Result<Vec<ModelOptionDto>> {
        self.runtime(provider)?.list_agents().await
    }

    pub async fn capabilities(
        &self,
        provider: Provider,
        agent_id: Option<&str>,
    ) -> Result<AgentCapabilitySnapshotDto> {
        self.runtime(provider)?.capabilities(agent_id).await
    }

    /// With `load` false, a thread without a harness gets the provider's
    /// capabilities and no process is started.
    pub async fn thread_capabilities(
        &self,
        id: &str,
        load: bool,
    ) -> Result<AgentCapabilitySnapshotDto> {
        // Read after the gate: a release may just have forgotten the session.
        let _harness = if load {
            Some(self.hold_harness(id).await)
        } else {
            None
        };
        let thread = self.get_thread(id)?;
        let runtime = self.runtime(thread.provider)?;
        let portable =
            Self::dsh_needs_recovery(&thread) && !self.live.lock().await.contains_key(id);
        let mut session_id = thread.provider_session_id.clone();
        if let (true, Some(session)) = (load, session_id.as_deref()) {
            let cwd = self.session_cwd(&thread);
            match self
                .resume_thread_session(&thread, session, cwd.as_deref(), HarnessLoadReason::View)
                .await
            {
                Ok(resumed) => {
                    session_id = Some(resumed);
                    self.settle_auto_approval(id).await?;
                }
                Err(error) if portable && !error.to_string().starts_with("conflict:") => {
                    self.ensure_thread_profile(&thread)?;
                    tracing::info!(
                        thread = id,
                        "DSH could not load; offering a fork from saved history"
                    );
                }
                Err(error) => return Err(error),
            }
        }
        let mut snapshot = if let Some(session) = session_id.as_deref() {
            runtime
                .session_capabilities(thread.agent_id.as_deref(), session)
                .await?
        } else {
            runtime.capabilities(thread.agent_key().as_deref()).await?
        };
        if portable {
            if let Some(caps) = snapshot.effective_capabilities.as_mut() {
                caps.branching.fork = true;
                caps.branching.fork_at = true;
            }
        }
        Ok(snapshot)
    }

    pub async fn harness_catalog(
        &self,
        provider: Provider,
        agent_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<serde_json::Value> {
        let mut catalog = self
            .runtime(provider)?
            .harness_catalog(agent_id, cwd)
            .await?;
        if catalog["models"].is_array() {
            let models = serde_json::from_value(catalog["models"].take())?;
            let key = agent_id.unwrap_or(if provider == Provider::Acp {
                "codex"
            } else {
                provider.as_str()
            });
            catalog["models"] = json!(self.prepare_models(
                provider,
                agent_id,
                models,
                Self::offers_thread_sources(key),
            )?);
        }
        Ok(catalog)
    }

    /// Typed harness-panel action for the thread's live session.
    pub async fn thread_harness_action(
        &self,
        id: &str,
        action: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let _harness = self.hold_harness(id).await;
        let thread = self.get_thread(id)?;
        let runtime = self.runtime(thread.provider)?;
        let session = self.ensure_thread_session(&thread).await?;
        let session = session.as_str();
        let cwd = self.session_cwd(&thread);
        let session = self
            .resume_thread_session(&thread, session, cwd.as_deref(), HarnessLoadReason::View)
            .await?;
        runtime.harness_action(&session, action).await
    }

    /// The thread harness's live MCP servers (owner only; see access.rs).
    /// Loads the session for viewing when it is not loaded, like the harness
    /// panel; a harness that cannot report gives an empty list.
    pub async fn thread_mcp_servers(&self, id: &str) -> Result<serde_json::Value> {
        let thread = self.get_thread(id)?;
        let runtime = self.runtime(thread.provider)?;
        if !runtime
            .negotiated_caps(thread.agent_key().as_deref())
            .management
            .mcp_status
        {
            return Ok(serde_json::json!({ "servers": [] }));
        }
        let _harness = self.hold_harness(id).await;
        let session = self.ensure_thread_session(&thread).await?;
        let cwd = self.session_cwd(&thread);
        let session = self
            .resume_thread_session(
                &thread,
                session.as_str(),
                cwd.as_deref(),
                HarnessLoadReason::View,
            )
            .await?;
        Ok(runtime
            .mcp_servers(&session)
            .await?
            .unwrap_or_else(|| serde_json::json!({ "servers": [] })))
    }

    pub async fn install(
        &self,
        provider: Provider,
        agent_id: Option<&str>,
    ) -> Result<AgentBackendDto> {
        self.runtime(provider)?.install(agent_id).await
    }
}

/// Maps `TURN_META_COLUMNS` (in order) to a turn without items.
fn turn_meta_row(row: &rusqlite::Row<'_>, catalog: &Value) -> rusqlite::Result<ThreadTurnDto> {
    let stored_usage = row
        .get::<_, Option<String>>(5)?
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let model = row.get::<_, Option<String>>(3)?;
    let pricing_model = crate::usage::prefer_concrete_model(
        row.get::<_, Option<String>>(8)?.as_deref(),
        model.as_deref(),
    );
    let tier = row.get::<_, Option<String>>(9)?;
    let price_estimate = stored_usage.as_ref().and_then(|usage| {
        crate::usage::estimate_price_with_catalog(
            usage,
            pricing_model.as_deref(),
            tier.as_deref(),
            catalog,
            row.get::<_, String>(6).ok().as_deref(),
        )
    });
    Ok(ThreadTurnDto {
        provider: row
            .get::<_, Option<String>>(11)?
            .and_then(|p| serde_json::from_value(json!(p)).ok()),
        agent_id: row.get(12)?,
        origin: Some(row.get(10)?),
        id: row.get(0)?,
        started_at: row.get(6)?,
        completed_at: row.get(7)?,
        status: row.get::<_, String>(1)?.into(),
        error: row.get(2)?,
        model,
        reasoning_effort: row.get(4)?,
        token_usage: stored_usage
            .as_ref()
            .and_then(crate::usage::public_usage)
            .or(stored_usage),
        price_estimate,
        has_deferred_items: None,
        deferred_item_count: None,
        earlier_item_count: None,
        activity: None,
        answered_requests: row
            .get::<_, Option<String>>(13)?
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default(),
        items: Vec::new(),
    })
}

/// Turn metadata columns read by [`turn_meta_row`].
const TURN_META_COLUMNS: &str = "id, status, error, model, reasoning_effort, token_usage_json, started_at, completed_at, pricing_model_key, pricing_tier_key, origin, provider, agent_id, \
    (SELECT json_group_array(json(r.note)) FROM thread_answered_requests r WHERE r.turn_id=id)";

fn normalize_imported_turns(turns: &mut [ThreadTurnDto]) {
    for turn in turns {
        let mut seen_messages = HashSet::new();
        turn.items.retain_mut(|item| {
            if item.kind == "userMessage" {
                let Some(text) = crate::local_sessions::sanitize_codex_user_text(&item.text) else {
                    return false;
                };
                item.text = text;
            }
            if let Some(key) = crate::local_sessions::message_key(item) {
                return seen_messages.insert(key);
            }
            true
        });
        for (sequence, item) in turn.items.iter_mut().enumerate() {
            item.sequence = Some(sequence as i64);
        }
    }
}

fn is_workspace_name(value: &str) -> bool {
    !Path::new(value).is_absolute()
        && value != "."
        && value != ".."
        && value.chars().enumerate().all(|(index, ch)| {
            if index == 0 {
                ch.is_ascii_alphanumeric()
            } else {
                ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')
            }
        })
        && (1..=128).contains(&value.len())
}

fn infer_git_repo_name(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/').trim_end_matches(".git");
    let name = trimmed
        .rsplit(['/', ':'])
        .find(|part| !part.is_empty())
        .unwrap_or("repo");
    if name.is_empty() {
        "repo".into()
    } else {
        name.into()
    }
}

fn sanitize_file_name(name: &str) -> String {
    let basename = std::path::Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "attachment".into());
    let extension = Path::new(&basename)
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| {
            value
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .take(15)
                .collect::<String>()
        })
        .filter(|value| !value.is_empty());
    let stem = Path::new(&basename)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("attachment");
    let cleaned: String = stem
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '-'
            }
        })
        .collect();
    let stem = cleaned.trim_matches('-');
    let stem = if stem.is_empty() { "attachment" } else { stem };
    let suffix = &Uuid::new_v4().to_string()[..8];
    match extension {
        Some(extension) => format!("{stem}-{suffix}.{extension}"),
        None => format!("{stem}-{suffix}"),
    }
}

/// How deep an agent-spawned chain may go. A root is 0, so this permits a thread
/// to delegate, and its delegate to delegate once more. Bounding it keeps a
/// misbehaving agent from opening an unbounded chain of live harness sessions.
pub const MAX_LINEAGE_DEPTH: i64 = 3;

/// Unfinished agent threads permitted beneath one lineage root. Matches the
/// concurrent-subagent limit Claude Code documents, and like that limit it is a hard
/// refusal rather than a queue: backpressure belongs with the agent deciding to
/// delegate, not in a scheduler holding half-started harness sessions open.
pub const MAX_OPEN_AGENT_THREADS: i64 = 20;

/// Detached threads (`thread create --detach`) one lineage may create per hour,
/// counted over every thread in the creator's lineage. A detached thread is its
/// own root, outside the caps above, so this is what bounds a looping agent.
pub const MAX_DETACHED_PER_HOUR: i64 = 10;

pub(crate) struct Lineage {
    pub parent: Option<String>,
    pub root: Option<String>,
    pub depth: i64,
}

impl Supervisor {
    /// Resolves a new thread's place in the tree from its parent. The root is copied
    /// from the parent (or *is* the parent, when the parent is itself a root), so the
    /// write costs one lookup and grouping never needs a recursive walk.
    pub(crate) fn resolve_lineage(&self, parent: Option<&str>) -> Result<Lineage> {
        let Some(parent) = parent.filter(|value| !value.trim().is_empty()) else {
            return Ok(Lineage {
                parent: None,
                root: None,
                depth: 0,
            });
        };
        let (root, depth): (Option<String>, i64) = self.db.with(|conn| {
            conn.query_row(
                "SELECT root_thread_id, lineage_depth FROM threads WHERE id=?1",
                params![parent],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("parent thread not found"))
        })?;
        let depth = depth + 1;
        anyhow::ensure!(
            depth <= MAX_LINEAGE_DEPTH,
            "agent thread nesting is limited to {MAX_LINEAGE_DEPTH} levels; \
             delegate from the root thread instead of chaining deeper"
        );
        // A root stores NULL for its own root, so descendants of a root anchor on
        // the parent id itself.
        let root = root.unwrap_or_else(|| parent.to_string());
        let open = self.open_agent_threads(&root)?;
        anyhow::ensure!(
            open < MAX_OPEN_AGENT_THREADS,
            "this thread already has {open} unfinished agent threads, which is the \
             limit of {MAX_OPEN_AGENT_THREADS}. Do not retry: creating another will \
             fail the same way. Close delegates whose work you have collected with \
             `pockymoe thread close NAME`, wait for running ones, or reuse an idle \
             peer instead of creating more."
        );
        Ok(Lineage {
            root: Some(root),
            parent: Some(parent.to_string()),
            depth,
        })
    }

    /// Whether `creator` may start a detached thread (`thread create --detach`).
    /// A detached thread escapes its creator's depth and open-thread caps, so it
    /// has a budget of its own, and it cannot be used to leave an isolated
    /// environment or to chain detached lineages without bound.
    pub(crate) fn ensure_detach_allowed(&self, creator: &str) -> Result<()> {
        let thread = self.get_thread(creator)?;
        let root = thread.root_thread_id.clone().unwrap_or(thread.id.clone());
        let (root_detached, recent): (bool, i64) = self.db.with(|conn| {
            // Started with --detach here, or by an agent of another device.
            let root_detached = conn
                .query_row(
                    "SELECT created_by_thread_id IS NOT NULL OR EXISTS(SELECT 1 FROM kv
                         WHERE key='peer:origin:'||?1 AND json_extract(value,'$.threadId') IS NOT NULL
                           AND NOT EXISTS(SELECT 1 FROM kv l WHERE l.key='peer:lineage:'||?1))
                     FROM threads WHERE id=?1",
                    [&root],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(false);
            let since = (chrono::Utc::now() - chrono::Duration::hours(1))
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let recent: i64 = conn.query_row(
                "SELECT COUNT(*) FROM threads
                 WHERE created_by_thread_id IN (SELECT id FROM threads WHERE id=?1 OR root_thread_id=?1)
                   AND created_at >= ?2",
                params![root, since],
                |row| row.get(0),
            )?;
            // Detached threads on other devices count too.
            conn.execute(
                "DELETE FROM kv WHERE key GLOB 'peer:detached:*' AND value < ?1",
                [&since],
            )?;
            let elsewhere: i64 = conn.query_row(
                "SELECT COUNT(*) FROM kv WHERE key GLOB ?1",
                [format!("peer:detached:{root}:*")],
                |row| row.get(0),
            )?;
            Ok((root_detached, recent + elsewhere))
        })?;
        ensure!(
            !root_detached,
            "forbidden: this lineage was itself started with --detach and cannot detach \
             again; create a child thread instead"
        );
        ensure!(
            recent < MAX_DETACHED_PER_HOUR,
            "conflict: this lineage created {recent} detached threads in the last hour, which \
             is the limit of {MAX_DETACHED_PER_HOUR}. Do not retry now: creating another will \
             fail the same way. Reuse a detached thread you already started (send it more \
             work), or create a child thread instead."
        );
        Ok(())
    }

    /// Counts a detached thread about to be created on another device against
    /// the same budget, or refuses it. A request that is repeated until it is
    /// done names its `request` and counts once. Returns what it took, for
    /// `return_remote_detach`.
    pub fn take_remote_detach(
        &self,
        creator: &str,
        request: Option<&str>,
    ) -> Result<Option<String>> {
        let root = self.get_thread(creator)?;
        let root = root.root_thread_id.unwrap_or(root.id);
        let request = request.map_or_else(|| Uuid::new_v4().to_string(), str::to_owned);
        let key = format!("peer:detached:{root}:{request}");
        if self.db.get_kv(&key)?.is_some() {
            return Ok(None);
        }
        self.ensure_detach_allowed(creator)?;
        self.db.set_kv(&key, &now_rfc3339())?;
        Ok(Some(key))
    }

    /// Gives back a slot of the budget whose thread was not created.
    pub fn return_remote_detach(&self, taken: &str) -> Result<()> {
        self.db.with(|conn| {
            conn.execute("DELETE FROM kv WHERE key=?1", [taken])?;
            Ok(())
        })
    }

    /// Descendants of `root` that still hold a slot. Counting *unfinished* rather than
    /// only *running* threads is deliberate: a freshly created thread sits at `idle`
    /// until it is prompted, so a running-only cap would not stop an agent opening
    /// hundreds of threads in a burst - the exact runaway this bound exists to prevent.
    /// A finished turn returns a thread to `idle`, which still counts: the delegate
    /// stays addressable until someone closes it, and closing is what frees the slot.
    /// Delegates on other devices hold slots of the same lineage.
    pub(crate) fn open_agent_threads(&self, root: &str) -> Result<i64> {
        self.db
            .with(|conn| crate::interaction::remote::open_slots(conn, root))
    }
}

fn thread_from_row(row: &rusqlite::Row<'_>) -> ThreadDto {
    let provider: String = row.get(2).unwrap_or_else(|_| "codex".into());
    let provider = match provider.as_str() {
        "claude" => Provider::Claude,
        "opencode" => Provider::Opencode,
        "acp" => Provider::Acp,
        _ => Provider::Codex,
    };
    let mut thread = ThreadDto {
        id: row.get(0).unwrap_or_default(),
        workspace_id: row.get(1).unwrap_or_default(),
        provider,
        agent_id: row.get(3).unwrap_or(None),
        provider_session_id: row.get(4).unwrap_or(None),
        source: row.get(5).unwrap_or_else(|_| "supervisor".into()),
        title: row.get(6).unwrap_or_default(),
        model: row.get(7).unwrap_or(None),
        reasoning_effort: row.get(8).unwrap_or(None),
        fast_mode: row.get::<_, i64>(9).unwrap_or(0) != 0,
        collaboration_mode: row.get(10).unwrap_or_else(|_| "default".into()),
        approval_mode: row.get(11).unwrap_or_else(|_| "guarded".into()),
        sandbox_mode: row.get(12).unwrap_or(None),
        status: row
            .get::<_, Option<String>>(13)
            .ok()
            .flatten()
            .unwrap_or_else(|| "idle".into())
            .into(),
        summary_text: row.get(14).unwrap_or(None),
        last_error: row.get(15).unwrap_or(None),
        active_turn_id: None,
        is_loaded: true,
        is_pinned: row.get::<_, i64>(20).unwrap_or(0) != 0,
        created_at: row.get(16).unwrap_or_default(),
        updated_at: row.get(17).unwrap_or_default(),
        last_turn_started_at: row.get(18).unwrap_or(None),
        last_turn_completed_at: row.get(19).unwrap_or(None),
        context_usage: row
            .get::<_, Option<String>>(21)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str(&s).ok()),
        parent_thread_id: row.get(22).unwrap_or(None),
        root_thread_id: row.get(23).unwrap_or(None),
        lineage_depth: row.get(24).unwrap_or(0),
        descendant_count: row.get::<_, i64>(25).ok().filter(|count| *count > 0),
        agent_name: row.get(26).unwrap_or(None),
        agent_role: row.get(27).unwrap_or(None),
        worktree_path: row.get(28).unwrap_or(None),
        closed_at: row.get(29).unwrap_or(None),
        created_by_thread_id: row.get(30).unwrap_or(None),
        harness_protocol: None,
        profile_user_id: row.get(32).unwrap_or(None),
        profile_generation: row.get(33).unwrap_or(None),
        side_of_thread_id: row.get(34).unwrap_or(None),
        side_chat_count: row.get::<_, i64>(35).ok().filter(|count| *count > 0),
        pending_request: None,
    };
    thread.harness_protocol = harness_protocol(&thread, row.get(31).unwrap_or(None));
    thread
}

/// A Codex or Claude thread's protocol; one created before threads recorded
/// it (NULL) runs natively, the default.
fn harness_protocol(thread: &ThreadDto, stored: Option<String>) -> Option<String> {
    let agent = thread.agent_id.as_deref().or(match thread.provider {
        Provider::Codex => Some("codex"),
        Provider::Claude => Some("claude"),
        _ => None,
    })?;
    pockymoe_protocol::NATIVE_AGENTS.contains(&agent).then(|| {
        stored
            .filter(|p| p == "acp")
            .unwrap_or_else(|| "native".into())
    })
}

// Native Codex stores image blocks separately while Pockymoe keeps PHOTO
// placeholders in display text. Compare their textual prompt within the same
// turn time window, still requiring exactly one match.
fn usage_prompt_key(text: &str) -> String {
    // The harness saw a recipient's prompt behind its guardrail line.
    let mut remaining = thread_summary::without_recipient_guardrail(text.trim_start());
    let mut result = String::new();
    while let Some(start) = remaining.find("[PHOTO ") {
        result.push_str(&remaining[..start]);
        let Some(end) = remaining[start..].find(']') else {
            result.push_str(&remaining[start..]);
            remaining = "";
            break;
        };
        remaining = &remaining[start + end + 1..];
    }
    result.push_str(remaining);
    result.chars().filter(|ch| !ch.is_whitespace()).collect()
}

fn usage_needs_hydration(turn: &ThreadTurnDto) -> bool {
    match &turn.token_usage {
        None => true,
        Some(usage) => {
            usage["total"]["totalTokens"].as_u64().unwrap_or_default()
                < usage["last"]["totalTokens"].as_u64().unwrap_or_default()
        }
    }
}

pub fn bootstrap_runtimes(config: &RuntimeConfig) -> Vec<SharedRuntime> {
    use crate::acp::AcpRuntime;
    use crate::fake::FakeRuntime;
    let mut out: Vec<SharedRuntime> = Vec::new();
    if config.fake_runtime {
        for provider in [
            Provider::Codex,
            Provider::Claude,
            Provider::Opencode,
            Provider::Acp,
        ] {
            if config.enabled_providers.contains(&provider) {
                let runtime = FakeRuntime::new(provider);
                if provider == Provider::Codex {
                    // One of its two models, so that both cases can be shown.
                    runtime.set_auto_approval(&["gpt-5.4"]);
                }
                out.push(Arc::new(runtime));
            }
        }
        return out;
    }
    for provider in &config.enabled_providers {
        match provider {
            Provider::Acp => out.push(Arc::new(
                AcpRuntime::catalog(config.acp_command.clone(), config.acp_startup_timeout_ms)
                    .with_upstreams(crate::upstreams::directory(&config.database_url)),
            )),
            Provider::Codex => out.push(Arc::new(
                AcpRuntime::bound(Provider::Codex, "codex", config.acp_startup_timeout_ms)
                    .with_upstreams(crate::upstreams::directory(&config.database_url)),
            )),
            Provider::Claude => out.push(Arc::new(
                AcpRuntime::bound(Provider::Claude, "claude", config.acp_startup_timeout_ms)
                    .with_upstreams(crate::upstreams::directory(&config.database_url)),
            )),
            Provider::Opencode => out.push(Arc::new(
                AcpRuntime::bound(
                    Provider::Opencode,
                    "opencode",
                    config.acp_startup_timeout_ms,
                )
                .with_upstreams(crate::upstreams::directory(&config.database_url)),
            )),
        }
    }
    out = out
        .into_iter()
        .map(|acp| {
            let provider = acp.provider();
            let bound = match provider {
                Provider::Codex => Some("codex".into()),
                Provider::Claude => Some("claude".into()),
                Provider::Opencode => Some("opencode".into()),
                Provider::Acp => None,
            };
            let router = crate::native::ProtocolRouter::new(
                acp.clone(),
                bound,
                Some(config.database_url.clone().into()),
            );
            let router = if matches!(provider, Provider::Acp | Provider::Codex) {
                router.with_backend(
                    "codex",
                    Arc::new(crate::native::codex::CodexRuntime::new(
                        provider,
                        acp.clone(),
                        crate::upstreams::directory(&config.database_url),
                    )),
                )
            } else {
                router
            };
            let router = if matches!(provider, Provider::Acp | Provider::Claude) {
                router.with_backend(
                    "claude",
                    Arc::new(crate::native::claude::ClaudeRuntime::new(
                        acp,
                        crate::acp::builtin_agents(None)
                            .into_iter()
                            .find(|a| a.id == "claude")
                            .map(|a| a.base_command)
                            .unwrap_or_else(|| "claude".into()),
                        Some(crate::upstreams::directory(&config.database_url)),
                    )),
                )
            } else {
                router
            };
            Arc::new(router) as SharedRuntime
        })
        .collect();

    out
}

/// The kept turn's final reply, so a harness can fork at that message.
fn fork_reply(turns: &[ThreadTurnDto], turn_id: &str) -> Option<crate::actor::ForkReply> {
    fn replies(turn: &ThreadTurnDto) -> impl Iterator<Item = &ThreadHistoryItemDto> {
        turn.items
            .iter()
            .filter(|item| matches!(item.kind, pockymoe_protocol::ThreadItemKind::AgentMessage))
            .filter(|item| !item.text.trim().is_empty())
    }
    let position = turns.iter().position(|turn| turn.id == turn_id)?;
    let reply = replies(&turns[position]).last()?;
    let occurrence = turns[..=position]
        .iter()
        .flat_map(replies)
        .filter(|item| item.text == reply.text)
        .count();
    Some(crate::actor::ForkReply {
        message_id: reply
            .extra
            .get("nativeMessageId")
            .and_then(Value::as_str)
            .map(str::to_string),
        text: reply.text.clone(),
        occurrence: u32::try_from(occurrence).unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
mod fork_reply_tests {
    use super::*;

    #[test]
    fn a_fork_point_is_the_turn_s_last_reply_and_its_repeat_count() {
        let turn = |id: &str, replies: &[(&str, Option<&str>)]| -> ThreadTurnDto {
            serde_json::from_value(json!({
                "id": id, "startedAt": null, "status": "completed", "error": null,
                "items": replies.iter().enumerate().map(|(n, (text, native))| {
                    let mut item = json!({"id": format!("{id}:{n}"), "kind": "agentMessage", "text": text});
                    if let Some(native) = native { item["nativeMessageId"] = json!(native); }
                    item
                }).collect::<Vec<_>>(),
            }))
            .unwrap()
        };
        let turns = [
            turn("a", &[("Done.", None)]),
            turn("b", &[("Working", None), ("Done.", Some("msg_b"))]),
            turn("c", &[("Done.", None)]),
        ];
        let reply = fork_reply(&turns, "b").unwrap();
        assert_eq!(reply.text, "Done.");
        assert_eq!(reply.message_id.as_deref(), Some("msg_b"));
        assert_eq!(reply.occurrence, 2);
        assert_eq!(fork_reply(&turns, "c").unwrap().occurrence, 3);
        assert!(fork_reply(&turns, "missing").is_none());
    }
}

#[cfg(test)]
mod accounting_tests;

/// The columns `thread_from_row` reads, in its order.
/// The columns `thread_from_row` reads, in its order.
macro_rules! thread_columns {
    () => {
        "t.id, t.workspace_id, t.provider, t.agent_id, t.provider_session_id, t.source, t.title, t.model,
                        t.reasoning_effort, t.fast_mode, t.collaboration_mode, t.approval_mode, t.sandbox_mode, t.status,
                        t.summary_text, t.last_error, t.created_at, t.updated_at, t.last_turn_started_at, t.last_turn_completed_at,
                        t.is_pinned, t.context_usage_json, t.parent_thread_id, t.root_thread_id, t.lineage_depth,
                        (SELECT COUNT(*) FROM threads d WHERE d.root_thread_id = t.id),
                        t.agent_name, t.agent_role, t.worktree_path, t.closed_at, t.created_by_thread_id, t.harness_protocol,
                        t.profile_user_id, t.profile_generation, t.side_of_thread_id,
                        (SELECT COUNT(*) FROM threads s WHERE s.side_of_thread_id = t.id)"
    };
}
const THREAD_SELECT: &str = concat!("SELECT ", thread_columns!(), " FROM threads t");
// A restart can leave the thread row one event behind its journal. An active
// turn wins. Only a row still marked running needs a lookup of the newest
// journal entry. Both probes use (thread_id, ordinal) indexes, in the same
// snapshot as the thread itself, without sorting the entire turn history.
macro_rules! last_running_status {
    () => {
        "CASE (SELECT status FROM thread_turns WHERE thread_id=t.id ORDER BY ordinal DESC,rowid DESC LIMIT 1)
           WHEN 'completed' THEN 'idle' WHEN 'failed' THEN 'failed'
           WHEN 'interrupted' THEN 'interrupted' WHEN 'recovering' THEN 'recovering'
           ELSE 'running' END"
    };
}
const THREAD_LIST: &str = concat!(
    "SELECT ",
    thread_columns!(),
    ", (SELECT id FROM thread_turns WHERE thread_id=t.id AND status='inProgress' ORDER BY ordinal DESC,rowid DESC LIMIT 1),
       CASE WHEN t.status='running' THEN ",
    last_running_status!(),
    " END FROM threads t"
);
const RUNNING_THREAD_IDS: &str = concat!(
    "SELECT t.id FROM threads t WHERE t.id IN (SELECT thread_id FROM thread_turns WHERE status='inProgress')
       OR (t.status='running' AND ",
    last_running_status!(),
    "='running')"
);
/// One thread in one statement, for `get_thread`: its columns, then its turn in
/// progress, then (when the thread stores no context snapshot, or is a Codex
/// import) the token usage of its newest turn that recorded any, then whether
/// that usage was read.
const THREAD_ONE: &str = concat!(
    "SELECT ",
    thread_columns!(),
    ", (SELECT id FROM thread_turns WHERE thread_id=t.id AND status='inProgress' ORDER BY ordinal DESC LIMIT 1),
       CASE WHEN t.context_usage_json IS NULL OR ifnull(t.source,'')='local_codex_import' THEN
         (SELECT token_usage_json FROM thread_turns WHERE thread_id=t.id AND token_usage_json IS NOT NULL ORDER BY ordinal DESC LIMIT 1)
       END,
       t.context_usage_json IS NULL OR ifnull(t.source,'')='local_codex_import'
     FROM threads t WHERE t.id=?1"
);

#[cfg(test)]
mod get_thread_tests {
    use super::*;

    #[tokio::test]
    async fn health_and_list_agree_when_thread_rows_lag_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let s = automation::tests::supervisor(dir.path());
        let ws = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into()),
                git_url: None,
                label: None,
            })
            .unwrap();
        let mut ids = Vec::new();
        for expected in [
            "running",
            "failed",
            "recovering",
            "interrupted",
            "idle",
            "running",
        ] {
            let id = s
                .create_thread(CreateThreadInput {
                    workspace_id: ws.id.clone(),
                    title: None,
                    provider: Some(Provider::Codex),
                    agent_id: None,
                    model: "ios-e2e-stream".into(),
                    reasoning_effort: None,
                    approval_mode: "yolo".into(),
                    parent_thread_id: None,
                })
                .await
                .unwrap()
                .id;
            s.db.with(|c| {
                c.execute("UPDATE threads SET status='running' WHERE id=?1", [&id])?;
                // No journal yet, tied ordinals, and a live turn under a stale idle row.
                if !ids.is_empty() {
                    let status = match expected { "idle" => "completed", "running" => "inProgress", other => other };
                    c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES(?1||'-first',?1,'completed',1),(?1||'-last',?1,?2,1)", params![id, status])?;
                    if status == "inProgress" {
                        c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&id])?;
                    }
                }
                Ok(())
            }).unwrap();
            ids.push((id, expected));
        }
        let statements = s.db.count_statements();
        let listed = s.list_threads(Some(&ws.id), true).unwrap();
        assert_eq!(statements.load(std::sync::atomic::Ordering::SeqCst), 1);
        for (id, expected) in ids {
            assert_eq!(
                listed.iter().find(|t| t.id == id).unwrap().status.as_str(),
                expected
            );
        }
        let statements = s.db.count_statements();
        assert_eq!(s.active_turn_count(), 2);
        assert_eq!(statements.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn one_statement_with_the_same_usage_fallback_and_turn_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let s = automation::tests::supervisor(dir.path());
        let workspace = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into()),
                git_url: None,
                label: None,
            })
            .unwrap();
        let id = s
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: None,
                provider: Some(Provider::Codex),
                agent_id: None,
                model: "ios-e2e-stream".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap()
            .id;
        let sql = |statement: &str| {
            s.db.with(|c| {
                c.execute(statement, [&id])?;
                Ok(())
            })
            .unwrap()
        };
        let used = |thread: &ThreadDto| {
            thread
                .context_usage
                .as_ref()
                .map(|u| u["tokensInContextWindow"].clone())
        };
        sql(
            r#"INSERT INTO thread_turns(id,thread_id,status,ordinal,token_usage_json) VALUES('old',?1,'completed',1,'{"size":1000,"used":250}'),('newer',?1,'completed',2,NULL)"#,
        );
        sql("UPDATE threads SET context_usage_json=NULL WHERE id=?1");

        // No snapshot: the newest turn's usage, read in the same statement.
        let statements = s.db.count_statements();
        let thread = s.get_thread(&id).unwrap();
        assert_eq!(statements.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(used(&thread), Some(json!(250)));
        assert_eq!(thread.active_turn_id, None);
        assert_eq!(thread.status, "idle");

        // A stored snapshot wins; a Codex import's turn usage wins over it.
        sql(r#"UPDATE threads SET context_usage_json='{"tokensInContextWindow":9}' WHERE id=?1"#);
        assert_eq!(used(&s.get_thread(&id).unwrap()), Some(json!(9)));
        sql("UPDATE threads SET source='local_codex_import' WHERE id=?1");
        assert_eq!(used(&s.get_thread(&id).unwrap()), Some(json!(250)));
        sql(
            r#"UPDATE threads SET last_turn_completed_at='2026-12-30T12:00:00.000Z',context_usage_json='{"tokensInContextWindow":8,"updatedAt":"2026-12-30T12:00:01.000Z"}' WHERE id=?1"#,
        );
        assert_eq!(used(&s.get_thread(&id).unwrap()), Some(json!(8)));
        sql("UPDATE threads SET source='supervisor' WHERE id=?1");

        // A snapshot that does not parse falls back as before.
        sql("UPDATE threads SET context_usage_json='not json' WHERE id=?1");
        assert_eq!(used(&s.get_thread(&id).unwrap()), Some(json!(250)));

        // A turn in progress is the active turn and makes the thread running.
        sql(
            "INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('now',?1,'inProgress',3)",
        );
        let statements = s.db.count_statements();
        let thread = s.get_thread(&id).unwrap();
        assert_eq!(
            statements.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "the unparsable snapshot's fallback"
        );
        assert_eq!(thread.active_turn_id.as_deref(), Some("now"));
        assert_eq!(thread.status, "running");
        let listed = s
            .list_threads(None, true)
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == id)
            .unwrap();
        assert_eq!(listed.active_turn_id.as_deref(), Some("now"));
        assert_eq!(listed.status, "running");
        assert_eq!(s.active_turn_count(), 1);

        sql("UPDATE thread_turns SET status='completed' WHERE id='now' AND thread_id=?1");
        sql("UPDATE threads SET status='running' WHERE id=?1");
        let listed = s
            .list_threads(None, true)
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == id)
            .unwrap();
        assert_eq!(listed.active_turn_id, None);
        assert_eq!(listed.status, "idle");
        assert_eq!(s.active_turn_count(), 0);
        assert!(s
            .get_thread("missing")
            .unwrap_err()
            .to_string()
            .contains("thread not found"));
    }
}
