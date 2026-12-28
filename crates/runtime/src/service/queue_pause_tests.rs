use super::*;
use crate::fake::{FakeRuntime, FixtureEventInput};
use std::time::Duration;

struct Lab {
    _dir: tempfile::TempDir,
    state: Arc<Supervisor>,
    thread: String,
}

async fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        web_origin: None,
        supervisor_restart_strategy: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.path().into(),
        database_url: dir.path().join("fixture.sqlite"),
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
        vec![Arc::new(
            FakeRuntime::new(Provider::Codex).with_slow_turn(Duration::from_millis(50)),
        )],
    ));
    state.spawn_live_item_persister();
    let workspace = state
        .create_workspace(
            serde_json::from_value(json!({"absPath":dir.path(),"label":"fixture"})).unwrap(),
        )
        .unwrap();
    let thread = state
        .create_thread(
            serde_json::from_value(json!({"workspaceId":workspace.id,"model":"ios-e2e-stream"}))
                .unwrap(),
        )
        .await
        .unwrap()
        .id;
    let lab = Lab {
        _dir: dir,
        state,
        thread,
    };
    lab.event("start", None).await;
    lab
}

impl Lab {
    async fn event(&self, kind: &str, text: Option<&str>) {
        self.state
            .fixture_event(FixtureEventInput {
                r#type: kind.into(),
                thread_id: self.thread.clone(),
                text: text.map(Into::into),
            })
            .await
            .unwrap();
    }

    async fn say(&self, text: &str) {
        self.state
            .accept_prompt(
                &self.thread,
                &serde_json::from_value(json!({"prompt":text})).unwrap(),
            )
            .await
            .unwrap();
        self.state.dispatch_inbox(self.thread.clone());
    }

    /// Queues what the Supervisor or another agent would.
    fn agent_says(&self, id: &str, text: &str) {
        self.state
            .db
            .with(|c| crate::interaction::enqueue(c, id, &self.thread, text, None, &now_rfc3339()))
            .unwrap();
    }

    fn queue(&self) -> Vec<(String, String, Option<String>)> {
        self.state
            .load_steers(&self.thread)
            .unwrap()
            .into_iter()
            .map(|s| (s.prompt, s.delivery, s.paused_reason))
            .collect()
    }

    fn prompts(&self) -> Vec<String> {
        self.state
            .db
            .with(|c| {
                let mut stmt = c.prepare(
                    "SELECT display_prompt FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal",
                )?;
                let rows = stmt
                    .query_map([&self.thread], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .unwrap()
    }

    async fn until(&self, what: &str, ready: impl Fn(&Self) -> bool) {
        for _ in 0..500 {
            if ready(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "{what}: queue {:?}, turns {:?}",
            self.queue(),
            self.prompts()
        );
    }

    fn idle(&self) -> bool {
        !matches!(
            self.state.get_thread(&self.thread).unwrap().status.as_str(),
            "running" | "recovering"
        )
    }
}

fn paused(text: &str, reason: &str) -> (String, String, Option<String>) {
    (text.into(), "paused".into(), Some(reason.into()))
}

#[tokio::test]
async fn a_stop_pauses_what_a_person_queued_and_nothing_else() {
    let lab = lab().await;
    lab.say("then commit").await;
    lab.say("then push").await;
    lab.agent_says("wake", "a delegate finished");
    lab.state.interrupt(&lab.thread).await.unwrap();
    lab.until("the agent's message runs", |l| {
        l.idle() && l.prompts().len() == 2
    })
    .await;
    assert_eq!(lab.prompts()[1], "a delegate finished");
    assert_eq!(
        lab.queue(),
        [
            paused("then commit", "stopped"),
            paused("then push", "stopped")
        ]
    );

    // A new instruction runs at once and leaves them waiting.
    lab.say("do this instead").await;
    lab.until("the new message runs", |l| {
        l.idle() && l.prompts().len() == 3
    })
    .await;
    assert_eq!(lab.queue().len(), 2);

    lab.state
        .resume_paused_prompts(&lab.thread, ALL_PAUSED)
        .await
        .unwrap();
    lab.until("both run in order", |l| l.idle() && l.queue().is_empty())
        .await;
    assert_eq!(lab.prompts()[3..], ["then commit", "then push"]);
    assert!(lab
        .state
        .resume_paused_prompts(&lab.thread, ALL_PAUSED)
        .await
        .is_err());
}

#[tokio::test]
async fn a_failure_pauses_the_queue_and_one_message_can_go_alone() {
    let lab = lab().await;
    lab.say("first").await;
    lab.say("second").await;
    lab.event("fail", Some("registry unavailable")).await;
    assert_eq!(
        lab.queue(),
        [paused("first", "failed"), paused("second", "failed")]
    );
    let second = lab.state.load_steers(&lab.thread).unwrap()[1].id.clone();
    lab.state
        .resume_paused_prompts(&lab.thread, &second)
        .await
        .unwrap();
    lab.until("the second runs", |l| l.idle() && l.prompts().len() == 2)
        .await;
    assert_eq!(lab.prompts()[1], "second");
    lab.state.clear_paused_prompts(&lab.thread).await.unwrap();
    assert!(lab.queue().is_empty());
}

#[tokio::test]
async fn a_message_sent_after_stop_was_pressed_is_not_paused() {
    let lab = lab().await;
    lab.say("left over").await;
    let turn = lab.state.active_turn_id(&lab.thread).unwrap().unwrap();
    lab.state
        .record_interrupt(&turn, json!({"by":"owner","at":now_rfc3339()}))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    lab.say("next instruction").await;
    lab.state.interrupt(&lab.thread).await.unwrap();
    lab.until("the new instruction runs", |l| {
        l.idle() && l.prompts().len() == 2
    })
    .await;
    assert_eq!(lab.prompts()[1], "next instruction");
    assert_eq!(lab.queue(), [paused("left over", "stopped")]);
}

#[tokio::test]
async fn words_that_refuse_a_request_run_even_if_the_refusal_ends_the_task() {
    let lab = lab().await;
    lab.say("queued before").await;
    lab.say("keep the build folder").await;
    let answer = lab.state.load_steers(&lab.thread).unwrap()[1].id.clone();
    lab.state.keep_after_refusal(&answer).unwrap();
    lab.state.interrupt(&lab.thread).await.unwrap();
    lab.until("the refusal's words run", |l| {
        l.idle() && l.prompts().len() == 2
    })
    .await;
    assert_eq!(lab.prompts()[1], "keep the build folder");
    assert_eq!(lab.queue(), [paused("queued before", "stopped")]);
}

#[tokio::test]
async fn a_limit_is_kept_and_continues_once_when_asked_to() {
    let lab = lab().await;
    lab.say("then commit").await;
    lab.event(
        "fail",
        Some("You've hit your 5-hour limit · resets 2:20pm (America/Toronto)"),
    )
    .await;
    assert_eq!(lab.queue(), [paused("then commit", "limit")]);
    let detail = lab
        .state
        .get_thread_detail(&lab.thread, None)
        .await
        .unwrap();
    let limit = detail.usage_limit.unwrap();
    assert!(!limit.resume);
    let reset = chrono::DateTime::parse_from_rfc3339(limit.resets_at.as_deref().unwrap())
        .unwrap()
        .to_utc();
    let after = reset + chrono::Duration::minutes(2);

    // Off by default: the time passing does nothing.
    lab.state.usage_limit_tick(after).await.unwrap();
    assert_eq!(lab.queue().len(), 1);

    lab.state.set_limit_resume(&lab.thread, true).await.unwrap();
    lab.state.usage_limit_tick(reset).await.unwrap();
    assert_eq!(lab.prompts().len(), 1, "not before it is really back");
    lab.state.usage_limit_tick(after).await.unwrap();
    lab.state.usage_limit_tick(after).await.unwrap();
    lab.until("the task continues", |l| l.idle() && l.prompts().len() == 3)
        .await;
    assert!(lab.prompts()[1].starts_with("[Pockymoe usage limit reset]"));
    assert_eq!(lab.prompts()[2], "then commit");
    assert!(lab.state.usage_limit(&lab.thread).unwrap().is_none());
}

#[tokio::test]
async fn sending_a_message_ends_the_wait_for_the_allowance() {
    let lab = lab().await;
    lab.event("fail", Some("The quota will reset at 12-30 16:00:00 UTC."))
        .await;
    lab.state.set_limit_resume(&lab.thread, true).await.unwrap();
    lab.say("use the other model").await;
    lab.until("it runs", |l| l.idle() && l.prompts().len() == 2)
        .await;
    assert!(lab.state.usage_limit(&lab.thread).unwrap().is_none());
    lab.state
        .usage_limit_tick(chrono::Utc::now() + chrono::Duration::days(400))
        .await
        .unwrap();
    assert!(lab.queue().is_empty());
    assert!(lab.state.set_limit_resume(&lab.thread, true).await.is_err());

    // A passing refusal is a plain failure.
    lab.event("fail", Some("429 Too Many Requests")).await;
    assert!(lab.state.usage_limit(&lab.thread).unwrap().is_none());
}

#[tokio::test]
async fn a_lost_task_pauses_what_was_queued_before_it_was_lost() {
    let lab = lab().await;
    lab.say("then commit").await;
    let turn = lab.state.active_turn_id(&lab.thread).unwrap().unwrap();
    // What startup and an uncertain harness exit do, then a reconnection that
    // finds the harness idle.
    let boundary = now_rfc3339();
    lab.state
        .db
        .with(|conn| queue_pause::lost(conn, &turn, &boundary))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    lab.say("start over").await;
    lab.state
        .db
        .with(|conn| queue_pause::settle_lost(conn, &lab.thread, &turn, &now_rfc3339()))
        .unwrap();
    let queue = lab.queue();
    assert_eq!(queue[0], paused("then commit", "interrupted"));
    assert_eq!(queue[1].1, "continuation");
    // Settled once: nothing is left to pause the next instruction with.
    lab.state
        .db
        .with(|conn| queue_pause::settle_lost(conn, &lab.thread, &turn, &now_rfc3339()))
        .unwrap();
    assert_eq!(lab.queue()[1].1, "continuation");
}
