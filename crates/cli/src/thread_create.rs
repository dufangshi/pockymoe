//! `thread create [TASK]`: one thread, several idle ones (`--count`) or one per
//! task (`--tasks-file`). Batches, and a single thread with a request ID, go to
//! the Supervisor's `createBatch`, which can be repeated safely
//! (docs/thread-interaction.md, "Creating several threads at once"). Everything
//! else is a create followed by a send, as every Supervisor version takes it.
use crate::threads::{read_text, Client};
use anyhow::{bail, ensure, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_BATCH: u32 = 20;
/// A batch of 20 tasks at the 256 KiB a task may have, with room for escapes.
const MAX_TASKS_FILE: u64 = 6 * 1024 * 1024;
const BATCH_WAIT: Duration = Duration::from_secs(1800);

/// The options of the earlier `--text` form, which also set how its first
/// message was sent. They do not mix with TASK, `--count` or `--tasks-file`.
const OLD_MESSAGE_OPTIONS: [&str; 11] = [
    "text",
    "text_file",
    "now",
    "after_turn",
    "delivery",
    "subject",
    "kind",
    "in_reply_to",
    "interrupt_reason",
    "topic_key",
    "retry_failed",
];

#[derive(Args, Default)]
#[command(after_long_help = r#"Examples:
  pockymoe thread create --template NAME --name tests "Fix the flaky auth test"
  pockymoe thread create --name docs --worktree - < brief.md
  pockymoe thread create --template NAME --count 5          # five idle threads
  pockymoe thread create --template NAME --tasks-file tasks.json

tasks.json has one entry per thread; you write the tasks, names are optional:
  [{"name":"r1","task":"Check the receipts."},{"name":"r2","task":"Check approvals."}]

Rules:
  - TASK starts the thread working. Without one it stays idle until you send it a task.
  - TASK, --count and --tasks-file exclude each other. Up to 20 threads per call, all with
    the same device, workspace, template and options.
  - Look up templates with `thread template list`. A template sets harness, model, effort
    and mode, so those options cannot be added. Without one the model is the harness's
    `default`, not yours. `thread capabilities --agent ID` lists models and modes.
  - Limits: depth 3 and 20 open threads per root. Do not retry a refusal; close delegates
    you have collected.
  - --worktree branches from COMMITTED HEAD; commit what the delegate builds on first.
  - --detach starts an independent thread: no parent, outside your tree and limits, and
    you cannot stop or close it. 10 per lineage per hour; no --name.
  - CLI-created threads use full access.

Results of --count and --tasks-file:
  - Each member has createStatus, sendStatus, state, threadId, messageId, error and next.
    One member's failure does not stop the others; the command then exits 1 and `failed`
    lists which and why. `accepted` means queued, not finished.
  - To resume after a timeout or interruption, or to retry only the failed members, repeat
    the same command with --request-id ID (the requestId in the result, printed on stderr
    before anything is sent). Members that succeeded are never created or sent twice.
    Changed input under the same ID is refused. Receipts are retained for 30 days.
    Use thread wait NAME… to collect results before closing your delegates."#)]
pub struct CreateArgs {
    /// What the new thread should do; `-` reads it from stdin. Omit it for an
    /// idle thread. Put `--` before text that starts with a dash.
    #[arg(value_name = "TASK", conflicts_with_all = OLD_MESSAGE_OPTIONS)]
    pub task: Option<String>,
    /// Named template on the target device (not the thread's name); replaces
    /// the harness, model, effort, mode and role options.
    #[arg(long, conflicts_with_all = ["agent", "model", "provider", "reasoning_effort", "run_mode", "role"])]
    pub template: Option<String>,
    /// Address for this delegate, unique among open threads in your lineage
    /// (`reviewer`). Every command that takes a thread id accepts it.
    #[arg(long)]
    pub name: Option<String>,
    /// Harness: `codex` (default) and `claude` run natively; `acp:codex` and
    /// `acp:claude` use their ACP adapters; other ACP agents by id (`opencode`, `gemini`, …).
    #[arg(long)]
    pub agent: Option<String>,
    /// Model ID from `thread capabilities`; the harness's default otherwise.
    #[arg(long)]
    pub model: Option<String>,
    /// Work in an isolated git worktree (sibling `REPO.worktrees/NAME`, branch
    /// `agent/NAME`) checked out from HEAD. Merge its branch when done.
    #[arg(long)]
    pub worktree: bool,
    /// Create this many idle threads with the same settings.
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=MAX_BATCH as i64),
        conflicts_with_all = ["task", "tasks_file"], conflicts_with_all = OLD_MESSAGE_OPTIONS)]
    pub count: Option<u32>,
    /// JSON array of {"name", "task"}: one thread per entry, each started on
    /// its own task; `-` reads stdin.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["task", "name", "title", "worktree_branch", "detach"],
        conflicts_with_all = OLD_MESSAGE_OPTIONS)]
    pub tasks_file: Option<PathBuf>,

    /// Other device; requires --workspace.
    #[arg(long, hide_short_help = true)]
    pub device: Option<String>,
    /// Workspace ID; defaults to yours.
    #[arg(long, hide_short_help = true)]
    pub workspace: Option<String>,
    /// Title shown in the Web; defaults to the name, else the task.
    #[arg(long, hide_short_help = true)]
    pub title: Option<String>,
    /// An effort the model offers.
    #[arg(long, hide_short_help = true)]
    pub reasoning_effort: Option<String>,
    /// DSH run mode ID from `thread capabilities --agent deepseek --view modes`.
    #[arg(long, hide_short_help = true)]
    pub run_mode: Option<String>,
    /// Branch for --worktree; an existing branch is checked out as is.
    #[arg(long, value_name = "BRANCH", hide_short_help = true)]
    pub worktree_branch: Option<String>,
    /// Start an independent thread instead of a delegate: it has no parent,
    /// is not in your tree or limits, and you have no control over it. It
    /// records you as its creator.
    #[arg(long, conflicts_with_all = ["name", "device"], hide_short_help = true)]
    pub detach: bool,
    /// Start from `.pockymoe/agents/ROLE.md` (workspace, then home): its
    /// model/effort/agent become defaults and its body prefixes the first prompt.
    #[arg(long, hide_short_help = true)]
    pub role: Option<String>,
    /// Makes the call repeatable: the same ID and input never create or send
    /// twice, and continue what was interrupted or failed.
    #[arg(long, value_name = "ID", hide_short_help = true)]
    pub request_id: Option<String>,
    /// Mail each task's result to your inbox when its turn ends.
    #[arg(long, hide_short_help = true)]
    pub notify_on_complete: bool,

    // Accepted for scripts written before TASK; see OLD_MESSAGE_OPTIONS.
    #[arg(long, hide = true)]
    pub provider: Option<String>,
    #[arg(long, hide = true, conflicts_with = "text_file")]
    pub text: Option<String>,
    #[arg(long, hide = true)]
    pub text_file: Option<PathBuf>,
    #[arg(long, hide = true, conflicts_with_all = ["after_turn", "delivery"])]
    pub now: bool,
    #[arg(long, hide = true, conflicts_with = "delivery")]
    pub after_turn: bool,
    #[arg(long, hide = true, value_parser = ["inbox", "direct", "queue", "steer"])]
    pub delivery: Option<String>,
    #[arg(long, hide = true, value_parser = ["inbox"], requires = "notify_on_complete")]
    pub notify_delivery: Option<String>,
    #[arg(long, hide = true)]
    pub subject: Option<String>,
    #[arg(long, hide = true, value_parser = ["result", "question", "status", "task"])]
    pub kind: Option<String>,
    #[arg(long, hide = true)]
    pub in_reply_to: Option<String>,
    #[arg(long, hide = true)]
    pub interrupt_reason: Option<String>,
    #[arg(long, hide = true)]
    pub topic_key: Option<String>,
    #[arg(long, hide = true)]
    pub retry_failed: bool,
}

impl CreateArgs {
    /// Settings a create and a batch share.
    fn settings(&self, from: Option<&str>) -> Value {
        let mut input = json!({
            "provider": self.provider.as_deref().unwrap_or("acp"), "agentId": self.agent,
            "model": self.model.as_deref().unwrap_or("default"),
            "reasoningEffort": self.reasoning_effort, "runMode": self.run_mode,
            "template": self.template, "role": self.role, "worktree": self.worktree,
            "worktreeBranch": self.worktree_branch, "fromThreadId": from,
        });
        for (field, value) in [("deviceId", &self.device), ("workspaceId", &self.workspace)] {
            if let Some(value) = value {
                input[field] = json!(value);
            }
        }
        if self.detach {
            input["detach"] = json!(true);
        }
        input
    }

    /// TASK or the earlier `--text`, read before anything is created.
    fn message(&self) -> Result<Option<String>> {
        let text = match self.task.as_deref() {
            Some("-") => read_text(None, Some("-".into()), 262145)?,
            Some(task) => Some(task.to_owned()),
            None => read_text(self.text.clone(), self.text_file.clone(), 262145)?,
        };
        ensure!(
            text.as_ref().is_none_or(|text| !text.trim().is_empty()),
            "the task is empty; nothing was created. Omit it for an idle thread"
        );
        ensure!(
            text.as_ref().is_none_or(|text| text.len() <= 256 * 1024),
            "the task is larger than 256 KiB; nothing was created"
        );
        Ok(text)
    }

    fn earlier_form(&self) -> bool {
        self.text.is_some() || self.text_file.is_some()
    }
}

/// The entries of a tasks file. Each one is checked by the Supervisor, which
/// reports a bad entry beside the good ones; only the file itself fails here.
fn read_tasks(path: &Path) -> Result<Vec<Value>> {
    let size = std::fs::metadata(path).map_or(0, |file| file.len());
    let too_large = || format!("{} is larger than 6 MiB", path.display());
    ensure!(size <= MAX_TASKS_FILE, too_large());
    let text = read_text(None, Some(path.to_owned()), MAX_TASKS_FILE + 1)
        .with_context(|| format!("cannot read {}; nothing was created", path.display()))?
        .unwrap_or_default();
    ensure!(text.len() as u64 <= MAX_TASKS_FILE, too_large());
    let tasks: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not JSON; nothing was created", path.display()))?;
    let Value::Array(tasks) = tasks else {
        bail!(
            "{} must be a JSON array of {{\"name\", \"task\"}} entries; nothing was created",
            path.display()
        );
    };
    ensure!(
        (1..=MAX_BATCH as usize).contains(&tasks.len()),
        "a tasks file has 1 to {MAX_BATCH} entries, not {}; nothing was created",
        tasks.len()
    );
    Ok(tasks)
}

/// A generated request ID, on disk from before the first request until its
/// outcome is known, so a killed command can still be resumed.
struct Pending(Option<PathBuf>);

impl Pending {
    fn dir() -> Option<PathBuf> {
        if cfg!(test) {
            return Some(
                std::env::temp_dir().join(format!("pockymoe-cli-test-{}", std::process::id())),
            );
        }
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|home| PathBuf::from(home).join(".remote-codex/pending-batches"))
    }

    fn save(id: &str, args: &CreateArgs, size: usize) -> Self {
        let path = Self::dir().and_then(|dir| {
            std::fs::create_dir_all(&dir).ok()?;
            forget_old(&dir);
            let path = dir.join(format!("{id}.json"));
            // Enough to recognize the command; never its tasks.
            let record = json!({
                "requestId": id, "createdAt": pockymoe_protocol::now_rfc3339(), "threads": size,
                "template": args.template, "tasksFile": args.tasks_file,
                "deviceId": args.device, "workspaceId": args.workspace,
            });
            std::fs::write(&path, record.to_string()).ok()?;
            Some(path)
        });
        eprintln!(
            "Request ID: {id}. To resume this exact command: --request-id {id}{}",
            path.as_ref()
                .map(|path| format!(" (saved in {} until it finishes)", path.display()))
                .unwrap_or_default()
        );
        Self(path)
    }

    fn done(&self) {
        if let Some(path) = &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The Supervisor forgets a batch after 30 days, so its ID is useless then.
fn forget_old(dir: &Path) {
    let old = Duration::from_secs(30 * 24 * 3600);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let expired = entry
            .metadata()
            .and_then(|file| file.modified())
            .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > old));
        if expired
            && entry.path().extension().is_some_and(|ext| ext == "json")
            && entry
                .path()
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Client {
    pub(crate) async fn create(&self, args: CreateArgs) -> Result<Value> {
        ensure!(
            args.device.is_none() || args.workspace.is_some(),
            "cross-device create requires --workspace"
        );
        let several = args.count.is_some_and(|count| count > 1);
        ensure!(
            !several
                || (args.name.is_none()
                    && args.title.is_none()
                    && args.worktree_branch.is_none()
                    && !args.detach),
            "--name, --title, --worktree-branch and --detach are for a single thread"
        );
        let tasks = args.tasks_file.as_deref().map(read_tasks).transpose()?;
        let message = args.message()?;
        if args.notify_on_complete {
            ensure!(
                message.is_some() || tasks.is_some(),
                "notification requires an initial prompt"
            );
            ensure!(
                self.from.is_some(),
                "notification requires --from ID or managed thread context"
            );
        }
        if args.count.is_some() || tasks.is_some() {
            return self.create_batch(&args, tasks, None).await;
        }
        // The earlier form's request ID covered its message only, and a script
        // that uses one may talk to a Supervisor without batches.
        if args.request_id.is_some() && !args.earlier_form() {
            let receipt = self.create_batch(&args, None, message).await?;
            return Ok(single(receipt));
        }
        self.create_then_send(&args, message).await
    }

    async fn create_then_send(&self, args: &CreateArgs, message: Option<String>) -> Result<Value> {
        let kind = args.kind.as_deref().unwrap_or("task");
        ensure!(
            !(args.now || args.after_turn) || kind == "task",
            "--now and --after-turn are timings for a task: add --kind task, or drop the flag"
        );
        let mut input = args.settings(self.from.as_deref());
        let configured = args.run_mode.is_some() || args.template.is_some() || args.role.is_some();
        input["operation"] = json!(if configured {
            "createConfigured"
        } else {
            "create"
        });
        input["title"] = json!(args.title.as_ref().or(args.name.as_ref()));
        input["name"] = json!(args.name);
        let mut result = self.request(input).await?;
        let Some(text) = message else {
            return Ok(result);
        };
        let id = result["threadId"]
            .as_str()
            .context("create returned no thread ID")?
            .to_owned();
        let timed = if args.now {
            Some("direct")
        } else if args.after_turn {
            Some("queue")
        } else {
            args.delivery.as_deref()
        };
        let mut send = json!({
            "operation": "send", "threadId": id, "text": text,
            "delivery": timed.unwrap_or("queue"), "notifyDelivery": "inbox",
            "fromThreadId": self.from, "notifyOnComplete": args.notify_on_complete,
            "clientRequestId": args.request_id,
            "subject": args.subject.as_ref().or(args.title.as_ref()), "kind": kind,
            "inReplyTo": args.in_reply_to, "interruptReason": args.interrupt_reason,
            "topicKey": args.topic_key,
        });
        if args.retry_failed {
            send["retryFailed"] = json!(true);
        }
        if args.earlier_form() && timed.is_none() && kind == "task" {
            send["timingUnspecified"] = json!(true);
        }
        if let Some(device) = &args.device {
            send["deviceId"] = json!(device);
        }
        result["send"] = self.request(send).await.with_context(|| {
            let target = args
                .device
                .as_ref()
                .map_or_else(|| id.clone(), |device| format!("{device}/{id}"));
            format!("Thread {target} was created, but initial send failed; reuse this thread")
        })?;
        Ok(result)
    }

    async fn create_batch(
        &self,
        args: &CreateArgs,
        tasks: Option<Vec<Value>>,
        message: Option<String>,
    ) -> Result<Value> {
        let mut input = args.settings(self.from.as_deref());
        input["operation"] = json!("createBatch");
        input["notifyOnComplete"] = json!(args.notify_on_complete);
        input["name"] = json!(args.name);
        input["title"] = json!(args.title);
        let tasks = tasks.or_else(|| message.map(|task| vec![json!({"task": task})]));
        let size = tasks
            .as_ref()
            .map_or(args.count.unwrap_or(1) as usize, Vec::len);
        match tasks {
            Some(tasks) => input["members"] = json!(tasks),
            None => input["count"] = json!(size),
        }
        // Identifies this invocation: its polls read, a later one also retries.
        input["attempt"] = json!(uuid::Uuid::new_v4().to_string());
        let (id, pending) = match &args.request_id {
            Some(id) => (id.clone(), Pending(None)),
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                let pending = Pending::save(&id, args, size);
                (id, pending)
            }
        };
        input["clientRequestId"] = json!(id);
        let started = Instant::now();
        let mut begun = false;
        loop {
            match self.request_for(input.clone(), 30).await {
                Ok(receipt) => {
                    if receipt["complete"] == true {
                        pending.done();
                        return Ok(receipt);
                    }
                    begun |= receipt["members"].as_array().is_some_and(|m| !m.is_empty());
                    // Creating goes on in the Supervisor; ask again for the rest.
                    if started.elapsed() > BATCH_WAIT {
                        return Ok(receipt);
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(error) => {
                    let text = error.to_string();
                    if text.contains("unknown CLI operation") {
                        pending.done();
                        bail!("this Supervisor runs a version without batch creation, so nothing was created. Update it, or create threads one at a time without --count, --tasks-file and --request-id");
                    }
                    if !begun && refused(&error) {
                        pending.done();
                        return Err(error);
                    }
                    return Err(error.context(format!(
                        "The outcome is not known yet. Repeat the same command with --request-id {id} to continue; nothing is created or sent twice"
                    )));
                }
            }
        }
    }
}

/// Whether nothing can have been created: the request never left, or the
/// Supervisor refused the whole batch, which it does only beforehand. An
/// unreachable device's answer also arrives as an error from the Supervisor.
fn refused(error: &anyhow::Error) -> bool {
    if let Some(error) = error.downcast_ref::<reqwest::Error>() {
        return error.is_connect();
    }
    let text = error.to_string();
    text.starts_with("HTTP 4")
        && ![
            "did not respond in time",
            "tunnel is not connected",
            "stopped unexpectedly",
            "could not record",
        ]
        .iter()
        .any(|unknown| text.contains(unknown))
}

/// A batch of one as `thread create` prints a single thread. A failure keeps
/// the batch form, which says what to do next.
fn single(receipt: Value) -> Value {
    if receipt["complete"] != true || receipt["failed"].as_array().is_none_or(|f| !f.is_empty()) {
        return receipt;
    }
    let mut thread = receipt["members"][0].clone();
    if let Some(fields) = thread.as_object_mut() {
        let sent = fields.remove("sendStatus") == Some(json!("accepted"));
        let message = fields.remove("messageId");
        for field in ["index", "createStatus", "error"] {
            fields.remove(field);
        }
        fields.retain(|_, value| !value.is_null());
        if sent {
            fields.insert(
                "send".into(),
                json!({"delivery":"queued","messageId":message,"kind":"task"}),
            );
        }
    }
    for field in ["requestId", "reused", "deviceId"] {
        if !receipt[field].is_null() {
            thread[field] = receipt[field].clone();
        }
    }
    thread
}

#[cfg(test)]
#[path = "thread_create_tests.rs"]
mod tests;
