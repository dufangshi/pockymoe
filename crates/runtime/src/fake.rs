use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use async_trait::async_trait;
use pockymoe_protocol::{
    now_rfc3339, toolbox_from_capabilities, AgentBackendDto, AgentBackendInstallationDto,
    AgentBackendManagementSchemaDto, AgentCapabilitySnapshotDto, AgentProviderCapabilitiesDto,
    AgentRuntimeStatusDto, ModelOptionDto, Provider, ReasoningEffortOptionDto,
    ThreadActionRequestDto, ThreadEventEnvelope, ThreadHistoryItemDto,
};
use serde_json::json;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::acp::{adapter_for, NegotiatedCaps};
use crate::actor::{
    AgentRuntime, EventBus, GoalState, ImportSessionMeta, LoadedSession, NoticeInsertion,
    ReleaseScope, SessionLifecycle, SessionSettings, StartSessionInput, StartSessionResult,
    StartTurnInput, SteerMode, SteerOutcome, TurnRunning, Unconfirmed,
};
use crate::auto_review;
use crate::import_id::session_ids_match;
use pockymoe_protocol::{HarnessBusyReason, HarnessLoadReason};

const HOLD_PROMPT: &str = "[remote-codex fixture: hold until controlled]";

#[derive(Clone)]
struct FixtureController {
    turn_id: String,
    tx: tokio::sync::mpsc::UnboundedSender<FixtureCommand>,
}

enum FixtureCommand {
    Complete(String),
    Fail(String),
    Request(String, String, tokio::sync::oneshot::Sender<()>),
    /// A command and what the automatic review said of it.
    Review(String, tokio::sync::oneshot::Sender<()>),
}

fn fixture_controllers() -> &'static Mutex<HashMap<String, FixtureController>> {
    static CONTROLLERS: OnceLock<Mutex<HashMap<String, FixtureController>>> = OnceLock::new();
    CONTROLLERS.get_or_init(Default::default)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureEventInput {
    pub r#type: String,
    pub thread_id: String,
    pub text: Option<String>,
}

impl crate::Supervisor {
    /// Only the fake-mode HTTP router exposes this control. Turn admission and
    /// settlement still use the ordinary durable prompt/runtime paths.
    pub async fn fixture_event(
        self: &Arc<Self>,
        input: FixtureEventInput,
    ) -> Result<serde_json::Value> {
        anyhow::ensure!(
            self.config.fake_runtime,
            "fixture controls require fake runtime"
        );
        anyhow::ensure!(
            matches!(
                input.r#type.as_str(),
                "start" | "complete" | "fail" | "approval" | "input" | "review"
            ),
            "invalid fixture event type"
        );
        self.get_thread(&input.thread_id)?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        if !fixture_controllers()
            .lock()
            .unwrap()
            .contains_key(&input.thread_id)
        {
            anyhow::ensure!(
                self.get_thread(&input.thread_id)?.active_turn_id.is_none(),
                "conflict: thread is running a non-controlled turn"
            );
            let prompt = serde_json::from_value(serde_json::json!({"prompt": HOLD_PROMPT}))?;
            self.accept_prompt(&input.thread_id, &prompt).await?;
            self.dispatch_inbox(input.thread_id.clone());
        }
        let controller = loop {
            let controller = fixture_controllers()
                .lock()
                .unwrap()
                .get(&input.thread_id)
                .cloned();
            if let Some(controller) = controller {
                break controller;
            }
            anyhow::ensure!(
                tokio::time::Instant::now() < deadline,
                "fixture turn did not start"
            );
            sleep(Duration::from_millis(2)).await;
        };
        let text = input.text.unwrap_or_else(|| match input.r#type.as_str() {
            "fail" => "Fixture: dependency registry unavailable; retry after reconnect.".into(),
            "approval" => "Run the focused regression checks?".into(),
            "input" => "Which rollout environment should be used?".into(),
            "review" => auto_review::APPROVED.into(),
            _ => "Implemented the change and verified the focused regression checks.".into(),
        });
        match input.r#type.as_str() {
            "start" => {}
            "approval" | "input" => {
                let (ack, ready) = tokio::sync::oneshot::channel();
                controller
                    .tx
                    .send(FixtureCommand::Request(input.r#type.clone(), text, ack))?;
                tokio::time::timeout_at(deadline, ready).await??;
            }
            "review" => {
                let (ack, ready) = tokio::sync::oneshot::channel();
                controller.tx.send(FixtureCommand::Review(text, ack))?;
                tokio::time::timeout_at(deadline, ready).await??;
            }
            _ => {
                let command = if input.r#type == "fail" {
                    FixtureCommand::Fail(text.clone())
                } else {
                    FixtureCommand::Complete(text.clone())
                };
                controller.tx.send(command)?;
                loop {
                    let thread = self.get_thread(&input.thread_id)?;
                    if thread.active_turn_id.is_none()
                        && thread.status != "running"
                        && !fixture_controllers()
                            .lock()
                            .unwrap()
                            .contains_key(&input.thread_id)
                    {
                        break;
                    }
                    anyhow::ensure!(
                        tokio::time::Instant::now() < deadline,
                        "fixture turn did not settle"
                    );
                    sleep(Duration::from_millis(2)).await;
                }
                if input.r#type == "fail" {
                    emit(
                        &self.bus,
                        &input.thread_id,
                        pockymoe_protocol::ThreadEventType::ThreadTurnFailed,
                        json!({
                            "turnId": controller.turn_id, "status": "failed", "error": text
                        }),
                    );
                }
            }
        }
        Ok(json!({"threadId":input.thread_id,"turnId":controller.turn_id,"type":input.r#type}))
    }
}

/// What the fake harness was asked, as the model would read it: turn prompts by
/// thread ID, steering input by provider session ID. Tests read it back with
/// `model_prompts`; IDs are unique, so parallel tests never share an entry.
static MODEL_PROMPTS: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Every prompt the fake harness received for a thread (turns) or a provider
/// session (steering), oldest first.
pub fn model_prompts(key: &str) -> Vec<String> {
    MODEL_PROMPTS
        .lock()
        .unwrap()
        .iter()
        .filter(|(id, _)| id == key)
        .map(|(_, prompt)| prompt.clone())
        .collect()
}

fn record_prompt(key: &str, prompt: &str) {
    let mut prompts = MODEL_PROMPTS.lock().unwrap();
    if prompts.len() >= 4096 {
        prompts.drain(..1024);
    }
    prompts.push((key.to_string(), prompt.to_string()));
}

/// The fake answers what the person typed; a share recipient's guardrail
/// (`[Pockymoe: sent by …]`, before a prompt or inside a goal) only reaches the
/// recorder.
fn typed_prompt(prompt: &str) -> std::borrow::Cow<'_, str> {
    // The delegate contract is the Supervisor's preamble, not what was asked,
    // so it must not make a short task look like a long one.
    if let Some(start) = prompt.find("[Pockymoe delegate contract]") {
        let end = prompt[start..]
            .find("\n\n")
            .map_or(prompt.len(), |end| start + end + 2);
        let rest = format!("{}{}", &prompt[..start], &prompt[end..]);
        return typed_prompt(&rest).into_owned().into();
    }
    // So is a template's preset prompt.
    if let Some(start) = prompt.find("[Pockymoe template instructions: ") {
        const END: &str = "[End of template instructions]\n\n";
        if let Some(end) = prompt[start..].find(END) {
            let rest = format!("{}{}", &prompt[..start], &prompt[start + end + END.len()..]);
            return typed_prompt(&rest).into_owned().into();
        }
    }
    let (command, rest) = match prompt.strip_prefix("/goal ") {
        Some(rest) => ("/goal ", rest),
        None => ("", prompt),
    };
    match rest
        .strip_prefix("[Pockymoe: sent by ")
        .and_then(|rest| rest.split_once(']'))
    {
        Some((_, typed)) => format!("{command}{}", typed.trim_start()).into(),
        None => prompt.into(),
    }
}

pub struct FakeRuntime {
    provider: Provider,
    active: Mutex<HashMap<String, String>>,
    sessions: Mutex<HashMap<String, String>>,
    /// What each loaded session would report as a process-backed harness.
    loads: Mutex<HashMap<String, LoadedSession>>,
    lifecycle: tokio::sync::broadcast::Sender<SessionLifecycle>,
    /// Every `session/new`, for tests of the settings a session starts with.
    starts: Mutex<Vec<StartSessionInput>>,
    started_at: Mutex<Option<String>>,
    goal: Mutex<Option<GoalState>>,
    import_sessions: Mutex<Vec<ImportSessionMeta>>,
    pending: Mutex<HashMap<String, Vec<ThreadActionRequestDto>>>,
    /// How long a long prompt ("inspect this repository" or over 180 typed
    /// characters) works before replying, unless interrupted.
    slow_turn: Mutex<Duration>,
    /// Sessions of the `e2e-missing-harness` agent: created, but never loadable.
    unloadable: Mutex<std::collections::HashSet<String>>,
    /// The fake harness uses no sign-ins, so it runs in any profile unless a
    /// test turns this off to stand for a runtime that cannot.
    profile_launch: std::sync::atomic::AtomicBool,
    /// The launch profile each start and fork ran in (`launch_profile`).
    launch_profiles: Mutex<Vec<(&'static str, Option<String>)>>,
    /// Test-only admission failures returned before a prompt reaches the fake
    /// harness. This lets Supervisor tests exercise safe retry behavior.
    start_turn_failures: Mutex<Vec<String>>,
    /// Stand for a harness that reviews approvals itself.
    reviewing: Mutex<Reviewing>,
    /// What becomes of a notice put into a running turn; `None`: none goes in.
    notices: Mutex<Option<NoticeInsertion>>,
}

#[derive(Default)]
struct Reviewing {
    /// The models it reviews with, and the one each session uses.
    models: Vec<String>,
    sessions: HashMap<String, String>,
    /// Every approval mode set, and every refusal the owner overruled.
    approvals: Vec<String>,
    allowed: Vec<serde_json::Value>,
}

/// The default work time of a long fake prompt, which E2E suites rely on to
/// interrupt, steer or queue behind a running turn.
const SLOW_TURN: Duration = Duration::from_secs(25);

/// An ACP agent id whose sessions are created but can never be loaded.
pub const MISSING_HARNESS: &str = "e2e-missing-harness";

impl FakeRuntime {
    /// Change how long later long prompts work, so a test that only needs a
    /// long prompt to finish does not wait the default 25 seconds.
    pub fn set_slow_turn(&self, duration: Duration) {
        *self.slow_turn.lock().unwrap() = duration;
    }

    pub fn with_slow_turn(self, duration: Duration) -> Self {
        self.set_slow_turn(duration);
        self
    }

    pub fn new(provider: Provider) -> Self {
        Self {
            provider,
            active: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            loads: Mutex::new(HashMap::new()),
            lifecycle: tokio::sync::broadcast::channel(64).0,
            starts: Mutex::new(Vec::new()),
            started_at: Mutex::new(None),
            goal: Mutex::new(None),
            import_sessions: Mutex::new(Vec::new()),
            pending: Default::default(),
            slow_turn: Mutex::new(SLOW_TURN),
            unloadable: Default::default(),
            profile_launch: std::sync::atomic::AtomicBool::new(true),
            launch_profiles: Default::default(),
            start_turn_failures: Default::default(),
            reviewing: Default::default(),
            notices: Default::default(),
        }
    }

    /// Stand for a harness that takes notices during a turn, with this outcome.
    /// One it did not certainly refuse is in `model_prompts` of the session.
    pub fn set_notices(&self, outcome: Option<NoticeInsertion>) {
        *self.notices.lock().unwrap() = outcome;
    }

    /// Review approvals automatically with these models only.
    pub fn set_auto_approval(&self, models: &[&str]) {
        self.reviewing.lock().unwrap().models = models.iter().map(|m| m.to_string()).collect();
    }

    pub fn approvals_set(&self) -> Vec<String> {
        self.reviewing.lock().unwrap().approvals.clone()
    }

    pub fn refusals_allowed(&self) -> Vec<serde_json::Value> {
        self.reviewing.lock().unwrap().allowed.clone()
    }

    /// Make the next visible turn fail before the prompt is admitted.
    pub fn fail_next_turn_before_admission(&self, error: impl Into<String>) {
        self.start_turn_failures.lock().unwrap().push(error.into());
    }

    /// Stand for a runtime that cannot launch in a personal profile.
    pub fn set_profile_launch(&self, supported: bool) {
        self.profile_launch
            .store(supported, std::sync::atomic::Ordering::SeqCst);
    }

    async fn controlled_turn(
        &self,
        input: &StartTurnInput,
        bus: &EventBus,
        cancel: CancellationToken,
    ) -> Result<Vec<ThreadHistoryItemDto>> {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        fixture_controllers().lock().unwrap().insert(
            input.thread_id.clone(),
            FixtureController {
                turn_id: input.turn_id.clone(),
                tx,
            },
        );
        struct Cleanup<'a>(&'a FakeRuntime, String);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                fixture_controllers().lock().unwrap().remove(&self.1);
                self.0.pending.lock().unwrap().remove(&self.1);
            }
        }
        let _cleanup = Cleanup(self, input.thread_id.clone());
        emit(
            bus,
            &input.thread_id,
            pockymoe_protocol::ThreadEventType::ThreadTurnStarted,
            json!({"turnId":input.turn_id}),
        );
        let mut reviewed = Vec::new();
        let outcome = loop {
            tokio::select! {
                _ = cancel.cancelled() => break ("interrupted", String::new()),
                command = rx.recv() => match command {
                    Some(FixtureCommand::Review(verdict, ack)) => {
                        let number = reviewed.len() + 1;
                        let (row, card) = reviewed_command(&input.turn_id, number, &verdict);
                        emit(bus, &input.thread_id, pockymoe_protocol::ThreadEventType::ThreadItemCompleted, json!({"turnId":input.turn_id,"item":row}));
                        reviewed.push(row);
                        if let Some(request) = card {
                            self.pending.lock().unwrap().entry(input.thread_id.clone()).or_default().push(request.clone());
                            emit(bus, &input.thread_id, pockymoe_protocol::ThreadEventType::ThreadRequestCreated, json!({"request":request}));
                        }
                        let _ = ack.send(());
                    }
                    Some(FixtureCommand::Complete(text)) => break ("completed", text),
                    Some(FixtureCommand::Fail(text)) => break ("failed", text),
                    Some(FixtureCommand::Request(kind, text, ack)) => {
                        let request = ThreadActionRequestDto {
                            id: format!("fixture-request-{}", Uuid::new_v4()),
                            kind: if kind == "input" { "requestUserInput" } else { "permissionRequest" }.into(),
                            title: text.clone(), description: Some(text),
                            turn_id: Some(input.turn_id.clone()), item_id: None,
                            created_at: now_rfc3339(),
                            questions: if kind == "input" { vec![json!({
                                "id":"environment", "header":"Environment", "question":"Which rollout environment?",
                                "options":[{"label":"Staging","description":"Validate before production."},
                                    {"label":"Preview","description":"Use an isolated preview."}]
                            })] } else { vec![] },
                            accepts_message: true,
            operation: None,
                        };
                        self.pending.lock().unwrap().entry(input.thread_id.clone()).or_default().push(request.clone());
                        emit(bus, &input.thread_id, pockymoe_protocol::ThreadEventType::ThreadRequestCreated, json!({"request":request}));
                        let _ = ack.send(());
                    }
                    None => break ("interrupted", String::new()),
                }
            }
        };
        let requests = self
            .pending
            .lock()
            .unwrap()
            .remove(&input.thread_id)
            .unwrap_or_default();
        for request in requests {
            emit(
                bus,
                &input.thread_id,
                pockymoe_protocol::ThreadEventType::ThreadRequestResolved,
                json!({"requestId":request.id}),
            );
        }
        let (status, text) = outcome;
        let items = if status == "completed" {
            let result = item(&format!("{}:assistant", input.turn_id), &text, Some(status));
            emit(
                bus,
                &input.thread_id,
                pockymoe_protocol::ThreadEventType::ThreadItemCompleted,
                json!({"turnId":input.turn_id,"item":result}),
            );
            reviewed.push(result);
            reviewed
        } else {
            reviewed
        };
        emit(
            bus,
            &input.thread_id,
            pockymoe_protocol::ThreadEventType::ThreadTurnCompleted,
            json!({
                "turnId":input.turn_id,"status":status,"error":if status == "failed" {Some(text.clone())} else {None}
            }),
        );
        if status == "failed" {
            bail!("{text}");
        }
        Ok(items)
    }

    fn record_load(&self, session_id: &str, reason: Option<HarnessLoadReason>) {
        let now = chrono::Utc::now();
        let intent = crate::actor::load_intent();
        let session = LoadedSession {
            session_id: session_id.into(),
            thread_id: intent.as_ref().map(|intent| intent.thread_id.clone()),
            process_id: Uuid::new_v4().to_string(),
            root_pid: None,
            load_reason: reason.unwrap_or_else(|| {
                intent
                    .as_ref()
                    .map_or(HarnessLoadReason::Other, |intent| intent.reason)
            }),
            requested_at: intent.map_or(now, |intent| intent.requested_at),
            loaded_at: now,
            last_activity_at: now,
            prompted: false,
            baseline: Vec::new(),
            busy: Vec::new(),
        };
        let _ = self.lifecycle.send(SessionLifecycle::Loaded {
            session_id: session.session_id.clone(),
            thread_id: session.thread_id.clone(),
            reason: session.load_reason,
            requested_at: session.requested_at,
        });
        self.loads
            .lock()
            .unwrap()
            .insert(session_id.into(), session);
    }

    pub fn seed_pending_requests(&self, thread: &str, requests: Vec<ThreadActionRequestDto>) {
        self.pending.lock().unwrap().insert(thread.into(), requests);
    }

    /// Simulate a dead process while its in-flight request still awaits cancellation.
    pub fn simulate_process_exit(&self) {
        self.sessions.lock().unwrap().clear();
        self.loads.lock().unwrap().clear();
    }

    /// The holder of the profile each start and fork ran in, in order.
    pub fn launch_profiles(&self) -> Vec<(&'static str, Option<String>)> {
        self.launch_profiles.lock().unwrap().clone()
    }

    fn record_launch_profile(&self, operation: &'static str) {
        let profile = crate::interaction::launch_profile().map(|p| p.user_id);
        self.launch_profiles
            .lock()
            .unwrap()
            .push((operation, profile));
    }

    pub fn started_sessions(&self) -> Vec<StartSessionInput> {
        self.starts.lock().unwrap().clone()
    }

    /// Serve `fork` from `parent`'s process, as Claude and Grok forks are.
    pub fn share_process(&self, parent: &str, fork: &str) {
        let mut loads = self.loads.lock().unwrap();
        if let Some(process) = loads.get(parent).map(|load| load.process_id.clone()) {
            if let Some(load) = loads.get_mut(fork) {
                load.process_id = process;
            }
        }
    }

    fn touch(&self, session_id: &str, prompted: bool) {
        if let Some(load) = self.loads.lock().unwrap().get_mut(session_id) {
            load.last_activity_at = chrono::Utc::now();
            load.prompted |= prompted;
        }
    }

    pub fn seed_import_session(&self, session: ImportSessionMeta) {
        self.import_sessions.lock().unwrap().push(session);
    }

    fn agent_id(&self) -> &'static str {
        self.provider.as_str()
    }

    fn caps(&self) -> AgentProviderCapabilitiesDto {
        let mut caps = AgentProviderCapabilitiesDto::conversational();
        let negotiated = match self.provider {
            Provider::Claude => NegotiatedCaps {
                load_session: true,
                resume: true,
                close: true,
                fork: true,
                steer: true,
                image: true,
                ..NegotiatedCaps::default()
            },
            _ => NegotiatedCaps {
                load_session: true,
                resume: true,
                close: true,
                steer: true,
                image: true,
                goals: true,
                ..NegotiatedCaps::default()
            },
        };
        adapter_for(self.agent_id()).patch_capabilities(&mut caps, &negotiated);
        caps.sessions.import_local = true;
        // A scripted quick ask (`quick_ask` below), for the Web's tests.
        caps.controls.quick_ask = true;
        caps.controls.quick_ask_conversations = true;
        caps
    }

    fn models() -> Vec<ModelOptionDto> {
        vec![
            ModelOptionDto {
                id: "ios-e2e-stream".into(),
                model: "ios-e2e-stream".into(),
                display_name: "E2E Stream".into(),
                description: "Deterministic streaming test model.".into(),
                is_default: true,
                hidden: false,
                supported_reasoning_efforts: efforts(),
                default_reasoning_effort: Some("medium".into()),
                input: vec!["text".into(), "image".into()],
                context_window: None,
                auto_approval: None,
                selection_kind: Some("model".into()),
                acp_agent: None,
            },
            ModelOptionDto {
                id: "gpt-5.4".into(),
                model: "gpt-5.4".into(),
                display_name: "GPT-5.4".into(),
                description: "Default coding model.".into(),
                is_default: false,
                hidden: false,
                supported_reasoning_efforts: efforts(),
                default_reasoning_effort: Some("medium".into()),
                input: vec!["text".into(), "image".into()],
                context_window: None,
                auto_approval: None,
                selection_kind: Some("model".into()),
                acp_agent: None,
            },
        ]
    }
}

fn efforts() -> Vec<ReasoningEffortOptionDto> {
    ["low", "medium", "high"]
        .into_iter()
        .map(|level| ReasoningEffortOptionDto {
            reasoning_effort: level.into(),
            description: level.to_string(),
        })
        .collect()
}

fn emit(
    bus: &EventBus,
    thread_id: &str,
    event_type: pockymoe_protocol::ThreadEventType,
    payload: serde_json::Value,
) {
    bus.emit(ThreadEventEnvelope {
        event_type,
        thread_id: thread_id.into(),
        timestamp: now_rfc3339(),
        payload,
    });
}

#[async_trait]
impl AgentRuntime for FakeRuntime {
    /// Streams `Aside: <question>` word by word. A question with `[slow]`
    /// writes slowly (for Stop), and one with `[fail]` fails like an
    /// upstream error.
    async fn quick_ask(
        &self,
        _session_id: &str,
        _cwd: &str,
        _settings: SessionSettings,
        prompt: &str,
        stream: crate::actor::QuickStream,
    ) -> Result<crate::actor::QuickAnswer> {
        let question = prompt.rsplit("\n\n").next().unwrap_or(prompt).trim();
        let pause =
            std::time::Duration::from_millis(if question.contains("[slow]") { 400 } else { 20 });
        stream.phase(crate::actor::QuickPhase::Thinking);
        tokio::time::sleep(pause).await;
        if question.contains("[fail]") {
            anyhow::bail!("model: API Error: 529 overloaded (fake)");
        }
        let answer = format!("Aside: {question}");
        stream.phase(crate::actor::QuickPhase::Writing);
        for (index, word) in answer.split(' ').enumerate() {
            if stream.cancel.is_cancelled() {
                anyhow::bail!("stopped: the quick ask was stopped");
            }
            stream.text(&if index == 0 {
                word.to_owned()
            } else {
                format!(" {word}")
            });
            tokio::select! {
                () = tokio::time::sleep(pause) => {}
                () = stream.cancel.cancelled() => anyhow::bail!("stopped: the quick ask was stopped"),
            }
        }
        Ok(crate::actor::QuickAnswer {
            answer,
            method: "fake-quick-ask".into(),
            model: None,
            usage: crate::actor::QuickUsage {
                requests: 1,
                input_tokens: 1000 + prompt.len() as u64,
                cached_input_tokens: 1000,
                cache_write_input_tokens: 0,
                output_tokens: question.len() as u64 / 4 + 2,
            },
            refused_tools: 0,
        })
    }
    fn provider(&self) -> Provider {
        self.provider
    }

    fn profile_launch_supported(&self) -> bool {
        self.profile_launch
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn descriptor(&self) -> AgentBackendDto {
        let started = self.started_at.lock().unwrap().clone();
        let caps = self.caps();
        let mut schema = AgentBackendManagementSchemaDto::default();
        schema.toolbox_items = toolbox_from_capabilities(&caps);
        AgentBackendDto {
            provider: self.provider,
            display_name: format!("Fake {}", self.provider.as_str()),
            description: "Deterministic runtime for local tests.".into(),
            enabled: true,
            is_default: self.provider == Provider::Codex,
            status: AgentRuntimeStatusDto {
                state: "ready".into(),
                transport: "none".into(),
                last_started_at: started,
                last_error: None,
                restart_count: 0,
            },
            capabilities: caps,
            management_schema: schema,
            installation: AgentBackendInstallationDto {
                package_name: Some("pockymoe-e2e-fake-runtime".into()),
                installed: true,
                installed_version: Some("test".into()),
                latest_version: None,
                install_command: None,
                update_command: None,
                busy: false,
                last_error: None,
            },
        }
    }

    fn negotiated_caps(&self, _agent_id: Option<&str>) -> AgentProviderCapabilitiesDto {
        self.caps()
    }

    fn session_negotiated_caps(
        &self,
        _agent_id: Option<&str>,
        session_id: &str,
    ) -> AgentProviderCapabilitiesDto {
        let mut caps = self.caps();
        let reviewing = self.reviewing.lock().unwrap();
        caps.controls.auto_approval = reviewing
            .sessions
            .get(session_id)
            .is_some_and(|model| reviewing.models.contains(model));
        caps
    }

    async fn apply_session_settings(
        &self,
        session_id: &str,
        settings: SessionSettings,
    ) -> Result<()> {
        let mut reviewing = self.reviewing.lock().unwrap();
        if let Some(model) = settings.model {
            reviewing.sessions.insert(session_id.into(), model);
        }
        reviewing.approvals.extend(settings.approval_mode);
        Ok(())
    }

    async fn allow_refused(&self, _session_id: &str, review: &serde_json::Value) -> Result<()> {
        self.reviewing.lock().unwrap().allowed.push(review.clone());
        Ok(())
    }

    async fn start(&self) -> Result<()> {
        *self.started_at.lock().unwrap() = Some(now_rfc3339());
        Ok(())
    }

    async fn list_models(
        &self,
        agent_id: Option<&str>,
        _cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>> {
        let mut models = Self::models();
        if self.provider == Provider::Claude || agent_id == Some("claude") {
            let mut opus = models[0].clone();
            opus.id = "claude-opus-5-5".into();
            opus.model = opus.id.clone();
            opus.display_name = "Opus 5.5".into();
            let mut sonnet = opus.clone();
            sonnet.id = "claude-sonnet-5-5".into();
            sonnet.model = sonnet.id.clone();
            sonnet.display_name = "Sonnet 5.5".into();
            models.retain(|model| !model.id.starts_with("gpt"));
            models.extend([opus, sonnet]);
        }
        let reviewing = self.reviewing.lock().unwrap();
        if !reviewing.models.is_empty() {
            for model in &mut models {
                model.auto_approval = Some(reviewing.models.contains(&model.model));
            }
        }
        Ok(models)
    }

    async fn list_agents(&self) -> Result<Vec<ModelOptionDto>> {
        Ok(vec![])
    }

    async fn capabilities(&self, agent_id: Option<&str>) -> Result<AgentCapabilitySnapshotDto> {
        Ok(AgentCapabilitySnapshotDto {
            provider: self.provider,
            agent_id: agent_id.unwrap_or(self.agent_id()).into(),
            availability: "ready".into(),
            negotiated: None,
            effective_capabilities: Some(self.caps()),
            toolbox_items: self.toolbox(agent_id),
        })
    }

    async fn start_session(&self, input: StartSessionInput) -> Result<StartSessionResult> {
        let id = if input.agent_id.as_deref() == Some("deepseek") {
            format!("deepseek::e2e-session-{}", Uuid::new_v4())
        } else {
            format!("e2e-session-{}", Uuid::new_v4())
        };
        self.record_launch_profile("start");
        self.starts.lock().unwrap().push(input.clone());
        self.reviewing
            .lock()
            .unwrap()
            .sessions
            .insert(id.clone(), input.model.clone());
        // A harness that was there when the thread was created and is gone when
        // its queue runs, so labs can exercise a delegate that cannot start.
        if input.agent_id.as_deref() == Some(MISSING_HARNESS) {
            self.unloadable.lock().unwrap().insert(id.clone());
            return Ok(StartSessionResult {
                provider_session_id: id,
                model: Some(input.model),
                reasoning_effort: input.reasoning_effort,
            });
        }
        self.sessions.lock().unwrap().insert(id.clone(), input.cwd);
        self.record_load(&id, None);
        Ok(StartSessionResult {
            provider_session_id: id,
            model: Some(input.model),
            reasoning_effort: input.reasoning_effort,
        })
    }

    async fn resume_session(
        &self,
        session_id: &str,
        cwd: Option<&str>,
        settings: SessionSettings,
    ) -> Result<StartSessionResult> {
        if let Some(model) = settings.model {
            let mut reviewing = self.reviewing.lock().unwrap();
            reviewing.sessions.insert(session_id.into(), model);
        }
        if self.unloadable.lock().unwrap().contains(session_id) {
            bail!("fixture: the {MISSING_HARNESS} harness is not installed on this device");
        }
        let inserted = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions
                .insert(session_id.into(), cwd.unwrap_or(".").into())
                .is_none()
        };
        if inserted {
            self.record_load(session_id, None);
        }
        Ok(StartSessionResult {
            provider_session_id: session_id.into(),
            model: None,
            reasoning_effort: None,
        })
    }

    async fn execution_state(&self, session: &str) -> crate::actor::ExecutionState {
        if let Some(turn) = self.active.lock().unwrap().get(session) {
            return crate::actor::ExecutionState::Running {
                turn_id: turn.clone(),
            };
        }
        if self.sessions.lock().unwrap().contains_key(session) {
            crate::actor::ExecutionState::Idle
        } else {
            crate::actor::ExecutionState::Unknown
        }
    }

    async fn start_turn(
        &self,
        input: StartTurnInput,
        bus: EventBus,
        cancel: CancellationToken,
    ) -> Result<Vec<ThreadHistoryItemDto>> {
        if input.hidden {
            return Ok(vec![]);
        }
        if let Some(error) = self.start_turn_failures.lock().unwrap().pop() {
            return Err(anyhow!(error));
        }
        // An opt-in lab fixture exercises the same per-thread CLI environment
        // that an ACP harness receives. No identity is written to test state.
        if let Some(driver) = std::env::var_os("POCKYMOE_E2E_FAKE_CLI_DRIVER") {
            let mut command = tokio::process::Command::new(driver);
            for key in crate::child_process::inherited_host_identity() {
                command.env_remove(key);
            }
            command
                .envs(crate::interaction::launch_env())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let child = command.spawn()?;
            // The fixture is a persistent harness peer; it owns its job loop.
            drop(child);
        }
        self.active
            .lock()
            .unwrap()
            .insert(input.provider_session_id.clone(), input.turn_id.clone());
        struct ActiveGuard<'a>(&'a Mutex<HashMap<String, String>>, String);
        impl Drop for ActiveGuard<'_> {
            fn drop(&mut self) {
                self.0.lock().unwrap().remove(&self.1);
            }
        }
        let _active = ActiveGuard(&self.active, input.provider_session_id.clone());
        self.touch(&input.provider_session_id, true);
        record_prompt(&input.thread_id, &input.prompt);
        if input.prompt.ends_with(HOLD_PROMPT) {
            return self.controlled_turn(&input, &bus, cancel).await;
        }

        if let Some(argument) = input.prompt.strip_prefix("/goal ") {
            self.set_goal(
                &input.provider_session_id,
                (argument != "resume").then(|| argument.to_string()),
                Some("active".into()),
            )
            .await?;
        }
        let typed = typed_prompt(&input.prompt);
        let reply = reply_for(&typed);
        let item_id = format!("{}:assistant", input.turn_id);
        emit(
            &bus,
            &input.thread_id,
            pockymoe_protocol::ThreadEventType::ThreadTurnStarted,
            json!({ "turnId": input.turn_id }),
        );
        if input.prompt.starts_with("Split prompt-queue.ts") {
            let hold = input.prompt.ends_with("(live)");
            return demo_live_turn(&input, &bus, &cancel, hold).await;
        }
        let slow = typed.len() > 180 || typed.to_lowercase().contains("inspect this repository");
        if slow {
            let slow_turn = *self.slow_turn.lock().unwrap();
            tokio::select! {
                _ = cancel.cancelled() => {
                    emit(&bus, &input.thread_id, pockymoe_protocol::ThreadEventType::ThreadTurnCompleted, json!({
                        "turnId": input.turn_id,
                        "status": "interrupted",
                        "error": null
                    }));
                    return Ok(vec![item(&item_id, "", Some("interrupted"))]);
                }
                _ = sleep(slow_turn) => {}
            }
        } else {
            for (i, ch) in reply.chars().enumerate() {
                if cancel.is_cancelled() {
                    emit(
                        &bus,
                        &input.thread_id,
                        pockymoe_protocol::ThreadEventType::ThreadTurnCompleted,
                        json!({
                            "turnId": input.turn_id,
                            "status": "interrupted",
                            "error": null
                        }),
                    );
                    return Ok(vec![item(&item_id, "", Some("interrupted"))]);
                }
                emit(
                    &bus,
                    &input.thread_id,
                    pockymoe_protocol::ThreadEventType::ThreadOutputDelta,
                    json!({
                        "turnId": input.turn_id,
                        "itemId": item_id,
                        "sequence": i,
                        "delta": ch.to_string(),
                    }),
                );
                sleep(Duration::from_millis(4)).await;
            }
        }
        let final_item = item(&item_id, &reply, Some("completed"));
        emit(
            &bus,
            &input.thread_id,
            pockymoe_protocol::ThreadEventType::ThreadItemCompleted,
            json!({ "turnId": input.turn_id, "item": final_item }),
        );
        emit(
            &bus,
            &input.thread_id,
            pockymoe_protocol::ThreadEventType::ThreadTurnCompleted,
            json!({
                "turnId": input.turn_id,
                "status": "completed",
                "error": null
            }),
        );
        Ok(vec![final_item])
    }

    async fn interrupt(&self, _session_id: &str, _turn_id: &str) -> Result<()> {
        Ok(())
    }

    async fn send_input(
        &self,
        session_id: &str,
        _turn_id: &str,
        prompt: &str,
    ) -> Result<SteerOutcome> {
        // A refusal before delivery, and an answer that never came after it.
        if prompt.contains("fake:steer-refused") {
            anyhow::bail!("conflict: the fake harness refused the message");
        }
        record_prompt(session_id, prompt);
        if prompt.contains("fake:steer-unconfirmed") {
            return Err(Unconfirmed("the fake harness did not answer".into()).into());
        }
        Ok(if prompt.contains("fake:steer-deferred") {
            SteerOutcome::written(SteerMode::Deferred)
        } else {
            SteerOutcome::acknowledged(SteerMode::Injected)
        })
    }

    async fn notice_slot(&self, _session_id: &str, turn_id: &str) -> Option<String> {
        self.notices
            .lock()
            .unwrap()
            .is_some()
            .then(|| turn_id.into())
    }

    async fn insert_notice(&self, session_id: &str, _slot: &str, text: &str) -> NoticeInsertion {
        let outcome = self.notices.lock().unwrap().clone();
        match outcome {
            Some(NoticeInsertion::Refused(reason)) => NoticeInsertion::Refused(reason),
            Some(taken) => {
                record_prompt(session_id, text);
                taken
            }
            None => NoticeInsertion::Refused("no notices".into()),
        }
    }

    async fn pending_requests(&self, thread: &str) -> Vec<ThreadActionRequestDto> {
        self.pending
            .lock()
            .unwrap()
            .get(thread)
            .cloned()
            .unwrap_or_default()
    }

    async fn respond_permission(
        &self,
        request_id: &str,
        _allow: bool,
        _answer: Option<&str>,
    ) -> Result<()> {
        for requests in self.pending.lock().unwrap().values_mut() {
            requests.retain(|request| request.id != request_id);
        }
        Ok(())
    }

    async fn compact_session(
        &self,
        _session_id: &str,
        _thread_id: &str,
        _bus: EventBus,
    ) -> Result<()> {
        if adapter_for(self.agent_id()).compact_prompt().is_none() {
            bail!("this harness does not implement compact");
        }
        Ok(())
    }

    async fn rewind_session(&self, session_id: &str, _turns: u32) -> Result<()> {
        if !self.sessions.lock().unwrap().contains_key(session_id) {
            bail!("session not found");
        }
        Ok(())
    }
    async fn fork_session(&self, session_id: &str) -> Result<StartSessionResult> {
        self.record_launch_profile("fork");
        if !self.caps().branching.fork {
            bail!("this harness does not support session/fork");
        }
        let id = format!("{session_id}-fork-{}", Uuid::new_v4());
        self.sessions
            .lock()
            .unwrap()
            .insert(id.clone(), "fork".into());
        self.record_load(&id, Some(HarnessLoadReason::Fork));
        if let Some(load) = self.loads.lock().unwrap().get_mut(&id) {
            load.thread_id = None;
        }
        Ok(StartSessionResult {
            provider_session_id: id,
            model: None,
            reasoning_effort: None,
        })
    }

    async fn stage_goal(&self, _session_id: &str, goal: GoalState) -> Result<()> {
        *self.goal.lock().unwrap() = Some(goal);
        Ok(())
    }

    async fn goal_prompt(&self, _session_id: &str, argument: &str) -> Result<Option<String>> {
        Ok(self
            .caps()
            .controls
            .goals
            .then(|| format!("/goal {argument}")))
    }

    async fn get_goal(&self, _session_id: &str) -> Result<Option<GoalState>> {
        Ok(self.goal.lock().unwrap().clone())
    }

    async fn set_goal(
        &self,
        _session_id: &str,
        objective: Option<String>,
        status: Option<String>,
    ) -> Result<Option<GoalState>> {
        if !self.caps().controls.goals {
            bail!("this harness does not support goals");
        }
        let mut current = self.goal.lock().unwrap();
        let next = if objective.as_ref().map(|s| s.is_empty()).unwrap_or(true)
            && status.as_deref() == Some("clear")
        {
            None
        } else if let Some(objective) = objective {
            Some(GoalState {
                objective,
                status: status.unwrap_or_else(|| "active".into()),
                tokens_used: 0,
                time_used_seconds: 0,
            })
        } else if let Some(mut goal) = current.clone() {
            if let Some(status) = status {
                goal.status = status;
            }
            Some(goal)
        } else {
            Some(GoalState {
                objective: "goal".into(),
                status: status.unwrap_or_else(|| "active".into()),
                tokens_used: 0,
                time_used_seconds: 0,
            })
        };
        *current = next.clone();
        Ok(next)
    }

    async fn list_import_sessions(&self, agent_id: Option<&str>) -> Result<Vec<ImportSessionMeta>> {
        let wanted = agent_id.unwrap_or(self.agent_id());
        Ok(self
            .import_sessions
            .lock()
            .unwrap()
            .iter()
            .filter(|session| session.agent_id == wanted || session.agent_id == self.agent_id())
            .cloned()
            .collect())
    }

    fn session_loaded(&self, session_id: &str) -> bool {
        let sessions = self.sessions.lock().unwrap();
        sessions.contains_key(session_id)
            || sessions
                .keys()
                .any(|stored| session_ids_match(stored, session_id))
    }

    async fn loaded_sessions(&self) -> Vec<LoadedSession> {
        let active = self.active.lock().unwrap().clone();
        let goal_active = self
            .goal
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|goal| goal.status == "active");
        self.loads
            .lock()
            .unwrap()
            .values()
            .cloned()
            .map(|mut load| {
                if active.contains_key(&load.session_id) {
                    load.busy.push(HarnessBusyReason::Turn);
                    if goal_active {
                        load.busy.push(HarnessBusyReason::Goal);
                    }
                }
                load
            })
            .collect()
    }

    async fn release_loaded(
        &self,
        session_id: &str,
        scope: ReleaseScope,
        process_id: Option<&str>,
    ) -> Result<Vec<LoadedSession>> {
        let key = self
            .sessions
            .lock()
            .unwrap()
            .keys()
            .find(|stored| session_ids_match(stored, session_id))
            .cloned();
        let Some(key) = key else {
            return Ok(Vec::new());
        };
        if self.active.lock().unwrap().contains_key(&key) {
            return Err(TurnRunning.into());
        }
        if process_id.is_some_and(|expected| {
            self.loads
                .lock()
                .unwrap()
                .get(&key)
                .is_some_and(|load| load.process_id != expected)
        }) {
            bail!("conflict: The harness was reloaded; check it again");
        }
        let mut loads = self.loads.lock().unwrap();
        let process = loads.get(&key).map(|load| load.process_id.clone());
        let keys: Vec<String> = match scope {
            ReleaseScope::Session => vec![key],
            ReleaseScope::Process => loads
                .values()
                .filter(|load| Some(&load.process_id) == process.as_ref())
                .map(|load| load.session_id.clone())
                .collect(),
        };
        if keys
            .iter()
            .any(|key| self.active.lock().unwrap().contains_key(key))
        {
            return Err(TurnRunning.into());
        }
        let mut sessions = self.sessions.lock().unwrap();
        Ok(keys
            .iter()
            .filter_map(|key| {
                sessions.remove(key);
                loads.remove(key)
            })
            .collect())
    }

    fn lifecycle(&self) -> Option<tokio::sync::broadcast::Receiver<SessionLifecycle>> {
        Some(self.lifecycle.subscribe())
    }

    async fn touch_session(&self, session_id: &str) {
        self.touch(session_id, false);
    }
}

/// A prompt starting "Split prompt-queue.ts" runs a scripted coding turn with
/// narration, commands, an edit with a diff, a failure and a plan, for looking
/// at live transcripts. Ending it with "(live)" keeps the turn running after
/// its last step until it is interrupted.
async fn demo_live_turn(
    input: &StartTurnInput,
    bus: &EventBus,
    cancel: &CancellationToken,
    hold: bool,
) -> Result<Vec<ThreadHistoryItemDto>> {
    let turn = input.turn_id.as_str();
    let thread = input.thread_id.as_str();
    let mut items: Vec<ThreadHistoryItemDto> = Vec::new();
    let mut sequence = 0i64;
    let mut put = |value: serde_json::Value| -> ThreadHistoryItemDto {
        let mut item: ThreadHistoryItemDto = serde_json::from_value(value).expect("demo item");
        if let Some(existing) = items.iter_mut().find(|existing| existing.id == item.id) {
            item.sequence = existing.sequence;
            item.created_at = existing.created_at.clone();
            *existing = item.clone();
        } else {
            sequence += 1;
            item.sequence = Some(sequence);
            item.created_at = Some(now_rfc3339());
            items.push(item.clone());
        }
        let done = matches!(item.status.as_deref(), Some("completed" | "failed"));
        emit(
            bus,
            thread,
            if done {
                pockymoe_protocol::ThreadEventType::ThreadItemCompleted
            } else {
                pockymoe_protocol::ThreadEventType::ThreadItemStarted
            },
            json!({ "turnId": turn, "item": item }),
        );
        item
    };
    let tool = |name: &str, status: &str, input: &str, output: &str| {
        format!(
            "Tool: {name}\n\nKind: execute\n\nStatus: {status}\n\nInput:\n{input}\n\nOutput:\n{}",
            json!(output)
        )
    };
    let pause = |ms: u64| async move {
        tokio::select! { _ = cancel.cancelled() => false, _ = sleep(Duration::from_millis(ms)) => true }
    };
    let interrupted = |items: Vec<ThreadHistoryItemDto>| {
        emit(
            bus,
            thread,
            pockymoe_protocol::ThreadEventType::ThreadTurnCompleted,
            json!({ "turnId": turn, "status": "interrupted", "error": null }),
        );
        Ok(items)
    };
    let id = |name: &str| format!("{turn}:{name}");
    let step = 900;

    put(
        json!({"id": id("think-1"), "kind": "reasoning", "text": "**Reading the queue before moving storage**\n\nThe queue mixes ordering and persistence; tests cover both through `PromptQueue`.", "status": "completed"}),
    );
    if !pause(step).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("say-1"), "kind": "agentMessage", "text": "I'll start by reading the queue and its tests, then separate the storage code.", "status": "completed", "responsePhase": "commentary"}),
    );
    if !pause(step).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("rg"), "kind": "commandExecution", "text": "/bin/bash -lc \"rg -n \\\"PromptQueue\\\" src tests\"", "status": "inProgress"}),
    );
    if !pause(step).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("rg"), "kind": "commandExecution", "text": "/bin/bash -lc \"rg -n \\\"PromptQueue\\\" src tests\"", "status": "completed",
        "detailText": tool("exec_command", "completed", "{\"command\": \"rg -n PromptQueue src tests\"}", "src/prompt-queue.ts:12:export class PromptQueue {\nsrc/server.ts:41:  const queue = new PromptQueue(runtime, file);\ntests/queue.test.ts:3:import { PromptQueue } from '../src/prompt-queue';\ntests/durable-queue.test.ts:5:import { PromptQueue } from '../src/prompt-queue';")}),
    );
    put(
        json!({"id": id("read"), "kind": "fileRead", "text": "src/prompt-queue.ts", "status": "completed"}),
    );
    put(
        json!({"id": id("test-1"), "kind": "commandExecution", "text": "node --test tests/queue.test.ts", "status": "inProgress"}),
    );
    if !pause(step * 2).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("test-1"), "kind": "commandExecution", "text": "node --test tests/queue.test.ts", "status": "completed",
        "detailText": tool("exec_command", "completed", "{\"command\": \"node --test tests/queue.test.ts\"}", "✔ keeps prompt order (2.1ms)\n✔ steers the running turn (0.8ms)\nℹ tests 2\nℹ pass 2\nℹ fail 0")}),
    );
    put(
        json!({"id": id("edit"), "kind": "fileChange", "text": "src/queue-store.ts", "previewText": "src/queue-store.ts", "status": "completed", "changedFiles": 1, "addedLines": 2, "removedLines": 1,
        "detailText": "--- a/src/queue-store.ts\n+++ b/src/queue-store.ts\n@@ -12,6 +12,7 @@\n export function load(file: string) {\n-  return JSON.parse(readFileSync(file));\n+  const text = readFileSync(file, \"utf8\");\n+  return JSON.parse(text);\n }\n \n export function save(file: string, queue: QueueState) {"}),
    );
    if !pause(step).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("say-2"), "kind": "agentMessage", "text": "Persistence now lives in `queue-store.ts`; `PromptQueue` only keeps ordering. The queue tests pass.", "status": "completed", "responsePhase": "commentary"}),
    );
    emit(
        bus,
        thread,
        pockymoe_protocol::ThreadEventType::ThreadPlanUpdated,
        json!({"turnId": turn, "explanation": null, "plan": [
            {"step": "Extract storage", "status": "completed"},
            {"step": "Update durable-queue tests", "status": "inProgress"},
            {"step": "Document the file format", "status": "pending"}
        ]}),
    );
    if !pause(step).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("test-2"), "kind": "commandExecution", "text": "node --test tests/durable-queue.test.ts", "status": "inProgress"}),
    );
    if !pause(step * 2).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("test-2"), "kind": "commandExecution", "text": "node --test tests/durable-queue.test.ts", "status": "failed",
        "detailText": tool("exec_command", "failed", "{\"command\": \"node --test tests/durable-queue.test.ts\"}", "Exit code 1\n✖ restores the queue after restart (4.2ms)\n  Error: ENOENT: no such file or directory, open 'fixtures/queue.json'\nℹ tests 3\nℹ pass 2\nℹ fail 1")}),
    );
    put(
        json!({"id": id("say-3"), "kind": "agentMessage", "text": "One durable-queue test still fails because of the fixture path; I'll fix that next.", "status": "completed", "responsePhase": "commentary"}),
    );
    put(
        json!({"id": id("fix"), "kind": "commandExecution", "text": "sed -i 's#fixtures/queue.json#tests/fixtures/queue.json#' tests/durable-queue.test.ts && node --test tests/durable-queue.test.ts", "status": "inProgress"}),
    );
    if hold {
        cancel.cancelled().await;
        return interrupted(items);
    }
    if !pause(step * 2).await {
        return interrupted(items);
    }
    put(
        json!({"id": id("fix"), "kind": "commandExecution", "text": "sed -i 's#fixtures/queue.json#tests/fixtures/queue.json#' tests/durable-queue.test.ts && node --test tests/durable-queue.test.ts", "status": "completed",
        "detailText": tool("exec_command", "completed", "{}", "✔ restores the queue after restart (3.9ms)\nℹ tests 3\nℹ pass 3\nℹ fail 0")}),
    );
    emit(
        bus,
        thread,
        pockymoe_protocol::ThreadEventType::ThreadPlanUpdated,
        json!({"turnId": turn, "explanation": null, "plan": [
            {"step": "Extract storage", "status": "completed"},
            {"step": "Update durable-queue tests", "status": "completed"},
            {"step": "Document the file format", "status": "completed"}
        ]}),
    );
    put(
        json!({"id": id("answer"), "kind": "agentMessage", "status": "completed", "responsePhase": "final",
        "text": "Persistence now lives in `queue-store.ts`; `PromptQueue` only keeps ordering. All queue tests pass.\n\n- Route handlers are untouched.\n- The `queue.json` format is unchanged.\n\n```ts\nconst store = openQueueStore(file);\nconst queue = new PromptQueue(runtime, store);\n```"}),
    );
    emit(
        bus,
        thread,
        pockymoe_protocol::ThreadEventType::ThreadTurnCompleted,
        json!({ "turnId": turn, "status": "completed", "error": null }),
    );
    Ok(items)
}

fn reply_for(prompt: &str) -> String {
    let lower = prompt.to_lowercase();
    if lower.contains("hello") {
        "hello".into()
    } else if let Some(rest) = prompt.strip_prefix("Reply with exactly ") {
        rest.trim_end_matches('.').trim().to_string()
    } else {
        format!("ok: {}", prompt.chars().take(80).collect::<String>())
    }
}

/// A command as a reviewing harness reports it: the row, and the owner's card
/// when there was no verdict.
fn reviewed_command(
    turn: &str,
    number: usize,
    verdict: &str,
) -> (ThreadHistoryItemDto, Option<ThreadActionRequestDto>) {
    let id = format!("{turn}:reviewed-{number}");
    let text = format!("make {verdict}");
    let approved = verdict == auto_review::APPROVED;
    let mut row = item(
        &id,
        &text,
        Some(if approved { "completed" } else { "failed" }),
    );
    row.kind = pockymoe_protocol::ThreadItemKind::CommandExecution;
    let reason = (!approved).then_some("Fixture: outside the workspace.");
    let mut review = auto_review::record(verdict, reason, None);
    if !approved {
        review["requestId"] = json!(auto_review::request_id(turn, &id));
        review["allow"] = json!({"action": auto_review::action("command", &json!(text))});
    }
    row.extra.insert("autoReview".into(), review);
    let card = (verdict == auto_review::UNCHECKED)
        .then(|| auto_review::request(turn, &id, &text, "command", reason));
    (row, card)
}

fn item(id: &str, text: &str, status: Option<&str>) -> ThreadHistoryItemDto {
    ThreadHistoryItemDto {
        id: id.into(),
        created_at: Some(now_rfc3339()),
        kind: pockymoe_protocol::ThreadItemKind::AgentMessage,
        text: text.into(),
        preview_text: None,
        detail_text: None,
        status: status.map(str::to_string),
        sequence: None,
        source_turn_id: None,
        artifact: None,
        extra: Default::default(),
    }
}

#[cfg(test)]
mod fixture_tests {
    use super::*;
    use crate::{Database, RuntimeConfig, Supervisor};

    #[tokio::test]
    async fn e2e_fixture_controls_hold_settle_and_resolve_real_requests() {
        let directory = tempfile::tempdir().unwrap();
        let config = RuntimeConfig {
            treer_enabled: false,
            host_mode: Default::default(),
            web_origin: None,
            supervisor_restart_strategy: Default::default(),
            mode: pockymoe_protocol::Mode::Local,
            host: "127.0.0.1".into(),
            port: 0,
            workspace_root: directory.path().into(),
            database_url: directory.path().join("fixture.sqlite"),
            app_name: "test".into(),
            app_version: "test".into(),
            environment: "test".into(),
            auth_required: false,
            admin_username: None,
            admin_password: None,
            session_secret: None,
            relay_server_url: None,
            relay_agent_token: None,
            enabled_providers: vec![Provider::Codex],
            acp_command: None,
            acp_startup_timeout_ms: 1000,
            fake_runtime: true,
        };
        let db = Database::open(&config.database_url).unwrap();
        let state = Arc::new(Supervisor::new(
            config,
            db,
            vec![Arc::new(FakeRuntime::new(Provider::Codex))],
        ));
        state.spawn_live_item_persister();
        let workspace = state
            .create_workspace(
                serde_json::from_value(json!({
                    "absPath":directory.path(),"label":"fixture"
                }))
                .unwrap(),
            )
            .unwrap();
        let thread = state
            .create_thread(
                serde_json::from_value(json!({
                    "workspaceId":workspace.id,"model":"ios-e2e-stream"
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        let mut events = state.bus.subscribe();
        for kind in ["start", "approval", "input"] {
            state
                .fixture_event(FixtureEventInput {
                    r#type: kind.into(),
                    thread_id: thread.id.clone(),
                    text: None,
                })
                .await
                .unwrap();
        }
        assert_eq!(state.get_thread(&thread.id).unwrap().status, "running");
        let requests = state
            .runtime(Provider::Codex)
            .unwrap()
            .pending_requests(&thread.id)
            .await;
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].kind, "permissionRequest");
        assert_eq!(requests[1].kind, "requestUserInput");
        for request in requests {
            state
                .respond_request(&thread.id, &request.id, true, Some("staging"), None)
                .await
                .unwrap();
        }
        assert!(state
            .runtime(Provider::Codex)
            .unwrap()
            .pending_requests(&thread.id)
            .await
            .is_empty());

        let detail = state.get_thread_detail(&thread.id, None).await.unwrap();
        let outcomes: Vec<_> = detail.turns[0]
            .answered_requests
            .iter()
            .map(|record| record.outcome.as_str())
            .collect();
        assert_eq!(outcomes, ["allowed", "dismissed"]);

        // Lists say that the thread waits, and for what since when.
        state
            .fixture_event(FixtureEventInput {
                r#type: "approval".into(),
                thread_id: thread.id.clone(),
                text: None,
            })
            .await
            .unwrap();
        let mut listed = state.list_threads(None, false).unwrap();
        state.mark_pending_requests(&mut listed).await;
        let waiting = listed[0].pending_request.clone().unwrap();
        assert_eq!(
            (waiting.count, waiting.kind.as_str()),
            (1, "permissionRequest")
        );
        // A refusal with words is refused and steered into the running turn.
        let request = state
            .runtime(Provider::Codex)
            .unwrap()
            .pending_requests(&thread.id)
            .await
            .remove(0);
        let state = Arc::new(state);
        let detail = state
            .refuse_request(&thread.id, &request.id, " Keep the build folder ", None)
            .await
            .unwrap();
        assert!(detail.pending_requests.is_empty());
        let words = |detail: &pockymoe_protocol::ThreadDetailDto| {
            detail
                .turns
                .iter()
                .flat_map(|turn| &turn.items)
                .filter(|item| item.text == "Keep the build folder")
                .count()
        };
        assert_eq!(words(&detail), 1);
        // Answered elsewhere meanwhile: an error, and no stray message is left.
        let error = state
            .refuse_request(&thread.id, &request.id, "Again", None)
            .await
            .unwrap_err();
        assert_eq!(error.to_string(), crate::actor::REQUEST_GONE);
        assert!(state
            .get_thread_detail(&thread.id, None)
            .await
            .unwrap()
            .pending_steers
            .iter()
            .all(|steer| steer.prompt != "Again"));
        state
            .fixture_event(FixtureEventInput {
                r#type: "complete".into(),
                thread_id: thread.id.clone(),
                text: None,
            })
            .await
            .unwrap();
        assert_eq!(state.get_thread(&thread.id).unwrap().status, "idle");
        state
            .fixture_event(FixtureEventInput {
                r#type: "fail".into(),
                thread_id: thread.id.clone(),
                text: Some("test failure".into()),
            })
            .await
            .unwrap();
        let failed = state.get_thread(&thread.id).unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.last_error.as_deref(), Some("test failure"));
        let mut types = Vec::new();
        while let Ok(event) = events.try_recv() {
            types.push(event.event_type);
        }
        for kind in [
            "thread.turn.started",
            "thread.turn.completed",
            "thread.turn.failed",
            "thread.request.created",
            "thread.request.resolved",
        ] {
            assert!(
                types.iter().any(|event| event.as_str() == kind),
                "missing {kind}"
            );
        }
    }
}
