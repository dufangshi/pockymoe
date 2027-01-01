//! Coordination over a lineage: names, roles, worktrees, close, tree, wait and wake.
//! Delegate wakes here are explicitly registered by the caller. Delayed unread
//! inbox reminders are handled separately by service::inbox_reminder.
use super::closing_message;
use crate::Supervisor;
use anyhow::{anyhow, bail, ensure, Result};
use pockymoe_protocol::{now_rfc3339, ThreadEventEnvelope};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use tokio::sync::broadcast;
use uuid::Uuid;

/// Options only an agent-created thread can carry.
#[derive(Default)]
pub struct AgentOptions {
    pub name: Option<String>,
    pub role: Option<RoleTemplate>,
    /// The device template the thread is created from; its preset prompt goes
    /// to the harness with the first task, however that task is sent.
    pub template: Option<super::TemplatePrompt>,
    pub run_mode: Option<String>,
    /// `Some(branch)` asks for an isolated git worktree; `Some(None)` names the
    /// branch after the agent.
    pub worktree: Option<Option<String>>,
    /// The worktree's directory and default branch name (`REPO.worktrees/NAME`,
    /// `agent/NAME`); defaults to `name`, else the thread id's first characters.
    pub worktree_name: Option<String>,
    /// The revision a new worktree branch starts from; defaults to `HEAD`.
    pub worktree_base: Option<String>,
    /// `thread create --detach`: the creating thread, recorded as
    /// `createdByThreadId`. The new thread has no parent and is its own root.
    pub detached_from: Option<String>,
    /// The ID the new thread gets, for a caller that records it before the
    /// thread exists (a thread batch). Must not belong to a thread already.
    pub thread_id: Option<String>,
}

pub struct RoleTemplate {
    pub name: String,
    pub description: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub agent: Option<String>,
    pub run_mode: Option<String>,
    pub instructions: String,
}

pub struct Worktree {
    pub path: PathBuf,
    pub branch: String,
}

/// Aliases resolved relative to the caller, so they cannot also be names.
const ALIASES: [&str; 3] = ["self", "parent", "root"];
pub(super) const MAX_WAIT: Duration = Duration::from_secs(1800);

pub fn validate_name(name: &str) -> Result<()> {
    let mut chars = name.chars();
    ensure!(
        chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && name.len() <= 32
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'),
        "name must match [a-z][a-z0-9_-]{{0,31}}"
    );
    ensure!(!ALIASES.contains(&name), "`{name}` is reserved");
    Ok(())
}

/// `.pockymoe/agents`, then `.remote-codex/agents` from before the rename, in
/// the workspace and then the home directory; the first definition of a name wins.
fn role_dirs(workspace: &Path) -> Vec<PathBuf> {
    let mut roots = vec![workspace.to_path_buf()];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home));
    }
    roots
        .iter()
        .flat_map(|root| {
            [
                root.join(".pockymoe/agents"),
                root.join(".remote-codex/agents"),
            ]
        })
        .collect()
}

/// `.pockymoe/agents/NAME.md` (or the pre-rename `.remote-codex/agents`) in the
/// workspace, then in the home directory.
/// Optional front matter sets `description`, `model`, `effort` and `agent`; the body
/// is prepended to the first prompt the thread runs.
pub fn load_role(workspace: &Path, name: &str) -> Result<RoleTemplate> {
    validate_name(name).map_err(|_| anyhow!("invalid role name `{name}`"))?;
    let text = role_dirs(workspace)
        .iter()
        .find_map(|dir| std::fs::read_to_string(dir.join(format!("{name}.md"))).ok())
        .ok_or_else(|| {
            anyhow!("role `{name}` not found; define .pockymoe/agents/{name}.md in the workspace or home directory, or list roles with `pockymoe thread roles`")
        })?;
    Ok(parse_role(name, &text))
}

fn parse_role(name: &str, text: &str) -> RoleTemplate {
    let mut role = RoleTemplate {
        name: name.into(),
        description: None,
        model: None,
        reasoning_effort: None,
        agent: None,
        run_mode: None,
        instructions: text.trim().into(),
    };
    let Some(rest) = text.strip_prefix("---\n") else {
        return role;
    };
    let Some((head, body)) = rest.split_once("\n---") else {
        return role;
    };
    for line in head.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = Some(value.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty());
        match key.trim() {
            "description" => role.description = value,
            "model" => role.model = value,
            "effort" | "reasoning_effort" | "reasoningEffort" => role.reasoning_effort = value,
            "agent" => role.agent = value,
            "runMode" | "run_mode" => role.run_mode = value,
            _ => {}
        }
    }
    role.instructions = body.trim().into();
    role
}

pub fn list_roles(workspace: &Path) -> Value {
    let mut seen = std::collections::BTreeMap::new();
    for dir in role_dirs(workspace) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|_| path.extension().is_some_and(|e| e == "md"))
            else {
                continue;
            };
            if seen.contains_key(name) || validate_name(name).is_err() {
                continue;
            }
            let role = parse_role(name, &std::fs::read_to_string(&path).unwrap_or_default());
            seen.insert(
                name.to_string(),
                json!({"name":name,"description":role.description,"model":role.model,"reasoningEffort":role.reasoning_effort,"agent":role.agent,"runMode":role.run_mode,"path":path}),
            );
        }
    }
    json!({"roles":seen.into_values().collect::<Vec<_>>()})
}

pub(crate) fn stage_role(conn: &Connection, thread: &str, role: &RoleTemplate) -> Result<()> {
    if role.instructions.is_empty() {
        return Ok(());
    }
    conn.execute(
        "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
        params![
            format!("cli:role:{thread}"),
            format!("[Pockymoe role: {}]\n{}", role.name, role.instructions)
        ],
    )?;
    Ok(())
}

pub(crate) fn take_role(state: &Supervisor, thread: &str) -> Option<String> {
    state
        .db
        .with(|c| {
            let key = format!("cli:role:{thread}");
            let text: Option<String> = c
                .query_row("SELECT value FROM kv WHERE key=?1", [&key], |r| r.get(0))
                .optional()?;
            if let Some(saved) = &text {
                c.execute(
                    "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
                    params![format!("handoff:role:{thread}"), saved],
                )?;
            }
            c.execute("DELETE FROM kv WHERE key=?1", [&key])?;
            Ok(text)
        })
        .ok()
        .flatten()
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    ensure!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A sibling `REPO.worktrees/SLUG` checkout of the workspace's HEAD. Sibling, not
/// nested, so the main checkout's own tooling never walks into it.
pub fn create_worktree(workspace: &Path, slug: &str, branch: Option<&str>) -> Result<Worktree> {
    create_worktree_from(workspace, slug, branch, None)
}

/// As `create_worktree`, with a new branch starting at `base` (default `HEAD`).
/// An existing branch is checked out as is, so a base does not apply to it.
pub fn create_worktree_from(
    workspace: &Path,
    slug: &str,
    branch: Option<&str>,
    base: Option<&str>,
) -> Result<Worktree> {
    let top = PathBuf::from(
        git(workspace, &["rev-parse", "--show-toplevel"])
            .map_err(|_| anyhow!("--worktree requires the workspace to be a git repository"))?,
    );
    let repo = top
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("workspace has no directory name"))?;
    let path = top
        .parent()
        .ok_or_else(|| anyhow!("workspace has no parent directory"))?
        .join(format!("{repo}.worktrees"))
        .join(slug);
    ensure!(
        !path.exists(),
        "worktree path {} already exists; pick another --name or remove it",
        path.display()
    );
    let exists = |b: &str| {
        git(
            &top,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{b}"),
            ],
        )
        .is_ok()
    };
    // A default branch left by an earlier delegate of the same name holds stale
    // work; start fresh rather than silently checking it out. An explicit branch
    // is checked out as is.
    let branch = match branch {
        Some(b) => b.to_owned(),
        None => {
            let mut candidate = format!("agent/{slug}");
            let mut n = 2;
            while exists(&candidate) {
                candidate = format!("agent/{slug}-{n}");
                n += 1;
            }
            candidate
        }
    };
    ensure!(
        !branch.starts_with('-') && git(&top, &["check-ref-format", "--branch", &branch]).is_ok(),
        "invalid branch name: {branch}"
    );
    let target = path.to_string_lossy().into_owned();
    if exists(&branch) {
        ensure!(
            base.is_none(),
            "branch {branch} already exists; leave the base empty to check it out as is"
        );
        git(&top, &["worktree", "add", &target, &branch])?;
    } else {
        let base = base.unwrap_or("HEAD");
        let commit = git(
            &top,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{base}^{{commit}}"),
            ],
        )
        .map_err(|_| anyhow!("base {base} is not a commit in this repository"))?;
        git(&top, &["worktree", "add", "-b", &branch, &target, &commit])?;
    }
    Ok(Worktree { path, branch })
}

pub fn remove_worktree(workspace: &Path, path: &Path) -> Result<()> {
    git(workspace, &["worktree", "remove", &path.to_string_lossy()])?;
    Ok(())
}

pub(crate) fn is_descendant(conn: &Connection, ancestor: &str, id: &str) -> Result<bool> {
    let mut current = id.to_string();
    for _ in 0..=crate::service::MAX_LINEAGE_DEPTH {
        let parent: Option<String> = conn
            .query_row(
                "SELECT parent_thread_id FROM threads WHERE id=?1",
                [&current],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        match parent {
            Some(p) if p == ancestor => return Ok(true),
            Some(p) => current = p,
            // Created for a thread on another device, or a delegate there.
            None => return super::remote::descends(conn, ancestor, &current),
        }
    }
    Ok(false)
}

/// Waits for the next thread update, or forever if the bus is gone (the caller's
/// timer still ends the wait).
async fn next_update(events: &mut broadcast::Receiver<ThreadEventEnvelope>) {
    loop {
        match events.recv().await {
            Ok(event) if event.event_type == "thread.updated" => return,
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => return,
            Err(broadcast::error::RecvError::Closed) => std::future::pending::<()>().await,
        }
    }
}

pub(crate) async fn pause(
    events: &mut broadcast::Receiver<ThreadEventEnvelope>,
    deadline: Instant,
) -> bool {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    tokio::select! {
        _ = next_update(events) => {}
        _ = tokio::time::sleep(left.min(Duration::from_secs(1))) => {}
    }
    true
}

/// A member's failing queue, as `member_state` judged it.
pub(super) struct MemberStall {
    /// The stall record when the member is `stalled`.
    pub record: Option<Value>,
    /// For a queued member whose queue keeps failing: how long until it
    /// counts as stalled.
    pub due: Option<Duration>,
}

pub fn clamp_wait(seconds: Option<u64>) -> Duration {
    Duration::from_secs(seconds.unwrap_or(300)).min(MAX_WAIT)
}

impl Supervisor {
    pub(super) fn root_of(&self, thread: &str) -> Result<String> {
        let t = self.get_thread(thread)?;
        Ok(t.root_thread_id.unwrap_or(t.id))
    }

    pub(crate) fn ensure_agent_name_free(&self, root: Option<&str>, name: &str) -> Result<()> {
        validate_name(name)?;
        ensure!(
            !super::remote::name_taken_elsewhere(name),
            "conflict: an open thread in this lineage is already named `{name}`; address it by name, or close it first"
        );
        let Some(root) = root else { return Ok(()) };
        let taken = if self
            .thread_host
            .get()
            .is_some_and(|h| h.reserve_closed_names())
        {
            self.list_threads(None, true)?.iter().any(|t| {
                t.root_thread_id.as_deref() == Some(root) && t.agent_name.as_deref() == Some(name)
            })
        } else {
            self.db.with(|c| {
            Ok(c.query_row(
                "SELECT 1 FROM threads WHERE root_thread_id=?1 AND agent_name=?2 AND closed_at IS NULL",
                params![root, name],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
                || super::remote::remote_names(c, root)?.iter().any(|n| n == name))
        })?
        };
        if taken
            && self
                .thread_host
                .get()
                .is_some_and(|h| h.reserve_closed_names())
        {
            bail!("conflict: thread name `{name}` is reserved in this lineage; reopen its thread or choose another name");
        }
        ensure!(
            !taken,
            "conflict: an open thread in this lineage is already named `{name}`; address it by name, or close it first"
        );
        Ok(())
    }

    /// UUID, `self`, `parent`, `root`, or the name of an open thread in the
    /// caller's lineage.
    pub fn resolve_agent(&self, caller: Option<&str>, target: &str) -> Result<String> {
        if let Ok(id) = Uuid::parse_str(target) {
            return Ok(id.to_string());
        }
        let caller = caller.ok_or_else(|| {
            anyhow!("`{target}` is not a thread id; names resolve only from a managed thread (or --from ID)")
        })?;
        let me = self.get_thread(caller)?;
        match target {
            "self" => return Ok(me.id),
            "parent" => {
                return me
                    .parent_thread_id
                    .ok_or_else(|| anyhow!("this thread has no parent"))
            }
            "root" => return Ok(me.root_thread_id.unwrap_or(me.id)),
            _ => {}
        }
        let root = me.root_thread_id.unwrap_or(me.id);
        if self
            .thread_host
            .get()
            .is_some_and(|h| h.reserve_closed_names())
        {
            let threads = self.list_threads(None, true)?;
            if let Some(thread) = threads.iter().find(|t| {
                t.root_thread_id.as_deref() == Some(&root)
                    && t.agent_name.as_deref() == Some(target)
            }) {
                return Ok(thread.id.clone());
            }
            bail!("no thread named `{target}` in this lineage");
        }
        self.db.with(|c| {
            if let Some(id) = c
                .query_row(
                    "SELECT id FROM threads WHERE root_thread_id=?1 AND agent_name=?2 AND closed_at IS NULL",
                    params![root, target],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                return Ok(id);
            }
            let mut stmt = c.prepare(
                "SELECT agent_name FROM threads WHERE root_thread_id=?1 AND agent_name IS NOT NULL AND closed_at IS NULL ORDER BY created_at",
            )?;
            let names = stmt
                .query_map([&root], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            bail!(
                "no open thread named `{target}` in this lineage (open names: {})",
                if names.is_empty() { "none".into() } else { names.join(", ") }
            )
        })
    }

    /// One thread's coordination state. `queued` and `running` are unsettled;
    /// `blocked` means a running turn waits on an approval, or on an answer to a
    /// `question` it mailed that nobody has acknowledged or replied to;
    /// `stalled` means its queue keeps failing to start. `outcome` says how the
    /// last turn ended (or why the thread needs attention now).
    pub(crate) async fn member_state(&self, id: &str) -> Result<Value> {
        Ok(self.member_state_detail(id).await?.0)
    }

    /// `member_state`, with what the worker needs to judge a wake on it.
    pub(super) async fn member_state_detail(&self, id: &str) -> Result<(Value, MemberStall)> {
        ensure!(
            self.thread_host.get().is_none_or(|h| h.visible(id)),
            "thread not found"
        );
        if let Some(remote) = self.remote_member_state(id)? {
            return Ok(remote);
        }
        let timers = self.interaction.timers();
        let (row, last, questions, stall, failures) = self.db.with(|c| {
            // One read transaction for all of it: a pending wake reads every
            // member each time one of them changes.
            let tx = c.unchecked_transaction()?;
            let c: &Connection = &tx;
            let row: (String, Option<String>, Option<String>, String, i64, i64, String) = c.query_row(
                "SELECT COALESCE(t.status,'idle'), t.agent_name, t.closed_at, t.title,
                        (SELECT COUNT(*) FROM thread_turns WHERE thread_id=t.id AND status='inProgress'),
                        (SELECT COUNT(*) FROM thread_pending_steers WHERE thread_id=t.id AND delivery='continuation'),
                        t.provider
                 FROM threads t WHERE t.id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            ).optional()?.ok_or_else(|| anyhow!("thread {id} not found"))?;
            let last: Option<(String, String, Option<String>, Option<String>)> = c
                .query_row(
                    "SELECT id,status,completed_at,error FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal DESC LIMIT 1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let last = match last {
                Some((turn, status, done, error)) => {
                    let message = if status == "inProgress" { None } else { closing_message(c, id, &turn)? };
                    let outcome = if matches!(status.as_str(), "inProgress" | "recovering") {
                        None
                    } else {
                        Some(super::coordination::turn_outcome(c, &turn, &status, error.as_deref())?)
                    };
                    Some((turn, status, done, message, outcome))
                }
                None => None,
            };
            let stall = super::coordination::stall_check(c, id, timers)?;
            let failures = super::coordination::consecutive_failures(c, id)?.0;
            // A passive question is invisible to the harness, but it is exactly the
            // moment a waiting parent must act, so surface it as blocking.
            let questions = {
                let mut stmt = c.prepare(super::inbox::OPEN_QUESTIONS)?;
                let questions = stmt
                    .query_map([id], |r| {
                        Ok(format!(
                            "question {} to {}: {}",
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(1)?
                        ))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                questions
            };
            tx.commit()?;
            Ok((row, last, questions, stall, failures))
        })?;
        let (status, name, closed, title, active, queued, provider) = row;
        let mut state = if closed.is_some() {
            "closed".to_string()
        } else if active > 0 || status == "running" {
            "running".into()
        } else if queued > 0 && status != "recovering" {
            "queued".into()
        } else {
            status
        };
        // Queued work that cannot start needs attention like a blocked turn.
        let (stall, stall_due) = match stall {
            super::coordination::StallCheck::Stalled(record) if state == "queued" => {
                (Some(record), None)
            }
            super::coordination::StallCheck::Pending(due) if state == "queued" => (None, Some(due)),
            _ => (None, None),
        };
        if stall.is_some() {
            state = "stalled".into();
        }
        let mut waiting_on = Vec::new();
        if state == "running" {
            let provider = serde_json::from_value(json!(provider))?;
            if let Ok(runtime) = self.runtime(provider) {
                waiting_on = runtime
                    .pending_requests(id)
                    .await
                    .into_iter()
                    .map(|r| r.title)
                    .collect();
            }
            waiting_on.extend(questions);
            if !waiting_on.is_empty() {
                state = "blocked".into();
            }
        }
        let settled = !matches!(state.as_str(), "running" | "queued" | "stalled");
        let last_outcome = last.as_ref().and_then(|l| l.4.clone());
        // What needs attention now wins over how the last turn ended.
        let outcome = match (&stall, state.as_str()) {
            (Some(stall), _) => json!({
                "kind": "stalled",
                "error": stall["error"],
                "failures": stall["failures"],
                "since": stall["since"],
            }),
            (None, "blocked") => json!({"kind":"blocked","waitingOn":waiting_on}),
            // Running: the last turn has not ended, so there is no outcome yet.
            _ => last_outcome.clone().unwrap_or(Value::Null),
        };
        let member = json!({
            "threadId": id,
            "name": name,
            "title": title,
            "state": state,
            "settled": settled,
            "waitingOn": if waiting_on.is_empty() { Value::Null } else { json!(waiting_on) },
            "outcome": outcome,
            "consecutiveFailures": failures,
            "lastTurn": last.map(|(turn, status, done, message, outcome)| json!({
                "turnId": turn, "status": status, "completedAt": done,
                "outcome": outcome,
                "closingMessage": message.map(|m| clip(&m, 4000)),
            })),
        });
        Ok((
            member,
            MemberStall {
                record: stall,
                due: stall_due,
            },
        ))
    }

    /// `wait_threads_for` nobody in particular: states only.
    pub async fn wait_threads(
        &self,
        ids: &[String],
        any: bool,
        timeout: Duration,
    ) -> Result<Value> {
        self.wait_threads_for(None, ids, any, timeout).await
    }

    /// Blocks until the threads settle (all, or any), one blocks on approval, or the
    /// timeout passes. Lets an orchestrator stay in its turn without polling.
    /// `caller` also gets what these threads asked and reported to it, so it
    /// need not look in its inbox, and no wake or notice says the same again.
    pub async fn wait_threads_for(
        &self,
        caller: Option<&str>,
        ids: &[String],
        any: bool,
        timeout: Duration,
    ) -> Result<Value> {
        ensure!(
            !ids.is_empty() && ids.len() <= 20,
            "wait for 1 to 20 threads"
        );
        let started = Instant::now();
        let deadline = started + timeout;
        let mut events = self.bus.subscribe();
        // Dropped after the caller's mail was taken below.
        let _waiting = caller.map(|caller| self.interaction.wait_on_threads(caller, ids));
        loop {
            let mut states = Vec::new();
            for id in ids {
                states.push(self.member_state(id).await?);
            }
            let settled = states.iter().filter(|s| s["settled"] == true).count();
            let blocked = states.iter().any(|s| s["state"] == "blocked");
            let stalled = states.iter().any(|s| s["state"] == "stalled");
            let done = if any {
                settled > 0
            } else {
                settled == ids.len()
            };
            if done || blocked || stalled || !pause(&mut events, deadline).await {
                let mut result = json!({
                    "done": done,
                    "allSettled": settled == ids.len(),
                    "blocked": blocked,
                    "stalled": stalled,
                    "timedOut": !done && !blocked && !stalled,
                    "waitedSeconds": started.elapsed().as_secs(),
                    "threads": states,
                    "next": if stalled {
                        super::coordination::STALLED_NEXT
                    } else if blocked {
                        "A delegate is blocked: answer its question (`questions` has its text and `answerCommand`) or resolve its approval, then wait again."
                    } else if done {
                        "Read results for earlier tasks and each settled thread's lastTurn.closingMessage; check artifacts before acting on them. Close delegates you no longer need with `pockymoe thread close NAME`."
                    } else {
                        "Still running. Wait again, or continue other work and check `pockymoe thread tree`."
                    },
                });
                if let Some(caller) = caller {
                    for (field, mail) in self
                        .db
                        .with(|c| super::waits::collect(c, caller, &states))?
                    {
                        result[field] = mail;
                    }
                }
                return Ok(result);
            }
        }
    }

    /// Lineage overview: every thread under the root with its state, unread mail,
    /// current task and worktree. Closed threads are hidden unless `all`.
    pub async fn agent_tree(&self, root: &str, all: bool) -> Result<Value> {
        let rows: Vec<(String, Option<String>, i64, Option<String>, Option<String>, Option<String>, String)> =
            self.db.with(|c| {
                let mut stmt = c.prepare(
                    "SELECT id, parent_thread_id, lineage_depth, agent_role, worktree_path, closed_at, updated_at
                     FROM threads WHERE id=?1 OR root_thread_id=?1 ORDER BY created_at",
                )?;
                let rows = stmt
                    .query_map([root], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                Ok(rows)
            })?;
        ensure!(!rows.is_empty(), "thread not found");
        // Depth-first so children print under their parent.
        let mut ordered = Vec::new();
        let mut stack = vec![rows[0].0.clone()];
        while let Some(id) = stack.pop() {
            ordered.push(id.clone());
            for row in rows.iter().rev().filter(|r| r.1.as_deref() == Some(&id)) {
                stack.push(row.0.clone());
            }
        }
        let tasks = self.task_counts(root)?;
        let mut threads = Vec::new();
        for id in ordered {
            let row = rows.iter().find(|r| r.0 == id).unwrap();
            if self.thread_host.get().is_some_and(|h| !h.visible(&id)) {
                continue;
            }
            if row.5.is_some() && !all {
                continue;
            }
            let mut state = self.member_state(&id).await?;
            if let Some(turn) = state["lastTurn"].as_object_mut() {
                turn.remove("closingMessage");
            }
            state["depth"] = json!(row.2);
            state["parentThreadId"] = json!(row.1);
            state["role"] = json!(row.3);
            state["worktreePath"] = json!(row.4);
            state["updatedAt"] = json!(row.6);
            let (unread, unacknowledged) = self.inbox_counts(&id)?;
            state["unreadMessages"] = json!(unread);
            state["unacknowledgedMessages"] = json!(unacknowledged);
            state["currentTask"] = self.current_task(root, &id)?;
            threads.push(state);
        }
        // Delegates on other devices, each under its parent when that is here.
        for mut remote in self.remote_tree(root, all)? {
            // A delegate of a delegate can be back on this device.
            if let Some(id) = remote["threadId"].as_str().map(str::to_owned) {
                if let Ok(thread) = self.get_thread(&id) {
                    let (depth, parent, device) = (
                        remote["depth"].clone(),
                        remote["parentThreadId"].clone(),
                        remote["parentDeviceId"].clone(),
                    );
                    remote = self.member_state(&id).await?;
                    if let Some(turn) = remote["lastTurn"].as_object_mut() {
                        turn.remove("closingMessage");
                    }
                    remote["depth"] = depth;
                    remote["parentThreadId"] = parent;
                    remote["parentDeviceId"] = device;
                    remote["worktreePath"] = json!(thread.worktree_path);
                }
            }
            // Below its parent and the rows that already hang there.
            let parent = threads
                .iter()
                .position(|t| t["threadId"] == remote["parentThreadId"]);
            let at = parent.map_or(threads.len(), |parent| {
                let depth = threads[parent]["depth"].as_i64();
                threads[parent + 1..]
                    .iter()
                    .position(|t| t["depth"].as_i64() <= depth)
                    .map_or(threads.len(), |below| parent + 1 + below)
            });
            threads.insert(at, remote);
        }
        Ok(json!({"rootThreadId": root, "threads": threads, "tasks": tasks}))
    }

    pub async fn lineage_tree(&self, caller: &str, all: bool) -> Result<Value> {
        let root = self.root_of(caller)?;
        self.agent_tree(&root, all).await
    }

    /// Closes a delegate: frees its slot and name, optionally removing its worktree.
    /// History is kept, and prompting it again reopens it.
    pub fn close_agent_thread(
        &self,
        caller: Option<&str>,
        id: &str,
        drop_worktree: bool,
    ) -> Result<Value> {
        let thread = self.get_thread(id)?;
        ensure!(
            thread.parent_thread_id.is_some()
                || self.db.with(|c| super::remote::lineage(c, id))?.is_some(),
            "only agent-created threads can be closed"
        );
        if let Some(caller) = caller.filter(|c| *c != id) {
            ensure!(
                self.db.with(|c| is_descendant(c, caller, id))?,
                "only an ancestor of a thread (or the thread itself) can close it"
            );
        }
        let queued: i64 = self.db.with(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM thread_pending_steers WHERE thread_id=?1",
                [id],
                |r| r.get(0),
            )?)
        })?;
        ensure!(
            thread.status != "running" && thread.active_turn_id.is_none() && queued == 0,
            "conflict: thread is still running or has queued work; wait for it (`pockymoe thread wait {id}`) before closing"
        );
        if let Some(host) = self.thread_host.get() {
            if drop_worktree {
                if let Some(path) = &thread.worktree_path {
                    ensure!(
                        git(Path::new(path), &["status", "--porcelain"])?.is_empty(),
                        "Commit or discard the worktree's changes first; the thread was not closed"
                    );
                }
            }
            host.before_close(&thread)?;
        }
        let mut removed = false;
        if drop_worktree {
            if let Some(path) = &thread.worktree_path {
                self.remove_configured_worktree(id, Path::new(path)).map_err(|e| {
                    anyhow!("{e}. Commit or discard the worktree's changes first; the thread was not closed")
                })?;
                removed = true;
            }
        }
        let now = now_rfc3339();
        self.db.with(|c| {
            c.execute(
                "UPDATE threads SET closed_at=?2, updated_at=?2, worktree_path=CASE WHEN ?3 THEN NULL ELSE worktree_path END WHERE id=?1",
                params![id, now, removed],
            )?;
            Ok(())
        })?;
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: id.into(),
            timestamp: now.clone(),
            payload: json!({"reason":"closed"}),
        });
        Ok(
            json!({"threadId":id,"name":thread.agent_name,"closedAt":now,"worktreeRemoved":removed,"worktreePath":if removed {None} else {thread.worktree_path}}),
        )
    }
}

/// Links a queued wake turn to the task turn that registered the wake.
pub(super) fn wake_task_context(
    tx: &Connection,
    caller: &str,
    pending: &str,
    registered: &Value,
    text: &str,
) -> Result<()> {
    if let Some(task) = registered["taskTurnId"].as_str() {
        if let Some(context) = crate::service::peer_work::context(tx, caller, task, text)? {
            tx.execute(
                "INSERT INTO kv(key,value) VALUES(?1,?2)",
                params![
                    format!("cli:peer-work:pending:{pending}"),
                    context.to_string()
                ],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.into();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}… [truncated]")
}
