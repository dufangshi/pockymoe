use anyhow::{ensure, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::{io::Read, path::PathBuf};

#[derive(Args, Clone)]
pub struct Connection {
    #[arg(long, global = true, env = "POCKYMOE_URL")]
    pub url: Option<String>,
    #[arg(long, global = true, env = "POCKYMOE_TOKEN", hide_env_values = true)]
    pub token: Option<String>,
    #[arg(long, global = true, env = "POCKYMOE_THREAD_ID")]
    pub from: Option<String>,
    #[arg(long, global = true, env = "POCKYMOE_CLI_CONFIG")]
    pub cli_config: Option<PathBuf>,
}
#[derive(Args)]
pub struct Body {
    /// Deliver a task now: into the thread's running turn, or as a new turn when
    /// it is idle. Use it when the task corrects, adds to or replaces what the
    /// thread is doing. To a thread that is not your delegate it also needs
    /// --interrupt-reason.
    #[arg(long, conflicts_with_all = ["after_turn", "delivery"])]
    pub now: bool,
    /// Queue a task as separate work: it starts when the thread's whole current
    /// turn has ended (and after anything queued before it).
    #[arg(long, conflicts_with = "delivery")]
    pub after_turn: bool,
    /// Low-level form of the same choice: inbox is passive mail (default for
    /// everything but tasks); queue = --after-turn; direct = --now; steer is
    /// direct that fails unless the thread is running.
    #[arg(long, value_parser=["inbox","direct","queue","steer"])]
    pub delivery: Option<String>,
    /// Completion notifications are passive inbox mail; they do not immediately wake or queue the caller.
    #[arg(long, default_value="inbox", value_parser=["inbox"], requires="notify_on_complete")]
    pub notify_delivery: String,
    /// One-line summary, shown in `inbox list` and in the unread notice so the
    /// receiver can triage without opening the message. Strongly recommended.
    #[arg(long)]
    pub subject: Option<String>,
    /// What this message is for. `question` is the only kind that implies you are
    /// waiting on a reply; the rest are informational.
    #[arg(long, value_parser=["result","question","status","task"])]
    pub kind: Option<String>,
    /// Message id this answers, so the exchange correlates.
    #[arg(long, value_name = "MESSAGE_ID")]
    pub in_reply_to: Option<String>,
    /// Why waiting for the next checkpoint would cause harm or wasted work.
    /// Required with --now (direct/steer) unless the receiver is your own delegate.
    #[arg(long)]
    pub interrupt_reason: Option<String>,
    /// Replace older full inbox status snapshots on this topic, from you only.
    /// Never use for results, questions, replies or incremental patches.
    #[arg(long)]
    pub topic_key: Option<String>,
    #[arg(long, conflicts_with = "text_file")]
    pub text: Option<String>,
    #[arg(long)]
    pub text_file: Option<PathBuf>,
    #[arg(long)]
    pub notify_on_complete: bool,
    #[arg(long)]
    pub request_id: Option<String>,
    /// Send a task to your delegate even though its last 3 or more turns failed.
    /// Investigate first (`thread status`, `transcript`); without this the send is refused.
    #[arg(long)]
    pub retry_failed: bool,
}
impl Body {
    fn text(&self) -> Result<Option<String>> {
        Ok(if let Some(path) = &self.text_file {
            Some(if path.as_os_str() == "-" {
                let mut s = String::new();
                std::io::stdin().take(262145).read_to_string(&mut s)?;
                s
            } else {
                std::fs::read_to_string(path)?
            })
        } else {
            self.text.clone()
        })
    }
}
#[derive(Subcommand)]
pub enum PreviewCommand {
    /// Reserve a stable private preview address BEFORE starting an HTTP service.
    #[command(after_long_help = r#"Rules:
  - Reserve the address BEFORE starting the HTTP service; bind the service to 127.0.0.1
    on this port (Vite: --strictPort).
  - Add only the returned hostname/origin to a framework allowlist, and only if the
    framework needs it; never `*` or disabled host checks.
  - Give the user `openUrl`. Never copy tokens or launch tickets into reports.
  - The app receives `Origin: http://127.0.0.1:<port>` by default. If it checks its
    public origin (CSRF, Origin allowlist), use `--origin preserve` and allow the
    returned origin.
  - `--embed` lets only the Pockymoe Web show the app in a frame, replacing the
    app's own X-Frame-Options/frame-ancestors. Ordinary previews do not need it.

More: pockymoe guide preview"#)]
    Create {
        #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
        port: u16,
        #[arg(long, default_value = "")]
        label: String,
        #[arg(long, default_value = "/")]
        path: String,
        /// Origin the app receives: `loopback` (http://127.0.0.1:<port>, the default
        /// for a new mapping) or `preserve` (the browser's preview origin). Omitted,
        /// an existing mapping keeps its mode.
        #[arg(long, value_parser = ["loopback", "preserve"])]
        origin: Option<String>,
        /// Let the Pockymoe Web show the app in a frame (and nobody else): the
        /// app's own X-Frame-Options and CSP frame-ancestors are replaced.
        /// Omitted, an existing mapping keeps its setting.
        #[arg(long, conflicts_with = "no_embed")]
        embed: bool,
        /// Turn `--embed` off again: the app's own framing rules apply.
        #[arg(long)]
        no_embed: bool,
    },
    /// Show enabled mappings, exact allowlist hostnames and browser entry URLs.
    List,
    /// Issue an eight-hour guest URL for a running HTTP service, or revoke it.
    Share {
        /// Mapping ID or port. A thread may only share its own mapping.
        target: String,
        /// Public exposes the entire service without login. Private revokes the URL.
        #[arg(long, value_parser = ["public", "password", "private"])]
        mode: String,
        /// Read a passphrase from stdin, not command history (required for password mode).
        #[arg(long)]
        password_stdin: bool,
    },
    /// Probe local HTTP and optionally a known WebSocket/HMR endpoint.
    Check {
        /// Mapping ID or local port.
        target: String,
        #[arg(long, default_value = "/")]
        path: String,
        /// Exact local endpoint; handshake acceptance alone does not verify browser HMR.
        #[arg(long)]
        websocket_path: Option<String>,
    },
    /// Probe this thread's embeddable mapping, then offer it in the Web dock.
    Show {
        target: String,
        #[arg(long, default_value = "/")]
        path: String,
    },
    /// Revoke a mapping and terminate its preview connections.
    Stop { target: String },
}

#[derive(Args)]
pub struct Discovery {
    #[arg(long)]
    device: Option<String>,
    #[arg(long)]
    workspace: Option<String>,
    #[arg(long, default_value = "acp")]
    provider: String,
    #[arg(long)]
    agent: Option<String>,
}

#[derive(Args)]
pub struct TemplateName {
    /// Template name on this device; not a thread name.
    #[arg(value_name = "NAME", required_unless_present = "name_flag")]
    name: Option<String>,
    #[arg(
        long = "name",
        id = "name_flag",
        value_name = "NAME",
        hide = true,
        conflicts_with = "name"
    )]
    name_flag: Option<String>,
}

impl TemplateName {
    fn get(&self) -> Option<&String> {
        self.name.as_ref().or(self.name_flag.as_ref())
    }
}

#[derive(Args)]
pub struct TemplateFields {
    /// One line that helps people and agents pick the template; never sent to the thread.
    #[arg(long)]
    description: Option<String>,
    /// Instructions every thread from this template reads once, before its first task.
    #[arg(long)]
    prompt: Option<String>,
    /// The same from a file; `-` reads standard input.
    #[arg(long, conflicts_with = "prompt", value_name = "PATH")]
    prompt_file: Option<PathBuf>,
    #[arg(long, hide = true)]
    provider: Option<String>,
    /// Model ID from `thread capabilities --agent ID`; `default` leaves it to the harness.
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    reasoning_effort: Option<String>,
    /// DSH run mode ID from `thread capabilities --agent deepseek`, including installed plugins'.
    #[arg(long)]
    run_mode: Option<String>,
}

impl TemplateFields {
    /// Only what was given, under the names the Supervisor stores.
    fn changes(self) -> Result<Value> {
        let mut changes = serde_json::Map::new();
        for (flag, field, value) in [
            ("description", "description", self.description),
            (
                "prompt",
                "prompt",
                read_text(self.prompt, self.prompt_file, 262_145)?,
            ),
            ("provider", "provider", self.provider),
            ("model", "model", self.model),
            ("reasoning-effort", "reasoningEffort", self.reasoning_effort),
            ("run-mode", "runMode", self.run_mode),
        ] {
            let Some(value) = value else { continue };
            // An empty substitution or file must not silently erase a setting.
            ensure!(
                !value.trim().is_empty(),
                "--{flag} is empty; leave it out, or clear a saved one with `template update NAME --clear {flag}`"
            );
            changes.insert(field.into(), json!(value));
        }
        Ok(Value::Object(changes))
    }
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
pub enum TemplateClear {
    Description,
    Prompt,
    Model,
    ReasoningEffort,
    RunMode,
}

impl TemplateClear {
    fn field(self) -> &'static str {
        match self {
            Self::Description => "description",
            Self::Prompt => "prompt",
            Self::Model => "model",
            Self::ReasoningEffort => "reasoningEffort",
            Self::RunMode => "runMode",
        }
    }
}

#[derive(Subcommand)]
pub enum TemplateCommand {
    /// Templates with their settings, preset prompt and revision. --device reads another device's.
    List,
    /// Save a template on this device. `runnable: false` means it is saved, but this
    /// device lacks something it names; `problems` says what.
    #[command(after_long_help = r#"Example:
  pockymoe thread template create 研究者 --agent codex --description 'Compare sources' \
    --prompt-file instructions.md"#)]
    Create {
        #[command(flatten)]
        name: TemplateName,
        /// Harness from `thread backends`, for example codex, claude or deepseek.
        #[arg(long)]
        agent: String,
        #[command(flatten)]
        fields: TemplateFields,
    },
    /// Change only the settings given here; threads already created are not affected.
    #[command(after_long_help = r#"Examples:
  pockymoe thread template update 研究者 --prompt-file instructions.md
  pockymoe thread template update 研究者 --rename 资料研究 --clear reasoning-effort"#)]
    Update {
        #[command(flatten)]
        name: TemplateName,
        /// Give it another name; copies synced from it stay linked.
        #[arg(long, value_name = "NEW_NAME")]
        rename: Option<String>,
        /// Another harness. Also give --model, --reasoning-effort or --run-mode if the old values do not apply.
        #[arg(long)]
        agent: Option<String>,
        #[command(flatten)]
        fields: TemplateFields,
        /// Remove a setting, or return the model to the harness's default. Repeatable.
        #[arg(long, value_name = "FIELD")]
        clear: Vec<TemplateClear>,
        /// Refuse if the template is no longer at this revision (from `template list`).
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Delete a template from this device; threads created from it are not affected.
    Delete {
        #[command(flatten)]
        name: TemplateName,
        /// Refuse if the template is no longer at this revision (from `template list`).
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Copy templates from another of your devices (--device) to this one.
    #[command(after_long_help = r#"Rules:
  - This is a one-time copy; later edits are not shared. Repeat it to bring a copy up to date.
  - An unrelated template of the same name is kept; the copy is saved as NAME（DEVICE）.
  - Edits made only here are kept. If both devices changed it, nothing is written: the
    entry in `failed` lists the differences. Repeat with --resolve source or local.
  - Models, plugins, connections and sign-ins are not copied. `runnable: false` with
    `problems` marks a copy this device cannot run yet.

Example:
  pockymoe thread template sync 研究者 --device 工作站"#)]
    Sync {
        /// Template names on the other device.
        #[arg(value_name = "NAME", required_unless_present = "all")]
        names: Vec<String>,
        /// Every template of that device.
        #[arg(long, conflicts_with = "names")]
        all: bool,
        /// Take the other device's version, or keep this one's, where both or this one changed.
        #[arg(long, value_parser = ["source", "local"])]
        resolve: Option<String>,
    },
}

impl TemplateCommand {
    pub(crate) fn input(self, device: Option<String>) -> Result<Value> {
        ensure!(
            device.is_none() || matches!(self, Self::List | Self::Sync { .. }),
            "--device reads another device's templates (list, sync); create, update and delete run on the device itself"
        );
        Ok(match self {
            Self::List => {
                let mut input = json!({"operation":"templates"});
                if let Some(device) = device {
                    input["deviceId"] = json!(device);
                }
                input
            }
            Self::Create {
                name,
                agent,
                fields,
            } => {
                let mut template = fields.changes()?;
                template["name"] = json!(name.get());
                template["agentId"] = json!(agent);
                json!({"operation":"templateCreate","template":template})
            }
            Self::Update {
                name,
                rename,
                agent,
                fields,
                clear,
                revision,
            } => {
                let mut changes = fields.changes()?;
                for (field, value) in [("name", rename), ("agentId", agent)] {
                    if let Some(value) = value {
                        changes[field] = json!(value);
                    }
                }
                for field in clear.into_iter().map(TemplateClear::field) {
                    ensure!(
                        changes.get(field).is_none_or(Value::is_null),
                        "{field} is both set and cleared"
                    );
                    changes[field] = Value::Null;
                }
                ensure!(
                    changes
                        .as_object()
                        .is_some_and(|changes| !changes.is_empty()),
                    "nothing to change; name at least one setting"
                );
                json!({"operation":"templateUpdate","name":name.get(),"revision":revision,"changes":changes})
            }
            Self::Delete { name, revision } => {
                json!({"operation":"templateDelete","name":name.get(),"revision":revision})
            }
            Self::Sync {
                names,
                all,
                resolve,
            } => {
                let device = device.context("name the device to copy from with --device")?;
                json!({"operation":"templateSync","sourceDeviceId":device,"names":names,"all":all,"resolve":resolve})
            }
        })
    }
}

#[derive(Subcommand)]
pub enum ThreadCommand {
    /// Remove this user turn and later turns from an idle thread. Files and external effects remain.
    Rewind {
        #[arg(default_value = "self")]
        id: String,
        #[arg(long)]
        turn_id: String,
        #[arg(long)]
        drop_queued: bool,
    },
    /// Switch an idle thread's harness, preserving portable conversation history.
    Switch {
        id: String,
        /// `codex` ↔ `acp:codex` (or Claude) keeps the session; another agent hands off history.
        #[arg(long)]
        agent: String,
        #[arg(long, default_value = "acp")]
        provider: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        reasoning_effort: Option<String>,
        /// Show the exact history prefix without changing the thread.
        #[arg(long)]
        preview: bool,
    },
    /// Current Pockymoe thread identity and status.
    #[command(name = "self")]
    SelfInfo,
    /// Threads a person started, with a count of the agent threads under each.
    /// With --workspace, also agent threads working there for a conversation
    /// started in another workspace.
    List {
        /// Relay device ID or unique device name; defaults to this device.
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// Include agent-created threads flat, instead of only lineage roots.
        #[arg(long)]
        all: bool,
        /// List the descendants of one root instead of the roots themselves.
        #[arg(long, value_name = "THREAD_ID")]
        group: Option<String>,
    },
    Show {
        id: String,
        #[arg(long)]
        device: Option<String>,
    },
    Status {
        id: String,
        #[arg(long)]
        device: Option<String>,
    },
    /// Delete your own finished or unused direct child. Running/queued children and children with descendants are refused.
    Delete {
        id: String,
        /// Delete even though its processes serve a web preview; the service ends with it.
        #[arg(long)]
        stop_preview_servers: bool,
    },
    Backends {
        #[arg(long)]
        device: Option<String>,
    },
    Models(Discovery),
    #[command(
        about = "List the harness's live run modes, including installed plugins (--agent deepseek)"
    )]
    Modes(Discovery),
    #[command(
        about = "Discover models, reasoning efforts, input modalities, run modes and harness controls"
    )]
    Capabilities(Discovery),
    #[command(
        visible_alias = "templates",
        about = "List device templates, or edit and sync them, for thread create --template"
    )]
    Template {
        /// Another of your devices: the one to list, or to copy from with `sync`.
        #[arg(long, global = true)]
        device: Option<String>,
        #[command(subcommand)]
        command: Option<TemplateCommand>,
    },
    #[command(after_long_help = r#"Rules:
  - Label the initial prompt with --kind and --subject. It defaults to queue delivery, so
    the new thread starts working; --delivery inbox makes it passive.
  - Give delegates a --name, wait with `thread wait NAME`, and `thread close NAME` once
    collected. Limits: depth 3 and 20 open threads per root; do not retry a refusal.
  - Look up named templates first with `thread templates`. Use --template NAME for each
    matching delegate, with a separate --name. New CLI threads use full access.
  - Otherwise the model defaults to `default`, not yours. Discover modes and models with
    `thread capabilities --agent ID`. A failed --run-mode never sends the prompt.
  - --worktree branches from COMMITTED HEAD; commit what the delegate builds on first.
  - If sending fails after creation, reuse the returned thread ID instead of creating again.
  - --detach starts an independent thread: no parent, outside your tree and limits, and
    you cannot stop or close it. 10 per lineage per hour; no --name.

More: pockymoe guide delegate"#)]
    Create {
        /// Other device; requires --workspace and creates no local lineage.
        #[arg(long)]
        device: Option<String>,
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = "acp")]
        provider: String,
        /// Harness: `codex` (default) and `claude` run natively; `acp:codex` and
        /// `acp:claude` use their ACP adapters; other ACP agents by id (`opencode`, `gemini`, …).
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, default_value = "default")]
        model: String,
        #[arg(long)]
        reasoning_effort: Option<String>,
        #[arg(long, help = "DSH run mode ID from thread modes --agent deepseek")]
        run_mode: Option<String>,
        #[arg(long, conflicts_with_all = ["agent", "model", "provider", "reasoning_effort", "run_mode", "role"], help = "Named template on the target device (not the thread name)")]
        template: Option<String>,
        /// Address for this delegate, unique among open threads in your lineage
        /// (`reviewer`). Every command that takes a thread id accepts it.
        #[arg(long)]
        name: Option<String>,
        /// Start from `.pockymoe/agents/ROLE.md` (workspace, then home): its
        /// model/effort/agent become defaults and its body prefixes the first prompt.
        #[arg(long)]
        role: Option<String>,
        /// Work in an isolated git worktree (sibling `REPO.worktrees/NAME`, branch
        /// `agent/NAME`) checked out from HEAD. Merge its branch when done.
        #[arg(long)]
        worktree: bool,
        /// Branch for --worktree; an existing branch is checked out as is.
        #[arg(long, value_name = "BRANCH")]
        worktree_branch: Option<String>,
        /// Start an independent thread instead of a delegate: it has no parent,
        /// is not in your tree or limits, and you have no control over it. It
        /// records you as its creator.
        #[arg(long, conflicts_with_all = ["name", "device"])]
        detach: bool,
        #[command(flatten)]
        body: Body,
    },
    /// Block until the threads settle (finish, fail, or go idle), one blocks on an
    /// approval or a question, one stalls, or the timeout passes. Returns each one's
    /// outcome and closing message.
    #[command(after_long_help = r#"Rules:
  - Block here when you will act on the result; your shell may return early, so keep
    waiting on the same command.
  - With nothing else to do for a long time, use --wake and end your turn saying what you
    wait for: exactly one turn is queued on you when they settle. Unread inbox mail has a separate 10-minute idle reminder.
  - `blocked: true` means a delegate waits on an approval or your answer (`waitingOn`).
  - `stalled: true` means a delegate's queued work keeps failing to start (`outcome.error`):
    fix the harness, `thread stop NAME --clear-queue --reason ...`, or recreate it.
  - Settled is not success: check `outcome` and the evidence in each closing message.

More: pockymoe guide delegate"#)]
    Wait {
        #[arg(required = true, num_args = 1..)]
        ids: Vec<String>,
        /// Return as soon as any one settles instead of all of them.
        #[arg(long)]
        any: bool,
        /// Seconds to wait (max 1800). Keep it below your shell tool's own timeout.
        #[arg(long, default_value_t = 300)]
        timeout: u64,
        /// Do not block: queue one turn on yourself when they all settle, so you can
        /// end your turn now.
        #[arg(long, conflicts_with_all = ["any", "timeout"])]
        wake: bool,
    },
    /// The wakes you registered that have not fired (`thread wait --wake`,
    /// `inbox wait --wake`); at most 3 wait at a time. Cancel ones you no longer
    /// need so they do not hold a slot or start a turn later.
    Wakes {
        /// Cancel these wake ids (`wakeId` in the registration receipt).
        #[arg(long, value_name = "WAKE_ID", num_args = 1..)]
        cancel: Vec<String>,
        /// Cancel every pending wake of yours.
        #[arg(long, conflicts_with = "cancel")]
        cancel_all: bool,
    },
    /// Your lineage at a glance: every delegate's state, unread mail, current task
    /// and worktree, plus task counts.
    Tree {
        /// A root thread id; defaults to your own lineage.
        root: Option<String>,
        /// Include closed threads.
        #[arg(long)]
        all: bool,
    },
    /// Close a finished delegate: frees its slot under the 20-thread cap and its
    /// name. History stays readable; prompting it again reopens it.
    Close {
        #[arg(required = true, num_args = 1..)]
        ids: Vec<String>,
        /// Also `git worktree remove` its worktree (fails if it has uncommitted changes).
        #[arg(long)]
        remove_worktree: bool,
        /// Close even though the delegate's processes serve a web preview. Closing
        /// ends them, so without this flag such a delegate is refused.
        #[arg(long)]
        stop_preview_servers: bool,
    },
    /// Stop what a delegate is doing now. For when it is on the wrong path and
    /// steering is not enough; its history stays, and it runs again on its next
    /// message.
    #[command(after_help = r#"You may stop only threads under you in your lineage.
A stop is followed by whatever still waits in the delegate's queue, in order.
To replace its work: stop it with --clear-queue, then send the new instructions:
  pockymoe thread stop NAME --clear-queue --reason "building against the wrong branch"
  pockymoe thread send NAME --now --kind task --subject "..." --text "..."
--clear-queue removes only the messages you sent; the owner's and other senders'
stay, and the receipt says how many remain. To redirect without stopping, use
`thread send --now`.

More: pockymoe guide messaging"#)]
    Stop {
        id: String,
        /// What is wrong with what it is doing. Required from a thread.
        #[arg(long)]
        reason: Option<String>,
        /// First withdraw the messages you sent that still wait in its queue.
        #[arg(long)]
        clear_queue: bool,
    },
    /// List the messages waiting in a delegate's queue, oldest first, with ids.
    Queue {
        id: String,
    },
    /// Withdraw messages you sent that still wait in a delegate's queue, by id
    /// (from `thread queue`) or all of yours with --all. A message that has
    /// started, or that someone else sent, is not removed.
    Unqueue {
        id: String,
        message_ids: Vec<String>,
        #[arg(long, conflicts_with = "message_ids")]
        all: bool,
    },
    /// Role templates available to `thread create --role`.
    Roles,
    /// Ask a thread (usually `parent`) a question and wait for its answer: mails a
    /// `question`, then blocks until a reply `--in-reply-to` it arrives and prints it.
    #[command(
        after_long_help = r#"Use it when you are blocked and guessing would waste work:
  pockymoe thread ask parent --subject 'Which staging key?' \
    --text 'The task names two keys; which one may I use for the smoke test?'
The answer comes back in `reply` (marked read; `inbox ack` it once handled).
An idle ancestor gets the question as a turn right away; a busy one at its next
idle moment. An ancestor that registered a wake on you hears it in that wake, with
the question quoted (`promptDelivery: wake`). Other recipients read it
from their inbox. One unanswered prompt question per recipient at a time: a
second ask while the first is open waits in the inbox (`promptDelivery: passive`).

On timeout (`answered: false`) the question stays open. Wait again with
  pockymoe inbox wait --in-reply-to QUESTION_ID
or rerun the same ask with the same --request-id; do not ask again.

More: pockymoe guide messaging"#
    )]
    Ask {
        /// Thread id or name (`parent`, `root`), or DEVICE/THREAD_UUID.
        id: String,
        /// One line naming what you need.
        #[arg(long)]
        subject: String,
        /// The question: what you tried, the options and what you need decided.
        #[arg(
            long,
            conflicts_with = "text_file",
            required_unless_present = "text_file"
        )]
        text: Option<String>,
        /// Read the question from a file (`-` for stdin).
        #[arg(long)]
        text_file: Option<PathBuf>,
        /// Seconds to wait for the answer (default 600, max 1800).
        #[arg(long, default_value_t = 600)]
        timeout: u64,
        /// Makes a rerun ask the same question and resume waiting for it.
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Mail a thread (results, questions, status) or give it a task.
    #[command(
        after_long_help = r#"A task (--kind task) needs a timing when the receiver is running:
  --now          it corrects, adds to or replaces what the thread is doing NOW.
                 Delivered into the running turn (a new turn if the thread is idle).
  --after-turn   it is separate work. It starts after the thread's whole current
                 turn ends, which can be much later.
With neither, a task to an idle thread just starts; to a running thread it is
refused and nothing is sent, so a correction never waits behind the work it corrects.
To a thread that is not your delegate, --now also needs --interrupt-reason.

Everything else is passive mail (the default): results, progress, questions,
acknowledgements. Do not use --now because a result is important.
Always pass --kind and --subject; use --in-reply-to when answering.
Read the whole JSON receipt: `queued` is acceptance (with `note` when the thread is
busy), `steered` means it reached the running turn, `held` needs inspection rather
than retries. Use --request-id for a send you may retry.

More: pockymoe guide messaging"#
    )]
    Send {
        id: String,
        #[arg(long)]
        device: Option<String>,
        /// Copy a local file or zip a directory to the remote thread. Repeatable, up to 20.
        #[arg(long, value_name = "PATH")]
        attach: Vec<PathBuf>,
        #[command(flatten)]
        body: Body,
    },
}
#[derive(Args)]
pub struct Transcript {
    /// Thread ID or name, DEVICE/THREAD_UUID, or a thread URL.
    pub id: String,
    #[arg(long)]
    pub device: Option<String>,
    /// Turns per page: 3 by default (at most 20); for the summary view 10 (at most 50).
    #[arg(long)]
    pub limit: Option<u32>,
    #[arg(long, conflicts_with = "turn")]
    pub before_turn: Option<String>,
    #[arg(long)]
    pub turn: Option<String>,
    #[arg(long, requires = "turn")]
    pub item: Option<String>,
    /// summary: each user message and the reply to it, newest turns, with turn ids.
    /// overview: a turn's conversation text. turn: a turn's item directory.
    #[arg(long, value_parser=["summary","overview","turn"])]
    pub view: Option<String>,
    #[arg(long, default_value_t = 0)]
    pub offset: u32,
    #[arg(long, default_value_t = 0)]
    pub text_offset: u32,
    #[arg(long, requires = "item")]
    pub raw: bool,
}

#[derive(Subcommand)]
pub enum DeviceCommand {
    /// Devices belonging to this relay owner, including this device.
    List,
    /// Inspect access, or enable/disable it using the local machine credential.
    Access {
        #[arg(value_parser = ["on", "off"])]
        enabled: Option<String>,
    },
    /// Forget a peer's pinned identity after verifying its new fingerprint.
    Trust {
        device: String,
        #[arg(long, required = true)]
        reset: bool,
    },
    /// Workspaces available on another device.
    Workspaces { device: String },
    /// Projects this device is attached to, from its own verified records.
    /// A thread sees only those covering its own workspace.
    #[command(
        after_long_help = r#"Read-only; attaching and members are managed in the Web.
More: pockymoe guide devices"#
    )]
    Projects,
}

#[derive(Subcommand)]
pub enum FsCommand {
    /// List one directory in a remote workspace.
    Ls {
        device: String,
        #[arg(long)]
        workspace: String,
        #[arg(default_value = ".")]
        path: String,
    },
    /// Download a remote workspace file and verify its hash.
    Get {
        device: String,
        #[arg(long)]
        workspace: String,
        path: String,
        /// Local destination; defaults to the caller's .temp downloads directory.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Debug, PartialEq)]
struct ThreadTarget {
    thread_id: String,
    device_id: Option<String>,
}
impl ThreadTarget {
    fn apply(&self, input: &mut Value) {
        input["threadId"] = json!(self.thread_id);
        if let Some(device) = &self.device_id {
            input["deviceId"] = json!(device);
        }
    }
}

fn thread_url(value: &str) -> bool {
    value.starts_with("https://") || value.starts_with("http://")
}

/// `project:DEVICE/THREAD`: a thread on another person's device in a
/// project (docs/orgs-and-projects.md, "Project messaging"). Only `thread
/// send` takes it.
fn project_target(value: &str) -> Result<Option<(String, String)>> {
    let Some(rest) = value.strip_prefix("project:") else {
        return Ok(None);
    };
    let (device, thread) = rest
        .split_once('/')
        .filter(|(device, thread)| !device.is_empty() && !thread.contains('/'))
        .context("expected project:DEVICE/THREAD with a thread UUID")?;
    Ok(Some((
        device.to_owned(),
        uuid::Uuid::parse_str(thread)
            .context("project thread target must be a UUID")?
            .to_string(),
    )))
}

/// A project mail sender for inbox filters: `project:DEVICE/THREAD`, as its
/// `replyTo` and `fromThreadId` name it.
fn project_sender(value: &str) -> Result<Option<String>> {
    Ok(project_target(value)?.map(|(device, thread)| format!("project:{device}/{thread}")))
}

fn parse_target(value: &str, device: Option<&str>) -> Result<Option<ThreadTarget>> {
    ensure!(
        !value.starts_with("project:"),
        "project:DEVICE/THREAD targets only take `thread send` (passive inbox mail); see `pockymoe project threads`"
    );
    ensure!(
        device.is_none_or(|d| !d.trim().is_empty()),
        "device is required"
    );
    let (target_device, thread) = if thread_url(value) {
        let url = reqwest::Url::parse(value)?;
        let parts = url
            .path_segments()
            .context("invalid thread URL")?
            .collect::<Vec<_>>();
        ensure!(
            parts.len() == 4
                && parts[0] == "devices"
                && parts[2] == "threads"
                && !parts[1].is_empty(),
            "expected /devices/DEVICE/threads/THREAD URL"
        );
        (Some(parts[1].to_owned()), parts[3].to_owned())
    } else if let Some((device, thread)) = value.split_once('/') {
        ensure!(
            !device.is_empty() && !thread.contains('/'),
            "expected DEVICE/THREAD with a thread UUID"
        );
        (Some(device.to_owned()), thread.to_owned())
    } else if let Ok(id) = uuid::Uuid::parse_str(value) {
        return Ok(Some(ThreadTarget {
            thread_id: id.to_string(),
            device_id: device.map(str::to_owned),
        }));
    } else {
        ensure!(device.is_none(), "thread names, self, parent and root only resolve locally; use a thread UUID on another device");
        return Ok(None);
    };
    ensure!(
        device.is_none_or(|d| target_device
            .as_deref()
            .is_some_and(|target| target.eq_ignore_ascii_case(d))),
        "--device conflicts with the device in the target"
    );
    Ok(Some(ThreadTarget {
        thread_id: uuid::Uuid::parse_str(&thread)
            .context("remote thread target must be a UUID")?
            .to_string(),
        device_id: target_device,
    }))
}

fn same_device(info: &Value, device: &str) -> bool {
    ["relayDeviceId", "deviceId"].iter().any(|key| {
        info[key]
            .as_str()
            .is_some_and(|id| id.eq_ignore_ascii_case(device))
    })
}

/// The other device writes its continuation commands with its own thread ID;
/// run from here, they need the device too.
fn qualify_commands(value: &mut Value, thread: &str, device: &str) {
    match value {
        Value::String(text) => {
            let local = format!("pockymoe transcript {thread} ");
            if let Some(rest) = text.strip_prefix(&local) {
                let target = format!("{device}/{thread}");
                let target = if target
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
                {
                    target
                } else {
                    format!("'{}'", target.replace('\'', r"'\''"))
                };
                *text = format!("pockymoe transcript {target} {rest}");
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|v| qualify_commands(v, thread, device)),
        Value::Object(fields) => fields
            .iter_mut()
            .filter(|(key, _)| key.as_str() != "text")
            .for_each(|(_, v)| qualify_commands(v, thread, device)),
        _ => {}
    }
}

pub struct Client {
    url: String,
    token: String,
    pub from: Option<String>,
    http: reqwest::Client,
}
impl Client {
    pub fn new(c: Connection) -> Result<Self> {
        let path = match c.cli_config {
            Some(path) => path,
            None => {
                // The configured Supervisor, else a local-mode install, else
                // the relay device installed by setup.
                let configured = pockymoe_runtime::RuntimeConfig::from_env()?
                    .database_url
                    .with_extension("cli.json");
                let home = std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(std::path::PathBuf::from)
                    .unwrap_or_default()
                    .join(".remote-codex");
                [
                    configured.clone(),
                    home.join("supervisor.cli.json"),
                    home.join("relay-supervisor.cli.json"),
                ]
                .into_iter()
                .find(|path| path.is_file())
                .unwrap_or(configured)
            }
        };
        let saved: Value = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null);
        let url=c.url.or_else(||saved["url"].as_str().map(str::to_owned)).context("No local Supervisor connection. Set POCKYMOE_URL and POCKYMOE_TOKEN, or --cli-config PATH.")?;
        let parsed = reqwest::Url::parse(&url)?;
        ensure!(
            matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
                && parsed.scheme() == "http",
            "CLI requires a local loopback HTTP Supervisor URL"
        );
        let token = c
            .token
            .or_else(|| saved["token"].as_str().map(str::to_owned))
            .context("Local CLI token is missing")?;
        Ok(Self {
            url,
            token,
            from: c.from,
            http: reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(120))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
        })
    }
    pub(crate) async fn request(&self, input: Value) -> Result<Value> {
        self.request_for(input, 0).await
    }
    pub async fn skill(&self) -> Result<String> {
        let value = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.request(json!({"operation":"skill"})),
        )
        .await??;
        Ok(value["text"]
            .as_str()
            .context("Supervisor did not return a skill")?
            .to_owned())
    }
    pub async fn guide(&self, topic: &str) -> Result<String> {
        let value = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.request(json!({"operation":"guide","topic":topic})),
        )
        .await??;
        Ok(value["text"]
            .as_str()
            .context("Supervisor did not return a guide")?
            .to_owned())
    }
    /// `wait_seconds` extends the HTTP timeout for operations that block server-side.
    pub(crate) async fn request_for(&self, input: Value, wait_seconds: u64) -> Result<Value> {
        let response = self
            .http
            .post(format!("{}/api/cli", self.url.trim_end_matches('/')))
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(120 + wait_seconds.min(1800)))
            .json(&input)
            .send()
            .await?;
        let status = response.status();
        let value: Value = response.json().await?;
        ensure!(status.is_success(), "HTTP {status}: {value}");
        Ok(value)
    }
    /// One request through the Supervisor's model proxy with this CLI's credential.
    pub(crate) async fn model_proxy(
        &self,
        connection: &str,
        path: &str,
        body: Option<String>,
    ) -> Result<(u16, String)> {
        let url = format!(
            "{}/api/agent-models/{connection}/{}",
            self.url.trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        let request = match body {
            Some(body) => self
                .http
                .post(url)
                .header("content-type", "application/json")
                .body(body),
            None => self.http.get(url),
        };
        let response = request
            .bearer_auth(&self.token)
            .timeout(std::time::Duration::from_secs(900))
            .send()
            .await?;
        Ok((response.status().as_u16(), response.text().await?))
    }
    async fn target(&self, value: &str, device: Option<&str>) -> Result<ThreadTarget> {
        if let Some(mut target) = parse_target(value, device)? {
            // A URL or DEVICE/THREAD naming this Supervisor is a local thread.
            if target.device_id.is_some() && value.contains('/') {
                let info = self.request(json!({"operation":"info"})).await?;
                if target
                    .device_id
                    .as_deref()
                    .is_some_and(|d| same_device(&info, d))
                {
                    target.device_id = None;
                }
            }
            return Ok(target);
        }
        let found = self
            .request(json!({"operation":"resolve","name":value,"fromThreadId":self.from}))
            .await?;
        Ok(ThreadTarget {
            thread_id: found["threadId"]
                .as_str()
                .context("resolve returned no thread")?
                .into(),
            device_id: None,
        })
    }
    pub(crate) async fn id(&self, value: &str) -> Result<String> {
        let target = self.target(value, None).await?;
        ensure!(
            target.device_id.is_none(),
            "this operation is not available across devices"
        );
        Ok(target.thread_id)
    }
    async fn send(
        &self,
        target: &ThreadTarget,
        attachments: &[PathBuf],
        body: &Body,
        default_delivery: &str,
    ) -> Result<Value> {
        let text = body
            .text()?
            .context("send requires --text or --text-file")?;
        // A task is work to execute: unless told otherwise it is queued, not
        // mailed. A task left in an inbox never starts a turn.
        let default_delivery = if body.kind.as_deref() == Some("task") {
            "queue"
        } else {
            default_delivery
        };
        ensure!(
            !(body.now || body.after_turn) || body.kind.as_deref() == Some("task"),
            "--now and --after-turn are timings for a task: add --kind task, or drop the flag to send passive mail"
        );
        let timed = if body.now {
            Some("direct")
        } else if body.after_turn {
            Some("queue")
        } else {
            body.delivery.as_deref()
        };
        let mut input = json!({"operation":"send","text":text,"delivery":timed.unwrap_or(default_delivery),"notifyDelivery":body.notify_delivery,"fromThreadId":self.from,"notifyOnComplete":body.notify_on_complete,"clientRequestId":body.request_id,"subject":body.subject,"kind":body.kind,"inReplyTo":body.in_reply_to,"interruptReason":body.interrupt_reason,"topicKey":body.topic_key});
        if body.retry_failed {
            input["retryFailed"] = json!(true);
        }
        // No timing named: the Supervisor refuses it if the receiver is busy.
        if timed.is_none() && body.kind.as_deref() == Some("task") {
            input["timingUnspecified"] = json!(true);
        }
        target.apply(&mut input);
        if !attachments.is_empty() {
            ensure!(
                attachments.len() <= 20,
                "at most 20 attachments are allowed"
            );
            input["attachments"] = json!(attachments
                .iter()
                .map(std::fs::canonicalize)
                .collect::<std::io::Result<Vec<_>>>()?);
        }
        self.request(input).await
    }
    /// One passive inbox message to a thread on another person's device in a
    /// project; the Supervisor refuses anything but inbox delivery.
    async fn project_send(&self, device: &str, thread: &str, body: &Body) -> Result<Value> {
        let text = body
            .text()?
            .context("send requires --text or --text-file")?;
        self.request(json!({"operation":"send","projectDeviceId":device,"threadId":thread,"text":text,
            "delivery":body.delivery.as_deref().unwrap_or("inbox"),"fromThreadId":self.from,
            "notifyOnComplete":body.notify_on_complete,"clientRequestId":body.request_id,"subject":body.subject,
            "kind":body.kind,"inReplyTo":body.in_reply_to,"interruptReason":body.interrupt_reason,"topicKey":body.topic_key}))
            .await
    }
    pub async fn thread(&self, command: ThreadCommand) -> Result<Value> {
        match command {
            ThreadCommand::Rewind{id,turn_id,drop_queued}=>self.request(json!({"operation":"threadRewind","threadId":self.id(&id).await?,"turnId":turn_id,"dropQueued":drop_queued,"fromThreadId":self.from})).await,
            ThreadCommand::Switch { id,agent,provider,model,reasoning_effort,preview } => {
                let id=self.id(&id).await?;
                self.request(json!({"operation":if preview {"harnessPreview"} else {"harnessSwitch"},"threadId":id,"target":{"provider":provider,"agentId":agent,"model":model,"reasoningEffort":reasoning_effort}})).await
            },
            ThreadCommand::SelfInfo => self.request(json!({"operation":"status","threadId":self.from.as_ref().context("Current thread is unknown; use --from ID")?})).await,
            ThreadCommand::List { device, workspace, limit, all, group } => {
                let mut input = json!({"operation":"list","workspaceId":workspace,"limit":limit,"includeAgentThreads":all,"groupId":group});
                if let Some(device) = device { input["deviceId"] = json!(device); }
                self.request(input).await
            }
            ThreadCommand::Show { id, device } | ThreadCommand::Status { id, device } => {
                let mut input = json!({"operation":"status"});
                self.target(&id, device.as_deref()).await?.apply(&mut input);
                self.request(input).await
            }
            ThreadCommand::Delete { id, stop_preview_servers } => self.request(json!({"operation":"delete","threadId":self.id(&id).await?,"stopPreviewServers":stop_preview_servers,"fromThreadId":self.from})).await,
            ThreadCommand::Backends { device } => {
                let mut input = json!({"operation":"backends"});
                if let Some(device) = device { input["deviceId"] = json!(device); }
                self.request(input).await
            }
            ThreadCommand::Models(query) => self.discovery("models", query).await,
            ThreadCommand::Modes(query) => self.discovery("modes", query).await,
            ThreadCommand::Capabilities(query) => self.discovery("capabilities", query).await,
            ThreadCommand::Template { device, command } => {
                let sync = matches!(command, Some(TemplateCommand::Sync { .. }));
                let mut input = command.unwrap_or(TemplateCommand::List).input(device)?;
                input["fromThreadId"] = json!(self.from);
                // Each copied template is checked against this device's harnesses.
                self.request_for(input, if sync { 600 } else { 0 }).await
            }
            ThreadCommand::Send { id, device, attach, body } => {
                if let Some((device_id, thread)) = project_target(&id)? {
                    ensure!(device.is_none(), "--device does not apply to a project:DEVICE/THREAD target");
                    ensure!(attach.is_empty(), "project messages carry no attachments");
                    return self.project_send(&device_id, &thread, &body).await;
                }
                self.send(&self.target(&id, device.as_deref()).await?, &attach, &body, "inbox").await
            }
            ThreadCommand::Wait { ids, any, timeout, wake } => {
                let mut resolved = Vec::new();
                for id in &ids { resolved.push(self.id(id).await?); }
                if wake {
                    return self.request(json!({"operation":"wake","threadIds":resolved,"fromThreadId":self.from})).await;
                }
                self.request_for(json!({"operation":"wait","threadIds":resolved,"any":any,"timeoutSeconds":timeout,"fromThreadId":self.from}), timeout).await
            }
            ThreadCommand::Wakes { cancel, cancel_all } => {
                self.request(json!({"operation":"wakes","cancel":cancel,"cancelAll":cancel_all,"fromThreadId":self.from})).await
            }
            ThreadCommand::Tree { root, all } => {
                let root = match root { Some(r) => Some(self.id(&r).await?), None => None };
                self.request(json!({"operation":"tree","rootThreadId":root,"all":all,"fromThreadId":self.from})).await
            }
            ThreadCommand::Close { ids, remove_worktree, stop_preview_servers } => {
                let (mut closed, mut failed) = (Vec::new(), Vec::new());
                for id in &ids {
                    let result = match self.id(id).await {
                        Ok(resolved) => self.request(json!({"operation":"close","threadId":resolved,"removeWorktree":remove_worktree,"stopPreviewServers":stop_preview_servers,"fromThreadId":self.from})).await,
                        Err(e) => Err(e),
                    };
                    match result { Ok(v) => closed.push(v), Err(e) => failed.push(json!({"thread":id,"error":e.to_string()})) }
                }
                Ok(json!({"closed":closed,"failed":failed}))
            }
            ThreadCommand::Stop { id, reason, clear_queue } => self.request(json!({"operation":"stop","threadId":self.id(&id).await?,"reason":reason,"clearQueue":clear_queue,"fromThreadId":self.from})).await,
            ThreadCommand::Queue { id } => self.request(json!({"operation":"queueList","threadId":self.id(&id).await?,"fromThreadId":self.from})).await,
            ThreadCommand::Unqueue { id, message_ids, all } => {
                ensure!(all != !message_ids.is_empty(), "name the message ids to withdraw, or pass --all");
                self.request(json!({"operation":"queueRemove","threadId":self.id(&id).await?,"messageIds":message_ids,"all":all,"fromThreadId":self.from})).await
            }
            ThreadCommand::Roles => self.request(json!({"operation":"roles","fromThreadId":self.from})).await,
            ThreadCommand::Ask { id, subject, text, text_file, timeout, request_id } => {
                let text = read_text(text, text_file, 262145)?.context("thread ask requires --text or --text-file")?;
                self.ask(&id, &subject, text, timeout, request_id).await
            }
            ThreadCommand::Create { device, workspace, title, provider, agent, model, reasoning_effort, run_mode, template, name, role, worktree, worktree_branch, detach, body } => {
                ensure!(device.is_none() || workspace.is_some(), "cross-device create requires --workspace");
                ensure!(!body.notify_on_complete || body.text.is_some() || body.text_file.is_some(), "notification requires an initial prompt");
                ensure!(!body.notify_on_complete || self.from.is_some(), "notification requires --from ID or managed thread context");
                let operation = if run_mode.is_some() || template.is_some() || role.is_some() { "createConfigured" } else { "create" };
                let mut input = json!({"operation":operation,"title":title.clone().or_else(||name.clone()),"provider":provider,"agentId":agent,"model":model,"reasoningEffort":reasoning_effort,"runMode":run_mode,"template":template,"fromThreadId":self.from,"name":name,"role":role,"worktree":worktree,"worktreeBranch":worktree_branch});
                if let Some(device) = &device { input["deviceId"] = json!(device); }
                if detach { input["detach"] = json!(true); }
                if let Some(ws) = workspace { input["workspaceId"] = json!(ws); }
                let mut result = self.request(input).await?;
                if body.text.is_some() || body.text_file.is_some() {
                    let id = result["threadId"].as_str().context("create returned no thread ID")?.to_string();
                    let target = ThreadTarget { thread_id: id.clone(), device_id: device };
                    let mut body = body;
                    if body.kind.is_none() { body.kind = Some("task".into()); }
                    if body.subject.is_none() { body.subject = title.clone(); }
                    result["send"] = self.send(&target, &[], &body, "queue").await.with_context(||format!("Thread {} was created, but initial send failed; reuse this thread", target.device_id.as_ref().map(|d| format!("{d}/{id}")).unwrap_or(id)))?;
                }
                Ok(result)
            }
        }
    }
    async fn discovery(&self, operation: &str, query: Discovery) -> Result<Value> {
        let mut input = json!({"operation":operation,"provider":query.provider,"agentId":query.agent,"fromThreadId":self.from});
        if let Some(device) = query.device {
            input["deviceId"] = json!(device);
        }
        if let Some(workspace) = query.workspace {
            input["workspaceId"] = json!(workspace);
        }
        self.request(input).await
    }
    pub async fn transcript(&self, q: Transcript) -> Result<Value> {
        let mut input = json!({"operation":"transcript","limit":q.limit,"beforeTurnId":q.before_turn,"turnId":q.turn,"itemId":q.item,"view":q.view,"offset":q.offset,"textOffset":q.text_offset,"raw":q.raw});
        let target = self.target(&q.id, q.device.as_deref()).await?;
        target.apply(&mut input);
        let mut value = self.request(input).await?;
        if let Some(device) = &target.device_id {
            qualify_commands(&mut value, &target.thread_id, device);
        }
        Ok(value)
    }
    pub async fn preview(&self, command: PreviewCommand) -> Result<Value> {
        let mut input = preview_input(command);
        if input["operation"] == "previewShare" {
            let password = input["mode"] == "password";
            ensure!(
                password == (input["passwordStdin"] == true),
                "Use --password-stdin only and always with --mode password"
            );
            if password {
                let mut secret = String::new();
                std::io::stdin().take(259).read_to_string(&mut secret)?;
                ensure!(secret.len() <= 258, "Passphrase too long");
                input["password"] = json!(secret.trim_end_matches(['\r', '\n']));
            }
        }
        // Only a Supervisor without the operation needs updating; every other
        // refusal already says what is wrong.
        self.request(input).await.map_err(|error| {
            if format!("{error:#}").contains("unknown CLI operation") {
                error.context("This Supervisor has no CLI preview support; update it")
            } else {
                error
            }
        })
    }
    pub async fn device(&self, command: DeviceCommand) -> Result<Value> {
        let input = match command {
            DeviceCommand::List => json!({"operation":"devices"}),
            DeviceCommand::Access { enabled } => {
                let mut input = json!({"operation":"peerAccess"});
                if let Some(enabled) = enabled {
                    input["enabled"] = json!(enabled == "on");
                }
                input
            }
            DeviceCommand::Trust { device, reset } => {
                json!({"operation":"peerTrust","deviceId":device,"reset":reset})
            }
            DeviceCommand::Workspaces { device } => {
                json!({"operation":"workspaces","deviceId":device})
            }
            DeviceCommand::Projects => return self.device_projects().await,
        };
        self.request(input).await
    }
    pub async fn fs(&self, command: FsCommand) -> Result<Value> {
        let input = match command {
            FsCommand::Ls {
                device,
                workspace,
                path,
            } => {
                json!({"operation":"fsList","deviceId":device,"workspaceId":workspace,"path":path})
            }
            FsCommand::Get {
                device,
                workspace,
                path,
                out,
            } => {
                let out = out
                    .map(|p| -> Result<PathBuf> {
                        Ok(if p.is_absolute() {
                            p
                        } else {
                            std::env::current_dir()?.join(p)
                        })
                    })
                    .transpose()?;
                json!({"operation":"fsGet","deviceId":device,"workspaceId":workspace,"path":path,"out":out,"fromThreadId":self.from})
            }
        };
        self.request(input).await
    }
    pub async fn outbox(&self) -> Result<Value> {
        self.request(json!({"operation":"outbox"})).await
    }
}

#[derive(Args)]
pub struct Inbox {
    /// Defaults to the managed caller's Pockymoe identity.
    #[arg(long, global = true)]
    pub thread: Option<String>,
    #[command(subcommand)]
    pub command: Option<InboxCommand>,
}
#[derive(Subcommand)]
pub enum InboxCommand {
    /// List bounded previews. Reading never marks mail as acknowledged.
    List {
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long)]
        before: Option<String>,
        #[arg(long)]
        all: bool,
        /// Only mail from these threads (ids or names). Repeatable.
        #[arg(long = "from-thread", value_name = "ID_OR_NAME")]
        from_threads: Vec<String>,
        /// Only these kinds. Repeatable; include question while waiting on results.
        #[arg(long, value_parser=["result","question","status","task"])]
        kind: Vec<String>,
    },
    /// Read one message, expanding long text in bounded chunks.
    Read {
        id: String,
        #[arg(long, default_value_t = 0)]
        text_offset: u32,
    },
    /// Acknowledge messages after handling them; keep them accessible with list --all.
    Ack {
        #[arg(required=true,num_args=1..)]
        ids: Vec<String>,
    },
    /// Block until unacknowledged mail (optionally from given threads, of given
    /// kinds, or answering one message) is waiting, and return it with text
    /// inline. Stays in your turn without polling. With --wake, do not block:
    /// one turn reaches you when matching new mail arrives.
    #[command(after_long_help = r#"Rules:
  - Block here when you will act on the mail now; include --kind question while
    waiting on results so a producer that needs your answer can reach you.
  - To end your turn while you wait for mail, register --wake and say what you wait
    for. It fires once, on mail that arrives after you register it, from any device:
      pockymoe thread send DEVICE/THREAD_UUID --delivery queue --kind task \
        --subject 'Build on the Mac' --text-file task.txt --notify-on-complete
      pockymoe inbox wait --from-thread DEVICE/THREAD_UUID --kind result --kind question --wake
  - Wakes of both kinds share a limit of 3 pending per thread. Never poll instead.

More: pockymoe guide inbox"#)]
    Wait {
        /// Only mail from these threads (ids, names or DEVICE/THREAD_UUID). Repeatable.
        #[arg(long = "from-thread", value_name = "ID_OR_NAME")]
        from_threads: Vec<String>,
        /// Only these kinds (result, question, status, task). Repeatable.
        #[arg(long, value_parser=["result","question","status","task"])]
        kind: Vec<String>,
        /// Only replies to this message (`thread ask` prints its questionId).
        #[arg(long, value_name = "MESSAGE_ID")]
        in_reply_to: Option<String>,
        /// Ignore mail already waiting when the wait starts (always so with --wake).
        #[arg(long)]
        new: bool,
        /// Seconds to wait (max 1800). Keep it below your shell tool's own timeout.
        #[arg(long, default_value_t = 300)]
        timeout: u64,
        /// Do not block: queue one turn on yourself when matching new mail arrives,
        /// so you can end your turn now.
        #[arg(long, conflicts_with = "timeout")]
        wake: bool,
        /// With --wake: how long the wake waits before it is dropped with a status
        /// note in your inbox (default 86400, max 604800).
        #[arg(long, value_name = "SECONDS", requires = "wake")]
        expires_in: Option<u64>,
    },
}
impl Client {
    /// `thread ask`: one call on this device; for a thread on another device,
    /// the question goes through the relay and the answer is awaited here.
    async fn ask(
        &self,
        id: &str,
        subject: &str,
        text: String,
        timeout: u64,
        request_id: Option<String>,
    ) -> Result<Value> {
        let from = self.from.clone().context(
            "thread ask needs your thread identity; run it from a managed thread or pass --from ID",
        )?;
        let timeout = timeout.min(1800);
        let target = self.target(id, None).await?;
        let Some(device) = &target.device_id else {
            return self
                .request_for(json!({"operation":"ask","threadId":target.thread_id,"subject":subject,"text":text,"clientRequestId":request_id,"timeoutSeconds":timeout,"fromThreadId":from}), timeout)
                .await;
        };
        let mut send = json!({"operation":"send","text":text,"delivery":"inbox","kind":"question","subject":subject,"clientRequestId":request_id,"fromThreadId":from});
        target.apply(&mut send);
        let receipt = self.request(send).await?;
        let Some(question) = receipt["messageId"].as_str().map(str::to_owned) else {
            // Saved in the outbox: its message id is only known once delivered.
            return Ok(json!({"answered":false,"receipt":receipt,
                "next":format!("The question is queued for delivery to {device}. Wait for the answer with `pockymoe inbox wait --from-thread {device}/{} --kind result --wake` and end your turn, or block on the same command without --wake.", target.thread_id)}));
        };
        let waited = self.request_for(json!({"operation":"inboxWait","threadId":from,"inReplyTo":question,"timeoutSeconds":timeout}), timeout).await?;
        let reply = waited["messages"]
            .as_array()
            .and_then(|m| m.first())
            .cloned();
        let mut result = json!({"threadId":target.thread_id,"deviceId":device,"questionId":question,"promptDelivery":"passive","answered":reply.is_some(),"waitedSeconds":waited["waitedSeconds"]});
        match reply {
            Some(reply) => {
                result["next"] = json!(format!("Act on the answer. It is marked read, not acknowledged: `pockymoe inbox ack {}` once handled.", reply["id"].as_str().unwrap_or("MESSAGE_ID")));
                result["reply"] = reply;
            }
            None => {
                result["timedOut"] = json!(true);
                result["next"] = json!(format!("No answer yet; the question stays open on {device}. Wait again with `pockymoe inbox wait --in-reply-to {question}`, or register `pockymoe inbox wait --in-reply-to {question} --wake` and end your turn."));
            }
        }
        Ok(result)
    }

    pub async fn inbox(&self, args: Inbox) -> Result<Value> {
        let thread = args
            .thread
            .or_else(|| self.from.clone())
            .context("Current thread is unknown; pass --thread ID")?;
        let thread = self.id(&thread).await?;
        let mut input = match args.command.unwrap_or(InboxCommand::List {
            limit: 20,
            before: None,
            all: false,
            from_threads: vec![],
            kind: vec![],
        }) {
            InboxCommand::List {
                limit,
                before,
                all,
                from_threads,
                kind,
            } => {
                let mut from = Vec::new();
                for id in &from_threads {
                    from.push(match project_sender(id)? {
                        Some(sender) => sender,
                        None => self.id(id).await?,
                    });
                }
                json!({"operation":"inbox","limit":limit,"before":before,"all":all,"fromThreadIds":from,"kinds":kind})
            }
            InboxCommand::Read { id, text_offset } => {
                json!({"operation":"inboxRead","messageId":id,"textOffset":text_offset})
            }
            InboxCommand::Ack { ids } => json!({"operation":"inboxAck","messageIds":ids}),
            InboxCommand::Wait {
                from_threads,
                kind,
                in_reply_to,
                new,
                timeout,
                wake,
                expires_in,
            } => {
                let mut from = Vec::new();
                for id in &from_threads {
                    // Mail from another device carries the sender's thread UUID;
                    // project mail its namespaced sender, the message's replyTo.
                    from.push(match project_sender(id)? {
                        Some(sender) => sender,
                        None => self.target(id, None).await?.thread_id,
                    });
                }
                if wake {
                    return self.request(json!({"operation":"inboxWake","threadId":thread,"fromThreadIds":from,"kinds":kind,"inReplyTo":in_reply_to,"lifetimeSeconds":expires_in,"fromThreadId":self.from})).await;
                }
                let input = json!({"operation":"inboxWait","threadId":thread,"fromThreadIds":from,"kinds":kind,"inReplyTo":in_reply_to,"onlyNew":new,"timeoutSeconds":timeout});
                return self.request_for(input, timeout).await;
            }
        };
        input["threadId"] = json!(thread);
        self.request(input).await
    }
}

/// A task board shared by every thread in one lineage.
#[derive(Subcommand)]
pub enum TaskCommand {
    /// Add a task. Use --after for dependencies and --assign to give it to a delegate.
    Add {
        title: String,
        #[arg(long, conflicts_with = "detail_file")]
        detail: Option<String>,
        #[arg(long)]
        detail_file: Option<PathBuf>,
        /// Task numbers that must complete first. Repeatable or comma-separated.
        #[arg(long, value_delimiter = ',')]
        after: Vec<i64>,
        /// Thread id or name that should do it; it gets passive mail.
        #[arg(long)]
        assign: Option<String>,
    },
    /// Open tasks with owner, dependencies and whether each is ready.
    List {
        /// Include completed and failed tasks.
        #[arg(long)]
        all: bool,
    },
    /// One task with its detail and result.
    Show { number: i64 },
    /// Take a task: the given one, or the lowest ready one assigned to you or nobody.
    /// `claimed: null` with `finished: false` means work is only blocked; use --wait.
    Claim {
        number: Option<i64>,
        /// Block while pending tasks are blocked on in-progress work, until one
        /// becomes ready or the board is finished.
        #[arg(long)]
        wait: bool,
        /// Seconds to wait (max 1800). Keep it below your shell tool's own timeout.
        #[arg(long, default_value_t = 300, requires = "wait")]
        timeout: u64,
    },
    /// Finish a task you own or created. Its creator gets the result as mail, and
    /// dependents become ready.
    Done {
        number: i64,
        #[arg(long, conflicts_with = "result_file")]
        result: Option<String>,
        #[arg(long)]
        result_file: Option<PathBuf>,
        /// Record failure instead; dependents stay blocked.
        #[arg(long)]
        failed: bool,
    },
    /// Hand an in-progress task back to the pool.
    Release { number: i64 },
}

fn read_text(inline: Option<String>, file: Option<PathBuf>, limit: u64) -> Result<Option<String>> {
    Ok(match file {
        Some(path) if path.as_os_str() == "-" => {
            let mut s = String::new();
            std::io::stdin().take(limit).read_to_string(&mut s)?;
            Some(s)
        }
        Some(path) => Some(std::fs::read_to_string(path)?),
        None => inline,
    })
}

impl Client {
    pub async fn task(&self, command: TaskCommand) -> Result<Value> {
        let from = self
            .from
            .clone()
            .context("Current thread is unknown; tasks belong to a lineage, pass --from ID")?;
        let input = match command {
            TaskCommand::Add {
                title,
                detail,
                detail_file,
                after,
                assign,
            } => {
                let assign = match assign {
                    Some(a) => Some(self.id(&a).await?),
                    None => None,
                };
                json!({"operation":"taskAdd","title":title,"detail":read_text(detail,detail_file,65537)?,"after":after,"assignThreadId":assign})
            }
            TaskCommand::List { all } => json!({"operation":"taskList","all":all}),
            TaskCommand::Show { number } => json!({"operation":"taskShow","number":number}),
            TaskCommand::Claim {
                number,
                wait,
                timeout,
            } => {
                let input = json!({"operation":"taskClaim","number":number,"wait":wait,"timeoutSeconds":timeout,"fromThreadId":from});
                return self
                    .request_for(input, if wait { timeout } else { 0 })
                    .await;
            }
            TaskCommand::Done {
                number,
                result,
                result_file,
                failed,
            } => {
                json!({"operation":"taskDone","number":number,"result":read_text(result,result_file,65537)?,"failed":failed})
            }
            TaskCommand::Release { number } => json!({"operation":"taskRelease","number":number}),
        };
        let mut input = input;
        input["fromThreadId"] = json!(from);
        self.request(input).await
    }
}

fn preview_input(command: PreviewCommand) -> Value {
    match command {
        PreviewCommand::Create {
            port,
            label,
            path,
            origin,
            embed,
            no_embed,
        } => {
            // Absent keeps the mapping's setting.
            let embed = (embed || no_embed).then_some(embed);
            json!({"operation":"previewCreate","port":port,"label":label,"path":path,"originMode":origin,"embed":embed})
        }
        PreviewCommand::List => json!({"operation":"previewList"}),
        PreviewCommand::Share {
            target,
            mode,
            password_stdin,
        } => {
            json!({"operation":"previewShare","target":target,"mode":mode,"passwordStdin":password_stdin})
        }
        PreviewCommand::Show { target, path } => {
            json!({"operation":"previewShow","target":target,"path":path})
        }
        PreviewCommand::Check {
            target,
            path,
            websocket_path,
        } => {
            json!({"operation":"previewCheck","target":target,"path":path,"websocketPath":websocket_path})
        }
        PreviewCommand::Stop { target } => json!({"operation":"previewStop","target":target}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const THREAD: &str = "00000000-0000-0000-0000-000000000001";
    const RELAY_DEVICE: &str = "00000000-0000-0000-0000-000000000002";
    const HOST: &str = "00000000-0000-0000-0000-000000000003";

    #[test]
    fn preview_create_embed_is_set_cleared_or_left_to_the_mapping() {
        use clap::Parser;
        let input = |extra: &[&str]| {
            let mut args = vec!["pockymoe", "preview", "create", "--port", "4013"];
            args.extend_from_slice(extra);
            let crate::Commands::Preview { command } =
                crate::Cli::try_parse_from(args).unwrap().command
            else {
                panic!("preview expected")
            };
            preview_input(command)
        };
        assert_eq!(input(&[])["embed"], Value::Null);
        assert_eq!(input(&["--embed"])["embed"], true);
        assert_eq!(input(&["--no-embed"])["embed"], false);
        assert!(crate::Cli::try_parse_from([
            "pockymoe",
            "preview",
            "create",
            "--port",
            "4013",
            "--embed",
            "--no-embed"
        ])
        .is_err());
    }

    #[test]
    fn project_targets_name_a_device_and_a_thread_uuid_and_only_send_takes_them() {
        assert_eq!(
            project_target(&format!("project:Desk Top/{THREAD}")).unwrap(),
            Some(("Desk Top".into(), THREAD.into()))
        );
        assert_eq!(project_target(&format!("Desk/{THREAD}")).unwrap(), None);
        for bad in [
            "project:",
            "project:/x",
            "project:dev/not-a-uuid",
            "project:dev/a/b",
        ] {
            assert!(project_target(bad).is_err(), "{bad}");
        }
        // Inbox filters name a project sender as its replyTo.
        assert_eq!(
            project_sender(&format!("project:dev/{THREAD}")).unwrap(),
            Some(format!("project:dev/{THREAD}"))
        );
        assert_eq!(project_sender(THREAD).unwrap(), None);
        let error = parse_target(&format!("project:dev/{THREAD}"), None).unwrap_err();
        assert!(error.to_string().contains("only take `thread send`"));
    }

    #[test]
    fn peer_cli_parses_qualified_ids_urls_and_local_names() {
        assert_eq!(
            parse_target(THREAD, None).unwrap().unwrap(),
            ThreadTarget {
                thread_id: THREAD.into(),
                device_id: None
            }
        );
        assert_eq!(
            parse_target(THREAD, Some("Treer"))
                .unwrap()
                .unwrap()
                .device_id
                .as_deref(),
            Some("Treer")
        );
        for device in ["Treer", RELAY_DEVICE] {
            let target = parse_target(&format!("{device}/{THREAD}"), None)
                .unwrap()
                .unwrap();
            assert_eq!(target.thread_id, THREAD);
            assert_eq!(target.device_id.as_deref(), Some(device));
        }
        let target = parse_target(
            &format!(
                "https://remote.example/devices/{RELAY_DEVICE}/threads/{THREAD}?view=full#item"
            ),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(target.device_id.as_deref(), Some(RELAY_DEVICE));
        for local in ["reviewer", "self", "parent", "root"] {
            assert!(parse_target(local, None).unwrap().is_none());
            assert!(parse_target(local, Some("Treer")).is_err());
            assert!(parse_target(&format!("Treer/{local}"), None).is_err());
        }
        for invalid in [
            "/00000000-0000-0000-0000-000000000001",
            "Treer/a/b",
            "https://remote.example/threads/00000000-0000-0000-0000-000000000001",
        ] {
            assert!(parse_target(invalid, None).is_err(), "{invalid}");
        }
        assert!(parse_target(&format!("Treer/{THREAD}"), Some("Desktop")).is_err());
        assert!(parse_target(THREAD, Some("")).is_err());
    }

    #[test]
    fn peer_cli_identifies_relay_and_legacy_host_ids_as_this_device() {
        let info = json!({"deviceId":HOST,"relayDeviceId":RELAY_DEVICE,"deviceName":"Treer"});
        assert!(same_device(&info, RELAY_DEVICE));
        assert!(same_device(&info, HOST));
        assert!(!same_device(&info, THREAD));
        assert!(same_device(&json!({"deviceId":HOST}), HOST));
        assert!(!same_device(&json!({"deviceId":HOST}), RELAY_DEVICE));
    }

    async fn mock_client(responses: Vec<Value>) -> (Client, tokio::task::JoinHandle<Vec<Value>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = Vec::new();
                let (body_start, body_len) = loop {
                    let mut chunk = [0; 4096];
                    let count = stream.read(&mut chunk).await.unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&chunk[..count]);
                    if let Some(end) = bytes.windows(4).position(|p| p == b"\r\n\r\n") {
                        let headers = std::str::from_utf8(&bytes[..end]).unwrap();
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                let (key, value) = line.split_once(':')?;
                                key.eq_ignore_ascii_case("content-length")
                                    .then(|| value.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        break (end + 4, length);
                    }
                };
                while bytes.len() < body_start + body_len {
                    let mut chunk = [0; 4096];
                    let count = stream.read(&mut chunk).await.unwrap();
                    assert!(count > 0);
                    bytes.extend_from_slice(&chunk[..count]);
                }
                requests.push(
                    serde_json::from_slice(&bytes[body_start..body_start + body_len]).unwrap(),
                );
                let body = response.to_string();
                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                stream.write_all(response.as_bytes()).await.unwrap();
                stream.shutdown().await.unwrap();
            }
            requests
        });
        (
            Client {
                url,
                token: "test-token".into(),
                from: Some(THREAD.into()),
                http: reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(5))
                    .build()
                    .unwrap(),
            },
            task,
        )
    }

    #[tokio::test]
    async fn a_project_target_sends_one_inbox_message_from_the_calling_thread() {
        use clap::Parser;
        let (client, task) = mock_client(vec![json!({"delivery":"inbox"})]).await;
        let cli = crate::Cli::try_parse_from([
            "pockymoe",
            "thread",
            "send",
            &format!("project:Desk/{THREAD}"),
            "--text",
            "Is the schema final?",
            "--kind",
            "question",
            "--subject",
            "Schema",
        ])
        .unwrap();
        let crate::Commands::Thread { command } = cli.command else {
            panic!("expected thread")
        };
        client.thread(command).await.unwrap();
        let requests = task.await.unwrap();
        assert_eq!(requests.len(), 1, "no info or resolve round trip");
        let sent = &requests[0];
        assert_eq!(sent["operation"], "send");
        assert_eq!(sent["projectDeviceId"], "Desk");
        assert_eq!(sent["threadId"], THREAD);
        assert_eq!(sent["delivery"], "inbox");
        assert_eq!(sent["fromThreadId"], THREAD);
        assert_eq!(sent["kind"], "question");
        assert!(sent.get("deviceId").is_none());
        // Attachments and --device do not apply.
        let (client, _task) = mock_client(vec![]).await;
        let error = client
            .thread(ThreadCommand::Send {
                id: format!("project:Desk/{THREAD}"),
                device: None,
                attach: vec!["/tmp/x".into()],
                body: crate::Cli::try_parse_from([
                    "pockymoe", "thread", "send", "x", "--text", "t",
                ])
                .ok()
                .and_then(|c| match c.command {
                    crate::Commands::Thread {
                        command: ThreadCommand::Send { body, .. },
                    } => Some(body),
                    _ => None,
                })
                .unwrap(),
            })
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no attachments"));
    }

    #[tokio::test]
    async fn peer_cli_routes_local_web_urls_locally_and_remote_web_urls_by_device() {
        for (url_device, expected_device) in
            [(RELAY_DEVICE, None), (HOST, None), (THREAD, Some(THREAD))]
        {
            let (client, task) = mock_client(vec![
                json!({"deviceId":HOST,"relayDeviceId":RELAY_DEVICE}),
                json!({"threadId":THREAD}),
            ])
            .await;
            let url = format!("https://remote.example/devices/{url_device}/threads/{THREAD}");
            client
                .thread(ThreadCommand::Status {
                    id: url,
                    device: None,
                })
                .await
                .unwrap();
            let requests = task.await.unwrap();
            assert_eq!(requests[0]["operation"], "info");
            assert_eq!(requests[1]["operation"], "status");
            assert_eq!(requests[1]["threadId"], THREAD);
            assert_eq!(requests[1]["deviceId"].as_str(), expected_device);
        }
        let (client, task) =
            mock_client(vec![json!({"deviceId":HOST}), json!({"threadId":THREAD})]).await;
        client
            .thread(ThreadCommand::Show {
                id: format!("http://old.example/devices/{HOST}/threads/{THREAD}"),
                device: None,
            })
            .await
            .unwrap();
        assert!(task.await.unwrap()[1].get("deviceId").is_none());
    }

    #[tokio::test]
    async fn peer_cli_routes_device_qualified_ids_of_this_device_locally() {
        for (device, expected_device) in [
            (RELAY_DEVICE, None),
            (RELAY_DEVICE.to_uppercase().as_str(), None),
            (HOST, None),
            (THREAD, Some(THREAD)),
        ] {
            let (client, task) = mock_client(vec![
                json!({"deviceId":HOST,"relayDeviceId":RELAY_DEVICE}),
                json!({"threadId":THREAD}),
            ])
            .await;
            client
                .thread(ThreadCommand::Status {
                    id: format!("{device}/{THREAD}"),
                    device: None,
                })
                .await
                .unwrap();
            let requests = task.await.unwrap();
            assert_eq!(requests[0]["operation"], "info");
            assert_eq!(requests[1]["threadId"], THREAD);
            assert_eq!(requests[1]["deviceId"].as_str(), expected_device);
        }
        // An operation that only works locally accepts this device's qualified ID.
        let (client, task) = mock_client(vec![
            json!({"deviceId":HOST,"relayDeviceId":RELAY_DEVICE}),
            json!({"threads":[]}),
        ])
        .await;
        client
            .thread(ThreadCommand::Wait {
                ids: vec![format!("{RELAY_DEVICE}/{THREAD}")],
                any: false,
                timeout: 1,
                wake: false,
            })
            .await
            .unwrap();
        assert_eq!(task.await.unwrap()[1]["threadIds"], json!([THREAD]));
        // A bare UUID needs no device lookup.
        let (client, task) = mock_client(vec![json!({"threadId":THREAD})]).await;
        client
            .thread(ThreadCommand::Status {
                id: THREAD.into(),
                device: None,
            })
            .await
            .unwrap();
        assert_eq!(task.await.unwrap()[0]["operation"], "status");
    }

    fn summary_query(id: String) -> Transcript {
        Transcript {
            id,
            device: None,
            limit: None,
            before_turn: None,
            turn: None,
            item: None,
            view: Some("summary".into()),
            offset: 0,
            text_offset: 0,
            raw: false,
        }
    }

    #[tokio::test]
    async fn transcript_summary_forwards_the_view_and_qualifies_remote_continuations() {
        let turn = "turn-1";
        let reply = json!({
            "threadId": THREAD, "view": "summary",
            "turns": [{"id":turn,"messages":[{"role":"user","text":format!("pockymoe transcript {THREAD} --x")}],
                "overview": format!("pockymoe transcript {THREAD} --turn {turn} --view overview")}],
            "next": format!("pockymoe transcript {THREAD} --view summary --before-turn {turn} --limit 10"),
        });
        let (client, task) = mock_client(vec![
            json!({"deviceId":HOST,"relayDeviceId":RELAY_DEVICE}),
            reply.clone(),
        ])
        .await;
        let value = client
            .transcript(summary_query(format!("Desk Top/{THREAD}")))
            .await
            .unwrap();
        let requests = task.await.unwrap();
        assert_eq!(requests[1]["operation"], "transcript");
        assert_eq!(requests[1]["view"], "summary");
        assert_eq!(requests[1]["deviceId"], "Desk Top");
        assert!(requests[1]["limit"].is_null());
        assert_eq!(
            value["turns"][0]["overview"],
            format!("pockymoe transcript 'Desk Top/{THREAD}' --turn {turn} --view overview")
        );
        assert_eq!(
            value["next"],
            format!("pockymoe transcript 'Desk Top/{THREAD}' --view summary --before-turn {turn} --limit 10")
        );
        // Conversation text is never rewritten.
        assert_eq!(
            value["turns"][0]["messages"][0]["text"],
            format!("pockymoe transcript {THREAD} --x")
        );
        // On this device the commands stay as the Supervisor wrote them.
        let (client, task) = mock_client(vec![
            json!({"deviceId":HOST,"relayDeviceId":RELAY_DEVICE}),
            reply.clone(),
        ])
        .await;
        let value = client
            .transcript(summary_query(format!("{RELAY_DEVICE}/{THREAD}")))
            .await
            .unwrap();
        assert!(task.await.unwrap()[1].get("deviceId").is_none());
        assert_eq!(value, reply);
    }

    #[tokio::test]
    async fn a_task_without_a_timing_is_marked_so_a_busy_receiver_can_refuse_it() {
        for (now, after_turn, delivery, untimed) in [
            (false, false, "queue", true),
            (true, false, "direct", false),
            (false, true, "queue", false),
        ] {
            let (client, task) = mock_client(vec![json!({"delivery":"queued"})]).await;
            let body = Body {
                now,
                after_turn,
                delivery: None,
                notify_delivery: "inbox".into(),
                subject: None,
                kind: Some("task".into()),
                in_reply_to: None,
                interrupt_reason: None,
                topic_key: None,
                text: Some("use the other branch".into()),
                text_file: None,
                notify_on_complete: false,
                request_id: None,
                retry_failed: false,
            };
            client
                .thread(ThreadCommand::Send {
                    id: THREAD.into(),
                    device: None,
                    attach: vec![],
                    body,
                })
                .await
                .unwrap();
            let requests = task.await.unwrap();
            let sent = requests.last().unwrap();
            assert_eq!(sent["delivery"], delivery);
            assert_eq!(
                sent["timingUnspecified"].as_bool().unwrap_or(false),
                untimed
            );
        }
    }

    #[tokio::test]
    async fn peer_cli_keeps_remote_create_initial_prompt_on_the_selected_device() {
        let (client, task) = mock_client(vec![
            json!({"threadId":THREAD}),
            json!({"delivery":"queued"}),
        ])
        .await;
        let body = Body {
            now: false,
            after_turn: false,
            delivery: None,
            notify_delivery: "inbox".into(),
            subject: None,
            kind: None,
            in_reply_to: None,
            interrupt_reason: None,
            topic_key: None,
            text: Some("do the task".into()),
            text_file: None,
            notify_on_complete: true,
            request_id: Some("stable".into()),
            retry_failed: false,
        };
        let result = client
            .thread(ThreadCommand::Create {
                device: Some("Treer".into()),
                workspace: Some("remote-ws".into()),
                title: Some("Task".into()),
                provider: "acp".into(),
                agent: None,
                model: "default".into(),
                reasoning_effort: None,
                run_mode: None,
                template: None,
                name: None,
                role: None,
                worktree: false,
                worktree_branch: None,
                detach: false,
                body,
            })
            .await
            .unwrap();
        assert_eq!(result["send"]["delivery"], "queued");
        let requests = task.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["operation"], "create");
        assert_eq!(requests[0]["workspaceId"], "remote-ws");
        assert_eq!(requests[1]["operation"], "send");
        assert_eq!(requests[1]["delivery"], "queue");
        assert_eq!(requests[1]["kind"], "task");
        assert_eq!(requests[1]["subject"], "Task");
        assert_eq!(requests[1]["notifyOnComplete"], true);
        assert!(requests
            .iter()
            .all(|r| r["deviceId"] == "Treer" && r["fromThreadId"] == THREAD));
    }

    #[tokio::test]
    async fn detached_create_asks_for_an_independent_thread_and_queues_its_prompt() {
        let (client, task) = mock_client(vec![
            json!({"threadId":THREAD,"detached":true}),
            json!({"delivery":"queued"}),
        ])
        .await;
        let body = Body {
            now: false,
            after_turn: false,
            delivery: None,
            notify_delivery: "inbox".into(),
            subject: None,
            kind: None,
            in_reply_to: None,
            interrupt_reason: None,
            topic_key: None,
            text: Some("look after the release".into()),
            text_file: None,
            notify_on_complete: false,
            request_id: None,
            retry_failed: false,
        };
        let result = client
            .thread(ThreadCommand::Create {
                device: None,
                workspace: None,
                title: Some("Release".into()),
                provider: "acp".into(),
                agent: None,
                model: "default".into(),
                reasoning_effort: None,
                run_mode: None,
                template: None,
                name: None,
                role: None,
                worktree: false,
                worktree_branch: None,
                detach: true,
                body,
            })
            .await
            .unwrap();
        assert_eq!(result["send"]["delivery"], "queued");
        let requests = task.await.unwrap();
        assert_eq!(requests[0]["operation"], "create");
        assert_eq!(requests[0]["detach"], true);
        assert_eq!(requests[0]["fromThreadId"], THREAD);
        assert!(requests[0].get("approvalMode").is_none());
        assert_eq!(requests[1]["operation"], "send");
        assert_eq!(requests[1]["delivery"], "queue");
        assert_eq!(requests[1]["threadId"], THREAD);
    }
}
