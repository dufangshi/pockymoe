//! A template's preset prompt reaches the harness once, with the first task.
use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Provider};
use pockymoe_runtime::{
    fake::{model_prompts, FakeRuntime},
    interaction::{AgentOptions, TemplatePrompt},
    service::HarnessSwitchInput,
    Database, RuntimeConfig, Supervisor,
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

const PRESET: &str = "Cite every source.";

async fn setup() -> (tempfile::TempDir, Arc<Supervisor>, Arc<FakeRuntime>, String) {
    let dir = tempfile::tempdir().unwrap();
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.path().into(),
        database_url: dir.path().join("db.sqlite"),
        app_name: "test".into(),
        app_version: "test".into(),
        environment: "test".into(),
        auth_required: false,
        admin_username: None,
        admin_password: None,
        session_secret: None,
        relay_server_url: None,
        web_origin: None,
        relay_agent_token: None,
        enabled_providers: vec![Provider::Codex],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    };
    let db = Database::open(&config.database_url).unwrap();
    let runtime = Arc::new(FakeRuntime::new(Provider::Codex).with_slow_turn(Duration::ZERO));
    let state = Arc::new(Supervisor::new(config, db, vec![runtime.clone()]));
    state.spawn_live_item_persister();
    let workspace = state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(dir.path().to_string_lossy().into()),
            git_url: None,
            label: None,
        })
        .unwrap()
        .id;
    let input = CreateThreadInput {
        workspace_id: workspace,
        title: None,
        provider: Some(Provider::Codex),
        agent_id: Some("codex".into()),
        model: "fake".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: None,
    };
    let options = AgentOptions {
        template: Some(TemplatePrompt {
            template_id: "t1".into(),
            name: "研究者".into(),
            revision: 2,
            prompt: PRESET.into(),
        }),
        ..Default::default()
    };
    let thread = state.create_thread_with(input, options).await.unwrap().id;
    (dir, state, runtime, thread)
}

async fn send(state: &Arc<Supervisor>, thread: &str, prompt: &str) {
    let input = serde_json::from_value(json!({"prompt": prompt})).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(10), state.prompt(thread, input))
        .await
        .expect("prompt settled");
}

/// For each prompt the harness got, whether it carried the instructions.
fn carried(thread: &str) -> Vec<bool> {
    model_prompts(thread)
        .iter()
        .map(|prompt| prompt.contains(PRESET))
        .collect()
}

#[tokio::test]
async fn an_idle_thread_runs_nothing_and_its_first_task_carries_the_instructions_apart() {
    let (_dir, state, _, thread) = setup().await;
    assert!(model_prompts(&thread).is_empty());
    assert_eq!(state.get_thread(&thread).unwrap().status, "idle");
    send(&state, &thread, "first").await;
    send(&state, &thread, "second").await;
    let prompts = model_prompts(&thread);
    assert_eq!(
        prompts[0],
        format!(
            "[Pockymoe template instructions: 研究者]\n{PRESET}\n[End of template instructions]\n\nfirst"
        )
    );
    assert_eq!(prompts[1], "second");
    // The conversation shows what was asked, not the instructions.
    let detail = state.get_thread_detail(&thread, None).await.unwrap();
    assert_eq!(detail.turns[0].items[0].text, "first");
}

#[tokio::test]
async fn a_first_task_that_never_reached_the_harness_carries_them_on_retry_only() {
    let (_dir, state, runtime, thread) = setup().await;
    runtime.fail_next_turn_before_admission("harness could not start");
    send(&state, &thread, "first").await;
    assert_eq!(state.get_thread(&thread).unwrap().status, "failed");
    assert!(model_prompts(&thread).is_empty());
    send(&state, &thread, "first").await;
    send(&state, &thread, "second").await;
    assert_eq!(carried(&thread), [true, false]);
}

#[tokio::test]
async fn a_failed_turn_the_harness_already_read_does_not_repeat_them() {
    let (_dir, state, runtime, thread) = setup().await;
    runtime.fail_next_turn_before_admission("usage limit reached");
    send(&state, &thread, "first").await;
    send(&state, &thread, "again").await;
    assert_eq!(carried(&thread), [false], "the session kept the prompt");
}

#[tokio::test]
async fn a_command_leaves_them_for_the_task_and_a_rewound_first_task_gets_them_again() {
    let (_dir, state, _, thread) = setup().await;
    send(&state, &thread, "/status").await;
    send(&state, &thread, "first").await;
    send(&state, &thread, "second").await;
    assert_eq!(carried(&thread), [false, true, false]);
    let turns = state.get_thread_detail(&thread, None).await.unwrap().turns;
    state
        .rewind_thread(&thread, &json!({"turnId": turns[1].id}))
        .await
        .unwrap();
    send(&state, &thread, "instead").await;
    assert_eq!(carried(&thread), [false, true, false, true]);
}

#[tokio::test]
async fn a_portable_fork_hands_them_over_once_with_the_history() {
    let (_dir, state, _, thread) = setup().await;
    send(&state, &thread, "first").await;
    let target = HarnessSwitchInput {
        provider: Provider::Codex,
        agent_id: "codex".into(),
        model: Some("fake".into()),
        reasoning_effort: None,
    };
    let fork = state
        .fork_thread_to_harness(&thread, None, target)
        .await
        .unwrap();
    send(&state, &fork.id, "in the fork").await;
    send(&state, &fork.id, "after it").await;
    let prompts = model_prompts(&fork.id);
    assert!(prompts[0].contains("portable history"), "{prompts:?}");
    assert_eq!(prompts[0].matches(PRESET).count(), 1, "{prompts:?}");
    assert_eq!(carried(&fork.id), [true, false]);
}
