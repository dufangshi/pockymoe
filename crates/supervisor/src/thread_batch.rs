//! `createBatch`: several threads, and optionally one task each, from one
//! request that can be repeated safely. Contract: docs/thread-interaction.md,
//! "Creating several threads at once".
//!
//! A ledger row (`thread-batch:CALLER:REQUEST_ID`) is written before anything
//! exists and after every step. A member's thread ID is in it before that
//! thread is created, so a retry after an interruption finds the thread
//! instead of creating another one. Task texts are not stored: the retry
//! brings them again, and a fingerprint proves it is the same request.
//!
//! Every member goes through the ordinary `createConfigured` and `send`
//! operations ([`Origin::create`], [`Origin::send`]), so lineage, templates,
//! isolation and delivery rules live there and not here.
use crate::{
    interaction::{self, CreatePlan},
    peer_api, peer_link,
};
use anyhow::{anyhow, ensure, Context, Result};
use pockymoe_protocol::now_rfc3339;
use pockymoe_runtime::interaction::remote::{current_delegation, with_delegation};
use pockymoe_runtime::{
    interaction::{validate_name, AgentRequester, RemoteSender, SendInput},
    service::{MAX_LINEAGE_DEPTH, MAX_OPEN_AGENT_THREADS},
    Supervisor,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::watch;
use uuid::Uuid;

const LEDGER: &str = "thread-batch:";
const LEDGER_DAYS: i64 = 30;
/// Below the 35 s a request to another device may take.
const MAX_REPLY_WAIT: u64 = 20;
const MAX_TEXT: usize = 256 * 1024;
/// How long a finished run answers late polls of the calls that waited on it.
const JOB_MEMORY: Duration = Duration::from_secs(600);

/// The request, apart from who sent it. Fields it does not know are ignored,
/// so they never change the fingerprint.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Batch {
    #[serde(skip_serializing)]
    client_request_id: String,
    /// One CLI invocation. Its polls only read; a new invocation with the same
    /// request ID also retries the members that failed.
    #[serde(skip_serializing)]
    attempt: Option<String>,
    /// Idle threads. Exactly one of `count` and `members`.
    count: Option<usize>,
    /// `{"name"?, "task"}` each, checked one by one.
    members: Option<Vec<Value>>,
    workspace_id: Option<String>,
    template: Option<String>,
    provider: Option<String>,
    agent_id: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    run_mode: Option<String>,
    role: Option<String>,
    approval_mode: Option<String>,
    #[serde(default)]
    worktree: bool,
    #[serde(default)]
    notify_on_complete: bool,
    // One thread only.
    name: Option<String>,
    title: Option<String>,
    worktree_branch: Option<String>,
    #[serde(default)]
    detach: bool,
}

impl Batch {
    /// Refuses a request that is wrong as a whole, before any side effect.
    fn parse(input: Value) -> Result<Self> {
        let batch: Self = serde_json::from_value(input).context("invalid createBatch request")?;
        let id = &batch.client_request_id;
        ensure!(
            !id.is_empty()
                && id.len() <= 96
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._:-".contains(c)),
            "a batch request ID (--request-id) is 1 to 96 letters, digits, '.', '_', ':' or '-'"
        );
        let size = match (batch.count, &batch.members) {
            (Some(count), None) => count,
            (None, Some(members)) => members.len(),
            _ => anyhow::bail!("a batch takes either count or members"),
        };
        let max = MAX_OPEN_AGENT_THREADS as usize;
        ensure!(
            (1..=max).contains(&size),
            "a batch creates 1 to {max} threads, not {size}"
        );
        ensure!(
            size == 1
                || (batch.name.is_none()
                    && batch.title.is_none()
                    && batch.worktree_branch.is_none()
                    && !batch.detach),
            "--name, --title, --worktree-branch and --detach are for a single thread; name batch members in the tasks file"
        );
        ensure!(
            !batch.detach || batch.name.is_none(),
            "--name addresses a thread within a lineage, and a detached thread starts its own; use --title"
        );
        ensure!(
            !batch.notify_on_complete || batch.members.is_some(),
            "completion notification requires a task"
        );
        Ok(batch)
    }

    fn size(&self) -> usize {
        self.count
            .unwrap_or_else(|| self.members.as_ref().map_or(0, Vec::len))
    }

    fn fingerprint(&self) -> Result<String> {
        Ok(hex::encode(Sha256::digest(serde_json::to_vec(self)?)))
    }

    fn task(&self, index: usize) -> Option<&str> {
        self.members.as_ref()?[index]["task"].as_str()
    }

    /// One entry's own name, or why the entry is unusable.
    fn entry_name(&self, index: usize) -> Result<Option<String>> {
        let Some(members) = &self.members else {
            return Ok(self.name.clone());
        };
        let entry = members[index]
            .as_object()
            .context("each entry must be an object with a task and an optional name")?;
        for (field, value) in entry {
            ensure!(
                matches!(field.as_str(), "name" | "task"),
                "unknown field `{field}`; an entry has name and task"
            );
            ensure!(
                value.is_string() || (field == "name" && value.is_null()),
                "`{field}` must be a string"
            );
        }
        let task = entry.get("task").and_then(Value::as_str).unwrap_or("");
        ensure!(!task.trim().is_empty(), "the task is empty");
        ensure!(task.len() <= MAX_TEXT, "the task is larger than 256 KiB");
        Ok(entry
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| self.name.clone()))
    }
}

/// Who asked: decides the ledger it may resume, the new threads' lineage and
/// the sender of their tasks.
#[derive(Clone)]
enum Origin {
    /// A thread's own credential, or the machine's with the thread it names.
    Local {
        caller: Option<String>,
        from: Option<String>,
    },
    /// Device and sender are verified before entering the batch. A managed
    /// delegation also has a verified lineage and shared admission budget.
    Peer(RemoteSender),
}

impl Origin {
    fn scope(&self) -> String {
        match self {
            Self::Local { from: Some(id), .. } => format!("thread:{id}"),
            Self::Local { .. } => "owner".into(),
            Self::Peer(sender) => format!(
                "peer:{}:{}",
                sender.device_id,
                sender.thread_id.as_deref().unwrap_or("local")
            ),
        }
    }

    /// The thread the new ones are addressed from, if they have a lineage.
    fn lineage(&self, batch: &Batch) -> Option<&str> {
        match self {
            Self::Local { from, .. } if !batch.detach => from.as_deref(),
            _ => None,
        }
    }

    async fn create(
        &self,
        state: &Arc<Supervisor>,
        mut input: Value,
        plan: CreatePlan,
    ) -> Result<Value> {
        input["operation"] = json!("createConfigured");
        match self {
            Self::Local { caller, from } => {
                input["fromThreadId"] = json!(from);
                interaction::run_planned(state, input, caller.clone(), plan).await
            }
            Self::Peer(sender) => {
                if current_delegation().is_none() {
                    input.as_object_mut().unwrap().remove("name");
                }
                let created = interaction::run_planned_from_peer(state, input, plan).await?;
                if let Some(id) = created["threadId"].as_str() {
                    peer_api::note_origin(state, id, sender)?;
                }
                Ok(created)
            }
        }
    }

    async fn send(
        &self,
        state: &Arc<Supervisor>,
        thread: &str,
        task: &str,
        key: String,
        notify: bool,
    ) -> Result<Value> {
        let mut input = json!({
            "operation": "send", "threadId": thread, "text": task, "delivery": "queue",
            "kind": "task", "clientRequestId": key, "notifyOnComplete": notify,
            "notifyDelivery": "inbox",
        });
        match self {
            Self::Local { caller, from } => {
                input["fromThreadId"] = json!(from);
                interaction::run_planned(state, input, caller.clone(), CreatePlan::default()).await
            }
            Self::Peer(sender) => {
                state.ensure_agent_reaches_thread(AgentRequester::Peer, thread)?;
                state.ensure_agent_drives(AgentRequester::Peer, thread)?;
                let body: SendInput = serde_json::from_value(input)?;
                state.send_to_thread_from_peer(thread, body, sender.clone())
            }
        }
    }

    /// How the requester addresses a member in its next command.
    fn target(&self, state: &Supervisor, member: &Member) -> Option<String> {
        let id = member.thread_id.as_ref()?;
        Some(match self {
            Self::Local { .. } => id.clone(),
            Self::Peer(_) => match peer_link::relay_identity(state) {
                Some(identity) => format!("{}/{id}", identity.device_id),
                None => id.clone(),
            },
        })
    }
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CreateStep {
    #[default]
    Pending,
    Creating,
    Created,
    Failed,
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum SendStep {
    /// An idle thread: it was given no task.
    #[default]
    None,
    Pending,
    Sending,
    Accepted,
    Failed,
    /// Its task failed earlier and the thread has since been used or closed.
    Skipped,
    /// The Supervisor stopped while sending and the outcome cannot be proven.
    Unknown,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Failure {
    /// `input`, `create` or `send`.
    stage: String,
    message: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Member {
    name: Option<String>,
    /// The name was generated here, so it may change until the thread exists.
    generated: bool,
    thread_id: Option<String>,
    create: CreateStep,
    send: SendStep,
    /// An earlier run stopped while creating it and may have left a worktree.
    interrupted: bool,
    created: Value,
    sent: Value,
    failure: Option<Failure>,
}

impl Member {
    fn fail(&mut self, stage: &str, error: impl std::fmt::Display) {
        let message = error.to_string();
        // The prefixes pick an HTTP status; they say nothing to the reader.
        let message = ["conflict: ", "forbidden: "]
            .iter()
            .find_map(|prefix| message.strip_prefix(prefix))
            .unwrap_or(&message);
        self.failure = Some(Failure {
            stage: stage.into(),
            message: message.to_owned(),
        });
    }
    fn settled(&self) -> bool {
        self.create == CreateStep::Created
            && matches!(self.send, SendStep::None | SendStep::Accepted)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Ledger {
    request_id: String,
    fingerprint: String,
    created_at: String,
    updated_at: String,
    /// Pin a shared revision once a thread exists, without copying its prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    template_digest: Option<String>,
    /// Every member was tried. Members may still have failed.
    complete: bool,
    members: Vec<Member>,
}

impl Ledger {
    fn load(state: &Supervisor, key: &str) -> Result<Option<Self>> {
        state
            .db
            .get_kv(key)?
            .map(|raw| serde_json::from_str(&raw).context("unreadable batch record"))
            .transpose()
    }
    fn save(&mut self, state: &Supervisor, key: &str) -> Result<()> {
        self.updated_at = now_rfc3339();
        state
            .db
            .set_kv(key, &serde_json::to_string(self)?)
            .context("could not record the batch's progress")
    }
}

/// Forgets batches nobody touched for [`LEDGER_DAYS`].
fn prune(state: &Supervisor) -> Result<()> {
    let before = (chrono::Utc::now() - chrono::Duration::days(LEDGER_DAYS))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    state.db.with(|conn| {
        conn.execute(
            "DELETE FROM kv WHERE key GLOB 'thread-batch:*' AND json_extract(value,'$.updatedAt') < ?1",
            [before],
        )?;
        Ok(())
    })
}

/// A run's outcome, once it has one.
type Done = watch::Receiver<Option<Result<(), String>>>;

/// One run of a batch. It is a task of its own, so a caller that times out or
/// disconnects does not cut a creation in half; repeated calls join it.
struct Job {
    fingerprint: String,
    /// Invocations that took part, and whether the batch existed before them.
    attempts: HashMap<String, bool>,
    done: Done,
    started: Instant,
}

impl Job {
    fn running(&self) -> bool {
        // A closed channel without a result is a run that panicked.
        self.done.borrow().is_none() && self.done.has_changed().is_ok()
    }
}

type Jobs = Mutex<HashMap<(PathBuf, String), Job>>;
static JOBS: OnceLock<Jobs> = OnceLock::new();

/// `createBatch` from this device's CLI.
pub(crate) async fn local(
    state: &Arc<Supervisor>,
    input: Value,
    caller: Option<String>,
) -> Result<Value> {
    // The same rule as `create`: a thread credential creates only as itself.
    let named = input["fromThreadId"].as_str().filter(|id| !id.is_empty());
    if let Some(caller) = &caller {
        ensure!(
            named.is_none_or(|from| from == caller),
            "forbidden: --from cannot override the authenticated caller for create"
        );
    }
    let from = caller.clone().or_else(|| named.map(str::to_owned));
    run(state, input, Origin::Local { caller, from }).await
}

/// `createBatch` from another device of the owner. The caller (`peer_api`) has
/// authenticated it and applied peer access and isolation.
pub(crate) async fn from_peer(
    state: &Arc<Supervisor>,
    input: Value,
    sender: RemoteSender,
) -> Result<Value> {
    ensure!(
        input["workspaceId"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "workspaceId required for remote create"
    );
    run(state, input, Origin::Peer(sender)).await
}

/// The caller's side of a batch on another device.
pub(crate) fn peer_reply(device: &str, reply: Result<Value>) -> Result<Value> {
    let mut reply = reply.map_err(|error| match error.downcast_ref() {
        Some(peer_link::PeerError::Remote { code, .. }) if code == "peer_operation_forbidden" => {
            anyhow!("device {device} runs a Pockymoe version without batch creation, so nothing was created. Update that device, or create its threads one at a time")
        }
        _ => error,
    })?;
    reply["deviceId"] = json!(device);
    Ok(reply)
}

async fn run(state: &Arc<Supervisor>, input: Value, origin: Origin) -> Result<Value> {
    let wait = input["waitSeconds"]
        .as_u64()
        .unwrap_or(MAX_REPLY_WAIT)
        .min(MAX_REPLY_WAIT);
    let batch = Batch::parse(input)?;
    let key = format!("{LEDGER}{}:{}", origin.scope(), batch.client_request_id);
    let (mut done, reused) = join_or_start(state, &key, &batch, &origin)?;
    let outcome = if wait == 0 {
        Ok(Ok(done.borrow_and_update().clone()))
    } else {
        // Owned: a borrow of the channel cannot be held across the awaits below.
        let finished = async { done.wait_for(Option::is_some).await.map(|o| (*o).clone()) };
        tokio::time::timeout(Duration::from_secs(wait), finished).await
    };
    let running = match outcome {
        Err(_) | Ok(Ok(None)) => true,
        Ok(Ok(Some(Err(message)))) => return Err(anyhow!(message)),
        Ok(Ok(Some(Ok(())))) => false,
        Ok(Err(_)) => anyhow::bail!(
            "the batch stopped unexpectedly; repeat it with --request-id {} to continue",
            batch.client_request_id
        ),
    };
    let ledger = Ledger::load(state, &key)?;
    Ok(report(state, &batch, &origin, ledger, running, reused).await)
}

/// Joins the run in progress, replays a finished batch, or starts a run.
fn join_or_start(
    state: &Arc<Supervisor>,
    key: &str,
    batch: &Batch,
    origin: &Origin,
) -> Result<(Done, bool)> {
    let fingerprint = batch.fingerprint()?;
    let same = |saved: &str| {
        ensure!(
            saved == fingerprint,
            "conflict: request ID {} was used for a different batch. Repeat the original input, or use a new request ID for a new batch",
            batch.client_request_id
        );
        Ok(())
    };
    let slot = (state.config.database_url.clone(), key.to_owned());
    let mut jobs = JOBS.get_or_init(Mutex::default).lock().unwrap();
    jobs.retain(|_, job| job.running() || job.started.elapsed() < JOB_MEMORY);
    if let Some(job) = jobs.get_mut(&slot) {
        let known = batch
            .attempt
            .as_ref()
            .and_then(|id| job.attempts.get(id).copied());
        if job.running() || known.is_some() {
            same(&job.fingerprint)?;
            if let (None, Some(id)) = (known, &batch.attempt) {
                job.attempts.insert(id.clone(), true);
            }
            return Ok((job.done.clone(), known.unwrap_or(true)));
        }
    }
    let ledger = Ledger::load(state, key)?;
    if let Some(ledger) = &ledger {
        same(&ledger.fingerprint)?;
        if ledger.complete
            && (batch.attempt.is_none() || ledger.members.iter().all(Member::settled))
        {
            return Ok((watch::channel(Some(Ok(()))).1, true));
        }
    }
    let reused = ledger.is_some();
    let (finish, done) = watch::channel(None);
    jobs.insert(
        slot,
        Job {
            fingerprint: fingerprint.clone(),
            attempts: batch
                .attempt
                .iter()
                .map(|id| (id.clone(), reused))
                .collect(),
            done: done.clone(),
            started: Instant::now(),
        },
    );
    let (state, key, batch, origin) =
        (state.clone(), key.to_owned(), batch.clone(), origin.clone());
    // A spawned task does not inherit Tokio task locals. Each member
    // must use the same verified parent, names and remaining slots.
    let delegation = current_delegation();
    tokio::spawn(async move {
        let future = execute(&state, &key, &batch, &origin, ledger, fingerprint);
        let result = match delegation {
            Some(grant) => with_delegation(grant, future).await,
            None => future.await,
        };
        let _ = finish.send(Some(result.map_err(|error| format!("{error:#}"))));
    });
    Ok((done, reused))
}

async fn execute(
    state: &Arc<Supervisor>,
    key: &str,
    batch: &Batch,
    origin: &Origin,
    ledger: Option<Ledger>,
    fingerprint: String,
) -> Result<()> {
    let fresh = ledger.is_none();
    let now = now_rfc3339();
    let mut ledger = ledger.unwrap_or_else(|| Ledger {
        request_id: batch.client_request_id.clone(),
        fingerprint,
        created_at: now.clone(),
        updated_at: now,
        template_digest: None,
        complete: false,
        members: vec![Member::default(); batch.size()],
    });
    for member in &mut ledger.members {
        recover(state, member);
    }
    validate(state, batch, origin, &mut ledger.members);
    let mut template = None;
    if ledger.members.iter().any(pending) {
        let locked = ledger
            .members
            .iter()
            .any(|m| m.create == CreateStep::Created);
        let checked = preflight(state, batch, origin).await.and_then(|saved| {
            let digest = saved.as_ref().map(|t| hex::encode(Sha256::digest(t.to_string())));
            ensure!(!locked || ledger.template_digest == digest,
                "template changed after part of this batch was created. Submit only the missing members under a new request ID");
            ledger.template_digest = digest;
            Ok(saved)
        });
        match checked {
            Ok(saved) => template = saved,
            // Nothing exists and nothing is recorded: once the cause is fixed,
            // the same request ID works.
            Err(error) if fresh => return Err(error),
            Err(error) => {
                for member in ledger.members.iter_mut().filter(|member| pending(member)) {
                    member.create = CreateStep::Failed;
                    member.fail("create", format!("{error:#}"));
                }
            }
        }
    }
    if let Err(error) = prune(state) {
        tracing::warn!(%error, "could not remove old thread batches");
    }
    ledger.complete = false;
    ledger.save(state, key)?;
    for index in 0..ledger.members.len() {
        if pending(&ledger.members[index]) {
            create_member(state, key, batch, origin, &mut ledger, index, &template).await?;
        }
        if ledger.members[index].create == CreateStep::Created {
            send_member(state, key, batch, origin, &mut ledger, index).await?;
        }
    }
    ledger.complete = true;
    ledger.save(state, key)
}

fn pending(member: &Member) -> bool {
    member.create == CreateStep::Pending
}

/// Settles what an interrupted run left open, and makes failed members
/// eligible again. A member whose thread exists never goes back.
fn recover(state: &Supervisor, member: &mut Member) {
    match member.create {
        CreateStep::Creating => {
            let existing = member
                .thread_id
                .as_deref()
                .and_then(|id| state.get_thread(id).ok());
            if let Some(thread) = existing {
                member.create = CreateStep::Created;
                member.created = json!({
                    "threadId": thread.id, "workspaceId": thread.workspace_id,
                    "worktreePath": thread.worktree_path, "provider": thread.provider,
                    "agentId": thread.agent_id, "harnessProtocol": thread.harness_protocol,
                    "model": thread.model, "reasoningEffort": thread.reasoning_effort,
                });
            } else {
                member.create = CreateStep::Pending;
                member.interrupted = true;
            }
        }
        CreateStep::Failed => {
            member.create = CreateStep::Pending;
            member.failure = None;
        }
        CreateStep::Pending | CreateStep::Created => {}
    }
}

/// Checks each entry that has no thread yet and settles its name. In file
/// order, so of two equal names the first usable entry keeps it.
fn validate(state: &Supervisor, batch: &Batch, origin: &Origin, members: &mut [Member]) {
    let lineage = origin.lineage(batch);
    let delegated = current_delegation();
    let free = |name: &str| {
        delegated.as_ref().is_none_or(|d| d.name_free(name))
            && match lineage {
                Some(from) => state.resolve_agent(Some(from), name).is_err(),
                None => true,
            }
    };
    let mut taken: HashSet<String> = members
        .iter()
        .filter(|member| member.create == CreateStep::Created)
        .filter_map(|member| member.name.clone())
        .collect();
    for (index, member) in members.iter_mut().enumerate() {
        if !pending(member) {
            continue;
        }
        let checked = batch.entry_name(index).and_then(|name| {
            if let Some(name) = &name {
                validate_name(name)?;
                ensure!(
                    !taken.contains(name),
                    "the name `{name}` is already used by an earlier entry"
                );
                ensure!(
                    free(name),
                    "an open thread in this lineage is already named `{name}`"
                );
            }
            Ok(name)
        });
        match checked {
            Ok(Some(name)) => {
                taken.insert(name.clone());
                member.name = Some(name);
                member.generated = false;
            }
            Ok(None) => member.generated = !batch.detach,
            Err(error) => {
                member.create = CreateStep::Failed;
                member.generated = false;
                // As written, so the caller recognizes its entry.
                member.name = batch.members.as_ref().and_then(|members| {
                    let name = members[index]["name"].as_str()?;
                    Some(name.chars().take(64).collect())
                });
                member.fail("input", error);
            }
        }
    }
    // After every explicit name is known, so a generated one never takes it.
    let base = name_base(state, batch);
    let mut number = 0;
    for member in members
        .iter_mut()
        .filter(|member| pending(member) && member.generated)
    {
        member.name = loop {
            number += 1;
            let name = format!("{base}-{number}");
            if !taken.contains(&name) && free(&name) {
                break Some(name);
            }
        };
    }
}

/// A template's name is for discovery. Generate addresses from the harness.
fn name_base(state: &Supervisor, batch: &Batch) -> String {
    let slug = |value: &str| {
        let mut slug = String::new();
        for c in value.chars() {
            if c.is_ascii_alphanumeric() {
                slug.push(c.to_ascii_lowercase());
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
        }
        slug.truncate(24);
        let slug = slug.trim_matches('-').to_owned();
        (slug.len() > 1 && slug.starts_with(|c: char| c.is_ascii_lowercase())).then_some(slug)
    };
    // `acp:codex` and `codex` are both codex.
    let harness = |agent: &str| slug(agent.rsplit(':').next().unwrap_or(agent));
    let template = batch.template.as_deref();
    template
        .and_then(|name| {
            let template = crate::thread_templates::resolve(state, name, None).ok()?;
            harness(json!(template)["agentId"].as_str()?)
        })
        .or_else(|| harness(batch.agent_id.as_deref()?))
        .unwrap_or_else(|| "agent".into())
}

/// What all members share: lineage depth, workspace, template, harness, model,
/// effort, role, and a repository for worktrees. Returns the template as read
/// now, which every member created in this run gets.
async fn preflight(
    state: &Arc<Supervisor>,
    batch: &Batch,
    origin: &Origin,
) -> Result<Option<Value>> {
    if let Some(from) = origin.lineage(batch) {
        ensure!(
            state.get_thread(from)?.lineage_depth < MAX_LINEAGE_DEPTH,
            "agent thread nesting is limited to {MAX_LINEAGE_DEPTH} levels; delegate from the root thread instead of chaining deeper"
        );
    }
    // Checked before the template is read, as `createConfigured` does.
    if let (
        Some(_),
        Origin::Local {
            caller: Some(caller),
            ..
        },
    ) = (&batch.template, origin)
    {
        state.ensure_owner_host_allowed(caller)?;
    }
    let template = batch
        .template
        .as_deref()
        .map(|name| {
            Ok::<_, anyhow::Error>(json!(crate::thread_templates::resolve(state, name, None)?))
        })
        .transpose()?;
    origin
        .create(
            state,
            create_input(batch, None),
            CreatePlan {
                check_only: true,
                template: template.clone(),
                ..Default::default()
            },
        )
        .await?;
    if batch.worktree {
        let workspace = match (&batch.workspace_id, origin) {
            (Some(id), _) => id.clone(),
            (
                None,
                Origin::Local {
                    from: Some(from), ..
                },
            ) => state.get_thread(from)?.workspace_id,
            _ => anyhow::bail!("workspaceId is required"),
        };
        let path = state.get_workspace(&workspace)?.abs_path;
        let inside = tokio::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .await
            .is_ok_and(|output| output.status.success());
        ensure!(
            inside,
            "--worktree requires the workspace to be a git repository"
        );
    }
    Ok(template)
}

/// A `createConfigured` request with the shared settings, for one member or
/// (`None`) for the check all of them share.
fn create_input(batch: &Batch, member: Option<&Member>) -> Value {
    let mut input = json!({
        "template": batch.template,
        "agentId": batch.agent_id,
        "model": batch.model.as_deref().unwrap_or("default"),
        "reasoningEffort": batch.reasoning_effort,
        "runMode": batch.run_mode,
        "role": batch.role,
        "worktree": batch.worktree,
        "worktreeBranch": batch.worktree_branch,
        "detach": batch.detach,
    });
    for (field, value) in [
        ("workspaceId", &batch.workspace_id),
        ("provider", &batch.provider),
        ("approvalMode", &batch.approval_mode),
    ] {
        if let Some(value) = value {
            input[field] = json!(value);
        }
    }
    if let Some(member) = member {
        input["name"] = json!(member.name);
    }
    input
}

/// An explicit title or address wins. Otherwise a task supplies the title,
/// and idle members use their generated address.
fn title(batch: &Batch, member: &Member) -> Option<String> {
    batch.title.clone().or_else(|| {
        if member.generated && batch.members.is_some() {
            None
        } else {
            member.name.clone()
        }
    })
}

async fn create_member(
    state: &Arc<Supervisor>,
    key: &str,
    batch: &Batch,
    origin: &Origin,
    ledger: &mut Ledger,
    index: usize,
    template: &Option<Value>,
) -> Result<()> {
    let member = &mut ledger.members[index];
    let id = member
        .thread_id
        .get_or_insert_with(|| Uuid::new_v4().to_string())
        .clone();
    member.create = CreateStep::Creating;
    // A generated name is free again once its thread closes, but that thread's
    // worktree may still be there; so may one of an interrupted run.
    let worktree_name = match &member.name {
        Some(name) if member.generated || member.interrupted => {
            Some(format!("{name}-{}", &id[..8]))
        }
        _ => None,
    };
    let mut input = create_input(batch, Some(member));
    input["title"] = json!(title(batch, member));
    ledger.save(state, key)?;
    let result = origin
        .create(
            state,
            input,
            CreatePlan {
                thread_id: Some(id.clone()),
                worktree_name,
                template: template.clone(),
                ..Default::default()
            },
        )
        .await;
    let member = &mut ledger.members[index];
    match result {
        Ok(created) => {
            member.create = CreateStep::Created;
            member.created = created;
        }
        // A late step failed, yet the thread is there: keep and report it.
        Err(error) if state.get_thread(&id).is_ok() => {
            member.create = CreateStep::Created;
            member.created = json!({"threadId": id, "warning": format!("{error:#}")});
        }
        Err(error) => {
            member.create = CreateStep::Failed;
            member.thread_id = None;
            member.fail("create", format!("{error:#}"));
        }
    }
    member.interrupted = false;
    if member.create == CreateStep::Created && batch.task(index).is_some() {
        member.send = SendStep::Pending;
    }
    ledger.save(state, key)
}

async fn send_member(
    state: &Arc<Supervisor>,
    key: &str,
    batch: &Batch,
    origin: &Origin,
    ledger: &mut Ledger,
    index: usize,
) -> Result<()> {
    let Some(task) = batch.task(index) else {
        return Ok(());
    };
    let member = &mut ledger.members[index];
    let id = member.thread_id.clone().context("member has no thread")?;
    let request = format!("batch:{}:{}", batch.client_request_id, index + 1);
    let before = member.send;
    if before == SendStep::Accepted {
        return Ok(());
    }
    match state.get_thread(&id) {
        Err(_) => {
            member.send = SendStep::Failed;
            member.fail("send", "its thread was deleted; use a new batch for it");
            return ledger.save(state, key);
        }
        Ok(thread) => {
            let seen = evidence(state, origin, &id, &request)?;
            let verdict = match before {
                // A delivery that was under way: look before sending again.
                // With its receipt still stored, sending returns that receipt.
                _ if seen.receipt => None,
                SendStep::None | SendStep::Sending | SendStep::Unknown if seen.used => {
                    Some(SendStep::Unknown)
                }
                // A delivery that was refused: the thread may have been put to
                // other use since, by someone who saw the failure.
                SendStep::Failed | SendStep::Skipped if seen.used || thread.closed_at.is_some() => {
                    Some(SendStep::Skipped)
                }
                _ => None,
            };
            if let Some(verdict) = verdict {
                member.send = verdict;
                match verdict {
                    SendStep::Accepted => member.failure = None,
                    SendStep::Skipped => member.fail(
                        "send",
                        "its task was not accepted, and the thread has been used or closed since; nothing more was sent",
                    ),
                    _ => member.fail(
                        "send",
                        "the thread has work but no matching receipt. Check it before sending again",
                    ),
                }
                return ledger.save(state, key);
            }
        }
    }
    member.send = SendStep::Sending;
    member.failure = None;
    ledger.save(state, key)?;
    let result = origin
        .send(state, &id, task, request, batch.notify_on_complete)
        .await;
    let member = &mut ledger.members[index];
    match result {
        Ok(receipt) => {
            member.send = SendStep::Accepted;
            member.sent = receipt;
        }
        Err(error) => {
            member.send = SendStep::Failed;
            member.fail("send", format!("{error:#}"));
        }
    }
    ledger.save(state, key)
}

struct Evidence {
    receipt: bool,
    used: bool,
}

/// The request receipt and enqueue are committed together. A missing receipt
/// on a used thread is ambiguous even when a prompt contains the exact text.
fn evidence(state: &Supervisor, origin: &Origin, thread: &str, request: &str) -> Result<Evidence> {
    let (from, remote) = match origin {
        Origin::Local { from, .. } => (from.as_deref(), None),
        Origin::Peer(sender) => (None, Some(sender)),
    };
    let key = pockymoe_runtime::interaction::send_receipt_key(thread, from, remote, request);
    state.db.with(|conn| {
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv WHERE key=?1),
                    EXISTS(SELECT 1 FROM thread_pending_steers WHERE thread_id=?2)
                    OR EXISTS(SELECT 1 FROM thread_turns WHERE thread_id=?2)",
            [&key, thread],
            |row| {
                Ok(Evidence {
                    receipt: row.get(0)?,
                    used: row.get(1)?,
                })
            },
        )?)
    })
}

/// What the caller sees: every member, what failed, and what it may do next.
async fn report(
    state: &Supervisor,
    batch: &Batch,
    origin: &Origin,
    ledger: Option<Ledger>,
    running: bool,
    reused: bool,
) -> Value {
    let request = &batch.client_request_id;
    let Some(ledger) = ledger else {
        // Still checking what the members share; nothing exists yet.
        return json!({
            "requestId": request, "complete": false, "reused": reused, "count": batch.size(),
            "members": [], "failed": [],
        });
    };
    let states = live_states(state, &ledger).await;
    let retry = format!("repeat the same command with --request-id {request}");
    let (mut members, mut failed) = (Vec::new(), Vec::new());
    let (mut created, mut accepted) = (0, 0);
    for (index, member) in ledger.members.iter().enumerate() {
        let target = origin.target(state, member);
        let exists = member.create == CreateStep::Created;
        created += usize::from(exists);
        accepted += usize::from(member.send == SendStep::Accepted);
        let create_status = match member.create {
            CreateStep::Creating if !running => "unknown",
            CreateStep::Pending | CreateStep::Creating => "pending",
            CreateStep::Created => "created",
            CreateStep::Failed => "failed",
        };
        let assigned = batch.members.is_some();
        let send_status = match member.send {
            SendStep::None if !assigned => "none",
            SendStep::None if member.create == CreateStep::Failed => "notSent",
            SendStep::None | SendStep::Pending => "pending",
            SendStep::Sending if running => "pending",
            SendStep::Sending | SendStep::Unknown => "unknown",
            SendStep::Accepted => "accepted",
            SendStep::Failed => "failed",
            SendStep::Skipped => "skipped",
        };
        let live = member.thread_id.as_ref().and_then(|id| states.get(id));
        let address = target.as_deref().unwrap_or_default();
        let next = match (&member.failure, member.send) {
            _ if running || create_status == "unknown" || create_status == "pending" => None,
            (Some(failure), _) if failure.stage == "input" => Some(
                "Correct this entry and submit it in a new batch of its own. If only the name was taken, close that thread and repeat this request.".to_owned(),
            ),
            (Some(failure), _) if failure.message.starts_with("template changed after") => {
                Some("Submit this member separately with the updated template and a new request ID.".to_owned())
            }
            (Some(failure), _) if failure.stage == "create" => {
                Some(format!("Fix the cause, then {retry}: only unfinished members are tried again."))
            }
            (Some(_), SendStep::Failed) if live.is_some() => Some(format!(
                "Its thread is kept. To send only this task again, {retry}, or run: pockymoe thread send {address} --task -"
            )),
            (Some(_), SendStep::Failed) => None,
            (Some(_), _) => Some(format!("Check it first: pockymoe transcript {address}")),
            (None, SendStep::None) => Some(format!(
                "Idle, with no task. Assign one: pockymoe thread send {address} --task \"...\""
            )),
            (None, _) => None,
        };
        let mut row = json!({
            "index": index + 1,
            "name": member.name,
            "threadId": if exists { member.thread_id.clone() } else { None },
            "createStatus": create_status,
            "sendStatus": send_status,
            "messageId": member.sent["messageId"],
            "state": live.map(|live| live["state"].clone())
                .or_else(|| exists.then(|| json!("deleted"))),
            "error": member.failure.as_ref().map(|failure| &failure.message),
            "next": next,
        });
        if let Some(target) = target.filter(|_| exists && matches!(origin, Origin::Peer(_))) {
            row["target"] = json!(target);
        }
        for field in [
            "worktreePath",
            "agentId",
            "harnessProtocol",
            "model",
            "reasoningEffort",
            "runMode",
            "detached",
            "reasoningEffortUnconfirmed",
            "warning",
        ] {
            if !member.created[field].is_null() {
                row[field] = member.created[field].clone();
            }
        }
        // Also names the question or approval a blocked member waits on.
        if let Some(outcome) = live.map(|live| &live["outcome"]) {
            if !outcome.is_null() {
                row["outcome"] = outcome.clone();
            }
        }
        if let Some(failure) = &member.failure {
            failed.push(json!({
                "index": index + 1, "name": member.name, "threadId": row["threadId"],
                "stage": failure.stage, "error": failure.message,
            }));
        }
        members.push(row);
    }
    let complete = ledger.complete && !running;
    json!({
        "requestId": request,
        "complete": complete,
        "reused": reused,
        "count": members.len(),
        "createdCount": created,
        "acceptedCount": accepted,
        "template": batch.template,
        "members": members,
        "next": if !complete {
            Some(format!("Not finished. To continue, {retry}."))
        } else if !failed.is_empty() {
            Some("Some members failed; the others are not affected. Follow each failed member's next.".to_owned())
        } else if accepted > 0 {
            Some(match origin {
                Origin::Local { .. } => "Collect results with pockymoe thread wait.",
                Origin::Peer(_) if current_delegation().is_some() => "Collect results with pockymoe thread wait NAME…",
                Origin::Peer(_) => "Accepted means queued, not done. Check a member with pockymoe thread status TARGET.",
            }.to_owned())
        } else {
            None
        },
        "failed": failed,
    })
}

/// Each created member's state now, by thread ID. A deleted thread has none.
async fn live_states(state: &Supervisor, ledger: &Ledger) -> HashMap<String, Value> {
    let mut states = HashMap::new();
    for member in &ledger.members {
        let Some(id) = member
            .thread_id
            .as_ref()
            .filter(|_| member.create == CreateStep::Created)
        else {
            continue;
        };
        if let Ok(found) = state
            .wait_threads(std::slice::from_ref(id), true, Duration::ZERO)
            .await
        {
            states.insert(id.clone(), found["threads"][0].clone());
        }
    }
    states
}
