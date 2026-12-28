use super::*;
use serde_json::json;

struct Asking {
    dir: tempfile::TempDir,
    runtime: Arc<AcpRuntime>,
    bus: EventBus,
    session: String,
}

impl Asking {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("approval_agent.py");
        std::fs::write(
            &script,
            include_str!("../../tests/fixtures/approval_agent.py"),
        )
        .unwrap();
        let python = which::which("python3").unwrap();
        let command = shell_words::join([python.to_str().unwrap(), script.to_str().unwrap()]);
        let runtime = Arc::new(AcpRuntime::catalog(Some(command), 5_000));
        runtime.start().await.unwrap();
        let session = runtime
            .start_session(StartSessionInput {
                cwd: dir.path().to_string_lossy().into_owned(),
                agent_id: Some("custom".into()),
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "guarded".into(),
                sandbox_mode: Some("workspace-write".into()),
            })
            .await
            .unwrap()
            .provider_session_id;
        Self {
            dir,
            runtime,
            bus: EventBus::new(),
            session,
        }
    }

    fn run(&self, turn: &str, cancel: &CancellationToken) -> tokio::task::JoinHandle<bool> {
        let (runtime, bus, cancel) = (self.runtime.clone(), self.bus.clone(), cancel.clone());
        let input = StartTurnInput {
            provider_session_id: self.session.clone(),
            prompt: "clean up".into(),
            model: None,
            reasoning_effort: None,
            sandbox_mode: Some("workspace-write".into()),
            collaboration_mode: None,
            approval_mode: Some("guarded".into()),
            performance_mode: None,
            thread_id: "thread-1".into(),
            turn_id: turn.into(),
            hidden: false,
            images: Vec::new(),
            title: None,
            context_delivered: true,
        };
        tokio::spawn(async move { runtime.start_turn(input, bus, cancel).await.is_ok() })
    }

    async fn asked(&self) -> ThreadActionRequestDto {
        for _ in 0..200 {
            if let Some(request) = self.runtime.pending_requests("thread-1").await.pop() {
                return request;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the agent never asked");
    }

    fn outcomes(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("outcomes.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

#[tokio::test]
async fn an_approval_waits_for_hours_and_takes_exactly_the_answer_given() {
    let f = Asking::new().await;
    let cancel = CancellationToken::new();
    let turn = f.run("t1", &cancel);
    let request = f.asked().await;
    assert_eq!(
        request.description.as_deref(),
        Some("execute: rm -rf build")
    );
    // Nobody looks at the phone for three hours: nothing is refused meanwhile.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(3 * 3600)).await;
    tokio::time::resume();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(f.outcomes().is_empty());
    assert_eq!(f.asked().await.id, request.id);
    f.runtime
        .respond_permission(&request.id, true, None)
        .await
        .unwrap();
    assert!(turn.await.unwrap());
    assert_eq!(
        f.outcomes(),
        [json!({"outcome":"selected","optionId":"once"})]
    );
    // A second client answering the same card hears that it is settled.
    let error = f
        .runtime
        .respond_permission(&request.id, true, None)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), crate::actor::REQUEST_GONE);
}

#[tokio::test]
async fn stopping_a_turn_withdraws_what_it_was_asking() {
    let f = Asking::new().await;
    let cancel = CancellationToken::new();
    let turn = f.run("t1", &cancel);
    f.asked().await;
    let stopped = std::time::Instant::now();
    cancel.cancel();
    // The agent ends its turn only once the approval is answered: it must hear
    // "cancelled" at once, not be killed after the five-second grace.
    assert!(turn.await.unwrap());
    assert!(stopped.elapsed() < Duration::from_secs(4));
    assert_eq!(f.outcomes(), [json!({"outcome":"cancelled"})]);
    assert!(f.runtime.pending_requests("thread-1").await.is_empty());
}

#[tokio::test]
async fn a_request_without_a_running_turn_is_refused_at_once() {
    let f = Asking::new().await;
    let asked = json!({"toolCall":{"title":"x"},"options":[{"optionId":"no","name":"No","kind":"reject_once"}]});
    let answer = tokio::time::timeout(
        Duration::from_secs(1),
        ask_permission(&f.runtime.inner, &None, "late", &asked),
    )
    .await
    .expect("nobody can see it, so nothing waits");
    assert_eq!(answer, None);
}
