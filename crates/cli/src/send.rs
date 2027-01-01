//! `thread send` and `thread ask`: a caller states what it wants (inform,
//! queue a task, correct the running turn, ask), and this maps it to the
//! Supervisor's delivery. The options from before that (`--text`,
//! `--delivery`, …) keep their exact meaning; the two are never mixed.
use crate::threads::{project_target, Client};
use anyhow::{bail, ensure, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use std::{io::Read, path::PathBuf};

/// The Supervisor's limit for one message.
const MAX_TEXT: usize = 256 * 1024;

#[derive(Args)]
#[command(
    override_usage = "pockymoe thread send [OPTIONS] <ID> <TEXT>",
    after_long_help = r#"Examples:
  pockymoe thread send alice "The dataset is uploaded, for your information"
  pockymoe thread send alice --task "After this analysis, check the sample bias"
  pockymoe thread send alice --now "Use the 2026 sample; the old data is wrong"
  pockymoe thread send alice --in-reply-to MESSAGE_ID "Leave out refunded orders"
  pockymoe thread send alice --task - < brief.md

Without --task or --now the message is passive mail: it starts and interrupts
nothing. Results, progress and answers belong there, however important.

Read `delivery` in the receipt:
  inbox     stored in its inbox.
  queued    accepted as later work, not started. `waitsForTurn` is the turn it
            waits for, `queuedAhead` the work before it. --now to an idle thread
            is queued too: there is no turn to correct.
  steered   the harness took it into the running turn. `steering.outcome` says how:
            injected; deferred (held until an open approval or question is
            answered); awakened (the main agent was idle behind its subagents);
            concurrentPrompt (may end the step in progress early); continued.
            `steering.acknowledged: false` means written, not confirmed.
  held      not resent and never run later. `steering.outcome`: notDelivered, or
            unknown (read the transcript before sending it again).
  outboxed  stored on this device only, until the other device is reachable.
None of them proves that the agent read or followed the message."#
)]
pub struct SendArgs {
    /// Thread ID or name (`parent`, `root`), DEVICE/THREAD_UUID, or project:DEVICE/THREAD.
    pub id: String,
    /// Required message. Use `-` for stdin or `--` before text starting with a dash.
    #[arg(value_name = "TEXT", required_unless_present_any = ["text", "text_file"])]
    pub message: Option<String>,
    /// Queue TEXT as separate work, after its whole current turn and earlier tasks.
    #[arg(long, conflicts_with_all = ["now", "after_turn", "delivery"])]
    pub task: bool,
    /// Steer a supported turn. Idle threads start work. Use --reason outside your delegates.
    ///
    /// If the targeted turn ends or refuses input, the message stays held.
    /// Check the receipt before retrying. A thread outside your delegates
    /// requires --reason explaining the urgency.
    #[arg(long, conflicts_with_all = ["after_turn", "delivery"])]
    pub now: bool,
    /// Answer this message. ID must be the thread that sent it.
    #[arg(long, value_name = "MESSAGE_ID")]
    pub in_reply_to: Option<String>,
    /// With --now: what goes wrong if the thread reads this later.
    #[arg(long, value_name = "WHY", conflicts_with = "interrupt_reason")]
    pub reason: Option<String>,

    /// Copy a file, or a directory as a zip, to a thread on another device. Up to 20.
    #[arg(long, value_name = "PATH", hide_short_help = true)]
    pub attach: Vec<PathBuf>,
    /// Makes a repeated command return the first receipt instead of sending twice.
    #[arg(long, value_name = "KEY", hide_short_help = true)]
    pub request_id: Option<String>,
    /// With --task or --now: mail you when the turn that takes it ends.
    #[arg(long, hide_short_help = true)]
    pub notify_on_complete: bool,
    /// Label passive mail: `status` (default), `result`, or a `question` you do not wait on.
    #[arg(long, value_parser = ["result", "question", "status", "task"], hide_short_help = true)]
    pub kind: Option<String>,
    /// One line for inbox listings; defaults to the first line of TEXT.
    #[arg(long, hide_short_help = true)]
    pub subject: Option<String>,
    /// Send a task to your delegate although its last 3 or more turns failed.
    /// Find out why first (`thread status`, `transcript`).
    #[arg(long, hide_short_help = true)]
    pub retry_failed: bool,
    /// Replace your older unread status mail on this topic with this full snapshot.
    #[arg(long, hide_short_help = true)]
    pub topic_key: Option<String>,
    /// Other device, for a thread UUID (same as DEVICE/THREAD_UUID).
    #[arg(long, hide_short_help = true)]
    pub device: Option<String>,

    // The syntax before TEXT was a positional argument; not advertised.
    #[arg(long, hide = true, conflicts_with = "text_file")]
    pub text: Option<String>,
    #[arg(long, hide = true)]
    pub text_file: Option<PathBuf>,
    #[arg(long, hide = true, conflicts_with = "delivery")]
    pub after_turn: bool,
    #[arg(long, hide = true, value_parser = ["inbox", "direct", "queue", "steer"])]
    pub delivery: Option<String>,
    #[arg(long, hide = true, value_parser = ["inbox"], requires = "notify_on_complete")]
    pub notify_delivery: Option<String>,
    #[arg(long, hide = true)]
    pub interrupt_reason: Option<String>,
}

#[derive(Args)]
#[command(
    override_usage = "pockymoe thread ask [OPTIONS] <ID> <QUESTION>",
    after_long_help = r#"Use it when you are blocked and guessing would waste work:
  pockymoe thread ask parent "Does the sample include refunded orders?"
  pockymoe thread ask parent - < question.md

The answer comes back in `reply`, marked read; `inbox ack` it once handled. The
recipient answers with `thread send YOU --in-reply-to QUESTION_ID TEXT`. An
available parent receives a notice in its turn where supported. Other harnesses
receive it through a wait or a later turn. Ordinary mail stays passive.

Check `answered` and `next`. When your parent times out, continue within your
existing authority. A late reply is additional information. It never grants
permission by default. Reuse --request-id to consult the same question."#
)]
pub struct AskArgs {
    /// Thread ID or name (`parent`, `root`), or DEVICE/THREAD_UUID.
    pub id: String,
    /// Required question. Use `-` for stdin.
    #[arg(value_name = "QUESTION", required_unless_present_any = ["text", "text_file"])]
    pub question: Option<String>,
    /// Seconds to wait for the answer (at most 1800).
    #[arg(long, default_value_t = 600)]
    pub timeout: u64,
    /// Makes a repeated command resume waiting for the same question.
    #[arg(long, value_name = "KEY", hide_short_help = true)]
    pub request_id: Option<String>,

    #[arg(long, hide = true)]
    pub subject: Option<String>,
    #[arg(long, hide = true, conflicts_with = "text_file")]
    pub text: Option<String>,
    #[arg(long, hide = true)]
    pub text_file: Option<PathBuf>,
}

/// Where a message's text comes from: the positional argument, or the older
/// options. Giving both is refused rather than guessed.
fn message_text(
    positional: Option<&str>,
    text: Option<&str>,
    file: Option<&PathBuf>,
    usage: &str,
    stdin: impl Read,
) -> Result<String> {
    let text = match (positional, text, file) {
        (Some(_), Some(_), _) => bail!("give the text once: as an argument, or with --text"),
        (Some(_), _, Some(_)) => {
            bail!("give the text once: as an argument (`-` reads stdin), or with --text-file")
        }
        (Some("-"), None, None) => read_stdin(stdin)?,
        (Some(text), None, None) => text.to_owned(),
        (None, Some(text), _) => text.to_owned(),
        (None, None, Some(path)) if path.as_os_str() == "-" => read_stdin(stdin)?,
        (None, None, Some(path)) => std::fs::read_to_string(path)
            .with_context(|| format!("cannot read {}", path.display()))?,
        (None, None, None) => bail!("the text is missing: {usage}"),
    };
    ensure!(!text.trim().is_empty(), "the text is empty");
    ensure!(text.len() <= MAX_TEXT, "the text is over 256 KiB");
    Ok(text)
}

fn read_stdin(stdin: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    stdin.take(MAX_TEXT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_TEXT, "the text is over 256 KiB");
    String::from_utf8(bytes).context("the text on stdin is not UTF-8")
}

/// A question's subject, for Supervisors that require one.
fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(72)
        .collect()
}

impl SendArgs {
    /// The older options that were used, which select the older rules.
    fn legacy(&self) -> Vec<&'static str> {
        [
            (self.text.is_some(), "--text"),
            (self.text_file.is_some(), "--text-file"),
            (self.after_turn, "--after-turn"),
            (self.delivery.is_some(), "--delivery"),
            (self.notify_delivery.is_some(), "--notify-delivery"),
            (self.interrupt_reason.is_some(), "--interrupt-reason"),
        ]
        .into_iter()
        .filter_map(|(used, name)| used.then_some(name))
        .collect()
    }

    /// The `send` request without its target, or why the arguments do not say
    /// one clear thing. Nothing has been sent when this fails.
    fn request(&self, stdin: impl Read) -> Result<Value> {
        let legacy = self.legacy();
        if !legacy.is_empty() {
            let new: Vec<_> = [
                (self.message.is_some(), "a TEXT argument"),
                (self.task, "--task"),
                (self.reason.is_some(), "--reason"),
            ]
            .into_iter()
            .filter_map(|(used, name)| used.then_some(name))
            .collect();
            ensure!(
                new.is_empty(),
                "{} belongs to the older syntax and does not combine with {}. Use `thread send ID TEXT` with --task (separate work, later) or --now (correct the running turn) and --reason. Nothing was sent.",
                legacy.join(", "),
                new.join(", ")
            );
            return self.legacy_request(stdin);
        }
        let usage = "`pockymoe thread send ID TEXT`, or `-` to read it from stdin";
        ensure!(self.message.is_some(), "the text is missing: {usage}");
        ensure!(
            self.in_reply_to.is_none() || !(self.task || self.now),
            "--in-reply-to answers a message as passive mail and does not combine with --task or --now; send the work separately"
        );
        ensure!(
            self.reason.is_none() || self.now,
            "--reason explains a --now correction; drop it, or add --now"
        );
        let timed = self.task || self.now;
        match self.kind.as_deref() {
            Some("task") => ensure!(
                timed,
                "say when the thread should do it: --task (separate work, after its current turn) or --now (correct the running turn)"
            ),
            Some(kind) => ensure!(
                !timed,
                "--kind {kind} labels passive mail and does not combine with --task or --now"
            ),
            None => {}
        }
        ensure!(
            timed || !(self.notify_on_complete || self.retry_failed),
            "--notify-on-complete and --retry-failed are for work: add --task or --now"
        );
        let text = message_text(self.message.as_deref(), None, None, usage, stdin)?;
        let delivery = match (self.task, self.now) {
            (true, _) => "queue",
            (_, true) => "direct",
            _ => "inbox",
        };
        let kind = if timed {
            "task"
        } else {
            self.kind.as_deref().unwrap_or("status")
        };
        let mut input = self.common(text, delivery, Some(kind));
        input["interruptReason"] = json!(self.reason);
        if self.in_reply_to.is_some() {
            input["replyToSender"] = json!(true);
        }
        // So a lost answer can be asked for again without sending twice.
        if timed && self.request_id.is_none() {
            input["clientRequestId"] = json!(uuid::Uuid::new_v4().to_string());
        }
        Ok(input)
    }

    fn legacy_request(&self, stdin: impl Read) -> Result<Value> {
        let task = self.kind.as_deref() == Some("task");
        ensure!(
            !(self.now || self.after_turn) || task,
            "--now and --after-turn are timings for a task: add --kind task, or drop the flag to send passive mail"
        );
        let text = message_text(
            None,
            self.text.as_deref(),
            self.text_file.as_ref(),
            "send requires --text or --text-file",
            stdin,
        )?;
        let timing = if self.now {
            Some("direct")
        } else if self.after_turn {
            Some("queue")
        } else {
            self.delivery.as_deref()
        };
        // A task is work to execute: unless told otherwise it is queued, not
        // mailed. A task left in an inbox never starts a turn.
        let default = if task { "queue" } else { "inbox" };
        let mut input = self.common(text, timing.unwrap_or(default), self.kind.as_deref());
        input["interruptReason"] = json!(self.interrupt_reason);
        // No timing named: the Supervisor refuses it if the receiver is busy.
        if timing.is_none() && task {
            input["timingUnspecified"] = json!(true);
        }
        Ok(input)
    }

    fn common(&self, text: String, delivery: &str, kind: Option<&str>) -> Value {
        let mut input = json!({"operation":"send","text":text,"delivery":delivery,"notifyDelivery":"inbox",
            "notifyOnComplete":self.notify_on_complete,"clientRequestId":self.request_id,"subject":self.subject,
            "kind":kind,"inReplyTo":self.in_reply_to,"topicKey":self.topic_key});
        if self.retry_failed {
            input["retryFailed"] = json!(true);
        }
        input
    }
}

impl Client {
    pub(crate) async fn send_message(&self, args: SendArgs) -> Result<Value> {
        let mut input = args.request(std::io::stdin())?;
        input["fromThreadId"] = json!(self.from);
        if let Some((device, thread)) = project_target(&args.id)? {
            ensure!(
                args.device.is_none(),
                "--device does not apply to a project:DEVICE/THREAD target"
            );
            ensure!(
                args.attach.is_empty(),
                "project messages carry no attachments"
            );
            ensure!(
                input["delivery"] == "inbox",
                "a thread on another person's device only takes passive mail: drop --task, --now or --delivery"
            );
            input["projectDeviceId"] = json!(device);
            input["threadId"] = json!(thread);
            return self.request(input).await;
        }
        self.target(&args.id, args.device.as_deref())
            .await?
            .apply(&mut input);
        if !args.attach.is_empty() {
            ensure!(
                args.attach.len() <= 20,
                "at most 20 attachments are allowed"
            );
            input["attachments"] = json!(args
                .attach
                .iter()
                .map(|path| std::fs::canonicalize(path)
                    .with_context(|| format!("cannot attach {}", path.display())))
                .collect::<Result<Vec<_>>>()?);
        }
        let key = input["clientRequestId"].as_str().map(str::to_owned);
        let mut receipt = self.request(input).await.map_err(|error| match key {
            // The request left, and no answer came back.
            Some(key) if error.is::<reqwest::Error>() => error.context(format!(
                "The Supervisor did not answer, so it is unknown whether this was sent. Repeat the command with --request-id {key} to get its receipt without sending it twice"
            )),
            _ => error,
        })?;
        if receipt["delivery"] == "outboxed" && receipt["note"].is_null() {
            receipt["note"] = json!("Stored on this device only. The other device has not received it; it is sent when that device is reachable, for up to 7 days.");
        }
        Ok(receipt)
    }

    pub(crate) async fn ask_question(&self, args: AskArgs) -> Result<Value> {
        let text = message_text(
            args.question.as_deref(),
            args.text.as_deref(),
            args.text_file.as_ref(),
            "`pockymoe thread ask ID QUESTION`, or `-` to read it from stdin",
            std::io::stdin(),
        )?;
        let subject = args.subject.unwrap_or_else(|| first_line(&text));
        self.ask(&args.id, &subject, text, args.timeout, args.request_id)
            .await
    }
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
