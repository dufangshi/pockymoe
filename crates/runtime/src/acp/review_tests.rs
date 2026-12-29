// Automatic approval through an ACP adapter that has it.
use super::*;

struct Reviewing {
    dir: tempfile::TempDir,
    runtime: Arc<AcpRuntime>,
    bus: EventBus,
    session: String,
    _process: StartupProcess,
}

impl Reviewing {
    async fn new(adapter: &'static str, policy: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("agent.py");
        std::fs::write(
            &script,
            include_str!("../../tests/fixtures/auto_review_agent.py"),
        )
        .unwrap();
        let python = which::which("python3").unwrap();
        let command =
            shell_words::join([python.to_str().unwrap(), script.to_str().unwrap(), adapter]);
        let def = AcpAgentDef {
            id: adapter.into(),
            display_name: "Review fixture".into(),
            description: String::new(),
            transport: "native".into(),
            base_command: command.clone(),
            server_command: command,
            install_command: None,
            model_list_command: None,
            sign_in_command: None,
        };
        let runtime = Arc::new(AcpRuntime::bound(Provider::Acp, adapter, 5_000));
        let policy = ProductSessionPolicy {
            approval_mode: Some(policy.into()),
            sandbox_mode: Some("workspace-write".into()),
            collaboration_mode: None,
        };
        let (session, live) = runtime
            .spawn_session(&def, dir.path().to_str().unwrap(), policy, None, None, None)
            .await
            .unwrap();
        let process = StartupProcess(Some(live.process.clone()));
        let mut sessions = runtime.inner.sessions.lock().await;
        sessions.insert(session.clone(), live);
        drop(sessions);
        Self {
            dir,
            runtime,
            bus: EventBus::new(),
            session,
            _process: process,
        }
    }

    fn start(&self, prompt: &str, model: Option<&str>) -> tokio::task::JoinHandle<Vec<Value>> {
        let (runtime, bus) = (self.runtime.clone(), self.bus.clone());
        let input = StartTurnInput {
            provider_session_id: self.session.clone(),
            prompt: prompt.into(),
            model: model.map(Into::into),
            reasoning_effort: None,
            sandbox_mode: Some("workspace-write".into()),
            collaboration_mode: None,
            approval_mode: Some("auto".into()),
            performance_mode: None,
            thread_id: "thread".into(),
            turn_id: "turn".into(),
            hidden: false,
            images: Vec::new(),
            title: None,
            context_delivered: true,
        };
        tokio::spawn(async move {
            let mut events = bus.subscribe();
            runtime
                .start_turn(input, bus, CancellationToken::new())
                .await
                .unwrap();
            let mut items = Vec::new();
            while let Ok(event) = events.try_recv() {
                if !event.payload["item"].is_null() {
                    items.push(event.payload["item"].clone());
                }
            }
            items
        })
    }

    async fn run(&self, prompt: &str) -> Vec<Value> {
        self.start(prompt, None).await.unwrap()
    }

    async fn asked(&self) -> ThreadActionRequestDto {
        for _ in 0..300 {
            if let Some(request) = self.runtime.pending_requests("thread").await.pop() {
                return request;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("nothing was asked");
    }

    fn lines(&self, name: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn offered(&self) -> bool {
        self.runtime
            .session_negotiated_caps(None, &self.session)
            .controls
            .auto_approval
    }
}

fn review(items: &[Value]) -> Value {
    items
        .iter()
        .rev()
        .find_map(|item| item.pointer("/autoReview"))
        .cloned()
        .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_refusal_the_owner_overrules_runs_once() {
    for adapter in ["claude", "codex"] {
        let f = Reviewing::new(adapter, "auto").await;
        assert!(f.offered());
        let items = f.run("denied").await;
        let denied = review(&items);
        assert_eq!(denied["status"], "denied", "{adapter}: {items:?}");
        assert_eq!(denied["reason"], "Writes outside the project.");
        assert_eq!(denied["requestId"], "review:turn:cmd-1");
        // The review is on the command's row, not a row of its own.
        assert!(items
            .iter()
            .all(|item| item["id"] != "guardian_assessment:r-cmd-1"));
        assert!(f.runtime.pending_requests("thread").await.is_empty());

        f.runtime.allow_refused(&f.session, &denied).await.unwrap();
        f.run("again").await;
        assert_eq!(
            f.lines("outcomes.jsonl"),
            [json!({"outcome":"selected","optionId":"once"})]
        );
        // The permission is spent, and the reviewer is back.
        assert_eq!(review(&f.run("denied").await)["status"], "denied");
    }
}

#[tokio::test]
async fn no_verdict_is_the_owners_question_and_holds_the_turn() {
    for adapter in ["claude", "codex"] {
        let f = Reviewing::new(adapter, "auto").await;
        let turn = f.start("unchecked", None);
        let card = f.asked().await;
        assert_eq!(card.title, "make");
        assert_eq!(card.operation.as_deref(), Some("command"));
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(!turn.is_finished(), "{adapter}");
        // The rest of the turn asks.
        let ask = if adapter == "claude" {
            "default"
        } else {
            "workspace-write"
        };
        assert_eq!(f.lines("modes.jsonl").last().unwrap(), ask);
        if adapter == "codex" {
            let reviewers = f.lines("reviewers.jsonl");
            assert_eq!(reviewers.first().unwrap(), "auto_review");
            assert_eq!(reviewers.last().unwrap(), "user");
            // The turn that is running asks too, not only the next one.
            assert_eq!(f.lines("running.jsonl")[0]["turnId"], "native-turn");
        }
        f.runtime
            .respond_permission(&card.id, false, None)
            .await
            .unwrap();
        assert_eq!(review(&turn.await.unwrap())["status"], "unchecked");
        assert!(f.runtime.pending_requests("thread").await.is_empty());
        let gone = f.runtime.respond_permission(&card.id, true, None).await;
        assert_eq!(gone.unwrap_err().to_string(), crate::actor::REQUEST_GONE);
    }
}

#[tokio::test]
async fn a_codex_approval_is_marked_on_its_command() {
    let f = Reviewing::new("codex", "auto").await;
    let items = f.run("approved").await;
    assert_eq!(review(&items), json!({"status":"approved","risk":"low"}));
}

#[tokio::test]
async fn a_model_without_review_asks_instead_of_accepting_edits() {
    let f = Reviewing::new("claude", "auto").await;
    let turn = f.start("approved", Some("plain"));
    let request = f.asked().await;
    assert!(request.id.starts_with("perm-"));
    assert_eq!(f.lines("modes.jsonl").last().unwrap(), "default");
    assert!(!f.offered());
    f.runtime
        .respond_permission(&request.id, true, None)
        .await
        .unwrap();
    let items = turn.await.unwrap();
    assert!(items.iter().any(|item| item
        .to_string()
        .contains("Automatic approval is not available")));
    // A model that has it reviews again.
    f.start("approved", Some("opus")).await.unwrap();
    assert!(f.offered());
    assert_eq!(f.lines("modes.jsonl").last().unwrap(), "auto");
}
