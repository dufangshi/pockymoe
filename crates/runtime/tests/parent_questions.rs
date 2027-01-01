//! A question to the asker's parent from `thread ask` on: how it ends, and by
//! which single way the parent hears of it: the command it waits in, a wake, a
//! notice in its running turn, or the start of its next turn
//! (docs/thread-interaction.md, "One channel per message").
use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Provider};
use pockymoe_runtime::{
    actor::NoticeInsertion,
    fake::{model_prompts, FakeRuntime, FixtureEventInput},
    interaction::{AgentOptions, CoordinationTimers, MailFilter, SendInput},
    Database, RuntimeConfig, Supervisor,
};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};
use tokio::task::JoinHandle;

fn config(dir: &Path) -> RuntimeConfig {
    RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.into(),
        database_url: dir.join("db.sqlite"),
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
    }
}

fn workspace(s: &Supervisor) -> String {
    s.list_workspaces()
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            s.create_workspace(CreateWorkspaceInput {
                abs_path: Some(s.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap()
        })
        .id
}

fn input(ws: &str, parent: Option<&str>) -> CreateThreadInput {
    CreateThreadInput {
        workspace_id: ws.into(),
        title: None,
        provider: Some(Provider::Codex),
        agent_id: Some("codex".into()),
        model: "ios-e2e-stream".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: parent.map(str::to_owned),
    }
}

async fn root(s: &Supervisor, ws: &str) -> String {
    s.create_thread(input(ws, None)).await.unwrap().id
}

async fn named(s: &Supervisor, ws: &str, parent: &str, name: &str) -> String {
    s.create_thread_with(
        input(ws, Some(parent)),
        AgentOptions {
            name: Some(name.into()),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .id
}

fn mail(from: &str, delivery: &str, kind: &str, text: &str) -> SendInput {
    SendInput {
        delivery: delivery.into(),
        notify_delivery: "inbox".into(),
        text: text.into(),
        from_thread_id: Some(from.into()),
        notify_on_complete: false,
        client_request_id: None,
        subject: Some(format!("{kind} subject")),
        kind: Some(kind.into()),
        in_reply_to: None,
        interrupt_reason: None,
        topic_key: None,
        retry_failed: false,
        timing_unspecified: false,
    }
}

async fn until(mut check: impl FnMut() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("condition was not reached");
}

fn turns(s: &Supervisor, thread: &str) -> Vec<(String, String, String)> {
    s.db.with(|c| {
        let mut stmt = c.prepare(
            "SELECT id,status,COALESCE(display_prompt,'') FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal",
        )?;
        let rows = stmt
            .query_map([thread], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })
    .unwrap()
}

fn settled_turns(s: &Supervisor, thread: &str) -> usize {
    turns(s, thread)
        .iter()
        .filter(|t| t.1 != "inProgress")
        .count()
}

const QUICK: CoordinationTimers = CoordinationTimers {
    notice_gather: Duration::from_millis(150),
    notice_spacing: Duration::from_millis(600),
    notice_recheck: Duration::from_millis(50),
    ..CoordinationTimers::PRODUCTION
};

struct Lab {
    _dir: tempfile::TempDir,
    s: Arc<Supervisor>,
    fake: Arc<FakeRuntime>,
    lead: String,
    /// r1, r2, r3: the lead's own delegates, each in a turn of its own.
    r: Vec<String>,
}

async fn lab() -> Lab {
    let lab = lab_without_worker().await;
    lab.s.start_interaction_worker();
    lab
}

async fn lab_without_worker() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let fake =
        Arc::new(FakeRuntime::new(Provider::Codex).with_slow_turn(Duration::from_millis(50)));
    let config = config(dir.path());
    let db = Database::open(&config.database_url).unwrap();
    let s = Arc::new(Supervisor::new(config, db, vec![fake.clone()]));
    s.interaction.set_timers(QUICK);
    s.spawn_live_item_persister();
    s.configure_cli("http://127.0.0.1:1".into());
    let ws = workspace(&s);
    let lead = root(&s, &ws).await;
    let mut r = Vec::new();
    for name in ["r1", "r2", "r3"] {
        let id = named(&s, &ws, &lead, name).await;
        fixture(&s, &id, "start").await;
        r.push(id);
    }
    Lab {
        _dir: dir,
        s,
        fake,
        lead,
        r,
    }
}

async fn fixture(s: &Arc<Supervisor>, thread: &str, event: &str) {
    s.fixture_event(FixtureEventInput {
        r#type: event.into(),
        thread_id: thread.into(),
        text: None,
    })
    .await
    .unwrap();
}

/// Asks the lead with the same request id each time, so a test can ask again.
fn ask(l: &Lab, from: &str, to: &str, text: &str, timeout: u64) -> JoinHandle<Value> {
    let (s, from, to, text) = (l.s.clone(), from.to_owned(), to.to_owned(), text.to_owned());
    tokio::spawn(async move {
        s.ask_thread(
            &to,
            &from,
            &format!("about {text}"),
            text.clone(),
            Some(format!("ask-{text}")),
            Duration::from_millis(timeout),
            true,
        )
        .await
        .unwrap()
    })
}

fn inbox(s: &Supervisor, thread: &str) -> Vec<Value> {
    s.inbox_list(thread, &json!({"all": true})).unwrap()["messages"]
        .as_array()
        .unwrap()
        .clone()
}

async fn question(s: &Supervisor, thread: &str, subject: &str) -> Value {
    let find = || {
        inbox(s, thread)
            .into_iter()
            .find(|mail| mail["subject"] == subject)
    };
    until(|| find().is_some()).await;
    find().unwrap()
}

fn reply(s: &Supervisor, from: Option<&str>, to: &str, question: &Value, text: &str) -> Value {
    let mut answer = mail("", "inbox", "result", text);
    answer.from_thread_id = from.map(str::to_owned);
    answer.in_reply_to = question["id"].as_str().map(str::to_owned);
    s.send_to_thread(to, answer).unwrap()
}

/// What the harness of `thread` was given inside its turns.
fn notices(s: &Supervisor, thread: &str) -> Vec<String> {
    let session = s.get_thread(thread).unwrap().provider_session_id.unwrap();
    model_prompts(&session)
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn an_unanswered_question_releases_its_asker_and_a_late_answer_reopens_nothing() {
    let l = lab().await;
    fixture(&l.s, &l.lead, "start").await;
    let expired = ask(&l, &l.r[0], &l.lead, "refunds?", 300).await.unwrap();
    assert_eq!(expired["answered"], false);
    assert_eq!(expired["timedOut"], true);
    assert_eq!(expired["questionShown"], false);
    assert!(expired["message"]
        .as_str()
        .unwrap()
        .contains("did not reply in time"));
    // No longer blocked, and its parent is not told that it is.
    let state =
        l.s.wait_threads(&l.r[..1], false, Duration::ZERO)
            .await
            .unwrap();
    assert_eq!(state["threads"][0]["state"], "running", "{state}");
    let asked = question(&l.s, &l.lead, "about refunds?").await;
    assert_eq!(asked["askOutcome"], "expired");
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    settle().await;
    assert!(notices(&l.s, &l.lead).is_empty());
    let later = (chrono::Utc::now() + chrono::Duration::minutes(30)).to_rfc3339();
    fixture(&l.s, &l.lead, "complete").await;
    until(|| settled_turns(&l.s, &l.lead) == 1).await;
    l.s.inbox_reminder_tick(&later).await.unwrap();
    settle().await;
    assert_eq!(
        turns(&l.s, &l.lead).len(),
        1,
        "an expired question starts no turn"
    );
    // Still listed for a reader, as what it is.
    assert!(l
        .s
        .pending_mail_notice(&l.lead)
        .unwrap()
        .contains("expired question"));

    let receipt = reply(&l.s, Some(&l.lead), &l.r[0], &asked, "include them");
    assert_eq!(receipt["lateReply"], true, "{receipt}");
    let late = inbox(&l.s, &l.r[0]).pop().unwrap();
    assert_eq!(late["lateReply"], true);
    assert!(late["remindAfter"].is_null());
    // The same request again: the stored deadline counts, and it brings the
    // late answer along.
    let again = ask(&l, &l.r[0], &l.lead, "refunds?", 60_000).await.unwrap();
    assert_eq!(again["timedOut"], true, "{again}");
    assert_eq!(again["lateReply"]["text"], "include them");
}

#[tokio::test]
async fn only_the_asked_thread_or_the_owner_answers_and_acknowledging_does_not() {
    let l = lab().await;
    fixture(&l.s, &l.lead, "start").await;
    let asking = ask(&l, &l.r[0], &l.lead, "scope?", 5_000);
    let asked = question(&l.s, &l.lead, "about scope?").await;
    let id = asked["id"].as_str().unwrap();
    let acked =
        l.s.inbox_ack(&l.lead, &json!({"messageIds": [id]}))
            .unwrap();
    assert_eq!(acked["stillAwaitingAnswer"], json!([id]));
    let other = reply(&l.s, Some(&l.r[1]), &l.r[0], &asked, "I think yes");
    assert!(other["note"].as_str().unwrap().contains("does not answer"));
    settle().await;
    assert!(!asking.is_finished());
    let state =
        l.s.wait_threads(&l.r[..1], false, Duration::ZERO)
            .await
            .unwrap();
    assert_eq!(state["threads"][0]["state"], "blocked", "{state}");
    // The owner decides in the lead's place.
    reply(&l.s, None, &l.r[0], &asked, "EU only");
    let answered = asking.await.unwrap();
    assert_eq!(answered["answered"], true, "{answered}");
    assert_eq!(answered["reply"]["text"], "EU only");
    // A lost connection: the same request returns the same answer.
    let again = ask(&l, &l.r[0], &l.lead, "scope?", 50).await.unwrap();
    assert_eq!(again["reply"]["text"], "EU only", "{again}");
}

#[tokio::test]
async fn two_threads_that_ask_each_other_do_not_both_wait() {
    let l = lab().await;
    fixture(&l.s, &l.lead, "start").await;
    let first = ask(&l, &l.lead, &l.r[0], "ready?", 5_000);
    let asked = question(&l.s, &l.r[0], "about ready?").await;
    let second = ask(&l, &l.r[0], &l.lead, "which branch?", 5_000)
        .await
        .unwrap();
    assert_eq!(second["answered"], false);
    assert_eq!(second["timedOut"], false);
    let step = &second["waitCycle"][0];
    assert_eq!(step["questionId"], asked["id"], "{second}");
    assert_eq!(step["text"], "ready?");
    assert_eq!(step["waitsForThreadId"], l.r[0].as_str());
    reply(&l.s, Some(&l.r[0]), &l.lead, &asked, "ready");
    assert_eq!(first.await.unwrap()["answered"], true);
    // Its own question was kept and can still be answered.
    let kept = question(&l.s, &l.lead, "about which branch?").await;
    reply(&l.s, Some(&l.lead), &l.r[0], &kept, "main");
    let again = ask(&l, &l.r[0], &l.lead, "which branch?", 1_000)
        .await
        .unwrap();
    assert_eq!(again["reply"]["text"], "main", "{again}");
}

#[tokio::test]
async fn a_busy_parent_gets_its_delegates_questions_in_one_notice() {
    let l = lab().await;
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    fixture(&l.s, &l.lead, "start").await;
    let long = format!("refunds?{}", " x".repeat(200));
    let first = ask(&l, &l.r[0], &l.lead, "region?", 5_000);
    let second = {
        let (s, r, lead, long) = (l.s.clone(), l.r[1].clone(), l.lead.clone(), long.clone());
        tokio::spawn(async move {
            s.ask_thread(
                &lead,
                &r,
                "Refunds",
                long,
                None,
                Duration::from_secs(5),
                true,
            )
            .await
            .unwrap()
        })
    };
    // Progress and a question that is no `thread ask` interrupt nothing.
    l.s.send_to_thread(&l.lead, mail(&l.r[2], "inbox", "status", "halfway"))
        .unwrap();
    l.s.send_to_thread(&l.lead, mail(&l.r[2], "inbox", "question", "URGENT!"))
        .unwrap();
    until(|| !notices(&l.s, &l.lead).is_empty()).await;
    settle().await;
    let sent = notices(&l.s, &l.lead);
    assert_eq!(sent.len(), 1, "{sent:#?}");
    let asked = question(&l.s, &l.lead, "about region?").await;
    let id = asked["id"].as_str().unwrap();
    assert!(sent[0].starts_with("[Pockymoe wake: your delegates are waiting for your answer]\n"));
    assert!(sent[0].contains(&format!(
        "pockymoe thread send r1 --in-reply-to {id} --text"
    )));
    assert!(sent[0].contains("- r2 (") && sent[0].contains("[shortened; read it"));
    assert!(!sent[0].contains("halfway") && !sent[0].contains("URGENT"));
    assert!(asked["promptedAt"].is_string() && asked["readAt"].is_null());
    // It is in the transcript of the same turn.
    let items: i64 = l
        .s
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(*) FROM thread_history_items WHERE thread_id=?1 AND item_id GLOB 'steer:*'
                   AND json_extract(item_json,'$.origin')='system'",
                [&l.lead],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(items, 1);
    // The next one keeps its distance, and comes alone.
    let third = ask(&l, &l.r[2], &l.lead, "format?", 5_000);
    until(|| notices(&l.s, &l.lead).len() == 2).await;
    assert!(!notices(&l.s, &l.lead)[1].contains("region?"));
    for (to, subject) in [(0, "about region?"), (1, "Refunds"), (2, "about format?")] {
        let asked = question(&l.s, &l.lead, subject).await;
        reply(&l.s, Some(&l.lead), &l.r[to], &asked, "decided");
    }
    for asking in [first, second, third] {
        assert_eq!(asking.await.unwrap()["answered"], true);
    }
    // Nothing repeats them once the turn is over.
    fixture(&l.s, &l.lead, "complete").await;
    settle().await;
    assert_eq!(turns(&l.s, &l.lead).len(), 1);
}

#[tokio::test]
async fn a_notice_waits_for_the_owners_decision_and_for_a_harness_that_takes_it() {
    let l = lab().await;
    l.fake
        .set_notices(Some(NoticeInsertion::Refused("turn is ending".into())));
    fixture(&l.s, &l.lead, "start").await;
    fixture(&l.s, &l.lead, "approval").await;
    let asking = ask(&l, &l.r[0], &l.lead, "region?", 8_000);
    settle().await;
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    settle().await;
    assert!(notices(&l.s, &l.lead).is_empty(), "an approval is open");
    l.fake
        .set_notices(Some(NoticeInsertion::Refused("turn is ending".into())));
    let request =
        l.s.get_thread_detail(&l.lead, None)
            .await
            .unwrap()
            .pending_requests[0]
            .id
            .clone();
    use pockymoe_runtime::actor::AgentRuntime;
    l.fake
        .respond_permission(&request, true, None)
        .await
        .unwrap();
    settle().await;
    assert!(notices(&l.s, &l.lead).is_empty());
    let asked = question(&l.s, &l.lead, "about region?").await;
    assert!(
        asked["promptedAt"].is_null(),
        "a refused notice showed nothing"
    );
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    until(|| notices(&l.s, &l.lead).len() == 1).await;
    reply(&l.s, Some(&l.lead), &l.r[0], &asked, "EU");
    assert_eq!(asking.await.unwrap()["answered"], true);
}

#[tokio::test]
async fn an_unconfirmed_notice_is_never_sent_again_but_named_later() {
    let l = lab().await;
    l.fake
        .set_notices(Some(NoticeInsertion::Uncertain("no answer".into())));
    fixture(&l.s, &l.lead, "start").await;
    let _asking = ask(&l, &l.r[0], &l.lead, "region?", 20_000);
    until(|| notices(&l.s, &l.lead).len() == 1).await;
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    settle().await;
    settle().await;
    assert_eq!(notices(&l.s, &l.lead).len(), 1);
    fixture(&l.s, &l.lead, "complete").await;
    settle().await;
    assert_eq!(turns(&l.s, &l.lead).len(), 1, "nor as a turn of its own");
    let next = l.s.pending_mail_notice(&l.lead).unwrap();
    assert!(next.contains("may not have reached you"), "{next}");
}

#[tokio::test]
async fn a_notice_cut_off_by_a_restart_counts_as_unconfirmed() {
    let l = lab().await;
    fixture(&l.s, &l.lead, "start").await;
    let _asking = ask(&l, &l.r[0], &l.lead, "region?", 20_000);
    let asked = question(&l.s, &l.lead, "about region?").await;
    l.s.db
        .with(|c| {
            assert_eq!(c.execute(
                "UPDATE kv SET value=json_set(value,'$.inserting','2026-01-01T00:00:00Z') WHERE key GLOB 'cli:ask:*'",
                [],
            )?, 1);
            Ok(())
        })
        .unwrap();
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    l.s.notify_interaction();
    settle().await;
    assert!(notices(&l.s, &l.lead).is_empty());
    let mail = question(&l.s, &l.lead, "about region?").await;
    assert_eq!(mail["id"], asked["id"]);
    assert_eq!(mail["noticeUncertain"], true);
}

#[tokio::test]
async fn a_waiting_parent_gets_the_question_and_results_from_the_wait_alone() {
    let l = lab().await;
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    fixture(&l.s, &l.lead, "start").await;
    // A wake on the same delegates stays quiet while it waits itself.
    l.s.register_wake(&l.lead, &l.r[..2]).unwrap();
    let wait = |timeout: u64| {
        let (s, lead, ids) = (l.s.clone(), l.lead.clone(), l.r[..2].to_vec());
        tokio::spawn(async move {
            s.wait_threads_for(Some(&lead), &ids, false, Duration::from_millis(timeout))
                .await
                .unwrap()
        })
    };
    let waiting = wait(10_000);
    tokio::time::sleep(Duration::from_millis(50)).await;
    let asking = ask(&l, &l.r[0], &l.lead, "region?", 10_000);
    let returned = waiting.await.unwrap();
    assert_eq!(returned["blocked"], true);
    let asked = &returned["questions"][0];
    assert_eq!(asked["text"], "region?", "{returned}");
    assert_eq!(asked["threadId"], l.r[0].as_str());
    assert!(asked["expiresAt"].is_string());
    assert!(asked["answerCommand"]
        .as_str()
        .unwrap()
        .starts_with("pockymoe thread send r1 --in-reply-to "));
    settle().await;
    assert!(
        notices(&l.s, &l.lead).is_empty(),
        "no notice or wake repeats it"
    );
    // Waiting again without answering names it, without the text.
    let again = wait(0).await.unwrap();
    assert_eq!(again["questions"][0]["shownBefore"], true, "{again}");
    assert!(again["questions"][0].get("text").is_none());

    reply(&l.s, Some(&l.lead), &l.r[0], asked, "EU");
    assert_eq!(asking.await.unwrap()["answered"], true);
    let waiting = wait(10_000);
    l.s.send_to_thread(&l.lead, mail(&l.r[0], "inbox", "result", "see report.md"))
        .unwrap();
    fixture(&l.s, &l.r[0], "complete").await;
    fixture(&l.s, &l.r[1], "complete").await;
    let done = waiting.await.unwrap();
    assert_eq!(done["allSettled"], true, "{done}");
    assert_eq!(done["results"][0]["text"], "see report.md");
    assert!(
        l.s.pending_wakes(&l.lead).unwrap().is_empty(),
        "it has nothing left to say"
    );
    fixture(&l.s, &l.lead, "complete").await;
    settle().await;
    assert_eq!(turns(&l.s, &l.lead).len(), 1);
    assert!(l.s.pending_mail_notice(&l.lead).is_none());
}

#[tokio::test]
async fn a_wake_that_would_fire_at_once_returns_its_report_instead() {
    let l = lab().await;
    fixture(&l.s, &l.lead, "start").await;
    let _asking = ask(&l, &l.r[0], &l.lead, "region?", 20_000);
    question(&l.s, &l.lead, "about region?").await;
    let now = l.s.wake_or_report(&l.lead, &l.r[..2]).await.unwrap();
    assert_eq!(now["registered"], false, "{now}");
    assert_eq!(now["questions"][0]["text"], "region?");
    // Told of it, the lead may wait for the rest.
    let later = l.s.wake_or_report(&l.lead, &l.r[..2]).await.unwrap();
    assert_eq!(later["registered"], true, "{later}");
    assert_eq!(
        later["unansweredQuestions"][0]["id"],
        now["questions"][0]["id"]
    );

    // Mail that came before the wake was registered.
    let filter = MailFilter {
        kinds: vec!["result".into()],
        ..Default::default()
    };
    l.s.send_to_thread(&l.lead, mail(&l.r[1], "inbox", "result", "fast"))
        .unwrap();
    let now = l.s.mail_wake_or_report(&l.lead, &filter, None).unwrap();
    assert_eq!(now["registered"], false);
    assert_eq!(now["messages"][0]["text"], "fast");
    let later = l.s.mail_wake_or_report(&l.lead, &filter, None).unwrap();
    assert_eq!(later["registered"], true, "{later}");
}

#[tokio::test]
async fn a_cancelled_wake_leaves_the_question_to_the_notice() {
    // The worker starts later, so the wake has no chance to fire first.
    let l = lab_without_worker().await;
    l.fake.set_notices(Some(NoticeInsertion::Inserted));
    fixture(&l.s, &l.lead, "start").await;
    l.s.register_wake(&l.lead, &l.r[..1]).unwrap();
    let asking = ask(&l, &l.r[0], &l.lead, "region?", 20_000);
    question(&l.s, &l.lead, "about region?").await;
    l.s.manage_wakes(&l.lead, &[], true).unwrap();
    settle().await;
    assert!(notices(&l.s, &l.lead).is_empty() && !asking.is_finished());
    l.s.start_interaction_worker();
    until(|| notices(&l.s, &l.lead).len() == 1).await;
}

#[tokio::test]
async fn a_turn_starts_with_new_mail_once_and_a_failed_start_gives_it_back() {
    let l = lab().await;
    l.s.send_to_thread(&l.lead, mail(&l.r[0], "inbox", "result", "all 12 pass"))
        .unwrap();
    let prompt = |text: &str| {
        l.s.send_to_thread(
            &l.lead,
            serde_json::from_value(json!({"text": text, "delivery": "queue"})).unwrap(),
        )
        .unwrap();
    };
    l.fake.fail_next_turn_before_admission("no harness");
    prompt("first");
    until(|| settled_turns(&l.s, &l.lead) == 1).await;
    assert!(l.s.pending_mail_notice(&l.lead).is_some(), "given back");
    // A harness command must come first; the mail waits for the next turn.
    prompt("/compact");
    until(|| settled_turns(&l.s, &l.lead) == 2).await;
    prompt("second");
    until(|| settled_turns(&l.s, &l.lead) == 3).await;
    prompt("third");
    until(|| settled_turns(&l.s, &l.lead) == 4).await;
    let sent = model_prompts(&l.lead);
    assert_eq!(sent[0], "/compact");
    assert!(
        sent[1].contains("all 12 pass") && sent[1].ends_with("\n\nsecond"),
        "{}",
        sent[1]
    );
    assert_eq!(sent[2], "third");
    // Listed is not read, and not handled.
    let mail = &inbox(&l.s, &l.lead)[0];
    assert!(mail["promptedAt"].is_string());
    assert!(mail["readAt"].is_null() && mail["acknowledgedAt"].is_null());
}
