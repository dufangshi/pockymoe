use super::*;
use crate::threads::{tests::mock_client, ThreadCommand};
use clap::{CommandFactory, Parser};

const THREAD: &str = "11111111-1111-4111-8111-111111111111";

fn parse(args: &[&str]) -> Result<CreateArgs, clap::Error> {
    let cli = crate::Cli::try_parse_from(
        ["pockymoe", "thread", "create"]
            .into_iter()
            .chain(args.iter().copied()),
    )?;
    let crate::Commands::Thread {
        command: ThreadCommand::Create(create),
    } = cli.command
    else {
        panic!("expected create")
    };
    Ok(*create)
}

fn file(name: &str, text: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pockymoe-tasks-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn batch_reply(complete: bool, failed: Value) -> Value {
    json!({"requestId":"r","complete":complete,"reused":false,
        "members":[{"index":1,"name":"a","threadId":THREAD,"createStatus":"created","sendStatus":"accepted","messageId":"m","state":"queued","error":null,"next":null}],
        "failed":failed})
}

#[test]
fn task_count_tasks_file_and_the_earlier_options_exclude_each_other() {
    assert_eq!(parse(&["do it"]).unwrap().task.as_deref(), Some("do it"));
    assert_eq!(parse(&["-"]).unwrap().task.as_deref(), Some("-"));
    assert_eq!(
        parse(&["--name", "a", "--", "--fix the flag"])
            .unwrap()
            .task
            .as_deref(),
        Some("--fix the flag")
    );
    let earlier: [&[&str]; 11] = [
        &["--text", "x"],
        &["--text-file", "x"],
        &["--now"],
        &["--after-turn"],
        &["--delivery", "queue"],
        &["--subject", "x"],
        &["--kind", "task"],
        &["--in-reply-to", "x"],
        &["--interrupt-reason", "x"],
        &["--topic-key", "x"],
        &["--retry-failed"],
    ];
    let forms: [&[&str]; 3] = [&["do it"], &["--count", "2"], &["--tasks-file", "t.json"]];
    for form in forms {
        for option in earlier {
            let args = [form, option].concat();
            assert!(parse(&args).is_err(), "{args:?}");
        }
        for other in forms.iter().filter(|other| **other != form) {
            let args = [form, other].concat();
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
    // Scripts in the earlier form parse as before.
    for args in [
        &["--text", "x", "--kind", "task", "--now"][..],
        &["--text-file", "-", "--delivery", "inbox", "--subject", "s"],
        &["--provider", "codex", "--text", "x", "--after-turn"],
        &[
            "--text",
            "x",
            "--notify-on-complete",
            "--notify-delivery",
            "inbox",
        ],
        &["--text", "x", "--in-reply-to", "m", "--retry-failed"],
    ] {
        assert!(parse(args).is_ok(), "{args:?}");
    }
    for args in [
        &["--count", "0"][..],
        &["--count", "21"],
        &["--tasks-file", "t", "--name", "a"],
        &["--tasks-file", "t", "--detach"],
        &["--text", "x", "--text-file", "y"],
        &["--text", "x", "--now", "--after-turn"],
    ] {
        assert!(parse(args).is_err(), "{args:?}");
    }
}

#[test]
fn short_help_shows_the_seven_everyday_options_and_no_help_shows_the_earlier_ones() {
    let mut command = crate::Cli::command();
    command.build();
    let create = command
        .find_subcommand_mut("thread")
        .unwrap()
        .find_subcommand_mut("create")
        .unwrap();
    let (short, long) = (
        create.render_help().to_string(),
        create.render_long_help().to_string(),
    );
    for option in [
        "--template",
        "--name",
        "--agent",
        "--model",
        "--worktree",
        "--count",
        "--tasks-file",
    ] {
        assert!(short.contains(&format!("{option} ")) || short.contains(&format!("{option}\n")));
    }
    for option in [
        "--device",
        "--workspace",
        "--title",
        "--reasoning-effort",
        "--run-mode",
        "--worktree-branch",
        "--detach",
        "--role",
        "--request-id",
        "--notify-on-complete",
    ] {
        assert!(
            !short.contains(&format!("      {option}")),
            "{option} in short help"
        );
        assert!(
            long.contains(&format!("      {option}")),
            "{option} not in long help"
        );
    }
    for option in [
        "--text",
        "--now",
        "--after-turn",
        "--delivery",
        "--subject",
        "--kind",
        "--provider",
    ] {
        assert!(
            !long.contains(&format!("      {option}")),
            "{option} in long help"
        );
    }
}

#[tokio::test]
async fn one_task_is_a_create_and_a_queued_send_in_both_forms() {
    for args in [
        vec!["--name", "fix", "do the task"],
        vec!["--name", "fix", "--text", "do the task"],
    ] {
        let (client, task) = mock_client(vec![
            json!({"threadId":THREAD}),
            json!({"delivery":"queued"}),
        ])
        .await;
        let result = client.create(parse(&args).unwrap()).await.unwrap();
        assert_eq!(result["send"]["delivery"], "queued");
        let requests = task.await.unwrap();
        assert_eq!(requests[0]["operation"], "create");
        assert_eq!(requests[0]["title"], "fix");
        assert_eq!(requests[0]["provider"], "acp");
        assert_eq!(requests[0]["model"], "default");
        assert_eq!(requests[1]["operation"], "send");
        assert_eq!(requests[1]["text"], "do the task");
        assert_eq!(requests[1]["delivery"], "queue");
        assert_eq!(requests[1]["kind"], "task");
        assert_eq!(
            requests[1]["timingUnspecified"] == true,
            args.contains(&"--text")
        );
    }
}

#[tokio::test]
async fn a_remote_create_keeps_its_task_and_request_id_on_the_selected_device() {
    let (client, task) = mock_client(vec![
        json!({"threadId":THREAD}),
        json!({"delivery":"queued"}),
    ])
    .await;
    let args = parse(&[
        "--device",
        "Treer",
        "--workspace",
        "remote-ws",
        "--title",
        "Task",
        "--text",
        "do the task",
        "--notify-on-complete",
        "--request-id",
        "stable",
    ])
    .unwrap();
    client.create(args).await.unwrap();
    let requests = task.await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["workspaceId"], "remote-ws");
    assert_eq!(requests[1]["subject"], "Task");
    assert_eq!(requests[1]["notifyOnComplete"], true);
    // The earlier form's request ID covers the message, as it always did.
    assert!(requests[0].get("clientRequestId").is_none());
    assert_eq!(requests[1]["clientRequestId"], "stable");
    let caller = client.from.clone();
    assert!(requests
        .iter()
        .all(|r| r["deviceId"] == "Treer" && r["fromThreadId"] == json!(caller)));
}

#[tokio::test]
async fn detached_create_asks_for_an_independent_thread_and_queues_its_prompt() {
    let (client, task) = mock_client(vec![
        json!({"threadId":THREAD,"detached":true}),
        json!({"delivery":"queued"}),
    ])
    .await;
    let args = parse(&["--detach", "--title", "Release", "look after the release"]).unwrap();
    client.create(args).await.unwrap();
    let requests = task.await.unwrap();
    assert_eq!(requests[0]["operation"], "create");
    assert_eq!(requests[0]["detach"], true);
    assert!(requests[0].get("approvalMode").is_none());
    assert_eq!(requests[1]["threadId"], THREAD);
}

#[tokio::test]
async fn bad_input_is_refused_before_any_request() {
    let (client, _task) = mock_client(vec![]).await;
    let missing = std::env::temp_dir().join("pockymoe-no-such-file.json");
    let missing = missing.to_str().unwrap();
    for (args, reason) in [
        (vec!["   "], "empty"),
        (vec!["--text", " \n"], "empty"),
        (vec!["--text-file", missing], "No such file"),
        (vec!["--tasks-file", missing], "cannot read"),
        (vec!["--count", "2", "--name", "a"], "single thread"),
        (vec!["--count", "2", "--detach"], "single thread"),
        (vec!["--count", "2", "--notify-on-complete"], "notification"),
        (vec!["--device", "Mac", "--count", "2"], "--workspace"),
        (
            vec!["--text", "x", "--kind", "status", "--now"],
            "timings for a task",
        ),
    ] {
        let error = client.create(parse(&args).unwrap()).await.unwrap_err();
        assert!(format!("{error:#}").contains(reason), "{args:?}: {error:#}");
    }
    for (text, reason) in [
        ("{", "not JSON"),
        ("{\"task\":\"a\"}", "JSON array"),
        ("[]", "1 to 20 entries"),
    ] {
        let path = file("tasks.json", text);
        let args = parse(&["--tasks-file", path.to_str().unwrap()]).unwrap();
        let error = client.create(args).await.unwrap_err();
        assert!(error.to_string().contains(reason), "{text}: {error}");
    }
}

#[tokio::test]
async fn a_tasks_file_is_one_repeatable_request_polled_until_it_is_complete() {
    let (client, task) = mock_client(vec![
        batch_reply(false, json!([])),
        batch_reply(true, json!([{"index":1}])),
    ])
    .await;
    // Entries go out as written; the Supervisor reports a bad one on its own.
    let path = file("tasks.json", r#"[{"name":"a","task":"A"},{"task":""},7]"#);
    let args = parse(&[
        "--template",
        "研究者",
        "--tasks-file",
        path.to_str().unwrap(),
        "--worktree",
    ])
    .unwrap();
    let result = client.create(args).await.unwrap();
    assert_eq!(result["failed"][0]["index"], 1);
    let requests = task.await.unwrap();
    assert_eq!(requests[0], requests[1], "a poll is the same request");
    let sent = &requests[0];
    assert_eq!(sent["operation"], "createBatch");
    assert_eq!(
        sent["members"],
        json!([{"name":"a","task":"A"},{"task":""},7])
    );
    assert!(sent.get("count").is_none());
    assert_eq!(
        (&sent["template"], &sent["worktree"]),
        (&json!("研究者"), &json!(true))
    );
    let id = sent["clientRequestId"].as_str().unwrap();
    assert!(uuid::Uuid::parse_str(id).is_ok());
    assert!(!Pending::dir().unwrap().join(format!("{id}.json")).exists());
}

#[tokio::test]
async fn an_unknown_outcome_keeps_the_request_id_and_says_how_to_resume() {
    // The connection ends after the first answer, as in a Supervisor restart.
    let (client, _task) = mock_client(vec![batch_reply(false, json!([]))]).await;
    let error = client
        .create(parse(&["--count", "3"]).unwrap())
        .await
        .unwrap_err();
    let text = format!("{error:#}");
    let id = text
        .split("--request-id ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or_else(|| panic!("{text}"));
    let saved = Pending::dir().unwrap().join(format!("{id}.json"));
    let record: Value = serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    assert_eq!(record["threads"], 3);
    std::fs::remove_file(saved).unwrap();
}

#[tokio::test]
async fn one_thread_with_a_request_id_is_a_batch_of_one_shown_as_a_thread() {
    let (client, task) = mock_client(vec![batch_reply(true, json!([]))]).await;
    let args = parse(&["--name", "a", "--request-id", "stable", "A"]).unwrap();
    let result = client.create(args).await.unwrap();
    assert_eq!(result["threadId"], THREAD);
    assert_eq!(result["send"]["messageId"], "m");
    assert_eq!(result["requestId"], "r");
    assert!(result.get("members").is_none());
    let sent = &task.await.unwrap()[0];
    assert_eq!(sent["clientRequestId"], "stable");
    assert_eq!(sent["name"], "a");
    assert_eq!(sent["members"], json!([{"task":"A"}]));
}

#[test]
fn only_a_refusal_before_anything_was_created_is_final() {
    for (text, expected) in [
        ("HTTP 400 Bad Request: model not available", true),
        ("HTTP 409 Conflict: request ID x was used", true),
        ("HTTP 400 Bad Request: device d is offline", true),
        (
            "HTTP 400 Bad Request: device d did not respond in time",
            false,
        ),
        ("HTTP 400 Bad Request: relay tunnel is not connected", false),
        ("HTTP 500 Internal Server Error: null", false),
        ("error decoding response body", false),
    ] {
        assert_eq!(refused(&anyhow::anyhow!("{text}")), expected, "{text}");
    }
}
