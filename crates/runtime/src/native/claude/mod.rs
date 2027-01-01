//! Native Claude Code stream-json runtime. ACP remains an independent backend.
mod completion;
mod mapping;
mod notice;
mod permissions;
mod pump;
mod quick_ask;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;
mod transport;

pub(crate) use permissions::{judged as judged_refusal, refusal_reason};

use crate::actor::*;
use crate::upstreams::thread_sources;
use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use pockymoe_protocol::*;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{broadcast, Mutex};
use tokio_util::sync::CancellationToken;
use transport::Process;

struct Session {
    process: Arc<Process>,
    /// The native store's session UUID, resolved once in the load's context.
    raw: String,
    cwd: String,
    settings: Mutex<SessionSettings>,
    /// The settings' model, readable without waiting for a settings change.
    model: std::sync::Mutex<Option<String>>,
    operation: Mutex<()>,
    active: Mutex<Option<(String, String)>>,
    /// Session-level CLI state (tasks, idle bookends), fed every frame.
    completion: std::sync::Mutex<completion::Completion>,
    /// The running turn's inbox. Frames outside a turn never reach a later
    /// turn: the pump records them and answers their callbacks.
    sink: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedSender<Value>>>,
    /// A stop was requested for the running turn: its error result is the
    /// interruption, not a failure.
    interrupting: AtomicBool,
    /// The model's context window once Claude reports it (0 = unknown).
    window: std::sync::atomic::AtomicU64,
    /// Claude's current permission mode as the CLI last reported or accepted
    /// it; a plan approval moves it without us, so each turn re-asserts ours.
    mode: std::sync::Mutex<String>,
    /// The models Claude's `auto` mode works with, by every name Claude gives them.
    auto_models: Vec<String>,
    /// Claude refused `auto` for the current model, or cannot check actions in
    /// this session; it then asks the owner (never a wider mode).
    auto_unavailable: std::sync::Mutex<Option<String>>,
    /// Ask the owner for the rest of the turn: a check ended without a verdict.
    asking: AtomicBool,
    /// Actions the owner allowed after the check refused them.
    grants: crate::auto_review::Grants,
    /// A mode the owner chose on a card for this session (Claude's suggested
    /// "allow all edits", or a plan approval's mode); kept until the product
    /// policy changes, so the next turn does not undo the owner's choice.
    owner_mode: std::sync::Mutex<Option<String>>,
    /// Slash commands and skills, from initialize and `commands_changed`.
    commands: std::sync::Mutex<Vec<crate::acp::NegotiatedCommand>>,
    /// Device-registry MCP servers passed at launch, and those whose startup
    /// failure was already reported (Claude repeats `init` on every turn).
    configured_mcp: Vec<String>,
    reported_mcp: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Fast mode as last applied.
    fast: std::sync::Mutex<Option<bool>>,
    load: Mutex<LoadedSession>,
    models: Vec<ModelOptionDto>,
    subagents: Mutex<Vec<ThreadSubagentDto>>,
}
impl Session {
    /// Track the mode Claude reports (init, a plan exit, `/permissions`).
    fn observe(&self, frame: &Value) {
        if frame["type"] == "system" && frame["subtype"] == "commands_changed" {
            *self.commands.lock().unwrap() = crate::acp::parse_commands(&frame["commands"]);
        }
        if frame["type"] == "system" {
            if let Some(mode) = frame["permissionMode"].as_str() {
                *self.mode.lock().unwrap() = mode.to_owned();
            }
        }
    }
    /// Claude's `auto` mode works with this model, as far as Claude has said.
    fn reviews(&self, model: Option<&str>) -> bool {
        self.auto_unavailable.lock().unwrap().is_none()
            && offers_auto(&self.auto_models, model.map(thread_sources::wire))
    }
    /// The mode Claude should be in now.
    fn desired_mode(&self, settings: &SessionSettings) -> String {
        let product = permission_mode(settings);
        let mode = match self.owner_mode.lock().unwrap().clone() {
            Some(mode) if product == "default" => mode,
            _ => product.to_owned(),
        };
        if mode == AUTO
            && (self.asking.load(Ordering::SeqCst)
                || !self.grants.is_empty()
                || !self.reviews(settings.model.as_deref()))
        {
            return "default".into();
        }
        mode
    }
    /// Put Claude in the product policy's mode if it drifted.
    async fn assert_mode(&self, settings: &SessionSettings) -> Result<()> {
        let desired = self.desired_mode(settings);
        if *self.mode.lock().unwrap() == desired {
            return Ok(());
        }
        let set = self
            .process
            .request(json!({"subtype":"set_permission_mode","mode":desired}))
            .await;
        if let (AUTO, Err(error)) = (desired.as_str(), &set) {
            // Claude will not check this model's actions: ask the owner.
            *self.auto_unavailable.lock().unwrap() = Some(error.to_string());
            self.process
                .request(json!({"subtype":"set_permission_mode","mode":"default"}))
                .await?;
            *self.mode.lock().unwrap() = "default".into();
            return Ok(());
        }
        set?;
        *self.mode.lock().unwrap() = desired;
        Ok(())
    }
}
struct Permission {
    /// The Claude tool asking (`ExitPlanMode` leaves plan mode when approved).
    tool: String,
    /// An MCP server's form (`elicitation`), answered as an MCP ElicitResult.
    elicitation: Option<Value>,
    session: String,
    choices: Vec<permissions::Choice>,
    tool_use: Option<String>,
    thread: String,
    native_id: String,
    input: Value,
    process: Arc<Process>,
    dto: ThreadActionRequestDto,
    bus: EventBus,
}
pub struct ClaudeRuntime {
    acp: SharedRuntime,
    command: String,
    upstream_directory: Option<PathBuf>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    pending: Mutex<HashMap<String, Permission>>,
    /// Automatic checks that ended without a verdict, for the owner to decide.
    unchecked: crate::auto_review::Cards,
    lifecycle: broadcast::Sender<SessionLifecycle>,
    /// The latest slash commands and account features Claude reported, for
    /// capabilities and the toolbox before a session is loaded.
    features: std::sync::Mutex<Features>,
    inspection: std::sync::RwLock<Option<Arc<crate::context_inspection::InspectionState>>>,
}
#[derive(Clone, Default)]
struct Features {
    commands: Vec<crate::acp::NegotiatedCommand>,
    fast: bool,
    auto_models: Vec<String>,
}
impl ClaudeRuntime {
    pub fn new(acp: SharedRuntime, command: String, upstream_directory: Option<PathBuf>) -> Self {
        Self {
            acp,
            command,
            upstream_directory,
            sessions: Default::default(),
            pending: Default::default(),
            unchecked: Default::default(),
            lifecycle: broadcast::channel(128).0,
            features: Default::default(),
            inspection: Default::default(),
        }
    }
    async fn session(&self, id: &str) -> Result<Arc<Session>> {
        self.sessions
            .lock()
            .await
            .get(id)
            .cloned()
            .context("Native Claude session is not loaded")
    }
    /// The command line of a session's process. A quick ask reuses it so its
    /// requests carry the same system prompt, tools and settings (the cached
    /// prefix) as the session's own.
    fn launch_args(
        &self,
        id: &str,
        settings: &SessionSettings,
        resume: Option<&str>,
        fork_at: Option<Option<&str>>,
    ) -> Result<(Vec<String>, Vec<String>, bool)> {
        let clean = self
            .upstream_directory
            .as_ref()
            .is_some_and(|dir| crate::upstreams::native::native_session_oauth(dir, "claude"));
        let mut args: Vec<String> = [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(String::from)
        .into();
        // Permit switching to full access later; this flag alone grants nothing.
        // Root users are deliberately left on guarded mode (CLI policy).
        #[cfg(unix)]
        let can_bypass = unsafe { libc::geteuid() } != 0;
        #[cfg(not(unix))]
        let can_bypass = true;
        if can_bypass {
            args.push("--allow-dangerously-skip-permissions".into());
        }
        args.extend(["--permission-mode".into(), launch_mode(settings).into()]);
        if let Some(model) = settings
            .model
            .as_ref()
            .filter(|m| !m.is_empty() && m.as_str() != "default")
        {
            args.extend(["--model".into(), thread_sources::wire(model).into()]);
        }
        if let Some(effort) = &settings.effort {
            args.extend(["--effort".into(), effort.clone()]);
        }
        if let Some(resume) = resume {
            args.extend(["--resume".into(), raw_id(resume)?.into()]);
        } else {
            args.extend(["--session-id".into(), raw_id(id)?.into()]);
        }
        if let Some(at) = fork_at {
            args.push("--fork-session".into());
            args.extend(["--session-id".into(), raw_id(id)?.into()]);
            if let Some(at) = at {
                args.extend(["--resume-session-at".into(), at.into()]);
            }
        }
        let caps = crate::acp::NegotiatedCaps {
            mcp_http: true,
            mcp_sse: true,
            ..Default::default()
        };
        let servers = crate::acp::mcp_servers::for_session(
            "claude",
            &caps,
            crate::interaction::launch_profile().is_some(),
        );
        let mut mcp = serde_json::Map::new();
        for s in servers.as_array().into_iter().flatten() {
            if let Some(name) = s["name"].as_str() {
                let config = match s["type"].as_str() {
                    Some("http" | "sse") => {
                        json!({"type":s["type"],"url":s["url"],"headers":s["headers"].as_array().into_iter().flatten().filter_map(|h|Some((h["name"].as_str()?.into(),h["value"].clone()))).collect::<serde_json::Map<String,Value>>()})
                    }
                    _ => {
                        json!({"command":s["command"],"args":s["args"],"env":s["env"].as_array().into_iter().flatten().filter_map(|e|Some((e["name"].as_str()?.into(),e["value"].clone()))).collect::<serde_json::Map<String,Value>>()})
                    }
                };
                mcp.insert(name.into(), config);
            }
        }
        let configured_mcp: Vec<String> = mcp.keys().cloned().collect();
        if !mcp.is_empty() {
            args.extend(["--mcp-config".into(), json!({"mcpServers":mcp}).to_string()]);
        }
        Ok((args, configured_mcp, clean))
    }
    async fn load(
        &self,
        id: &str,
        cwd: &str,
        settings: SessionSettings,
        resume: Option<&str>,
        fork_at: Option<Option<&str>>,
    ) -> Result<StartSessionResult> {
        ensure!(
            !self.sessions.lock().await.contains_key(id),
            "conflict: Claude session already loaded"
        );
        let (args, configured_mcp, clean) = self.launch_args(id, &settings, resume, fork_at)?;
        let process = Process::spawn(
            &self.command,
            cwd,
            &args,
            clean,
            self.upstream_directory.as_deref(),
            settings.model.as_deref(),
        )
        .await?;
        let init = match process.request(json!({"subtype":"initialize","hooks":{},"sdkMcpServers":[],"agents":{},"forwardSubagentText":false,"askWhenAutoModeCannotCheck":true})).await {
            Ok(init) => init,
            Err(e) => { process.stop().await; return Err(e); }
        };
        let spawned_mode = init["current_permission_mode"]
            .as_str()
            .unwrap_or(launch_mode(&settings))
            .to_owned();
        let auto_models = auto_models(&init["models"]);
        let commands = crate::acp::parse_commands(&init["commands"]);
        *self.features.lock().unwrap() = Features {
            commands: commands.clone(),
            fast: init["models"]
                .as_array()
                .is_some_and(|models| models.iter().any(|m| m["supportsFastMode"] == true)),
            auto_models: auto_models.clone(),
        };
        let intent = load_intent();
        let now = chrono::Utc::now();
        let load = LoadedSession {
            session_id: id.into(),
            thread_id: intent.as_ref().map(|i| i.thread_id.clone()),
            process_id: process.id.clone(),
            root_pid: process.pid,
            load_reason: intent
                .as_ref()
                .map(|i| i.reason)
                .unwrap_or(HarnessLoadReason::Turn),
            requested_at: intent.map(|i| i.requested_at).unwrap_or(now),
            loaded_at: now,
            last_activity_at: now,
            prompted: false,
            baseline: Vec::new(),
            busy: Vec::new(),
        };
        let _ = self.lifecycle.send(SessionLifecycle::Loaded {
            session_id: id.into(),
            thread_id: load.thread_id.clone(),
            reason: load.load_reason,
            requested_at: load.requested_at,
        });
        let result = StartSessionResult {
            provider_session_id: id.into(),
            model: settings.model.clone(),
            reasoning_effort: settings.effort.clone(),
        };
        self.sessions.lock().await.insert(
            id.into(),
            Arc::new(Session {
                process,
                raw: raw_id(id)?.into(),
                cwd: cwd.into(),
                model: std::sync::Mutex::new(settings.model.clone()),
                settings: Mutex::new(settings),
                operation: Mutex::new(()),
                active: Mutex::new(None),
                completion: Default::default(),
                sink: Default::default(),
                interrupting: AtomicBool::new(false),
                window: Default::default(),
                mode: std::sync::Mutex::new(spawned_mode),
                auto_models,
                auto_unavailable: Default::default(),
                asking: AtomicBool::new(false),
                grants: Default::default(),
                owner_mode: Default::default(),
                commands: std::sync::Mutex::new(commands.clone()),
                fast: Default::default(),
                configured_mcp,
                reported_mcp: Default::default(),
                load: Mutex::new(load),
                models: parse_models(&init["models"]),
                subagents: Mutex::new(Vec::new()),
            }),
        );
        let session = self.sessions.lock().await.get(id).cloned();
        if let Some(session) = session {
            pump::spawn(&session);
            // The window before the first result: Claude's own context count.
            let probe = session.clone();
            tokio::spawn(async move {
                if let Ok(usage) = probe
                    .process
                    .request(json!({"subtype":"get_context_usage","detail":"summary"}))
                    .await
                {
                    if let Some(window) = usage["rawMaxTokens"]
                        .as_u64()
                        .or(usage["maxTokens"].as_u64())
                    {
                        let _ = probe.window.compare_exchange(
                            0,
                            window,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
                    }
                }
            });
            let settings = session.settings.lock().await.clone();
            session.assert_mode(&settings).await?;
        }
        Ok(result)
    }
    /// An MCP server asks the user for input (form mode), as ACP elicitation.
    async fn elicit(
        &self,
        session_id: &str,
        session: &Arc<Session>,
        input: &StartTurnInput,
        bus: &EventBus,
        native_id: String,
        request: &Value,
    ) -> Result<()> {
        let params = json!({
            "mode": request["mode"].as_str().unwrap_or("form"),
            "message": request["message"],
            "requestedSchema": request["requested_schema"],
        });
        let questions = match crate::acp::elicitation_questions(&params, false) {
            Ok(questions) => questions,
            Err(_) => {
                // URL mode and empty forms are declined, as on ACP.
                return session.process.write(json!({"type":"control_response","response":{"subtype":"success","request_id":native_id,"response":{"action":"decline"}}})).await;
            }
        };
        let id = format!("claude-native:{}", uuid::Uuid::new_v4());
        let server = request["mcp_server_name"].as_str().unwrap_or("MCP server");
        let dto = ThreadActionRequestDto {
            id: id.clone(),
            kind: "requestUserInput".into(),
            title: request["title"].as_str().unwrap_or(server).into(),
            description: request["message"].as_str().map(str::to_owned),
            turn_id: Some(input.turn_id.clone()),
            item_id: None,
            created_at: now_rfc3339(),
            questions,
            accepts_message: true,
            operation: None,
        };
        self.pending.lock().await.insert(
            id,
            Permission {
                tool: "elicitation".into(),
                elicitation: Some(params),
                session: session_id.into(),
                choices: Vec::new(),
                tool_use: None,
                thread: input.thread_id.clone(),
                native_id,
                input: Value::Null,
                process: session.process.clone(),
                dto: dto.clone(),
                bus: bus.clone(),
            },
        );
        bus.emit(ThreadEventEnvelope {
            event_type: "thread.request.created".into(),
            thread_id: input.thread_id.clone(),
            timestamp: now_rfc3339(),
            payload: json!({"turnId":input.turn_id,"request":dto}),
        });
        Ok(())
    }
    /// Ask Claude what its context holds and publish it (inspection opt-in).
    fn spawn_context_summary(
        &self,
        session: &Arc<Session>,
        id: &str,
        thread: &str,
        bus: &EventBus,
        busy: Option<Arc<AtomicBool>>,
    ) {
        let Some(state) = self
            .inspection
            .read()
            .unwrap()
            .clone()
            .filter(|s| s.enabled())
        else {
            return;
        };
        if busy
            .as_ref()
            .is_some_and(|b| b.swap(true, Ordering::AcqRel))
        {
            return;
        }
        let process = session.process.clone();
        let (id, thread, bus) = (id.to_owned(), thread.to_owned(), bus.session_observation());
        tokio::spawn(async move {
            let raw = tokio::time::timeout(
                Duration::from_secs(20),
                process.request(json!({"subtype":"get_context_usage","detail":"summary"})),
            )
            .await;
            if let Ok(Ok(raw)) = raw {
                if let Some(snapshot) = crate::context_inspection::claude_snapshot(&raw, "summary")
                {
                    crate::context_inspection::emit(&state, &id, &thread, &bus, snapshot);
                }
            }
            if let Some(busy) = busy {
                busy.store(false, Ordering::Release);
            }
        });
    }
    /// Claude's own model list: a loaded session's, or a short probe session's.
    async fn native_models(&self, cwd: Option<&str>) -> Result<Vec<ModelOptionDto>> {
        for session in self.sessions.lock().await.values() {
            if thread_sources::source(session.model.lock().unwrap().as_deref()).is_some() {
                continue;
            }
            if session.process.alive.load(Ordering::SeqCst) && !session.models.is_empty() {
                return Ok(session.models.clone());
            }
        }
        let id = format!("claude::{}", uuid::Uuid::new_v4());
        self.load(
            &id,
            cwd.unwrap_or("."),
            SessionSettings::default(),
            None,
            None,
        )
        .await?;
        let models = self.session(&id).await?.models.clone();
        self.release_session(&id).await?;
        Ok(models)
    }
    async fn resolve(
        &self,
        permission: Permission,
        allow: bool,
        answer: Option<&str>,
    ) -> Result<()> {
        let response = if let Some(params) = &permission.elicitation {
            // A malformed answer declines rather than failing the request.
            crate::acp::elicitation_response(params, false, allow, answer)
                .unwrap_or_else(|_| json!({"action":"decline"}))
        } else if permission.dto.kind != "requestUserInput" {
            permissions::response(
                &permission.choices,
                allow,
                answer,
                &permission.input,
                permission.tool_use.as_deref(),
            )
        } else if allow {
            let mut input = permission.input.clone();
            if let Some(answer) = answer {
                if let Ok(value) = serde_json::from_str::<Value>(answer) {
                    if value.is_object() {
                        let mut answers = serde_json::Map::new();
                        for (index, q) in input["questions"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .enumerate()
                        {
                            if let Some(question) = q["question"].as_str() {
                                let answer = value[format!("question_{index}")]["answers"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(", ");
                                answers.insert(question.into(), json!(answer));
                            }
                        }
                        input["answers"] = json!(answers);
                    }
                }
            }
            json!({"behavior":"allow","updatedInput":input})
        } else {
            json!({"behavior":"deny","message":"The user declined to answer"})
        };
        if response["behavior"] == "allow" {
            self.after_approval(&permission, &response).await;
        }
        self.answer(permission, response).await
    }
    /// What an approval changes beyond the tool call: a session mode the owner
    /// picked, and leaving the product's plan mode when a plan is approved
    /// (as native Codex `implement_plan` and DSH do).
    async fn after_approval(&self, permission: &Permission, response: &Value) {
        let Ok(s) = self.session(&permission.session).await else {
            return;
        };
        if let Some(mode) = response["updatedPermissions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|u| u["type"] == "setMode" && u["destination"] == "session")
            .find_map(|u| u["mode"].as_str())
        {
            *s.owner_mode.lock().unwrap() = Some(mode.to_owned());
        }
        if permission.tool != "ExitPlanMode" {
            return;
        }
        let mut settings = s.settings.lock().await;
        if settings.collaboration_mode.as_deref() == Some("plan") {
            settings.collaboration_mode = Some("default".into());
            permission.bus.emit(ThreadEventEnvelope {
                event_type: "thread.collaboration.updated".into(),
                thread_id: permission.thread.clone(),
                timestamp: now_rfc3339(),
                payload: json!({"turnId": permission.dto.turn_id, "collaborationMode": "default"}),
            });
        }
    }
    async fn answer(&self, permission: Permission, response: Value) -> Result<()> {
        permission.process.write(json!({"type":"control_response","response":{"subtype":"success","request_id":permission.native_id,"response":response}})).await?;
        permission.bus.emit(ThreadEventEnvelope {
            event_type: "thread.request.resolved".into(),
            thread_id: permission.thread,
            timestamp: now_rfc3339(),
            payload: json!({"requestId":permission.dto.id}),
        });
        Ok(())
    }
    /// Claude's check refused a call without asking anyone. Judged too risky, it
    /// stays refused and the row says why; without a verdict the owner decides,
    /// and is asked for the rest of the turn.
    async fn refused(
        &self,
        s: &Arc<Session>,
        input: &StartTurnInput,
        bus: &EventBus,
        mapper: &mut mapping::Mapper,
        refused: permissions::Refused,
    ) {
        let row = mapper
            .inner
            .auto_review(&refused.item, refused.record.clone(), None);
        crate::acp::runtime::emit_mapped(bus, &input.thread_id, &input.turn_id, row, input.hidden);
        if refused.judged {
            return;
        }
        let turned_off = {
            let mut owner = s.owner_mode.lock().unwrap();
            let auto = owner.as_deref() == Some(AUTO);
            if auto {
                owner.take();
            }
            auto
        };
        s.asking.store(true, Ordering::SeqCst);
        let settings = s.settings.lock().await.clone();
        let _ = tokio::time::timeout(Duration::from_secs(10), s.assert_mode(&settings)).await;
        if turned_off {
            // Auto was chosen on a plan's card, for this session only.
            let notice = mapper.notice(
                "warning",
                "Auto mode is off: Claude will ask you",
                "Claude's automatic check gave no verdict, so this session asks you again.",
            );
            crate::acp::runtime::emit_mapped(
                bus,
                &input.thread_id,
                &input.turn_id,
                notice,
                input.hidden,
            );
        }
        if input.hidden {
            return;
        }
        let session = input.provider_session_id.as_str();
        self.unchecked.replaced(session, &refused.action);
        self.unchecked.open(
            session,
            &input.thread_id,
            refused.action,
            crate::auto_review::request(
                &input.turn_id,
                &refused.item,
                &refused.title,
                refused.operation,
                refused.record["reason"].as_str(),
            ),
            bus,
        );
    }
    async fn control(
        &self,
        session_id: &str,
        session: &Arc<Session>,
        input: &StartTurnInput,
        bus: &EventBus,
        message: &Value,
    ) -> Result<()> {
        let native_id = message["request_id"]
            .as_str()
            .context("Claude control request missing id")?
            .to_owned();
        let request = &message["request"];
        if request["subtype"] == "elicitation" {
            return self
                .elicit(session_id, session, input, bus, native_id, request)
                .await;
        }
        if request["subtype"] != "can_use_tool" {
            // Unsupported callbacks must never hang or silently approve an action.
            return session.process.write(json!({"type":"control_response","response":{"subtype":"error","request_id":native_id,"error":"Unsupported native Claude control callback"}})).await;
        }
        let tool = request["tool_name"].as_str().unwrap_or("Tool");
        let settings = session.settings.lock().await.clone();
        let id = format!("claude-native:{}", uuid::Uuid::new_v4());
        let auto = session.reviews(settings.model.as_deref());
        let choices = permissions::choices(tool, request, auto);
        let ask = tool == "AskUserQuestion";
        let (title, description, questions) = if ask {
            (
                "Question".to_owned(),
                None,
                request_questions(tool, &request["input"]),
            )
        } else {
            let (title, description, questions) =
                permissions::dto_parts(tool, request, &choices, &session.cwd);
            let title = if tool == "ExitPlanMode" {
                "Approve Plan".into()
            } else {
                title
            };
            (title, description, questions)
        };
        let dto = ThreadActionRequestDto {
            id: id.clone(),
            kind: if ask {
                "requestUserInput"
            } else {
                "permissionRequest"
            }
            .into(),
            title,
            description,
            turn_id: Some(input.turn_id.clone()),
            item_id: request["tool_use_id"].as_str().map(str::to_owned),
            created_at: now_rfc3339(),
            questions,
            accepts_message: true,
            operation: (!ask).then(|| permissions::operation(tool).into()),
        };
        let permission = Permission {
            session: session_id.into(),
            tool: tool.to_owned(),
            elicitation: None,
            choices,
            tool_use: request["tool_use_id"].as_str().map(str::to_owned),
            thread: input.thread_id.clone(),
            native_id,
            input: request["input"].clone(),
            process: session.process.clone(),
            dto: dto.clone(),
            bus: bus.clone(),
        };
        // The product policy answers first, as on ACP: full access or yolo
        // approves (ACP's `auto_approve`), read-only refuses writes. Questions
        // and plan exits always need a person.
        let interactive = matches!(tool, "AskUserQuestion" | "ExitPlanMode");
        if settings.sandbox_mode.as_deref() == Some("read-only")
            && !matches!(
                tool,
                "Read" | "Glob" | "Grep" | "WebSearch" | "WebFetch" | "AskUserQuestion"
            )
        {
            return self
                .answer(
                    permission,
                    json!({"behavior":"deny","message":"This thread is read-only"}),
                )
                .await;
        }
        if policy(&settings).auto_approve() && !interactive {
            return self.resolve(permission, true, None).await;
        }
        if !interactive {
            let action = permissions::action(tool, &request["input"]);
            self.unchecked.replaced(session_id, &action);
            // The owner allowed exactly this after an automatic refusal.
            if session.grants.take(&action) {
                self.resolve(permission, true, None).await?;
                return session.assert_mode(&settings).await;
            }
        }
        self.pending.lock().await.insert(id, permission);
        bus.emit(ThreadEventEnvelope {
            event_type: "thread.request.created".into(),
            thread_id: input.thread_id.clone(),
            timestamp: now_rfc3339(),
            payload: json!({"turnId":input.turn_id,"request":dto}),
        });
        Ok(())
    }
}
/// The native store's session UUID.
fn raw_id(id: &str) -> Result<&str> {
    let raw = id.strip_prefix("claude::").unwrap_or(id);
    ensure!(
        !raw.contains("::") && !raw.contains('/') && !raw.is_empty(),
        "Invalid Claude session identity"
    );
    Ok(raw)
}
fn canonical_id(id: &str) -> Result<String> {
    Ok(format!("claude::{}", raw_id(id)?))
}
fn policy(settings: &SessionSettings) -> crate::acp::ProductSessionPolicy {
    crate::acp::ProductSessionPolicy {
        collaboration_mode: settings.collaboration_mode.clone(),
        sandbox_mode: settings.sandbox_mode.clone(),
        approval_mode: settings.approval_mode.clone(),
    }
}
/// Claude's permission mode for the product policy. Full access wins over
/// plan; plan and read-only refuse writes. Guarded work runs in Claude's
/// `default` mode: everything Claude's own rules do not allow asks the owner
/// through `can_use_tool`. Automatic approval runs in Claude's `auto` mode, whose
/// classifier answers instead (docs/auto-approval.md).
fn permission_mode(settings: &SessionSettings) -> &'static str {
    let policy = policy(settings);
    if policy.allows_writes_outside_workspace() {
        "bypassPermissions"
    } else if policy.rejects_writes() {
        "plan"
    } else if policy.auto_review() {
        AUTO
    } else {
        "default"
    }
}
/// The mode a process starts in. `auto` is set afterwards, once Claude has said
/// whether the model has it.
fn launch_mode(settings: &SessionSettings) -> &'static str {
    match permission_mode(settings) {
        AUTO => "default",
        mode => mode,
    }
}
/// Claude's notice that `auto` cannot check anything through this connection.
const NO_SERVER_CHECK: &str = "auto_mode_no_server_check";
/// Claude's mode in which its classifier answers approvals.
const AUTO: &str = "auto";

/// Every name of the models that have `auto`: the option's value and the model
/// it stands for.
fn auto_models(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|model| model["supportsAutoMode"] == true)
        .flat_map(|model| [model["value"].as_str(), model["resolvedModel"].as_str()])
        .flatten()
        .map(str::to_owned)
        .collect()
}
fn offers_auto(models: &[String], model: Option<&str>) -> bool {
    let model = model.filter(|m| !m.is_empty()).unwrap_or("default");
    models.iter().any(|name| name == model)
}
fn parse_models(value: &Value) -> Vec<ModelOptionDto> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["value"].as_str()?;
            let efforts: Vec<_> = m["supportedEffortLevels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str())
                .map(|e| ReasoningEffortOptionDto {
                    reasoning_effort: e.into(),
                    description: e.into(),
                })
                .collect();
            Some(ModelOptionDto {
                id: id.into(),
                model: id.into(),
                display_name: m["displayName"].as_str().unwrap_or(id).into(),
                description: m["description"].as_str().unwrap_or("").into(),
                is_default: id == "default",
                hidden: false,
                supported_reasoning_efforts: efforts.clone(),
                // As ACP learns per model: medium where offered, else the first.
                default_reasoning_effort: efforts
                    .iter()
                    .find(|e| e.reasoning_effort == "medium")
                    .or(efforts.first())
                    .map(|e| e.reasoning_effort.clone()),
                input: vec![],
                context_window: None,
                auto_approval: Some(m["supportsAutoMode"] == true),
                selection_kind: None,
                acp_agent: None,
            })
        })
        .collect()
}

#[async_trait]
impl AgentRuntime for ClaudeRuntime {
    async fn quick_ask(
        &self,
        session_id: &str,
        cwd: &str,
        settings: SessionSettings,
        prompt: &str,
        stream: crate::actor::QuickStream,
    ) -> Result<QuickAnswer> {
        self.quick_ask_fork(session_id, cwd, settings, prompt, stream)
            .await
    }
    fn session_loaded(&self, id: &str) -> bool {
        self.sessions.try_lock().ok().is_some_and(|sessions| {
            sessions
                .get(id)
                .is_some_and(|s| s.process.alive.load(Ordering::SeqCst))
        })
    }
    fn provider(&self) -> Provider {
        self.acp.provider()
    }
    fn descriptor(&self) -> AgentBackendDto {
        let mut d = self.acp.descriptor();
        d.capabilities = self.negotiated_caps(Some("claude"));
        d
    }
    async fn inspect_context(&self, id: &str, detail: &str) -> Result<Option<Value>> {
        // Opt-in, like ACP's context bridge; native needs no bridge and works
        // inside environments too.
        let Some(state) = self
            .inspection
            .read()
            .unwrap()
            .clone()
            .filter(|s| s.enabled())
        else {
            return Ok(None);
        };
        let s = self.session(id).await?;
        let raw = tokio::time::timeout(
            Duration::from_secs(20),
            s.process
                .request(json!({"subtype":"get_context_usage","detail":detail})),
        )
        .await??;
        let snapshot = crate::context_inspection::claude_snapshot(&raw, detail);
        if let Some(snapshot) = &snapshot {
            state.store(id, snapshot.clone());
        }
        Ok(snapshot)
    }
    async fn start(&self) -> Result<()> {
        Ok(())
    }
    async fn restart(&self, _agent: &str) -> Result<usize> {
        let ids: Vec<_> = self.sessions.lock().await.keys().cloned().collect();
        let count = ids.len();
        for id in ids {
            self.release_session(&id).await?;
        }
        Ok(count)
    }
    async fn touch_session(&self, id: &str) {
        if let Ok(s) = self.session(id).await {
            s.load.lock().await.last_activity_at = chrono::Utc::now();
        }
    }
    async fn list_agents(&self) -> Result<Vec<ModelOptionDto>> {
        self.acp.list_agents().await
    }
    /// A session Claude refused its automatic check offers it with no model.
    async fn session_models(
        &self,
        agent_id: Option<&str>,
        session_id: &str,
        cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>> {
        let mut models = self.list_models(agent_id, cwd).await?;
        let refused = self
            .session(session_id)
            .await
            .is_ok_and(|s| s.auto_unavailable.lock().unwrap().is_some());
        for model in models.iter_mut().filter(|_| refused) {
            model.auto_approval = Some(false);
        }
        Ok(models)
    }
    async fn list_models(
        &self,
        _agent_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<Vec<ModelOptionDto>> {
        let native = self.native_models(cwd).await?;
        let auto = self.features.lock().unwrap().auto_models.clone();
        // A saved upstream connection names the models, as on ACP; Claude's own
        // list supplies efforts for the ones it knows.
        if let Some(directory) = self.upstream_directory.clone() {
            if let Some((profile, models)) =
                crate::acp::upstream_models::UpstreamModels::new(directory)
                    .catalog("claude")
                    .await?
            {
                return Ok(models
                    .iter()
                    .map(|m| {
                        let mut option =
                            m.option(&profile, native.iter().find(|n| n.model == m.id));
                        // Claude's own list may name the same model another way.
                        if option.auto_approval.is_none() && offers_auto(&auto, Some(&m.id)) {
                            option.auto_approval = Some(true);
                        }
                        option
                    })
                    .collect());
            }
        }
        Ok(native)
    }
    fn negotiated_caps(&self, _agent: Option<&str>) -> AgentProviderCapabilitiesDto {
        let features = self.features.lock().unwrap().clone();
        caps(&features.commands, features.fast)
    }
    fn session_negotiated_caps(
        &self,
        agent: Option<&str>,
        session_id: &str,
    ) -> AgentProviderCapabilitiesDto {
        let session = self
            .sessions
            .try_lock()
            .ok()
            .and_then(|sessions| sessions.get(session_id).cloned());
        match session {
            Some(s) => {
                let mut caps = caps(
                    &s.commands.lock().unwrap(),
                    self.features.lock().unwrap().fast,
                );
                let model = s.model.lock().unwrap().clone();
                caps.controls.auto_approval = s.reviews(model.as_deref());
                caps
            }
            None => self.negotiated_caps(agent),
        }
    }
    fn toolbox(&self, _agent: Option<&str>) -> Vec<ToolboxItemDto> {
        let features = self.features.lock().unwrap().clone();
        toolbox(&self.negotiated_caps(None), &features.commands)
    }
    async fn session_capabilities(
        &self,
        agent: Option<&str>,
        session_id: &str,
    ) -> Result<AgentCapabilitySnapshotDto> {
        let mut snapshot = self.capabilities(agent).await?;
        if let Ok(s) = self.session(session_id).await {
            let caps = self.session_negotiated_caps(agent, session_id);
            snapshot.toolbox_items = toolbox(&caps, &s.commands.lock().unwrap());
            snapshot.effective_capabilities = Some(caps);
        }
        Ok(snapshot)
    }
    async fn mcp_servers(&self, id: &str) -> Result<Option<Value>> {
        let s = self.session(id).await?;
        let status = tokio::time::timeout(
            Duration::from_secs(10),
            s.process.request(json!({"subtype":"mcp_status"})),
        )
        .await??;
        Ok(Some(mcp_servers(&status)))
    }
    fn configure_context_inspection(&self, state: Arc<crate::context_inspection::InspectionState>) {
        *self.inspection.write().unwrap() = Some(state);
    }
    async fn capabilities(&self, _agent: Option<&str>) -> Result<AgentCapabilitySnapshotDto> {
        Ok(AgentCapabilitySnapshotDto {
            provider: self.provider(),
            agent_id: "claude".into(),
            availability: "available".into(),
            negotiated: Some(json!({"protocol":"stream-json"})),
            effective_capabilities: Some(self.negotiated_caps(None)),
            toolbox_items: self.toolbox(None),
        })
    }
    async fn start_session(&self, input: StartSessionInput) -> Result<StartSessionResult> {
        self.load(
            &format!("claude::{}", uuid::Uuid::new_v4()),
            &input.cwd,
            SessionSettings {
                model: Some(input.model),
                effort: input.reasoning_effort,
                sandbox_mode: input.sandbox_mode,
                approval_mode: Some(input.approval_mode),
                ..Default::default()
            },
            None,
            None,
        )
        .await
    }
    async fn resume_session(
        &self,
        id: &str,
        cwd: Option<&str>,
        settings: SessionSettings,
    ) -> Result<StartSessionResult> {
        let canonical = canonical_id(id)?;
        let existing = self.sessions.lock().await.get(&canonical).cloned();
        if let Some(session) = existing {
            if session.process.alive.load(Ordering::SeqCst) {
                self.apply_session_settings(&canonical, settings.clone())
                    .await?;
                return Ok(StartSessionResult {
                    provider_session_id: canonical,
                    model: settings.model,
                    reasoning_effort: settings.effort,
                });
            }
        }
        self.sessions.lock().await.remove(&canonical);
        self.load(
            &canonical,
            cwd.context("Claude resume requires a working directory")?,
            settings,
            Some(id),
            None,
        )
        .await
    }
    async fn apply_session_settings(&self, id: &str, settings: SessionSettings) -> Result<()> {
        let s = self.session(id).await?;
        let mut current = s.settings.lock().await;
        if let Some(model) = &settings.model {
            if current.model.as_ref() != Some(model) {
                ensure!(
                    thread_sources::source(current.model.as_deref())
                        == thread_sources::source(Some(model)),
                    "Reload the session before changing upstreams"
                );
                s.process
                    .request(json!({"subtype":"set_model","model":thread_sources::wire(model)}))
                    .await?;
                current.model = Some(model.clone());
                *s.model.lock().unwrap() = Some(model.clone());
                // Another model may have what the last one did not.
                s.auto_unavailable.lock().unwrap().take();
            }
        }
        if let Some(effort) = &settings.effort {
            if current.effort.as_ref() != Some(effort) {
                s.process
                    .request(
                        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":effort}}),
                    )
                    .await?;
                current.effort = Some(effort.clone());
            }
        }
        let mut next = current.clone();
        if settings.approval_mode.is_some() {
            next.approval_mode = settings.approval_mode;
        }
        if settings.sandbox_mode.is_some() {
            next.sandbox_mode = settings.sandbox_mode;
        }
        if settings.collaboration_mode.is_some() {
            next.collaboration_mode = settings.collaboration_mode;
        }
        if permission_mode(&next) != permission_mode(&current) {
            s.owner_mode.lock().unwrap().take();
        }
        s.assert_mode(&next).await?;
        if let Some(fast) = settings.performance_mode {
            let applied = *s.fast.lock().unwrap();
            if applied.unwrap_or(false) != fast {
                // Fast mode is Claude's own flag setting, as claude-agent-acp sets it.
                let result = s
                    .process
                    .request(json!({"subtype":"apply_flag_settings","settings":{"fastMode":fast}}))
                    .await;
                if fast {
                    result.context("Claude did not accept fast mode for this model")?;
                }
                *s.fast.lock().unwrap() = Some(fast);
            }
        }
        *current = next;
        Ok(())
    }
    async fn start_turn(
        &self,
        input: StartTurnInput,
        bus: EventBus,
        cancel: CancellationToken,
    ) -> Result<Vec<ThreadHistoryItemDto>> {
        let s = self.session(&input.provider_session_id).await?;
        let _operation = s
            .operation
            .try_lock()
            .context("conflict: Claude is already running a turn")?;
        ensure!(
            s.process.alive.load(Ordering::SeqCst),
            "Claude process exited; resume the session before sending again"
        );
        s.asking.store(false, Ordering::SeqCst);
        self.apply_session_settings(
            &input.provider_session_id,
            SessionSettings {
                model: input.model.clone(),
                effort: input.reasoning_effort.clone(),
                sandbox_mode: input.sandbox_mode.clone(),
                collaboration_mode: input.collaboration_mode.clone(),
                approval_mode: input.approval_mode.clone(),
                performance_mode: input.performance_mode,
            },
        )
        .await?;
        let mut actual_input = input.clone();
        if !input.hidden && !input.context_delivered && !crate::interaction::launch_env().is_empty()
        {
            actual_input.prompt = crate::acp::prompt::with_thread_context(&input.prompt);
        }
        let blocks = prompt_blocks(&actual_input, &s.cwd)?;
        *s.active.lock().await = Some((input.thread_id.clone(), input.turn_id.clone()));
        if !input.hidden {
            bus.emit(ThreadEventEnvelope {
                event_type: "thread.harness.ready".into(),
                thread_id: input.thread_id.clone(),
                timestamp: now_rfc3339(),
                payload: json!({"turnId":input.turn_id,"instanceId":s.process.id}),
            });
        }
        {
            let mut load = s.load.lock().await;
            load.prompted = true;
            load.last_activity_at = chrono::Utc::now();
        }
        crate::native::turn_events::started(&bus, &input);
        // On the host the JSONL reader bills every request (subagents included)
        // exactly as the ACP path does, once it has read one of this turn; in an
        // environment, and until then, the stream bills.
        let host = !input.provider_session_id.contains("::env/");
        let mut reader =
            host.then(|| crate::acp::ClaudeUsageReader::new(&input.provider_session_id));
        let known_window = s.window.load(Ordering::SeqCst);
        let mut mapper = mapping::Mapper::with(
            &input.turn_id,
            !host,
            (known_window > 0).then_some(known_window),
        );
        let include_context = actual_input.prompt != input.prompt;
        let mut usage_tick = tokio::time::interval(Duration::from_secs(1));
        let context_busy = Arc::new(AtomicBool::new(false));
        let mut allowance = crate::subscription::Announcer::default();
        let prompt_id = uuid::Uuid::new_v4().to_string();
        s.interrupting.store(false, Ordering::SeqCst);
        s.completion.lock().unwrap().begin_turn(&prompt_id);
        let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
        *s.sink.lock().unwrap() = Some(tx);
        let mut waiting_shown = false;
        let settings = s.settings.lock().await.clone();
        if permission_mode(&settings) == AUTO && !s.reviews(settings.model.as_deref()) {
            let notice = mapper.notice(
                "warning",
                "Automatic approval is not available",
                "Claude cannot check actions itself with this model, so it asks you.",
            );
            crate::acp::runtime::emit_mapped(
                &bus,
                &input.thread_id,
                &input.turn_id,
                notice,
                input.hidden,
            );
        }
        // Claude is done, but a check without a verdict still waits for the owner.
        let mut held = false;
        let manual_compact = input.hidden && input.prompt == "/compact";
        let mut compact_failure = None;
        let outcome: Result<bool> = async {
            s.process.write(json!({"type":"user","uuid":prompt_id,"session_id":s.raw,"parent_tool_use_id":null,"message":{"role":"user","content":blocks}})).await?;
            let mut stopping: Option<tokio::time::Instant> = None;
            loop {
                let message = tokio::select! {
                    _ = cancel.cancelled(), if stopping.is_none() && held => return Ok(true),
                    _ = self.unchecked.answered(&input.provider_session_id), if held => {
                        // An allowed action's message may already run again.
                        if s.completion.lock().unwrap().complete() { return Ok(false); }
                        held = false;
                        continue;
                    }
                    _ = cancel.cancelled(), if stopping.is_none() && !held => {
                        // Stop the turn, keep the process: Claude settles the
                        // interrupted prompt with a result and returns to idle.
                        s.interrupting.store(true, Ordering::SeqCst);
                        s.completion.lock().unwrap().stop();
                        stopping = Some(tokio::time::Instant::now() + STOP_GRACE);
                        if tokio::time::timeout(Duration::from_secs(3), s.process.request(json!({"subtype":"interrupt"}))).await.is_err() {
                            s.process.stop().await;
                            return Ok(true);
                        }
                        continue;
                    }
                    _ = tokio::time::sleep_until(stopping.unwrap_or_else(tokio::time::Instant::now)), if stopping.is_some() => {
                        // Claude did not settle the stop in time: end the process.
                        s.process.stop().await;
                        return Ok(true);
                    }
                    _ = usage_tick.tick() => {
                        let reports = reader.as_mut().map(|r| r.poll()).unwrap_or_default();
                        if !reports.is_empty() && !input.hidden {
                            // One composition per model request, as ACP's bridge does.
                            self.spawn_context_summary(&s, &input.provider_session_id, &input.thread_id, &bus, Some(context_busy.clone()));
                        }
                        for usage in reports {
                            crate::acp::runtime::emit_mapped(&bus,&input.thread_id,&input.turn_id,mapping::usage(usage),input.hidden);
                        }
                        continue;
                    }
                    message = events.recv() => message.context(ExecutionUncertain("Claude stream closed mid-turn".into()))?
                };
                if manual_compact && message["type"] == "system" {
                    if message["compact_result"] == "failed" {
                        compact_failure = Some(message["compact_error"].as_str().unwrap_or("Claude compaction failed").to_owned());
                    }
                    // Only the boundary counts. The synthetic result and the
                    // summary request are not the remaining context.
                    if message["subtype"] == "compact_boundary" {
                        if let (Some(size), Some(used)) = (mapper.window(), message["compact_metadata"]["post_tokens"].as_u64()) {
                            crate::acp::runtime::emit_context(&bus,&input.thread_id,&json!({"used":used,"size":size}));
                        }
                    }
                }
                s.completion.lock().unwrap().record(&message);
                s.observe(&message);
                if message["type"]=="system" && message["subtype"]=="init" {
                    // A device MCP server that failed to start, once per session, as ACP
                    // reports client-supplied servers; the account's own connectors are not ours.
                    for server in message["mcp_servers"].as_array().into_iter().flatten() {
                        let Some(name) = server["name"].as_str().filter(|n| s.configured_mcp.iter().any(|c| c == n)) else { continue };
                        let notice = match server["status"].as_str() {
                            Some("failed") => Some(("warning", format!("MCP server \"{name}\" failed to start"), "Its tools are unavailable in this session.")),
                            Some("needs-auth") => Some(("info", format!("MCP server \"{name}\" needs authentication"), "Sign in to it to use its tools.")),
                            _ => None,
                        };
                        if let Some((severity, title, detail)) = notice {
                            if s.reported_mcp.lock().unwrap().insert(name.to_owned()) {
                                crate::acp::runtime::emit_mapped(&bus,&input.thread_id,&input.turn_id,mapper.notice(severity,&title,detail),input.hidden);
                            }
                        }
                    }
                }
                if message["type"]=="system" && message["subtype"]=="informational" && message.to_string().contains(NO_SERVER_CHECK) {
                    // Every action asks the owner in this session: say so once
                    // and stop offering the mode here.
                    *s.auto_unavailable.lock().unwrap() = message["content"].as_str().map(str::to_owned).or(Some(String::new()));
                }
                if message["type"]=="rate_limit_event" {
                    // Live plan allowance from the API response itself; ACP drops it.
                    if let Some(update)=crate::subscription::claude_rate_update(&message["rate_limit_info"]) { allowance.announce(&bus,&input.thread_id,"claude",update,input.hidden); }
                    continue;
                }
                if message["type"]=="control_request" { self.control(&input.provider_session_id,&s,&input,&bus,&message).await?; continue; }
                if message["type"]=="control_cancel_request" {
                    let native=message["request_id"].as_str().unwrap_or("");
                    let mut pending=self.pending.lock().await;
                    let ids:Vec<_>=pending.iter().filter(|(_,p)|p.session==input.provider_session_id&&p.native_id==native).map(|(id,_)|id.clone()).collect();
                    for id in ids { if let Some(p)=pending.remove(&id) { p.bus.emit(ThreadEventEnvelope { event_type:"thread.request.resolved".into(), thread_id:p.thread,timestamp:now_rfc3339(),payload:json!({"requestId":id}) }); } }
                    continue;
                }
                mapper.set_bills(reader.as_ref().is_none_or(|r| !r.bills()));
                if s.interrupting.load(Ordering::SeqCst) { mapper.set_stopping(); }
                let refused = (message["type"]=="system" && message["subtype"]=="permission_denied" && message["decision_reason_type"]=="classifier")
                    .then(|| permissions::refused(&input.turn_id, &message, mapper.call(message["tool_use_id"].as_str().unwrap_or("")))).flatten();
                for mapped in mapper.apply(&message) { if let Some(agents)=&mapped.active_subagents { *s.subagents.lock().await=agents.clone(); } crate::acp::runtime::emit_mapped(&bus,&input.thread_id,&input.turn_id,mapped,input.hidden); }
                if let Some(refused) = refused {
                    self.refused(&s, &input, &bus, &mut mapper, refused).await;
                }
                let (complete, waiting, error) = {
                    let c = s.completion.lock().unwrap();
                    (c.complete(), c.waiting(), c.error().cloned())
                };
                if let Some(count) = waiting.filter(|_| !waiting_shown) {
                    waiting_shown = true;
                    crate::acp::runtime::emit_mapped(&bus,&input.thread_id,&input.turn_id,mapper.inner.native_background_wait(count),input.hidden);
                } else if waiting.is_none() {
                    waiting_shown = false;
                }
                if complete {
                    if s.interrupting.load(Ordering::SeqCst) { return Ok(true); }
                    if let Some(error) = error { return Err(TurnResultError(result_error(&error)).into()); }
                    if !self.unchecked.waiting(&input.provider_session_id) { return Ok(false); }
                    held = true;
                } else {
                    held = false;
                }
            }
        }.await;
        // Frames already forwarded but not read still update the session.
        s.sink.lock().unwrap().take();
        while let Ok(frame) = events.try_recv() {
            s.completion.lock().unwrap().record(&frame);
        }
        let failed = outcome.is_err();
        let interrupted = outcome.as_ref().copied().unwrap_or(false);
        // A result error (API error, refusal, limit) leaves a healthy process;
        // only a broken stream or protocol fault ends it.
        if failed
            && !outcome
                .as_ref()
                .err()
                .is_some_and(|e| e.is::<TurnResultError>())
        {
            s.process.stop().await;
        }
        *s.active.lock().await = None;
        self.unchecked.close_session(&input.provider_session_id);
        s.grants.expire(&input.turn_id);
        s.subagents.lock().await.clear();
        let mut pending = self.pending.lock().await;
        let ids: Vec<_> = pending
            .iter()
            .filter(|(_, p)| p.session == input.provider_session_id)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(p) = pending.remove(&id) {
                p.bus.emit(ThreadEventEnvelope {
                    event_type: "thread.request.resolved".into(),
                    thread_id: p.thread,
                    timestamp: now_rfc3339(),
                    payload: json!({"requestId":id}),
                });
            }
        }
        drop(pending);
        if let Some(reader) = reader.as_mut() {
            for usage in reader.poll_final() {
                crate::acp::runtime::emit_mapped(
                    &bus,
                    &input.thread_id,
                    &input.turn_id,
                    mapping::usage(usage),
                    input.hidden,
                );
            }
            if reader.found_without_usage() && mapper.billed_requests() > 0 {
                static WARNED: std::sync::Once = std::sync::Once::new();
                WARNED.call_once(|| {
                    tracing::warn!(
                        "Claude's session file has no usage records this version can read; turns are billed from the stream"
                    )
                });
            }
        }
        if let Some(window) = mapper.window() {
            s.window.store(window, Ordering::SeqCst);
        }
        if !input.hidden && !failed {
            self.spawn_context_summary(
                &s,
                &input.provider_session_id,
                &input.thread_id,
                &bus,
                None,
            );
        }
        let completed_tools = mapper.inner.completed_tool_ids();
        let mut items = mapper.finish(interrupted || failed);
        if include_context && !failed && !items.iter().any(|i| i.kind == "contextCompaction") {
            // Persisted by the service, so a resumed session keeps knowing.
            bus.emit(ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadContextDelivered,
                thread_id: input.thread_id.clone(),
                timestamp: now_rfc3339(),
                payload: json!({"providerSessionId": input.provider_session_id}),
            });
        }
        if let Some(reader) = reader.as_ref() {
            reader.annotate_background_reply_phases(&mut items, !interrupted && !failed);
        }
        // Native completion already waited for every task and the final idle,
        // so the last reply of a completed turn is its answer, not commentary.
        if !interrupted && !failed {
            if let Some(last) = items.iter_mut().rev().find(|i| i.kind == "agentMessage") {
                if last.extra.contains_key("responsePhase") {
                    last.extra.insert("responsePhase".into(), json!("final"));
                }
            }
        }
        // Like ACP: whatever did not finish takes the turn's status, so no
        // tool stays "running" in history.
        let status = match &outcome {
            Ok(_) if interrupted => "interrupted",
            Ok(_) => "completed",
            Err(e) if e.is::<ExecutionUncertain>() => "recovering",
            Err(_) => "failed",
        };
        for item in &mut items {
            if item.status.as_deref() != Some("failed")
                && !completed_tools.contains(&item.id)
                && item.extra.get("origin").and_then(Value::as_str)
                    != Some("nativeTaskNotification")
            {
                item.status = Some(status.into());
            }
        }
        crate::native::turn_events::finished(&bus, &input, &outcome, interrupted, Some(&mut items));
        outcome?;
        if let Some(reason) = compact_failure {
            anyhow::bail!("{reason}");
        }
        ensure!(
            !manual_compact || !interrupted,
            "Claude compaction interrupted"
        );
        Ok(items)
    }
    async fn interrupt(&self, id: &str, turn: &str) -> Result<()> {
        let s = self.session(id).await?;
        ensure!(
            s.active
                .lock()
                .await
                .as_ref()
                .is_some_and(|(_, active)| active == turn),
            "Claude turn is no longer active"
        );
        s.interrupting.store(true, Ordering::SeqCst);
        s.completion.lock().unwrap().stop();
        s.process
            .request(json!({"subtype":"interrupt","cancel_queued_messages":true}))
            .await?;
        Ok(())
    }
    async fn send_input(&self, id: &str, turn: &str, prompt: &str) -> Result<SteerOutcome> {
        let s = self.session(id).await?;
        ensure!(
            s.active
                .lock()
                .await
                .as_ref()
                .is_some_and(|(_, active)| active == turn),
            "conflict: Claude turn is no longer active"
        );
        ensure!(
            s.process.alive.load(Ordering::SeqCst),
            "Claude is no longer running"
        );
        let uuid = uuid::Uuid::new_v4().to_string();
        s.completion.lock().unwrap().add_prompt(&uuid);
        // Like claude-agent-acp's steering: into the running turn now, or after
        // an open question or permission so its card is not withdrawn.
        let waiting = self.pending.lock().await.values().any(|p| p.session == id);
        let (priority, mode) = if waiting {
            ("later", SteerMode::Deferred)
        } else {
            ("now", SteerMode::Injected)
        };
        s.process.write(json!({"type":"user","uuid":uuid,"session_id":s.raw,"parent_tool_use_id":null,"priority":priority,"message":{"role":"user","content":[{"type":"text","text":prompt}]}})).await?;
        // The stream protocol does not answer user input.
        Ok(SteerOutcome::written(mode))
    }
    async fn notice_slot(&self, id: &str, turn: &str) -> Option<String> {
        self.open_notice_slot(id, turn).await
    }
    async fn insert_notice(&self, id: &str, slot: &str, text: &str) -> NoticeInsertion {
        self.write_notice(id, slot, text).await
    }
    async fn active_subagents(&self, id: &str) -> Vec<ThreadSubagentDto> {
        match self.session(id).await {
            Ok(s) => s.subagents.lock().await.clone(),
            Err(_) => Vec::new(),
        }
    }
    async fn execution_state(&self, id: &str) -> ExecutionState {
        let Ok(s) = self.session(id).await else {
            return ExecutionState::Unknown;
        };
        if !s.process.alive.load(Ordering::SeqCst) {
            return ExecutionState::Unknown;
        }
        let active = s.active.lock().await;
        active
            .as_ref()
            .map(|(_, id)| ExecutionState::Running {
                turn_id: id.clone(),
            })
            .unwrap_or(ExecutionState::Idle)
    }
    async fn allow_refused(&self, id: &str, review: &Value) -> Result<()> {
        let s = self.session(id).await?;
        let action = review["allow"]["action"]
            .as_str()
            .context("This refusal cannot be overruled")?;
        let turn = s.active.lock().await.as_ref().map(|(_, turn)| turn.clone());
        s.grants.add(action.into(), turn);
        // Claude's check would refuse it again: until the agent has run it,
        // actions ask the owner, and this one is answered by their permission.
        let settings = s.settings.lock().await.clone();
        s.assert_mode(&settings).await
    }
    async fn respond_permission(&self, id: &str, allow: bool, answer: Option<&str>) -> Result<()> {
        // Allowing it is `allow_refused`; either answer takes the card away.
        if self.unchecked.close(id) {
            return Ok(());
        }
        let p = self
            .pending
            .lock()
            .await
            .remove(id)
            .context(crate::actor::REQUEST_GONE)?;
        self.resolve(p, allow, answer).await
    }
    async fn pending_requests(&self, thread: &str) -> Vec<ThreadActionRequestDto> {
        self.pending
            .lock()
            .await
            .values()
            .filter(|p| p.thread == thread)
            .map(|p| p.dto.clone())
            .chain(self.unchecked.of_thread(thread))
            .collect()
    }
    async fn loaded_sessions(&self) -> Vec<LoadedSession> {
        let sessions: Vec<_> = self.sessions.lock().await.values().cloned().collect();
        let mut loaded = Vec::new();
        for s in sessions {
            if !s.process.alive.load(Ordering::SeqCst) {
                continue;
            }
            let mut load = s.load.lock().await.clone();
            if s.active.lock().await.is_some() {
                load.busy.push(HarnessBusyReason::Turn);
            }
            let idle_turn = s.active.lock().await.is_none();
            let background = {
                let c = s.completion.lock().unwrap();
                c.holds_background_work() || (idle_turn && c.autonomous_running())
            };
            if background {
                load.busy.push(HarnessBusyReason::BackgroundTask);
            }
            loaded.push(load);
        }
        loaded
    }
    async fn release_loaded(
        &self,
        id: &str,
        _scope: ReleaseScope,
        process_id: Option<&str>,
    ) -> Result<Vec<LoadedSession>> {
        let Some(s) = self.sessions.lock().await.get(id).cloned() else {
            return Ok(Vec::new());
        };
        let _op = s.operation.try_lock().map_err(|_| TurnRunning)?;
        let load = s.load.lock().await.clone();
        ensure!(
            process_id.is_none_or(|p| p == load.process_id),
            "conflict: Claude process changed"
        );
        ensure!(
            !{
                let c = s.completion.lock().unwrap();
                c.holds_background_work() || c.autonomous_running()
            },
            "conflict: Claude background work is still running"
        );
        s.process.stop().await;
        self.sessions.lock().await.remove(id);
        let _ = self.lifecycle.send(SessionLifecycle::Released {
            session_id: id.into(),
            thread_id: load.thread_id.clone(),
            reason: ReleaseReason::Explicit,
            load_reason: load.load_reason,
            prompted: load.prompted,
        });
        Ok(vec![load])
    }
    async fn release_session(&self, id: &str) -> Result<()> {
        self.release_loaded(id, ReleaseScope::Session, None).await?;
        Ok(())
    }
    fn lifecycle(&self) -> Option<broadcast::Receiver<SessionLifecycle>> {
        Some(self.lifecycle.subscribe())
    }
    async fn compact_session(&self, id: &str, thread: &str, bus: EventBus) -> Result<()> {
        self.start_turn(
            StartTurnInput {
                provider_session_id: id.into(),
                prompt: "/compact".into(),
                model: None,
                reasoning_effort: None,
                sandbox_mode: None,
                collaboration_mode: None,
                approval_mode: None,
                performance_mode: None,
                thread_id: thread.into(),
                turn_id: uuid::Uuid::new_v4().to_string(),
                hidden: true,
                images: vec![],
                title: None,
                context_delivered: true,
            },
            bus,
            CancellationToken::new(),
        )
        .await?;
        Ok(())
    }
    async fn fork_session(&self, id: &str) -> Result<StartSessionResult> {
        Ok(self
            .fork_session_at(id, &ForkPoint::default())
            .await?
            .session)
    }
    async fn fork_session_at(&self, id: &str, point: &ForkPoint) -> Result<ForkResult> {
        let s = self.session(id).await?;
        let original_at = point.reply.as_ref().and_then(|r| r.message_id.as_deref());
        let resolved_at =
            original_at.map(|at| resolve_fork_uuid(id, at).unwrap_or_else(|| at.into()));
        let at = resolved_at.as_deref();
        ensure!(
            point.rollback_count == 0 || at.is_some(),
            "Claude fork at a prior turn requires the native message UUID"
        );
        // A fork at an earlier reply reads a finished prefix of the session's
        // file in a new process, so it may run beside a turn (a side chat of a
        // running thread); a fork of the latest state waits for none.
        let _op = if point.rollback_count > 0 {
            None
        } else {
            Some(s.operation.try_lock().map_err(|_| TurnRunning)?)
        };
        let new = format!("claude::{}", uuid::Uuid::new_v4());
        let settings = s.settings.lock().await.clone();
        let session = self
            .load(&new, &s.cwd, settings, Some(id), Some(at))
            .await?;
        Ok(ForkResult {
            session,
            release_source: false,
        })
    }
    async fn list_import_sessions(&self, agent: Option<&str>) -> Result<Vec<ImportSessionMeta>> {
        self.acp.list_import_sessions(agent).await
    }
    async fn session_instance_id(&self, id: &str) -> Option<String> {
        Some(self.session(id).await.ok()?.process.id.clone())
    }
    async fn session_instance_started_at(&self, id: &str) -> Option<String> {
        Some(
            self.session(id)
                .await
                .ok()?
                .load
                .lock()
                .await
                .loaded_at
                .to_rfc3339(),
        )
    }
}
/// Capabilities as the ACP Claude adapter computes them (`ClaudeAdapter`),
/// plus what the native protocol adds: input during a turn, fork at a reply.
fn caps(commands: &[crate::acp::NegotiatedCommand], fast: bool) -> AgentProviderCapabilitiesDto {
    use crate::acp::HarnessAdapter;
    let negotiated = crate::acp::NegotiatedCaps {
        load_session: true,
        resume: true,
        list: true,
        close: true,
        fork: true,
        steer: true,
        compact: true,
        fast,
        image: true,
        available_commands: commands.to_vec(),
        ..Default::default()
    };
    let mut caps = AgentProviderCapabilitiesDto::conversational();
    crate::acp::ClaudeAdapter.patch_capabilities(&mut caps, &negotiated);
    caps.turns.stream_input = true;
    caps.turns.compact = true;
    caps.branching.fork_at = true;
    caps.branching.resume_at = true;
    caps.sessions.import_local = true;
    // Live MCP server state from Claude itself (`mcp_status`); ACP has none.
    caps.management.mcp_status = true;
    // A one-shot unsaved fork beside the session (`quick_ask.rs`).
    caps.controls.quick_ask = true;
    caps.controls.quick_ask_conversations = true;
    caps
}

/// Claude's `mcp_status` as `ThreadMcpServersDto`, plus each server's live
/// state, which ACP never reports. Configs (URLs, headers, commands) stay out.
fn mcp_servers(status: &Value) -> Value {
    let servers: Vec<Value> = status["mcpServers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|server| {
            let state = server["status"].as_str().unwrap_or("pending");
            let auth = match (state, server["config"]["type"].as_str()) {
                ("needs-auth", _) => "notLoggedIn",
                (_, Some("claudeai-proxy")) => "oAuth",
                (_, Some("http" | "sse")) if server["config"]["headers"].is_object() => {
                    "bearerToken"
                }
                _ => "unsupported",
            };
            json!({
                "name": server["name"],
                "authStatus": auth,
                "status": match state { "needs-auth" => "needsAuth", other => other },
                "error": server["error"],
                "scope": server["scope"],
                "tools": server["tools"].as_array().into_iter().flatten().map(|t| json!({
                    "name": t["name"],
                    "title": t["annotations"]["title"],
                    "description": t["description"],
                })).collect::<Vec<_>>(),
                // Claude does not count resources.
                "resourceCount": null,
                "resourceTemplateCount": null,
            })
        })
        .collect();
    json!({ "servers": servers })
}

/// The toolbox: product actions plus Claude's slash commands and skills.
fn toolbox(
    caps: &AgentProviderCapabilitiesDto,
    commands: &[crate::acp::NegotiatedCommand],
) -> Vec<ToolboxItemDto> {
    use crate::acp::HarnessAdapter;
    let negotiated = crate::acp::NegotiatedCaps {
        available_commands: commands.to_vec(),
        ..Default::default()
    };
    crate::acp::ClaudeAdapter.toolbox_items(caps, &negotiated)
}

/// How long a stopped turn may take to settle before its process is ended.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// Claude answered the prompt with an error result. The process stays usable.
#[derive(Debug)]
struct TurnResultError(String);
impl std::fmt::Display for TurnResultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for TurnResultError {}

/// The message a failed result carries, as claude-agent-acp reports it: the
/// result text for an API error, otherwise the error list or the subtype.
fn result_error(result: &Value) -> String {
    let text = result["result"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let errors = result["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .filter_map(Value::as_str)
                .filter(|e| !e.starts_with("[ede_diagnostic]"))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|e| !e.is_empty());
    let detail = text
        .map(str::to_owned)
        .or(errors)
        .unwrap_or_else(|| result["subtype"].as_str().unwrap_or("error").to_owned());
    format!("Claude turn failed: {detail}")
}

fn prompt_blocks(input: &StartTurnInput, cwd: &str) -> Result<Vec<Value>> {
    let mut blocks = Vec::new();
    for block in crate::acp::prompt::build_prompt_blocks(
        &input.prompt,
        std::path::Path::new(cwd),
        true,
        &input.images,
    )? {
        blocks.push(match block["type"].as_str() {
            Some("image")=>json!({"type":"image","source":{"type":"base64","media_type":block["mimeType"],"data":block["data"]}}),
            Some("resource_link")=>json!({"type":"text","text":format!("[FILE {}] {}",block["name"].as_str().unwrap_or("file"),block["uri"].as_str().unwrap_or(""))}),
            _=>block,
        });
    }
    Ok(blocks)
}

// ACP groups replies by API message id, whereas --resume-session-at takes a
// persisted chain UUID. Resolve either spelling against Claude's shared store.
fn resolve_fork_uuid(session: &str, message: &str) -> Option<String> {
    use std::io::BufRead;
    let root = crate::local_sessions::LocalSessionHomes::from_env()
        .claude_home
        .join("projects");
    let filename = format!("{}.jsonl", raw_id(session).ok()?);
    for project in std::fs::read_dir(root).ok()?.flatten() {
        let Ok(file) = std::fs::File::open(project.path().join(&filename)) else {
            continue;
        };
        let mut found = None;
        for line in std::io::BufReader::new(file)
            .lines()
            .map_while(std::result::Result::ok)
        {
            let Ok(entry) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if entry["type"] == "assistant"
                && entry["isSidechain"] != true
                && (entry["message"]["id"] == message || entry["uuid"] == message)
            {
                found = entry["uuid"].as_str().map(str::to_owned);
            }
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

fn request_questions(tool: &str, input: &Value) -> Vec<Value> {
    if tool == "AskUserQuestion" {
        input["questions"].as_array().into_iter().flatten().enumerate().map(|(index,q)|json!({
            "id":format!("question_{index}"),"header":q["header"],"question":q["question"],"options":q["options"],"multiSelect":q["multiSelect"].as_bool().unwrap_or(false),"isOther":true,"isSecret":false
        })).collect()
    } else {
        vec![
            json!({"id":"permission","header":"Permission","question":tool,"isOther":false,"isSecret":false,"options":[{"label":"Allow once","description":"allow once"},{"label":"Reject","description":"reject once"}]}),
        ]
    }
}
