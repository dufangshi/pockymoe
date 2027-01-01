use std::future::Future;
use std::sync::{Arc, RwLock};

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use pockymoe_protocol::{
    AgentBackendDto, AgentCapabilitySnapshotDto, AgentProviderCapabilitiesDto, HarnessBusyReason,
    HarnessLoadReason, ModelOptionDto, Provider, ThreadActionRequestDto, ThreadEventEnvelope,
    ThreadHistoryItemDto, ThreadSubagentDto, ThreadTurnDto, ToolboxItemDto,
};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// Why a loaded harness was released (`thread.runtime.released`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReleaseReason {
    View,
    Idle,
    Limit,
    Explicit,
    Deleted,
    Closed,
}

/// The thread a caller loads a harness for, and why. A runtime records it on
/// any session it starts inside [`with_load_intent`].
#[derive(Debug, Clone)]
pub struct LoadIntent {
    pub thread_id: String,
    pub reason: HarnessLoadReason,
    pub requested_at: DateTime<Utc>,
}

tokio::task_local! { static LOAD_INTENT: LoadIntent; }

pub async fn with_load_intent<T>(
    thread_id: &str,
    reason: HarnessLoadReason,
    future: impl Future<Output = T>,
) -> T {
    let intent = LoadIntent {
        thread_id: thread_id.into(),
        reason,
        requested_at: Utc::now(),
    };
    LOAD_INTENT.scope(intent, future).await
}

pub fn load_intent() -> Option<LoadIntent> {
    LOAD_INTENT.try_with(Clone::clone).ok()
}

/// A session that currently holds a harness process.
#[derive(Debug, Clone)]
pub struct LoadedSession {
    pub session_id: String,
    /// Known when the load ran inside [`with_load_intent`]; a fork has none yet.
    pub thread_id: Option<String>,
    /// Sessions with the same value share one process.
    pub process_id: String,
    pub root_pid: Option<u32>,
    pub load_reason: HarnessLoadReason,
    /// When the caller asked for the load; `loaded_at` is when it finished.
    pub requested_at: DateTime<Utc>,
    pub loaded_at: DateTime<Utc>,
    pub last_activity_at: DateTime<Utc>,
    pub prompted: bool,
    /// Processes (PID, start time) in the tree just before the first prompt:
    /// the harness itself and its MCP servers, never tool commands.
    pub baseline: Vec<(u32, Option<u64>)>,
    /// What the runtime itself can see: turns, steers, harness background
    /// tasks and terminals, subagents of the running turn, active goals.
    pub busy: Vec<HarnessBusyReason>,
}

#[derive(Debug, Clone)]
pub enum SessionLifecycle {
    Loaded {
        session_id: String,
        thread_id: Option<String>,
        reason: HarnessLoadReason,
        requested_at: DateTime<Utc>,
    },
    /// A session ended outside [`AgentRuntime::release_loaded`], such as a
    /// harness restart from Settings.
    Released {
        session_id: String,
        thread_id: Option<String>,
        reason: ReleaseReason,
        load_reason: HarnessLoadReason,
        prompted: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseScope {
    /// The session and every session that shares its process.
    Process,
    /// Only this session. A process it shares with others keeps running.
    Session,
}

/// Release refused because an affected session is running a turn.
#[derive(Debug, thiserror::Error)]
#[error("conflict: A turn is running; interrupt it before releasing the harness")]
pub struct TurnRunning;

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<ThreadEventEnvelope>,
    persister: Arc<RwLock<Option<Arc<EventPersister>>>>,
    archive: Arc<RwLock<Option<Arc<HistoryArchive>>>>,
    scope: Option<Arc<EventScope>>,
    stream: Arc<std::sync::Mutex<StreamCoalescer>>,
}

/// How long streamed output of one item is gathered before it is saved and
/// sent as one event. A model streams tens of small pieces a second, and each
/// event is a database write (the whole item, synced to disk, under the one
/// database lock) and a frame to every socket; at this window it is about
/// twelve a second, which reads as continuous.
const STREAM_WINDOW: std::time::Duration = std::time::Duration::from_millis(80);

/// (thread, turn, item, kind of event).
type StreamKey = (String, String, String, &'static str);

#[derive(Default)]
struct StreamCoalescer {
    /// Events held back, in arrival order.
    pending: Vec<(StreamKey, ThreadEventEnvelope)>,
    /// When each item's stream last went out.
    sent: std::collections::HashMap<StreamKey, std::time::Instant>,
}

/// The item a streaming event belongs to, when the event may be merged with
/// the next one of its kind: an output delta (the pieces are joined), or a
/// repeated snapshot of an item still in progress (the newest replaces it).
fn stream_key(event: &ThreadEventEnvelope) -> Option<StreamKey> {
    let turn = event.payload.get("turnId")?.as_str()?;
    let (item, kind) = match event.event_type.as_str() {
        "thread.output.delta" => (event.payload.get("itemId")?.as_str()?, "delta"),
        "thread.item.started" => {
            let item = event.payload.get("item")?;
            if matches!(
                item.get("status").and_then(serde_json::Value::as_str),
                Some("completed" | "failed" | "interrupted")
            ) {
                return None;
            }
            (item.get("id")?.as_str()?, "item")
        }
        _ => return None,
    };
    Some((event.thread_id.clone(), turn.into(), item.into(), kind))
}

struct EventScope {
    thread_id: String,
    turn_id: String,
    open: std::sync::atomic::AtomicBool,
    started: std::sync::atomic::AtomicBool,
}

type EventPersister = dyn Fn(&mut ThreadEventEnvelope) -> Result<()> + Send + Sync;
type HistoryArchive = dyn Fn(&str, &str, &[ThreadHistoryItemDto]) -> Result<()> + Send + Sync;

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self {
            tx,
            persister: Arc::new(RwLock::new(None)),
            archive: Default::default(),
            scope: None,
            stream: Default::default(),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ThreadEventEnvelope> {
        self.tx.subscribe()
    }

    pub fn for_turn(&self, thread_id: &str, turn_id: &str) -> Self {
        let mut bus = self.clone();
        bus.scope = Some(Arc::new(EventScope {
            thread_id: thread_id.into(),
            turn_id: turn_id.into(),
            open: std::sync::atomic::AtomicBool::new(true),
            started: std::sync::atomic::AtomicBool::new(false),
        }));
        bus
    }

    pub fn close_turn(&self) {
        if let Some(scope) = &self.scope {
            scope.open.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    /// Diagnostics describe the session and may finish after the prompt's output lease.
    pub(crate) fn session_observation(&self) -> Self {
        let mut bus = self.clone();
        bus.scope = None;
        bus
    }

    pub fn emit(&self, event: ThreadEventEnvelope) {
        if let Some(scope) = &self.scope {
            if !scope.open.load(std::sync::atomic::Ordering::SeqCst)
                || event.thread_id != scope.thread_id
                || event
                    .payload
                    .get("turnId")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|id| id != scope.turn_id)
            {
                return;
            }
            if event.event_type == pockymoe_protocol::ThreadEventType::ThreadTurnStarted
                && scope
                    .started
                    .swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                return;
            }
        }
        // Streamed pieces of one item are gathered for a moment; everything else
        // first lets out what the thread still holds, so order is kept.
        let ready = match stream_key(&event) {
            Some(key) => self.gather(key, event),
            None => {
                let mut held = self.take_pending(|key| key.0 == event.thread_id);
                held.push(event);
                held
            }
        };
        for event in ready {
            self.deliver(event);
        }
    }

    /// Returns what may go out now. The first piece of an item goes at once;
    /// pieces that follow within the window are merged and leave together when
    /// it ends (a timer covers a stream that pauses).
    fn gather(&self, key: StreamKey, event: ThreadEventEnvelope) -> Vec<ThreadEventEnvelope> {
        let mut stream = self.stream.lock().unwrap();
        let now = std::time::Instant::now();
        if let Some((_, held)) = stream.pending.iter_mut().find(|(held, _)| *held == key) {
            if key.3 == "delta" {
                let more = event.payload["delta"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let mut joined = held.payload["delta"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                joined.push_str(&more);
                held.payload["delta"] = serde_json::Value::String(joined);
                if let Some(sequence) = event.payload.get("sequence") {
                    held.payload["sequence"] = sequence.clone();
                }
                held.timestamp = event.timestamp;
            } else {
                *held = event;
            }
            return Vec::new();
        }
        let recent = stream
            .sent
            .get(&key)
            .is_some_and(|sent| now.duration_since(*sent) < STREAM_WINDOW);
        // Outside a runtime nothing could let a held event out later.
        let Some(runtime) = recent
            .then(|| tokio::runtime::Handle::try_current().ok())
            .flatten()
        else {
            if stream.sent.len() > 512 {
                stream.sent.retain(|_, sent| {
                    now.duration_since(*sent) < std::time::Duration::from_secs(10)
                });
            }
            stream.sent.insert(key, now);
            return vec![event];
        };
        stream.pending.push((key.clone(), event));
        drop(stream);
        let bus = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(STREAM_WINDOW).await;
            for event in bus.take_pending(|held| *held == key) {
                bus.deliver(event);
            }
        });
        Vec::new()
    }

    fn take_pending(&self, matches: impl Fn(&StreamKey) -> bool) -> Vec<ThreadEventEnvelope> {
        let mut stream = self.stream.lock().unwrap();
        if stream.pending.is_empty() {
            return Vec::new();
        }
        let now = std::time::Instant::now();
        let (out, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut stream.pending)
            .into_iter()
            .partition(|(key, _)| matches(key));
        stream.pending = kept;
        for (key, _) in &out {
            stream.sent.insert(key.clone(), now);
        }
        out.into_iter().map(|(_, event)| event).collect()
    }

    fn deliver(&self, mut event: ThreadEventEnvelope) {
        // Persistence must finish before a websocket can expose the update. The
        // callback may emit a derived event (token usage), so release the lock first.
        let persister = self.persister.read().unwrap().clone();
        if let Some(persist) = persister {
            if let Err(error) = persist(&mut event) {
                tracing::error!(
                    %error,
                    event_type = %event.event_type,
                    thread_id = %event.thread_id,
                    "failed to persist runtime event before broadcast"
                );
                // Never expose output that a subsequent snapshot cannot recover.
                let _ = self.tx.send(ThreadEventEnvelope {
                    event_type: pockymoe_protocol::ThreadEventType::ThreadPersistenceFailed,
                    thread_id: event.thread_id,
                    timestamp: event.timestamp,
                    payload: serde_json::json!({"message":"Output could not be saved. Live updates are paused until storage recovers."}),
                });
                return;
            }
        }
        if event.event_type == pockymoe_protocol::ThreadEventType::RuntimeTimingUpdated {
            return;
        }
        let completed = event.event_type == "thread.turn.completed";
        let _ = self.tx.send(event);
        if completed {
            self.close_turn();
        }
    }

    pub(crate) fn set_persister(&self, persister: Arc<EventPersister>) {
        *self.persister.write().unwrap() = Some(persister);
    }

    pub(crate) fn set_history_archive(&self, archive: Arc<HistoryArchive>) {
        *self.archive.write().unwrap() = Some(archive);
    }

    pub(crate) fn emit_final_items(
        &self,
        thread: &str,
        turn: &str,
        items: &mut Vec<ThreadHistoryItemDto>,
    ) {
        let earlier = items.len().saturating_sub(crate::history::TURN_EVENT_TAIL);
        if earlier > 0
            && self.scope.as_ref().is_some_and(|scope| {
                scope.thread_id == thread
                    && scope.turn_id == turn
                    && scope.open.load(std::sync::atomic::Ordering::SeqCst)
            })
        {
            let archive = self.archive.read().unwrap().clone();
            if let Some(archive) = archive {
                for event in self.take_pending(|key| key.0 == thread) {
                    self.deliver(event);
                }
                match archive(thread, turn, &items[..earlier]) {
                    Ok(()) => {
                        items.drain(..earlier);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "falling back to individual final history events")
                    }
                }
            }
        }
        for item in items {
            self.emit(ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadItemCompleted,
                thread_id: thread.into(),
                timestamp: pockymoe_protocol::now_rfc3339(),
                payload: serde_json::json!({"turnId":turn, "item":item}),
            });
        }
    }
}

#[derive(Debug, Clone)]
pub struct StartSessionInput {
    pub cwd: String,
    pub agent_id: Option<String>,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub approval_mode: String,
    pub sandbox_mode: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StartSessionResult {
    pub provider_session_id: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
}

/// Where a fork keeps history up to: the source's last turn when
/// `rollback_count` is zero, otherwise that many of its latest turns dropped.
#[derive(Debug, Clone, Default)]
pub struct ForkPoint {
    pub rollback_count: u32,
    /// The kept turn's final reply, for harnesses that fork at a message.
    pub reply: Option<ForkReply>,
}

#[derive(Debug, Clone)]
pub struct ForkReply {
    /// The harness's own id for the message, when it streamed one.
    pub message_id: Option<String>,
    pub text: String,
    /// 1-based count of replies with this exact text up to this one.
    pub occurrence: u32,
}

#[derive(Debug, Clone)]
pub struct ForkResult {
    pub session: StartSessionResult,
    /// The fork's harness keeps the new session open in the source's process
    /// and does not share it with another one: release that process before
    /// the fork loads on its own.
    pub release_source: bool,
}

#[derive(Debug, Clone)]
pub struct StartTurnInput {
    pub provider_session_id: String,
    pub prompt: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub sandbox_mode: Option<String>,
    pub collaboration_mode: Option<String>,
    pub approval_mode: Option<String>,
    pub performance_mode: Option<bool>,
    pub thread_id: String,
    pub turn_id: String,
    pub hidden: bool,
    pub images: Vec<PromptImage>,
    /// The thread's title, for harnesses that list their own sessions (DSH).
    pub title: Option<String>,
    /// This harness session already received the Pockymoe context (it is
    /// in its history), so a resumed or restarted process must not add it again.
    pub context_delivered: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SessionSettings {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub sandbox_mode: Option<String>,
    pub collaboration_mode: Option<String>,
    pub approval_mode: Option<String>,
    pub performance_mode: Option<bool>,
}

/// One answer of a quick ask (`Supervisor::quick_ask`): what the
/// harness answered from a session's context and what its requests cost.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAnswer {
    pub answer: String,
    /// How the harness was asked, e.g. `claude-fork-no-persistence`.
    pub method: String,
    /// The model that answered, where the harness reports it (Claude names
    /// the full model behind an alias such as `opus`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub usage: QuickUsage,
    /// Tool calls the harness tried and was refused.
    pub refused_tools: u32,
}

/// Where a quick ask stands while it runs (docs/quick-ask.md): the harness
/// is being started, it has sent the question to the model, or the answer is
/// being written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickPhase {
    Starting,
    Thinking,
    Writing,
}

impl QuickPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Thinking => "thinking",
            Self::Writing => "writing",
        }
    }
}

/// What a running quick ask reports as it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickProgress {
    Phase(QuickPhase),
    /// A piece of the answer's text, in order. The final answer replaces
    /// what was streamed.
    Text(String),
}

/// The channel a harness streams a quick ask on, and the person's Stop.
#[derive(Clone)]
pub struct QuickStream {
    progress: tokio::sync::mpsc::UnboundedSender<QuickProgress>,
    pub cancel: tokio_util::sync::CancellationToken,
}

impl QuickStream {
    pub fn new(
        cancel: tokio_util::sync::CancellationToken,
    ) -> (Self, tokio::sync::mpsc::UnboundedReceiver<QuickProgress>) {
        let (progress, receiver) = tokio::sync::mpsc::unbounded_channel();
        (Self { progress, cancel }, receiver)
    }
    pub fn phase(&self, phase: QuickPhase) {
        let _ = self.progress.send(QuickProgress::Phase(phase));
    }
    pub fn text(&self, text: &str) {
        if !text.is_empty() {
            let _ = self.progress.send(QuickProgress::Text(text.to_owned()));
        }
    }
}

/// Token usage summed over the quick ask's model requests. `input_tokens`
/// counts every prompt token, cached or not.
#[derive(Debug, Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickUsage {
    pub requests: u32,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Clone)]
pub struct PromptImage {
    pub mime_type: String,
    pub data: String,
}

#[derive(Debug, Clone, Default)]
pub struct GoalState {
    pub objective: String,
    pub status: String,
    pub tokens_used: u32,
    pub time_used_seconds: u32,
}

#[derive(Debug, Clone, Default)]
pub struct ImportSessionMeta {
    pub history_branch: Option<String>,
    pub session_id: String,
    pub agent_id: String,
    pub cwd: String,
    pub title: String,
    pub preview: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub model: Option<String>,
    pub turns: Vec<ThreadTurnDto>,
}

/// Observed on the backend-owned connection, never inferred from transcript age.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionState {
    Running { turn_id: String },
    Idle,
    Unknown,
}

/// The transport ended without a protocol completion. Do not call this a model failure.
#[derive(Debug, thiserror::Error)]
#[error("Backend connection lost before completion was confirmed: {0}")]
pub struct ExecutionUncertain(pub String);

/// How a harness took a message into its running turn. None of them proves
/// that the model read or followed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SteerMode {
    /// Added to the running turn's input.
    Injected,
    /// Accepted for this turn, but held by the harness until an open approval
    /// or question is answered (native Claude's `later` priority).
    Deferred,
    /// Woke the main agent, which was idle while its subagents worked (DSH).
    Awakened,
    /// A second prompt inside the same turn, which may end the work in
    /// progress early (Antigravity).
    ConcurrentPrompt,
    /// A prompt for the same turn, whose foreground was idle while its
    /// background tasks ran (Claude over ACP).
    Continued,
}

/// What a harness reported about a message sent into its running turn.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerOutcome {
    #[serde(rename = "outcome")]
    pub mode: SteerMode,
    /// The harness answered that it took the message. False: the message was
    /// only written to it, and its protocol has no answer.
    pub acknowledged: bool,
    /// The turn ID the harness itself uses, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_turn_id: Option<String>,
}

impl SteerOutcome {
    pub fn acknowledged(mode: SteerMode) -> Self {
        Self {
            mode,
            acknowledged: true,
            harness_turn_id: None,
        }
    }
    pub fn written(mode: SteerMode) -> Self {
        Self {
            acknowledged: false,
            ..Self::acknowledged(mode)
        }
    }
}

/// A request reached the harness, or may have, and no usable answer came back.
/// Sending it again could deliver it twice. Every other `send_input` error
/// means the message was not delivered.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct Unconfirmed(pub String);

/// What became of a collaboration notice put into a running turn
/// (`AgentRuntime::insert_notice`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoticeInsertion {
    /// The harness has it; the model reads it at its next request.
    Inserted,
    /// Certainly not delivered: it may be tried again or go another way.
    Refused(String),
    /// Written, but not confirmed. Sending it again could repeat it.
    Uncertain(String),
}

/// Someone else answered first, or the turn that asked is over.
pub const REQUEST_GONE: &str =
    "conflict: This request was already answered, or the turn that asked has ended.";

#[async_trait]
pub trait AgentRuntime: Send + Sync {
    fn provider(&self) -> Provider;
    /// Whether a harness can run in a person's profile (docs/device-profiles.md):
    /// with that profile's sign-ins and none of the owner's. A runtime that
    /// cannot says so, and profile-pinned threads then refuse to start with
    /// `profile_launch_unavailable` rather than use the owner's sign-ins.
    fn profile_launch_supported(&self) -> bool {
        false
    }
    /// Whether this runtime launches `agent` (its agent key; `None` for its
    /// default) in a person's profile. A router answers per backend: only
    /// ACP adapters run in a profile.
    fn profile_harness_supported(&self, _agent: Option<&str>) -> bool {
        true
    }
    fn configure_context_inspection(
        &self,
        _state: Arc<crate::context_inspection::InspectionState>,
    ) {
    }
    fn configure_antigravity_auth(
        &self,
        _state: Arc<crate::antigravity_auth::AntigravityAuthState>,
    ) {
    }
    async fn inspect_context(
        &self,
        _session_id: &str,
        _detail: &str,
    ) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }
    async fn execution_state(&self, _session_id: &str) -> ExecutionState {
        ExecutionState::Unknown
    }
    async fn active_subagents(&self, _session_id: &str) -> Vec<ThreadSubagentDto> {
        Vec::new()
    }
    fn descriptor(&self) -> AgentBackendDto;
    async fn start(&self) -> Result<()>;
    async fn invalidate_models(&self, _agent_id: &str) {}
    /// The "Sign-in required: …" message when the harness's last ACP check
    /// answered `auth_required`; `None` when it did not or was not checked.
    fn sign_in_error(&self, _agent_id: &str) -> Option<String> {
        None
    }
    async fn restart(&self, _agent_id: &str) -> Result<usize> {
        self.start().await?;
        Ok(0)
    }
    async fn list_models(
        &self,
        agent_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>>;
    /// Keep a loaded thread's model catalog on the backend that owns it.
    async fn session_models(
        &self,
        agent_id: Option<&str>,
        _session_id: &str,
        cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>> {
        self.list_models(agent_id, cwd).await
    }
    async fn list_agents(&self) -> Result<Vec<ModelOptionDto>>;
    async fn capabilities(&self, agent_id: Option<&str>) -> Result<AgentCapabilitySnapshotDto>;
    async fn session_capabilities(
        &self,
        agent_id: Option<&str>,
        _session_id: &str,
    ) -> Result<AgentCapabilitySnapshotDto> {
        self.capabilities(agent_id).await
    }
    fn negotiated_caps(&self, _agent_id: Option<&str>) -> AgentProviderCapabilitiesDto {
        AgentProviderCapabilitiesDto::conversational()
    }
    fn session_negotiated_caps(
        &self,
        agent_id: Option<&str>,
        _session_id: &str,
    ) -> AgentProviderCapabilitiesDto {
        self.negotiated_caps(agent_id)
    }
    async fn start_session(&self, input: StartSessionInput) -> Result<StartSessionResult>;
    async fn resume_session(
        &self,
        session_id: &str,
        cwd: Option<&str>,
        settings: SessionSettings,
    ) -> Result<StartSessionResult>;
    async fn start_turn(
        &self,
        input: StartTurnInput,
        bus: EventBus,
        cancel: CancellationToken,
    ) -> Result<Vec<ThreadHistoryItemDto>>;
    async fn interrupt(&self, session_id: &str, turn_id: &str) -> Result<()>;
    /// Release an idle session's owned process during explicit thread cleanup.
    async fn release_session(&self, _session_id: &str) -> Result<()> {
        Ok(())
    }
    async fn loaded_sessions(&self) -> Vec<LoadedSession> {
        Vec::new()
    }
    /// End a loaded session: send `session/close` when the adapter supports
    /// it, then stop its process tree. Fails with [`TurnRunning`] while an
    /// affected session runs a turn, and with a conflict when `process_id` no
    /// longer serves the session. Returns the sessions that were removed.
    async fn release_loaded(
        &self,
        _session_id: &str,
        _scope: ReleaseScope,
        _process_id: Option<&str>,
    ) -> Result<Vec<LoadedSession>> {
        Ok(Vec::new())
    }
    /// Record activity the runtime did not see, such as a scheduled turn.
    async fn touch_session(&self, _session_id: &str) {}
    fn lifecycle(&self) -> Option<broadcast::Receiver<SessionLifecycle>> {
        None
    }
    async fn respond_permission(
        &self,
        request_id: &str,
        allow: bool,
        answer: Option<&str>,
    ) -> Result<()>;
    /// The owner allows what the harness's automatic review refused: `review` is
    /// the `extra.autoReview` of the refused row. The action then runs once
    /// without another refusal when the agent tries it again.
    async fn allow_refused(&self, _session_id: &str, _review: &serde_json::Value) -> Result<()> {
        anyhow::bail!("this harness cannot run an action its automatic review refused")
    }
    async fn pending_requests(&self, _thread_id: &str) -> Vec<ThreadActionRequestDto> {
        Vec::new()
    }
    async fn compact_session(
        &self,
        _session_id: &str,
        _thread_id: &str,
        _bus: EventBus,
    ) -> Result<()> {
        anyhow::bail!("compact is not supported by this harness");
    }
    async fn rewind_session(&self, _session_id: &str, _turns: u32) -> Result<()> {
        anyhow::bail!("unsupported_rewind")
    }
    async fn fork_session(&self, _session_id: &str) -> Result<StartSessionResult> {
        anyhow::bail!("fork is not supported by this harness");
    }
    /// Optional harness-specific explanation when `branching.fork` is false
    /// for a loaded session (e.g. an older `agy` release).
    fn fork_unsupported_reason(&self, _session_id: &str) -> Option<String> {
        None
    }
    async fn fork_session_at(&self, session_id: &str, point: &ForkPoint) -> Result<ForkResult> {
        if point.rollback_count != 0 {
            anyhow::bail!("conflict: This backend supports latest-session fork only.");
        }
        Ok(ForkResult {
            session: self.fork_session(session_id).await?,
            release_source: false,
        })
    }
    /// Answers `prompt` (the wrapped question, `crate::quick_ask::prompt`)
    /// once from the session's current context, without tools and without
    /// changing the session, while it may be running a turn
    /// (docs/quick-ask.md). Offered where `controls.quickAsk` says so. The
    /// answer streams on `stream` where the harness can, and `stream.cancel`
    /// stops it.
    async fn quick_ask(
        &self,
        _session_id: &str,
        _cwd: &str,
        _settings: SessionSettings,
        _prompt: &str,
        _stream: QuickStream,
    ) -> Result<QuickAnswer> {
        anyhow::bail!("unsupported_quick_ask")
    }
    /// Removes what the harness stores on disk for a session that belonged
    /// to one thread alone (a side chat's fork) when that thread is deleted.
    async fn discard_session_store(&self, _session_id: &str) -> Result<()> {
        Ok(())
    }
    /// Sends a message into the running turn `turn_id`, never into another
    /// turn. An error is `Unconfirmed` when the harness may have taken it.
    async fn send_input(
        &self,
        _session_id: &str,
        _turn_id: &str,
        _prompt: &str,
    ) -> Result<SteerOutcome> {
        anyhow::bail!("steering is not supported by this harness");
    }
    /// Where a notice nobody asked for may join the running product turn now:
    /// the value `insert_notice` takes, naming the turn for the harness. Steering
    /// support is not enough: `Some` only for a harness version on which the
    /// insertion was checked to cancel no tool, replace no foreground request,
    /// wake no idle agent and leave open approvals alone
    /// (docs/thread-interaction.md, "Notices a running parent gets").
    async fn notice_slot(&self, _session_id: &str, _turn_id: &str) -> Option<String> {
        None
    }
    /// Puts `text` into the turn `slot` names, and never into another turn.
    async fn insert_notice(&self, _session_id: &str, _slot: &str, _text: &str) -> NoticeInsertion {
        NoticeInsertion::Refused("this harness takes no notices during a turn".into())
    }
    /// Harness-owned goal commands that must run inside a tracked prompt turn.
    async fn stage_goal(&self, _session_id: &str, _goal: GoalState) -> Result<()> {
        Ok(())
    }
    async fn goal_prompt(&self, _session_id: &str, _argument: &str) -> Result<Option<String>> {
        Ok(None)
    }
    async fn get_goal(&self, _session_id: &str) -> Result<Option<GoalState>> {
        Ok(None)
    }
    async fn set_goal(
        &self,
        _session_id: &str,
        _objective: Option<String>,
        _status: Option<String>,
    ) -> Result<Option<GoalState>> {
        anyhow::bail!("goals are not supported by this harness");
    }
    fn toolbox(&self, agent_id: Option<&str>) -> Vec<ToolboxItemDto> {
        pockymoe_protocol::toolbox_from_capabilities(&self.negotiated_caps(agent_id))
    }
    /// Harness-specific options for thread creation (DSH run modes), probing
    /// in `cwd` when nothing is cached. Null when the harness has none.
    async fn harness_catalog(
        &self,
        _agent_id: Option<&str>,
        _cwd: Option<&str>,
    ) -> Result<serde_json::Value> {
        Ok(serde_json::Value::Null)
    }
    /// The session's MCP servers as the harness reports them right now
    /// (`ThreadMcpServersDto`), or None when the harness cannot say.
    async fn mcp_servers(&self, _session_id: &str) -> Result<Option<serde_json::Value>> {
        Ok(None)
    }
    /// A typed harness-panel action. Adapters accept only their own action
    /// kinds; this is never a raw passthrough to the harness.
    async fn harness_action(
        &self,
        _session_id: &str,
        _action: serde_json::Value,
    ) -> Result<serde_json::Value> {
        anyhow::bail!("this harness has no settings panel actions");
    }
    async fn apply_session_settings(
        &self,
        _session_id: &str,
        _settings: SessionSettings,
    ) -> Result<()> {
        Ok(())
    }
    async fn install(&self, _agent_id: Option<&str>) -> Result<AgentBackendDto> {
        Ok(self.descriptor())
    }
    async fn list_import_sessions(
        &self,
        _agent_id: Option<&str>,
    ) -> Result<Vec<ImportSessionMeta>> {
        Ok(Vec::new())
    }
    async fn resolve_import_session(
        &self,
        agent_id: Option<&str>,
        session_id: &str,
    ) -> Result<Option<ImportSessionMeta>> {
        Ok(self
            .list_import_sessions(agent_id)
            .await?
            .into_iter()
            .find(|session| crate::import_id::session_ids_match(&session.session_id, session_id)))
    }
    fn session_loaded(&self, _session_id: &str) -> bool {
        false
    }
    /// Route an unloaded session by this agent key (`acp:codex`) from now on;
    /// a router uses it after a thread changed protocol.
    fn set_session_route(&self, _session_id: &str, _agent_key: &str) {}
    async fn session_instance_id(&self, _session_id: &str) -> Option<String> {
        None
    }
    async fn session_instance_started_at(&self, _session_id: &str) -> Option<String> {
        None
    }
}

pub type SharedRuntime = Arc<dyn AgentRuntime>;

#[cfg(test)]
mod reliability_tests {
    use super::*;
    use serde_json::json;
    fn event(kind: &str) -> ThreadEventEnvelope {
        ThreadEventEnvelope {
            event_type: kind.into(),
            thread_id: "thread".into(),
            timestamp: "now".into(),
            payload: json!({"turnId":"turn"}),
        }
    }
    #[test]
    fn failed_persistence_is_visible_without_broadcasting_unsaved_output() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.set_persister(Arc::new(|_| anyhow::bail!("disk full")));
        bus.emit(event("thread.output.delta"));
        assert_eq!(
            rx.try_recv().unwrap().event_type,
            "thread.persistence.failed"
        );
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn completion_fences_late_events_from_the_previous_turn() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        let scoped = bus.for_turn("thread", "turn");
        scoped.emit(event("thread.turn.completed"));
        assert_eq!(rx.try_recv().unwrap().event_type, "thread.turn.completed");
        scoped.emit(event("thread.output.delta"));
        assert!(rx.try_recv().is_err());
        let mut wrong = event("thread.output.delta");
        wrong.payload["turnId"] = json!("other");
        bus.for_turn("thread", "turn").emit(wrong);
        assert!(rx.try_recv().is_err());
    }

    fn delta(item: &str, text: &str, sequence: i64) -> ThreadEventEnvelope {
        ThreadEventEnvelope {
            event_type: "thread.output.delta".into(),
            thread_id: "thread".into(),
            timestamp: "now".into(),
            payload: json!({"turnId":"turn","itemId":item,"delta":text,"sequence":sequence}),
        }
    }
    fn snapshot(item: &str, text: &str, status: &str) -> ThreadEventEnvelope {
        ThreadEventEnvelope {
            event_type: "thread.item.started".into(),
            thread_id: "thread".into(),
            timestamp: "now".into(),
            payload: json!({"turnId":"turn","item":{"id":item,"text":text,"status":status}}),
        }
    }
    fn drain(rx: &mut broadcast::Receiver<ThreadEventEnvelope>) -> Vec<ThreadEventEnvelope> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[tokio::test]
    async fn a_burst_of_streamed_pieces_is_saved_and_sent_as_few_events_with_nothing_lost() {
        let bus = EventBus::new();
        let saves = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = saves.clone();
        bus.set_persister(Arc::new(move |_| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }));
        let mut rx = bus.subscribe();
        // Forty pieces within one window: the first goes at once, the rest together.
        for index in 0..40 {
            bus.emit(delta("answer", &format!("{index},"), index));
        }
        let first = drain(&mut rx);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].payload["delta"], "0,");
        tokio::time::sleep(STREAM_WINDOW * 2).await;
        let rest = drain(&mut rx);
        assert_eq!(rest.len(), 1);
        let expected: String = (1..40).map(|index| format!("{index},")).collect();
        assert_eq!(rest[0].payload["delta"], expected.as_str());
        assert_eq!(rest[0].payload["sequence"], 39);
        assert_eq!(saves.load(std::sync::atomic::Ordering::SeqCst), 2);
        // A piece after a quiet window goes at once again.
        tokio::time::sleep(STREAM_WINDOW * 2).await;
        bus.emit(delta("answer", "later", 40));
        assert_eq!(drain(&mut rx).len(), 1);
    }

    #[tokio::test]
    async fn held_pieces_leave_before_any_other_event_of_the_thread_and_items_stay_apart() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.emit(delta("answer", "a", 0));
        bus.emit(delta("answer", "b", 1));
        bus.emit(delta("answer", "c", 2));
        // Another item streams on its own; a repeated snapshot keeps only the newest.
        bus.emit(snapshot("thinking", "t", "running"));
        bus.emit(snapshot("thinking", "th", "running"));
        bus.emit(snapshot("thinking", "thi", "running"));
        // A finished item is never held, and lets everything before it out first.
        bus.emit(snapshot("thinking", "thin", "completed"));
        let order: Vec<_> = drain(&mut rx)
            .into_iter()
            .map(|event| {
                event.payload["delta"]
                    .as_str()
                    .or(event.payload["item"]["text"].as_str())
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(order, ["a", "t", "bc", "thi", "thin"]);
        // Nothing is left for the timer to send twice.
        tokio::time::sleep(STREAM_WINDOW * 2).await;
        assert!(drain(&mut rx).is_empty());
        // The end of the turn does the same.
        bus.emit(delta("answer", "d", 3));
        bus.emit(delta("answer", "e", 4));
        bus.emit(delta("answer", "f", 5));
        bus.emit(event("thread.turn.completed"));
        let kinds: Vec<_> = drain(&mut rx)
            .into_iter()
            .map(|event| event.event_type.to_string())
            .collect();
        assert_eq!(
            kinds,
            [
                "thread.output.delta",
                "thread.output.delta",
                "thread.turn.completed"
            ]
        );
    }

    #[test]
    fn without_a_runtime_every_piece_goes_at_once() {
        let bus = EventBus::new();
        let mut rx = bus.subscribe();
        bus.emit(delta("answer", "a", 0));
        bus.emit(delta("answer", "b", 1));
        assert_eq!(drain(&mut rx).len(), 2);
    }
}
