//! Threads whose approvals the harness reviews itself (docs/auto-approval.md).
use super::*;
use crate::auto_review;
use anyhow::Context as _;
use pockymoe_protocol::MessageSenderDto;

/// The longest message that goes with a refused action the owner allows.
const MESSAGE_LIMIT: usize = 4_000;

/// The approval and sandbox a permission choice stands for. `sandbox` alone is
/// how clients without automatic approval choose.
pub(super) fn permission(
    approval: Option<&str>,
    sandbox: Option<&str>,
) -> Result<Option<(&'static str, String)>> {
    const FULL: &str = "danger-full-access";
    const WORKSPACE: &str = "workspace-write";
    Ok(Some(match (approval, sandbox) {
        (None, None) => return Ok(None),
        (None | Some("yolo"), Some(FULL)) | (Some("yolo"), None) => ("yolo", FULL.into()),
        (None | Some("guarded"), Some(sandbox)) if sandbox != FULL => ("guarded", sandbox.into()),
        (Some("guarded"), None) => ("guarded", WORKSPACE.into()),
        (Some(auto_review::MODE), None | Some(WORKSPACE)) => (auto_review::MODE, WORKSPACE.into()),
        _ => bail!("approvalMode must be yolo, guarded or auto, and agree with sandboxMode"),
    }))
}

impl Supervisor {
    /// Whether the thread's loaded session reviews approvals itself. None while
    /// it is not loaded.
    async fn reviews_approvals(&self, thread: &ThreadDto) -> Result<Option<bool>> {
        let runtime = self.runtime(thread.provider)?;
        let Some(session) = thread
            .provider_session_id
            .as_deref()
            .filter(|session| runtime.session_loaded(session))
        else {
            return Ok(None);
        };
        // A runtime that is busy with the session answers with what it knows of
        // the harness in general, so one "no" may be too early.
        for _ in 0..3 {
            if runtime
                .session_negotiated_caps(thread.agent_key().as_deref(), session)
                .controls
                .auto_approval
            {
                return Ok(Some(true));
            }
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        }
        Ok(Some(false))
    }

    /// Choose automatic approval for a thread, or leave everything as it was.
    pub(super) async fn choose_auto_approval(&self, thread: &ThreadDto) -> Result<()> {
        let session = self.ensure_thread_session(thread).await?;
        let mut thread = self.get_thread(&thread.id)?;
        let runtime = self.runtime(thread.provider)?;
        if !runtime.session_loaded(&session) {
            let cwd = self.session_cwd(&thread);
            thread.provider_session_id = Some(
                self.resume_thread_session(
                    &thread,
                    &session,
                    cwd.as_deref(),
                    HarnessLoadReason::View,
                )
                .await?,
            );
        }
        let apply = |approval: String, sandbox: Option<String>| {
            let session = thread.provider_session_id.clone().unwrap_or_default();
            async move {
                runtime
                    .apply_session_settings(
                        &session,
                        SessionSettings {
                            sandbox_mode: sandbox,
                            approval_mode: Some(approval),
                            ..Default::default()
                        },
                    )
                    .await
            }
        };
        let chosen = apply(auto_review::MODE.into(), Some("workspace-write".into())).await;
        if chosen.is_ok() && self.reviews_approvals(&thread).await? == Some(true) {
            return Ok(());
        }
        let before =
            thread
                .sandbox_mode
                .clone()
                .unwrap_or_else(|| match thread.approval_mode.as_str() {
                    "yolo" => "danger-full-access".into(),
                    _ => "workspace-write".into(),
                });
        apply(thread.approval_mode.clone(), Some(before)).await?;
        chosen?;
        bail!("unsupported_auto_approval: This agent cannot review approvals itself with the current model.")
    }

    /// A thread set to automatic approval whose harness no longer reviews goes
    /// back to asking first, never to a wider permission, and pages are told.
    pub(super) async fn settle_auto_approval(&self, id: &str) -> Result<()> {
        let thread = self.get_thread(id)?;
        if thread.approval_mode != auto_review::MODE
            || self.reviews_approvals(&thread).await? != Some(false)
        {
            return Ok(());
        }
        let changed = self.db.with(|conn| {
            Ok(conn.execute(
                "UPDATE threads SET approval_mode='guarded', sandbox_mode='workspace-write' WHERE id=?1 AND approval_mode=?2",
                params![id, auto_review::MODE],
            )?)
        })?;
        if changed == 0 {
            return Ok(());
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: id.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"permission_changed","autoApprovalUnavailable":true}),
        });
        // The harness asks already; this only makes its settings say so too.
        self.runtime(thread.provider)?
            .apply_session_settings(
                thread.provider_session_id.as_deref().unwrap_or_default(),
                SessionSettings {
                    sandbox_mode: Some("workspace-write".into()),
                    approval_mode: Some("guarded".into()),
                    ..Default::default()
                },
            )
            .await
    }

    /// Allow what the automatic review refused, or gave no verdict on: the
    /// harness accepts exactly that action once, and the agent is told to run it
    /// again.
    pub(super) async fn allow_refused_action(
        self: &Arc<Self>,
        id: &str,
        request_id: &str,
        answer: Option<&str>,
        sender: Option<&MessageSenderDto>,
    ) -> Result<()> {
        let (turn, item_id) =
            auto_review::parse_request_id(request_id).context(crate::actor::REQUEST_GONE)?;
        // One of two clients that answer at once.
        let lock = self.prompt_lock(id, request_id).await;
        let _answering = lock.lock().await;
        let (item, answered) = self.db.with(|conn| {
            let stored = conn
                .query_row(
                    "SELECT item_json, detail_zstd FROM thread_history_items
                     WHERE thread_id=?1 AND turn_id=?2 AND item_id=?3 LIMIT 1",
                    params![id, turn, item_id],
                    StoredItem::read,
                )
                .optional()?;
            let answered: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_answered_requests
                 WHERE thread_id=?1 AND json_extract(note,'$.id')=?2)",
                params![id, request_id],
                |row| row.get(0),
            )?;
            Ok((stored, answered))
        })?;
        ensure!(!answered, crate::actor::REQUEST_GONE);
        let item: ThreadHistoryItemDto = serde_json::from_str(
            &item
                .ok_or_else(|| anyhow!("The refused action was not found."))?
                .restore()?,
        )?;
        let review = item
            .extra
            .get("autoReview")
            .filter(|review| review["allow"].is_object())
            .ok_or_else(|| anyhow!("This refusal cannot be overruled."))?;
        self.ensure_not_updating()?;
        let _harness = self.hold_harness(id).await;
        let thread = self.get_thread(id)?;
        let runtime = self.runtime(thread.provider)?;
        let mut session = self.ensure_thread_session(&thread).await?;
        if !runtime.session_loaded(&session) {
            let cwd = self.session_cwd(&thread);
            session = self
                .resume_thread_session(&thread, &session, cwd.as_deref(), HarnessLoadReason::View)
                .await?;
        }
        let open = runtime
            .pending_requests(id)
            .await
            .into_iter()
            .find(|request| request.id == request_id);
        let request = open.clone().unwrap_or_else(|| {
            let operation = match item.kind {
                pockymoe_protocol::ThreadItemKind::FileChange => "edit",
                pockymoe_protocol::ThreadItemKind::CommandExecution => "command",
                _ => "tool",
            };
            auto_review::request(turn, item_id, &item.text, operation, None)
        });
        runtime.allow_refused(&session, review).await?;
        let words = answer
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|answers| {
                answers["review"]["answers"][0]
                    .as_str()
                    .map(|text| text.trim().chars().take(MESSAGE_LIMIT).collect::<String>())
            })
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "I allow the action your automatic review refused. Run it once more, exactly as before:\n\n{}",
                    request.title
                )
            });
        let saved = self
            .save_prompt(
                id,
                &SendThreadPromptInput {
                    prompt: words,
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
        // Before the card closes: the turn may be waiting only for it.
        if let Err(error) = self.steer_pending_prompt(id, &saved).await {
            tracing::info!(thread_id = id, %error, "an allowed action waits for the next turn");
        }
        if open.is_some() {
            if let Err(error) = runtime.respond_permission(request_id, true, None).await {
                tracing::info!(thread_id = id, %error, "the review's card was already closed");
            }
        }
        // Kept with the turn that asked, not with one that runs now.
        let asked = ThreadDto {
            active_turn_id: None,
            ..thread
        };
        if let Err(error) = self.record_answered_request(&asked, &request, true, None, None, sender)
        {
            tracing::warn!(thread_id = id, %error, "could not record an answered request");
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadRequestResolved,
            thread_id: id.into(),
            timestamp: now_rfc3339(),
            payload: json!({ "requestId": request_id }),
        });
        self.dispatch_inbox(id.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{model_prompts, FakeRuntime};

    struct Fixture {
        _dir: tempfile::TempDir,
        supervisor: Arc<Supervisor>,
        runtime: Arc<FakeRuntime>,
        workspace: String,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let mut config = crate::config::RuntimeConfig::from_env().unwrap();
            config.database_url = dir.path().join("test.sqlite");
            config.workspace_root = dir.path().into();
            config.fake_runtime = true;
            config.relay_server_url = None;
            config.relay_agent_token = None;
            let runtime = Arc::new(FakeRuntime::new(Provider::Codex));
            runtime.set_auto_approval(&["careful", "careful-2"]);
            let supervisor = Arc::new(Supervisor::new(
                config.clone(),
                Database::open(&config.database_url).unwrap(),
                vec![runtime.clone()],
            ));
            supervisor.spawn_live_item_persister();
            let workspace = supervisor
                .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                    abs_path: Some(dir.path().to_string_lossy().into_owned()),
                    git_url: None,
                    label: None,
                })
                .unwrap()
                .id;
            Self {
                _dir: dir,
                supervisor,
                runtime,
                workspace,
            }
        }

        async fn thread(&self, model: &str, approval: &str) -> ThreadDto {
            let input = json!({"workspaceId":self.workspace,"model":model,"approvalMode":approval});
            self.supervisor
                .create_thread(serde_json::from_value(input).unwrap())
                .await
                .unwrap()
        }

        async fn set(
            &self,
            id: &str,
            model: Option<&str>,
            approval: Option<&str>,
        ) -> Result<ThreadDto> {
            let (model, approval) = (model.map(Into::into), approval.map(Into::into));
            self.supervisor
                .update_settings(id, model, None, None, None, None, approval)
                .await
        }
    }

    fn mode(thread: &ThreadDto) -> (&str, &str) {
        (
            &thread.approval_mode,
            thread.sandbox_mode.as_deref().unwrap_or(""),
        )
    }

    const AUTO: (&str, &str) = ("auto", "workspace-write");
    const ASK: (&str, &str) = ("guarded", "workspace-write");

    #[tokio::test]
    async fn support_decides_and_nothing_widens_when_it_ends() {
        let f = Fixture::new();
        assert_eq!(mode(&f.thread("careful", "auto").await), AUTO);
        // Created on a model that cannot: the thread asks, and says so.
        assert_eq!(mode(&f.thread("plain", "auto").await), ASK);
        // Chosen on such a model: refused, and the old choice stays in force.
        let full = f.thread("plain", "yolo").await;
        let error = f.set(&full.id, None, Some("auto")).await.unwrap_err();
        assert!(error.to_string().starts_with("unsupported_auto_approval"));
        let kept = f.supervisor.get_thread(&full.id).unwrap();
        assert_eq!(mode(&kept), ("yolo", "danger-full-access"));
        assert_eq!(f.runtime.approvals_set().last().unwrap(), "yolo");
        // Chosen together with a model that can.
        let auto = f
            .set(&full.id, Some("careful"), Some("auto"))
            .await
            .unwrap();
        assert_eq!(mode(&auto), AUTO);
        let auto = f.set(&full.id, Some("careful-2"), None).await.unwrap();
        assert_eq!(mode(&auto), AUTO);
        // The next model cannot: ask first, and every page hears why.
        let mut events = f.supervisor.bus.subscribe();
        let asks = f.set(&full.id, Some("plain"), None).await.unwrap();
        assert_eq!(mode(&asks), ASK);
        let told = std::iter::from_fn(|| events.try_recv().ok())
            .any(|event| event.payload["autoApprovalUnavailable"] == true);
        assert!(told);
        assert_eq!(f.runtime.approvals_set().last().unwrap(), "guarded");
    }

    #[tokio::test]
    async fn a_refused_action_is_allowed_once_and_run_again() {
        let f = Fixture::new();
        let thread = f.thread("careful", "auto").await;
        let prompt = serde_json::from_value(json!({"prompt":"clean up"})).unwrap();
        f.supervisor.prompt(&thread.id, prompt).await.unwrap();
        let turn = f.supervisor.load_turns_meta(&thread.id).unwrap()[0]
            .id
            .clone();
        let request = auto_review::request_id(&turn, "cmd");
        let mut item = ThreadHistoryItemDto {
            id: "cmd".into(),
            created_at: None,
            kind: pockymoe_protocol::ThreadItemKind::CommandExecution,
            text: "rm -rf build".into(),
            preview_text: None,
            detail_text: None,
            status: Some("failed".into()),
            sequence: None,
            source_turn_id: Some(turn.clone()),
            artifact: None,
            extra: Default::default(),
        };
        let review = json!({"status":"denied","requestId":request,"allow":{"action":"x"}});
        item.extra.insert("autoReview".into(), review.clone());
        let now = now_rfc3339();
        f.supervisor
            .db
            .with(|conn| HistoryWrite::Final.save(conn, &thread.id, &turn, &item, &now, &now))
            .unwrap();
        let allow = |id: String, words: Option<String>| {
            let (supervisor, thread) = (f.supervisor.clone(), thread.id.clone());
            async move {
                supervisor
                    .respond_request(&thread, &id, true, words.as_deref(), None)
                    .await
            }
        };
        assert!(allow(auto_review::request_id(&turn, "other"), None)
            .await
            .is_err());
        let words = json!({"review":{"answers":["Go on: rm -rf build"]}}).to_string();
        // Two clients at once: one of them hears that it is settled.
        let (one, two) = tokio::join!(
            allow(request.clone(), Some(words.clone())),
            allow(request.clone(), Some(words))
        );
        let refused = [one, two]
            .into_iter()
            .filter_map(Result::err)
            .collect::<Vec<_>>();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].to_string(), crate::actor::REQUEST_GONE);
        assert_eq!(f.runtime.refusals_allowed(), [review]);
        for _ in 0..200 {
            if model_prompts(&thread.id).len() > 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(
            model_prompts(&thread.id)
                .iter()
                .filter(|prompt| prompt.contains("Go on: rm -rf build"))
                .count(),
            1
        );
        // The decision stays with the turn that asked.
        let detail = f
            .supervisor
            .get_thread_detail(&thread.id, None)
            .await
            .unwrap();
        let asked = detail.turns.iter().find(|t| t.id == turn).unwrap();
        assert_eq!(asked.answered_requests[0].outcome, "allowed");
        assert_eq!(asked.answered_requests[0].subject, "rm -rf build");
        assert_eq!(asked.answered_requests[0].item_id.as_deref(), Some("cmd"));
    }

    #[test]
    fn a_permission_choice_is_one_of_the_known_pairs() {
        let chosen = |approval, sandbox| {
            permission(approval, sandbox)
                .unwrap()
                .map(|(approval, sandbox)| format!("{approval} {sandbox}"))
        };
        assert_eq!(chosen(None, None), None);
        // Clients that know only sandboxes keep working.
        assert_eq!(
            chosen(None, Some("danger-full-access")).unwrap(),
            "yolo danger-full-access"
        );
        assert_eq!(
            chosen(None, Some("workspace-write")).unwrap(),
            "guarded workspace-write"
        );
        assert_eq!(
            chosen(None, Some("read-only")).unwrap(),
            "guarded read-only"
        );
        assert_eq!(chosen(Some("auto"), None).unwrap(), "auto workspace-write");
        assert_eq!(
            chosen(Some("guarded"), None).unwrap(),
            "guarded workspace-write"
        );
        for (approval, sandbox) in [
            (Some("auto"), Some("danger-full-access")),
            (Some("auto"), Some("read-only")),
            (Some("guarded"), Some("danger-full-access")),
            (Some("yolo"), Some("workspace-write")),
            (Some("always"), None),
        ] {
            assert!(permission(approval, sandbox).is_err());
        }
    }
}
