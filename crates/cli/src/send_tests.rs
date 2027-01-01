use super::*;
use crate::threads::{
    tests::{mock_client, THREAD},
    ThreadCommand,
};
use clap::{CommandFactory, Parser};

fn parse(args: &[&str]) -> Result<ThreadCommand, clap::Error> {
    let cli = crate::Cli::try_parse_from(["pockymoe", "thread"].iter().chain(args).copied())?;
    let crate::Commands::Thread { command } = cli.command else {
        panic!("expected thread")
    };
    Ok(command)
}

fn send(args: &[&str]) -> SendArgs {
    match parse(&[&["send", "alice"], args].concat()) {
        Ok(ThreadCommand::Send(args)) => args,
        Ok(_) => panic!("expected send"),
        Err(error) => panic!("{args:?}: {error}"),
    }
}

fn request(args: &[&str]) -> Result<Value> {
    send(args).request(&b""[..])
}

fn refusal(args: &[&str]) -> String {
    match parse(&[&["send", "alice"], args].concat()) {
        Ok(ThreadCommand::Send(send)) => send.request(&b""[..]).unwrap_err().to_string(),
        Ok(_) => panic!("expected send"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn each_intent_names_its_delivery() {
    let inform = request(&["the sample is updated"]).unwrap();
    assert_eq!(inform["text"], "the sample is updated");
    assert_eq!(
        (&inform["delivery"], &inform["kind"]),
        (&json!("inbox"), &json!("status"))
    );
    assert!(inform["clientRequestId"].is_null());
    let task = request(&["--task", "check the bias"]).unwrap();
    assert_eq!(
        (&task["delivery"], &task["kind"]),
        (&json!("queue"), &json!("task"))
    );
    // Said to be later work, so a busy receiver does not refuse it.
    assert!(task.get("timingUnspecified").is_none());
    assert!(task["clientRequestId"].is_string());
    let now = request(&["--now", "use 2026", "--reason", "the 2025 data is wrong"]).unwrap();
    assert_eq!(
        (&now["delivery"], &now["kind"]),
        (&json!("direct"), &json!("task"))
    );
    assert_eq!(now["interruptReason"], "the 2025 data is wrong");
    let reply = request(&["--in-reply-to", "Q1", "leave them out"]).unwrap();
    assert_eq!(
        (&reply["delivery"], &reply["kind"]),
        (&json!("inbox"), &json!("status"))
    );
    assert_eq!(reply["inReplyTo"], "Q1");
    assert_eq!(reply["replyToSender"], true);
    let result = request(&["--kind", "result", "done"]).unwrap();
    assert_eq!(result["kind"], "result");
    assert_eq!(
        request(&["--task", "x", "--request-id", "mine"]).unwrap()["clientRequestId"],
        "mine"
    );
}

#[test]
fn contradictory_intents_are_refused_before_anything_is_sent() {
    for (args, reason) in [
        (&["--task", "--now", "x"][..], "cannot be used with"),
        (&["--task", "--in-reply-to", "Q", "x"], "--in-reply-to"),
        (&["--now", "--in-reply-to", "Q", "x"], "--in-reply-to"),
        (&["--reason", "because", "x"], "--reason"),
        (&["--task", "--reason", "because", "x"], "--reason"),
        (&["--kind", "task", "x"], "say when"),
        (&["--now", "--kind", "question", "x"], "passive mail"),
        (&["--notify-on-complete", "x"], "add --task or --now"),
        (&["--retry-failed", "x"], "add --task or --now"),
        (&["   \n"], "empty"),
        (&[], "TEXT"),
        (&["--task"], "TEXT"),
        (&["two", "words"], "unexpected argument"),
        (&["--bullet"], "unexpected argument"),
    ] {
        let error = refusal(args);
        assert!(error.contains(reason), "{args:?}: {error}");
    }
    assert!(request(&["--task", "--kind", "task", "x"]).is_ok());
    assert_eq!(request(&["--", "--bullet"]).unwrap()["text"], "--bullet");
}

#[test]
fn new_syntax_never_mixes_with_the_older_options() {
    for args in [
        &["hello", "--text", "other"][..],
        &["hello", "--text-file", "x"],
        &["hello", "--after-turn"],
        &["hello", "--delivery", "queue"],
        &["hello", "--now", "--interrupt-reason", "because"],
        &[
            "hello",
            "--task",
            "--notify-on-complete",
            "--notify-delivery",
            "inbox",
        ],
        &["--task", "--text", "x"],
        &[
            "--now", "--reason", "because", "--kind", "task", "--text", "x",
        ],
    ] {
        let error = refusal(args);
        assert!(error.contains("older syntax"), "{args:?}: {error}");
        assert!(error.contains("Nothing was sent"), "{error}");
    }
}

#[test]
fn the_older_options_keep_their_meaning() {
    let legacy = |args: &[&str]| request(&[args, &["--text", "x"]].concat());
    // A task without a timing is refused by a busy receiver, as before.
    let untimed = legacy(&["--kind", "task"]).unwrap();
    assert_eq!(untimed["delivery"], "queue");
    assert_eq!(untimed["timingUnspecified"], true);
    for (args, delivery) in [
        (&["--kind", "task", "--now"][..], "direct"),
        (&["--kind", "task", "--after-turn"], "queue"),
        (&["--kind", "task", "--delivery", "steer"], "steer"),
        (&["--kind", "question", "--delivery", "direct"], "direct"),
        (&["--kind", "task", "--delivery", "inbox"], "inbox"),
        (&[], "inbox"),
    ] {
        let sent = legacy(args).unwrap();
        assert_eq!(sent["delivery"], delivery, "{args:?}");
        assert!(sent.get("timingUnspecified").is_none());
        assert!(sent["clientRequestId"].is_null());
    }
    assert!(legacy(&[]).unwrap()["kind"].is_null());
    assert!(legacy(&["--now"])
        .unwrap_err()
        .to_string()
        .contains("add --kind task"));
    // An older reply is not held to the original sender.
    let reply = legacy(&["--kind", "question", "--in-reply-to", "Q"]).unwrap();
    assert!(reply.get("replyToSender").is_none());
    let urgent = legacy(&["--kind", "task", "--now", "--interrupt-reason", "stale"]).unwrap();
    assert_eq!(urgent["interruptReason"], "stale");
}

#[test]
fn long_text_comes_from_stdin_or_a_file() {
    let brief = "第一行\n--not an option\n";
    let sent = send(&["--task", "-"]).request(brief.as_bytes()).unwrap();
    assert_eq!(sent["text"], brief);
    let sent = send(&["--text-file", "-"])
        .request(brief.as_bytes())
        .unwrap();
    assert_eq!(sent["text"], brief);
    let refused = |bytes: &[u8]| send(&["-"]).request(bytes).unwrap_err().to_string();
    assert!(refused(b" \n").contains("empty"));
    assert!(refused(&[0xff, 0xfe]).contains("UTF-8"));
    // Cut in the middle of a character, it is still too long and not invalid.
    assert!(refused("汉".repeat(100_000).as_bytes()).contains("256 KiB"));
    assert!(send(&["-"]).request("汉".repeat(80_000).as_bytes()).is_ok());
    let path = std::env::temp_dir().join(format!("pockymoe-send-{}.md", uuid::Uuid::new_v4()));
    std::fs::write(&path, brief).unwrap();
    let read = request(&["--text-file", path.to_str().unwrap()]);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(read.unwrap()["text"], brief);
    let missing = request(&["--text-file", "/nonexistent/brief"]).unwrap_err();
    assert!(missing.to_string().contains("/nonexistent/brief"));
}

#[test]
fn short_help_shows_the_common_options_and_long_help_hides_only_the_older_ones() {
    let mut cli = crate::Cli::command();
    cli.build();
    let thread = cli.find_subcommand_mut("thread").unwrap();
    let send = thread.find_subcommand_mut("send").unwrap();
    let (short, long) = (
        send.render_help().to_string(),
        send.render_long_help().to_string(),
    );
    for option in ["--task", "--now", "--in-reply-to", "--reason"] {
        assert!(short.contains(option) && long.contains(option), "{option}");
    }
    for option in [
        "--attach",
        "--request-id",
        "--notify-on-complete",
        "--kind",
        "--subject",
        "--retry-failed",
        "--topic-key",
        "--device",
    ] {
        assert!(!short.contains(option) && long.contains(option), "{option}");
    }
    for option in [
        "--after-turn",
        "--delivery",
        "--interrupt-reason",
        "--text",
        "--notify-delivery",
    ] {
        assert!(!long.contains(option), "{option}");
    }
    let ask = thread.find_subcommand_mut("ask").unwrap();
    assert!(ask.render_help().to_string().contains("--timeout"));
    assert!(!ask.render_long_help().to_string().contains("--subject"));
}

#[tokio::test]
async fn a_send_goes_to_the_named_thread_from_the_caller() {
    let (client, task) = mock_client(vec![
        json!({"threadId":THREAD}),
        json!({"delivery":"outboxed","outboxId":"o"}),
    ])
    .await;
    let receipt = client
        .thread(parse(&["send", "alice", "--task", "check the bias"]).unwrap())
        .await
        .unwrap();
    assert!(receipt["note"]
        .as_str()
        .unwrap()
        .contains("has not received"));
    let requests = task.await.unwrap();
    assert_eq!(requests[0]["operation"], "resolve");
    assert_eq!(requests[1]["threadId"], THREAD);
    assert_eq!(requests[1]["fromThreadId"], THREAD);
    assert_eq!(requests[1]["delivery"], "queue");
}

#[tokio::test]
async fn an_unanswered_send_says_how_to_repeat_it_once() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = Client::for_test(format!("http://{}", listener.local_addr().unwrap()), THREAD);
    let dropped = tokio::spawn(async move { drop(listener.accept().await.unwrap()) });
    let error = client
        .thread(parse(&["send", THREAD, "--now", "stop", "--request-id", "k1"]).unwrap())
        .await
        .unwrap_err();
    dropped.await.unwrap();
    assert!(error.to_string().contains("--request-id k1"), "{error}");
}

#[tokio::test]
async fn a_project_target_takes_one_passive_message() {
    let target = format!("project:Desk/{THREAD}");
    let (client, task) = mock_client(vec![json!({"delivery":"inbox"})]).await;
    client
        .thread(
            parse(&[
                "send",
                &target,
                "--kind",
                "question",
                "Is the schema final?",
            ])
            .unwrap(),
        )
        .await
        .unwrap();
    let requests = task.await.unwrap();
    assert_eq!(requests.len(), 1, "no info or resolve round trip");
    let sent = &requests[0];
    assert_eq!(sent["projectDeviceId"], "Desk");
    assert_eq!(sent["threadId"], THREAD);
    assert_eq!(sent["delivery"], "inbox");
    assert_eq!(sent["fromThreadId"], THREAD);
    assert_eq!(sent["kind"], "question");
    assert!(sent.get("deviceId").is_none());
    for (args, reason) in [
        (
            &["send", &target, "x", "--attach", "/tmp/x"][..],
            "no attachments",
        ),
        (&["send", &target, "x", "--device", "Desk"], "--device"),
        (&["send", &target, "--now", "x"], "passive mail"),
        (
            &["send", &target, "--kind", "task", "--text", "x"],
            "passive mail",
        ),
    ] {
        let (client, _task) = mock_client(vec![]).await;
        let error = client.thread(parse(args).unwrap()).await.unwrap_err();
        assert!(error.to_string().contains(reason), "{args:?}: {error}");
    }
}

#[tokio::test]
async fn ask_takes_a_plain_question_and_names_it_by_its_first_line() {
    for (args, subject, text) in [
        (
            &["ask", THREAD, "\n  Keep the old data?\nIt is 2 GB."][..],
            "Keep the old data?",
            "\n  Keep the old data?\nIt is 2 GB.",
        ),
        (
            &[
                "ask",
                THREAD,
                "--subject",
                "Which key?",
                "--text",
                "Two keys.",
            ],
            "Which key?",
            "Two keys.",
        ),
        (
            &["ask", THREAD, "--text", "Two keys."],
            "Two keys.",
            "Two keys.",
        ),
    ] {
        let (client, task) = mock_client(vec![json!({"answered":true})]).await;
        client.thread(parse(args).unwrap()).await.unwrap();
        let sent = &task.await.unwrap()[0];
        assert_eq!(sent["operation"], "ask");
        assert_eq!(sent["subject"], subject);
        assert_eq!(sent["text"], text);
        assert_eq!(sent["timeoutSeconds"], 600);
    }
    assert_eq!(first_line(&"汉".repeat(100)).chars().count(), 72);
    for args in [
        &["ask", THREAD, " "][..],
        &["ask", THREAD, "q", "--text", "q"],
        &["ask", THREAD, "q", "--text-file", "f"],
    ] {
        let (client, _task) = mock_client(vec![]).await;
        assert!(
            client.thread(parse(args).unwrap()).await.is_err(),
            "{args:?}"
        );
    }
    assert!(parse(&["ask", THREAD]).is_err());
}
