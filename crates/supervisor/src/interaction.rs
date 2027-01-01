use super::http::{map_err, ApiErr};
use anyhow::Context;
use axum::{extract::State, Extension, Json};
use pockymoe_protocol::{CreateThreadInput, Provider, ThreadDto};
use pockymoe_runtime::{
    interaction::{
        clamp_ask_wait, clamp_wait, list_roles, load_role, AgentOptions, AgentRequester,
        MailFilter, SendInput, TranscriptQuery,
    },
    Supervisor,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Threads that are top-level from one workspace's point of view: the lineage
/// roots started there, and agent threads that work there for a conversation
/// started in another workspace. An agent thread folds into its topmost ancestor
/// in its own workspace, so one working where its root or an earlier ancestor
/// also works is not listed again. `threads` must hold every thread, of every
/// workspace, so ancestors can be found; their order is kept.
fn workspace_top_level(threads: Vec<ThreadDto>, workspace: &str) -> Vec<ThreadDto> {
    let by_id: HashMap<&str, &ThreadDto> = threads.iter().map(|t| (t.id.as_str(), t)).collect();
    let folded = |thread: &ThreadDto| {
        let shares_workspace = |id: &str| {
            by_id.get(id).is_some_and(|ancestor| {
                ancestor.id != thread.id && ancestor.workspace_id == thread.workspace_id
            })
        };
        let mut parent = thread.parent_thread_id.as_deref();
        // Lineages are at most a few levels deep; the bound only guards bad data.
        for _ in 0..16 {
            let Some(id) = parent else { break };
            if shares_workspace(id) {
                return true;
            }
            parent = by_id.get(id).and_then(|t| t.parent_thread_id.as_deref());
        }
        // A missing intermediate thread still leaves the root to fold into.
        thread
            .root_thread_id
            .as_deref()
            .is_some_and(shares_workspace)
    };
    let top: HashSet<String> = threads
        .iter()
        .filter(|t| t.workspace_id == workspace && !folded(t))
        .map(|t| t.id.clone())
        .collect();
    threads
        .into_iter()
        .filter(|t| top.contains(&t.id))
        .collect()
}

/// `thread send ID --in-reply-to MESSAGE_ID TEXT` sets `replyToSender`: the
/// answer may only go to the thread the message came from. `device` is the
/// target's device when it is another one.
pub(crate) fn ensure_reply_target(
    state: &Supervisor,
    caller: Option<&str>,
    input: &Value,
    device: Option<&str>,
    project: bool,
) -> anyhow::Result<()> {
    if input["replyToSender"] != true {
        return Ok(());
    }
    let me = caller
        .or_else(|| input["fromThreadId"].as_str().filter(|id| !id.is_empty()))
        .context("a reply needs the replying thread's identity; run it from a managed thread or pass --from ID")?;
    state.ensure_reply_to_sender(
        me,
        input["inReplyTo"]
            .as_str()
            .context("replyToSender requires inReplyTo")?,
        input["threadId"].as_str().context("threadId is required")?,
        device,
        project,
    )
}

/// Roles are looked up from the caller's workspace, or the default root.
fn caller_cwd(state: &Supervisor, from: Option<&str>) -> anyhow::Result<String> {
    Ok(match from {
        Some(from) => {
            state
                .get_workspace(&state.get_thread(from)?.workspace_id)?
                .abs_path
        }
        None => state.config.workspace_root.to_string_lossy().into_owned(),
    })
}

pub(crate) async fn command(
    State(state): State<Arc<Supervisor>>,
    Extension(caller): Extension<crate::auth::CliCaller>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    if input["operation"] == "outsideMcp" {
        return Ok(Json(
            crate::mcp::local(&state, &input, caller.0.as_deref())
                .await
                .map_err(map_err)?,
        ));
    }
    let input = crate::treer::messages::prepare_send(&state, caller.0.as_deref(), input)
        .map_err(map_err)?;
    if let Some(reply) = crate::peer_send::intercept(&state, caller.0.as_deref(), &input)
        .await
        .map_err(map_err)?
    {
        return Ok(Json(reply));
    }
    Ok(Json(run(&state, input, caller.0).await.map_err(map_err)?))
}

/// One local CLI operation.
pub(crate) async fn run(
    state: &Arc<Supervisor>,
    input: Value,
    caller: Option<String>,
) -> anyhow::Result<Value> {
    if input["operation"] == "outsideMcp" {
        return crate::mcp::local(state, &input, caller.as_deref()).await;
    }
    if input["operation"] == "createBatch" {
        return crate::thread_batch::local(state, input, caller).await;
    }
    run_planned(state, input, caller, CreatePlan::default()).await
}

/// How one `create` runs for a thread batch (`thread_batch.rs`). Set by the
/// Supervisor only; no request can carry it.
#[derive(Clone, Default)]
pub(crate) struct CreatePlan {
    /// Validate everything the members share, then stop before creating.
    pub check_only: bool,
    /// The ID the batch recorded for this thread.
    pub thread_id: Option<String>,
    pub worktree_name: Option<String>,
    /// The template as the batch read it, so every member gets one revision.
    pub template: Option<Value>,
}

/// `run` for one member of a batch.
pub(crate) async fn run_planned(
    state: &Arc<Supervisor>,
    input: Value,
    caller: Option<String>,
    plan: CreatePlan,
) -> anyhow::Result<Value> {
    let selected = caller.as_deref().or_else(|| input["threadId"].as_str());
    let host = selected.map(|id| state.environments.host_process_context(id));
    pockymoe_runtime::execution::host_process::scope(
        host,
        // This dispatcher includes all CLI operations. Keep its largest future
        // off the task stack, including when a peer creates a whole batch.
        Box::pin(run_as(state, input, caller, false, plan)),
    )
    .await
}

/// The read/create subset for requests from other devices, after `peer_api`
/// removed the caller's `fromThreadId`.
pub(crate) async fn run_from_peer(state: &Arc<Supervisor>, input: Value) -> anyhow::Result<Value> {
    Box::pin(run_as(state, input, None, true, CreatePlan::default())).await
}

/// `run_from_peer` for one member of a batch.
pub(crate) async fn run_planned_from_peer(
    state: &Arc<Supervisor>,
    input: Value,
    plan: CreatePlan,
) -> anyhow::Result<Value> {
    Box::pin(run_as(state, input, None, true, plan)).await
}

/// Who an operation acts for, for agent isolation. The machine's own credential
/// is the owner; a thread credential is that thread.
pub(crate) fn requester(caller: Option<&str>, peer: bool) -> AgentRequester<'_> {
    match caller {
        _ if peer => AgentRequester::Peer,
        Some(thread) => AgentRequester::Thread(thread),
        None => AgentRequester::Owner,
    }
}

async fn run_as(
    state: &Arc<Supervisor>,
    input: Value,
    caller: Option<String>,
    peer: bool,
    plan: CreatePlan,
) -> anyhow::Result<Value> {
    crate::host_policy::require_command(state, &input)?;
    let requester = requester(caller.as_deref(), peer);
    let reach = |thread: &str| state.ensure_agent_reaches_thread(requester, thread);
    // Delivering to, asking, stopping or ending a thread also follows the
    // profile driving rule.
    let drive = |thread: &str| {
        reach(thread)?;
        state.ensure_agent_drives(requester, thread)
    };
    let id = input.get("threadId").and_then(Value::as_str).unwrap_or("");
    // An empty id (an empty `POCKYMOE_THREAD_ID`) names no thread: treat it
    // as omitted rather than as a claim to be someone else.
    let from = input["fromThreadId"].as_str().filter(|id| !id.is_empty());
    let me = || from.context("this command needs the caller's thread identity; pass --from ID");
    let number = || input["number"].as_i64().context("task number required");
    let all = input["all"] == true;
    let wait = clamp_wait(input["timeoutSeconds"].as_u64());
    match input.get("operation").and_then(Value::as_str).unwrap_or("") {
        "harnessSwitch" | "harnessPreview" => {
            anyhow::ensure!(
                caller.is_none() && !peer,
                "forbidden: harness switching requires the owner's machine CLI credential"
            );
            reach(id)?;
            let target = serde_json::from_value(input["target"].clone())?;
            if input["operation"] == "harnessPreview" {
                Ok(serde_json::to_value(
                    state.preview_harness_switch(id, &target)?,
                )?)
            } else {
                Ok(serde_json::to_value(
                    state.switch_thread_harness(id, target).await?,
                )?)
            }
        }
        "sandboxConnections" | "sandboxCreate" | "sandboxList" | "sandboxStatus"
        | "sandboxShow" | "sandboxStart" | "sandboxStop" | "sandboxRebuild" | "sandboxDelete" => {
            crate::environments::cli(state, &input, caller.as_deref(), peer).await
        }
        "previewCreate"
        | "previewList"
        | "previewCheck"
        | "previewShow"
        | "previewStop"
        | "previewShare"
        | "previewCreateLongTerm"
        | "previewGrant"
        | "previewPromote"
        | "previewRebind" => {
            // Another device may look, and reserve an address that ends by
            // itself; what guests reach and what stays is decided here.
            anyhow::ensure!(
                !peer
                    || !matches!(
                        input["operation"].as_str(),
                        Some(
                            "previewShare"
                                | "previewCreateLongTerm"
                                | "previewGrant"
                                | "previewPromote"
                                | "previewRebind"
                        )
                    ),
                "Sharing and long-term mappings require a local credential"
            );
            // Only the authenticated credential names the thread, never `fromThreadId`.
            crate::preview_cli::run(state, &input, caller.as_deref()).await
        }
        "automationCreate" | "automationPreview" | "automationList" | "automationShow"
        | "automationRuns" | "automationPause" | "automationResume" | "automationCancel"
        | "automationRun" | "commandRun" | "commandShow" => {
            crate::automations::cli(state, &input, requester).await
        }
        "sourceControl" => {
            anyhow::ensure!(
                !peer,
                "forbidden: source control requires a local credential"
            );
            reach(id)?;
            if let Some(caller) = caller.as_deref() {
                anyhow::ensure!(
                    caller == id && from.is_none_or(|from| from == caller),
                    "forbidden: source-control operation must use the authenticated thread"
                );
            }
            let action = input["action"]
                .as_str()
                .context("source-control action required")?;
            let mut scoped = input.clone();
            scoped["agentCaller"] = json!(caller.is_some());
            if action == "review" {
                return state.source_review_action(id, &scoped).await;
            }
            state.source_control_action(id, action, scoped).await
        }
        "fileSuggest" | "filePublish" | "dockLink" | "threadRewind" | "worktreeCreate"
        | "worktreeList" | "worktreeCurrent" | "worktreeShow" | "worktreeAdopt" | "worktreeUse"
        | "worktreeRemove" => {
            anyhow::ensure!(
                !peer,
                "forbidden: worktree management requires a local credential"
            );
            reach(id)?;
            if let Some(caller) = caller.as_deref() {
                anyhow::ensure!(
                    caller == id && from.is_none_or(|from| from == caller),
                    "forbidden: worktree operation must use the authenticated thread"
                );
            }
            crate::worktrees::cli(state, input.clone()).await
        }
        "pluginList" | "pluginInstall" | "pluginUpdate" | "pluginRemove" | "pluginEnable"
        | "pluginRun" | "pluginRuns" | "workspaceEnsure" | "mcpList" | "mcpSet" | "mcpRemove" => {
            // Installing runs code: only the machine's own credential, never a
            // thread or peer.
            anyhow::ensure!(
                matches!(requester, AgentRequester::Owner),
                "Only the computer's owner can manage plugins or MCP servers"
            );
            crate::plugins::cli(state, &input).await
        }
        // Model calls spend the owner's upstream keys: a thread reaches only the
        // connections the owner opened to agents, a peer none.
        "modelList" | "modelEnv" | "modelComplete" => {
            crate::model_proxy::cli(state, &input, requester).await
        }
        "modelCatalog" => crate::model_catalog::run(state, &input, requester).await,
        // Calling a connection never includes changing one: management is the
        // owner's, or a local thread's once the owner allowed it.
        "modelTest" | "modelManagement" | "modelCreate" | "modelUpdate" | "modelDelete"
        | "modelAccess" | "modelSync" => crate::model_admin::cli(state, &input, requester).await,
        // Plane work items through the Plane plugin: reading its index, and
        // creating items and comments with its key behind a separate switch.
        // The owner, or a local thread once the owner allows it; never a
        // shared thread or a peer.
        "planeQuery" | "planeShow" | "planeCreate" | "planeComment" => {
            crate::plane_cli::cli(state, &input, requester).await
        }
        // Read-only, from this device's verified records; a thread sees only
        // the projects its own workspace is in.
        "deviceProjects" | "projectList" | "projectShow" => {
            crate::projects::cli::run(state, &input, caller.as_deref(), peer)
        }
        "info" => {
            let identity = crate::peer_link::relay_identity(state);
            Ok(
                json!({"hostMode":state.config.host_mode,"hostCapabilities":state.host_capabilities,"deviceId":state.db.host_id,"relayDeviceId":identity.as_ref().map(|i| &i.device_id),"deviceName":identity.as_ref().map(|i| &i.device_name)}),
            )
        }
        // Recovery for a forgotten local passcode needs the machine owner's own
        // CLI credentials; a thread's scoped token cannot change it.
        "passcodeStatus" | "passcodeOff" => {
            anyhow::ensure!(
                caller.is_none(),
                "Only the computer's owner can change the passcode"
            );
            if input["operation"] == "passcodeOff" {
                crate::auth::set_passcode(state, None)?;
            }
            Ok(json!({"passcode": crate::auth::local_passcode(state).is_some()}))
        }
        "skill" => Ok(json!({
            "version": pockymoe_protocol::APP_VERSION,
            "text": crate::treer::messages::interaction_text(state, pockymoe_protocol::THREAD_INTERACTION_SKILL),
        })),
        "guide" => {
            let topic = input["topic"].as_str().context("guide topic required")?;
            let (_, _, text) = pockymoe_protocol::THREAD_INTERACTION_GUIDES
                .iter()
                .find(|(name, _, _)| *name == topic)
                .context("unknown guide topic")?;
            Ok(json!({"text":crate::treer::messages::interaction_text(state,text)}))
        }
        "list" => {
            let group = input["groupId"].as_str().map(str::to_owned);
            // Drilling into a group, or asking for --all, needs every row; the
            // default listing keeps to lineage roots so a fan-out stays collapsed.
            // A workspace's listing also has the agent threads working there for
            // a conversation started elsewhere: there, they are top-level.
            let include_all =
                group.is_some() || input["includeAgentThreads"].as_bool() == Some(true);
            let workspace = input.get("workspaceId").and_then(Value::as_str);
            let mut threads = match workspace {
                Some(workspace) if !include_all => {
                    workspace_top_level(state.list_threads(None, true)?, workspace)
                }
                _ => state.list_threads(workspace, include_all)?,
            };
            if let Some(group) = &group {
                threads.retain(|t| t.root_thread_id.as_deref() == Some(group.as_str()));
            }
            threads.retain(|t| state.agent_reaches_workspace(requester, &t.workspace_id));
            // A side chat belongs to its thread's page, not to listings.
            threads.retain(|t| t.side_of_thread_id.is_none());
            let limit = input["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
            Ok(
                json!({"threads":threads.iter().take(limit).map(|t|json!({"id":t.id,"name":t.agent_name,"title":t.title,"workspaceId":t.workspace_id,"provider":t.provider,"agentId":t.agent_id,"harnessProtocol":t.harness_protocol,"model":t.model,"status":t.status,"updatedAt":t.updated_at,"parentThreadId":t.parent_thread_id,"rootThreadId":t.root_thread_id,"createdByThreadId":t.created_by_thread_id,"agentThreadCount":t.descendant_count,"closedAt":t.closed_at})).collect::<Vec<_>>(),"totalCount":threads.len()}),
            )
        }
        "show" | "status" => {
            reach(id)?;
            state.interaction_status(id).await
        }
        "delete" => {
            let caller = caller.clone().ok_or_else(|| anyhow::anyhow!(
                    "forbidden: deletion requires a managed thread credential; reconnect the parent session to obtain one"
                ))?;
            anyhow::ensure!(
                input["fromThreadId"]
                    .as_str()
                    .is_none_or(|from| from == caller),
                "forbidden: --from cannot override the authenticated parent for deletion"
            );
            drive(id)?;
            let served = crate::ports::served_by_thread(state, id).await;
            anyhow::ensure!(
                served.is_empty() || input["stopPreviewServers"] == true,
                "{}",
                crate::ports::serving_previews_refusal("delete", &served)
            );
            let mut deleted = state.delete_child_thread(&caller, id).await?;
            if !served.is_empty() {
                deleted["stoppedPreviewServers"] = json!(served);
            }
            Ok(deleted)
        }
        "send" => {
            drive(id)?;
            ensure_reply_target(state, caller.as_deref(), &input, None, false)?;
            let mut body = serde_json::from_value::<SendInput>(input.clone())?;
            if let Some(caller) = &caller {
                anyhow::ensure!(
                    body.from_thread_id
                        .as_deref()
                        .is_none_or(|from| from == caller),
                    "forbidden: --from cannot override the authenticated caller for peer sends"
                );
                // Omitting attribution must not bypass the peer delivery policy.
                body.from_thread_id = Some(caller.clone());
            }
            // A thread's own credential is subject to the failure breaker; the
            // owner (machine credential, Web) never is.
            let agent = caller.is_some();
            let send = move |state: &Supervisor, id: &str, body| {
                if agent {
                    state.send_to_thread_as_agent(id, body)
                } else {
                    state.send_to_thread(id, body)
                }
            };
            let mut receipt = if state.config.treer_enabled {
                let state = state.clone();
                let id = id.to_owned();
                // A Treer prompt can return through this hub's AIS endpoint. Keep
                // the HTTP executor free while the synchronous transport waits.
                tokio::task::spawn_blocking(move || send(&state, &id, body)).await??
            } else {
                send(state, id, body)?
            };
            state.settle_steer(id, &mut receipt).await;
            Ok(receipt)
        }
        // A thread stops and unqueues only under itself, and only its own
        // messages; the machine's credential acts for the owner. Never a peer.
        "stop" | "queueList" | "queueRemove" => {
            anyhow::ensure!(
                !peer,
                "forbidden: stopping a thread or changing its queue requires a local credential"
            );
            drive(id)?;
            if let Some(caller) = caller.as_deref() {
                anyhow::ensure!(
                    from.is_none_or(|from| from == caller),
                    "forbidden: --from cannot override the authenticated caller"
                );
                state.ensure_delegate_of(caller, id)?;
            }
            match input["operation"].as_str() {
                Some("queueList") => state.queued_messages(id, caller.as_deref()),
                Some("queueRemove") => {
                    state
                        .remove_queued_messages(
                            id,
                            &strings(&input["messageIds"]),
                            all,
                            caller.as_deref(),
                        )
                        .await
                }
                _ => {
                    let reason = input["reason"].as_str();
                    anyhow::ensure!(
                        caller.is_none() || reason.is_some(),
                        "stopping a delegate requires a reason (--reason): what is wrong with what it is doing"
                    );
                    state
                        .stop_thread_for_agent(
                            id,
                            reason,
                            input["clearQueue"] == true,
                            caller.as_deref(),
                        )
                        .await
                }
            }
        }
        "resolve" => {
            Ok(json!({"threadId":state.resolve_agent(from, input["name"].as_str().unwrap_or(""))?}))
        }
        "tree" => match input["rootThreadId"].as_str() {
            Some(root) => {
                reach(root)?;
                state.agent_tree(root, all).await
            }
            None => {
                state
                    .lineage_tree(from.context("tree needs a thread; pass --from ID")?, all)
                    .await
            }
        },
        "wait" => {
            let threads = strings(&input["threadIds"]);
            threads.iter().try_for_each(|thread| reach(thread))?;
            // With an identity it also returns what these threads asked and
            // mailed the caller, marked as shown.
            let me = caller
                .as_deref()
                .or(from.filter(|from| !peer && state.get_thread(from).is_ok()));
            state
                .wait_threads_for(me, &threads, input["any"] == true, wait)
                .await
        }
        "wake" => {
            let threads = strings(&input["threadIds"]);
            threads.iter().try_for_each(|thread| reach(thread))?;
            state
                .wake_or_report(from.context("wake needs the caller's identity")?, &threads)
                .await
        }
        "wakes" => {
            // A thread lists and cancels only its own wakes.
            let me = caller.as_deref().or(from).context(
                "wakes needs the caller's identity; run it from a managed thread or pass --from ID",
            )?;
            anyhow::ensure!(
                caller
                    .as_deref()
                    .is_none_or(|c| from.is_none_or(|f| f == c)),
                "forbidden: --from cannot override the authenticated caller for wakes"
            );
            state.manage_wakes(me, &strings(&input["cancel"]), input["cancelAll"] == true)
        }
        "close" => {
            // Like delete: a managed thread's own credential decides who is closing.
            anyhow::ensure!(
                caller
                    .as_deref()
                    .is_none_or(|c| from.is_none_or(|f| f == c)),
                "forbidden: --from cannot override the authenticated caller for close"
            );
            drive(id)?;
            // Closing ends the delegate's whole process tree, including a dev
            // server whose preview link the caller may be about to hand over.
            let served = crate::ports::served_by_thread(state, id).await;
            anyhow::ensure!(
                served.is_empty() || input["stopPreviewServers"] == true,
                "{}",
                crate::ports::serving_previews_refusal("close", &served)
            );
            let mut closed = state
                .close_agent_thread_releasing(
                    caller.as_deref().or(from),
                    id,
                    input["removeWorktree"] == true,
                )
                .await?;
            if !served.is_empty() {
                closed["stoppedPreviewServers"] = json!(served);
            }
            Ok(closed)
        }
        "roles" => Ok(list_roles(Path::new(&caller_cwd(state, from)?))),
        "inboxWait" | "inboxWake" => {
            reach(id)?;
            let filter = MailFilter {
                from_thread_ids: strings(&input["fromThreadIds"]),
                kinds: strings(&input["kinds"]),
                in_reply_to: input["inReplyTo"].as_str().map(str::to_owned),
            };
            if input["operation"] == "inboxWait" {
                return state
                    .inbox_wait_matching(id, &filter, input["onlyNew"] == true, wait)
                    .await;
            }
            // A wake continues the thread that registers it, in its own inbox.
            let me = caller.as_deref().or(from).context(
                "a mail wake needs the caller's identity; run it from a managed thread or pass --from ID",
            )?;
            anyhow::ensure!(
                me == id && from.is_none_or(|from| from == me),
                "forbidden: a mail wake watches only your own inbox"
            );
            let lifetime = input["lifetimeSeconds"]
                .as_u64()
                .map(std::time::Duration::from_secs);
            if input["onlyNew"] == true {
                state.register_mail_wake(me, &filter, lifetime)
            } else {
                state.mail_wake_or_report(me, &filter, lifetime)
            }
        }
        "ask" => {
            drive(id)?;
            let asker = caller.as_deref().or(from).context(
                "thread ask needs the asking thread's identity; run it from a managed thread or pass --from ID",
            )?;
            anyhow::ensure!(
                from.is_none_or(|from| from == asker),
                "forbidden: --from cannot override the authenticated caller"
            );
            let subject = input["subject"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .context("thread ask requires --subject")?;
            let text = input["text"]
                .as_str()
                .context("thread ask requires --text or --text-file")?;
            state
                .ask_thread(
                    id,
                    asker,
                    subject,
                    text.to_owned(),
                    input["clientRequestId"].as_str().map(str::to_owned),
                    clamp_ask_wait(input["timeoutSeconds"].as_u64()),
                    caller.is_some(),
                )
                .await
        }
        "taskAdd" => {
            if let Some(assignee) = input["assignThreadId"].as_str() {
                reach(assignee)?;
            }
            state.task_add(
                me()?,
                input["title"].as_str().unwrap_or(""),
                input["detail"].as_str(),
                &input["after"]
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
                    .unwrap_or_default(),
                input["assignThreadId"].as_str(),
            )
        }
        "taskList" => state.task_list(me()?, all),
        "taskShow" => state.task_show(me()?, number()?),
        "taskClaim" if input["wait"] == true => {
            state
                .task_claim_wait(me()?, input["number"].as_i64(), wait)
                .await
        }
        "taskClaim" => state.task_claim(me()?, input["number"].as_i64()),
        "taskDone" => state.task_done(
            me()?,
            number()?,
            input["result"].as_str(),
            input["failed"] == true,
        ),
        "taskRelease" => state.task_release(me()?, number()?),
        operation @ ("inbox" | "inboxRead" | "inboxAck") => {
            reach(id)?;
            match operation {
                "inbox" => state.inbox_list(id, &input),
                "inboxRead" => state.inbox_read(id, &input),
                _ => state.inbox_ack(id, &input),
            }
        }
        "transcript" => {
            reach(id)?;
            state.sync_claude_scheduled_history(id).await?;
            state.transcript(
                id,
                &serde_json::from_value::<TranscriptQuery>(input.clone())?,
            )
        }
        "backends" => Ok(serde_json::to_value(state.backends())?),
        "templates" | "templateCreate" | "templateUpdate" | "templateDelete" | "templateSync" => {
            if let Some(caller) = caller.as_deref() {
                state.ensure_owner_host_allowed(caller)?;
            }
            if input["operation"] == "templates" {
                return crate::thread_templates::list(state);
            }
            anyhow::ensure!(!peer, "forbidden: edit templates locally");
            crate::thread_templates::command(state, &input, caller.as_deref().or(from)).await
        }
        "agents" | "models" | "modes" | "capabilities" => {
            let provider = serde_json::from_value::<Provider>(
                input.get("provider").cloned().unwrap_or(json!("acp")),
            )?;
            let profile_thread = caller.as_deref().or(from);
            let cwd = if let Some(workspace) = input["workspaceId"].as_str() {
                state.ensure_agent_reaches_workspace(requester, workspace)?;
                state.get_workspace(workspace)?.abs_path
            } else if let Some(thread) = profile_thread {
                state
                    .get_workspace(&state.get_thread(thread)?.workspace_id)?
                    .abs_path
            } else {
                state.config.workspace_root.to_string_lossy().into_owned()
            };
            // Web installation records contain local paths, commands and raw
            // errors. Only return the fields needed to choose a harness.
            if input["operation"] == "agents" {
                let agents = state
                    .with_thread_profile(profile_thread, state.list_agents(provider))
                    .await?;
                let choices: Vec<_> = agents.into_iter().filter(|agent| !agent.hidden).map(|agent| {
                    let details = agent.acp_agent.unwrap_or_default();
                    json!({"id": agent.id, "displayName": agent.display_name,
                           "availability": details["availability"], "connectionStatus": details["connectionStatus"]})
                }).collect();
                return Ok(json!({"agents": choices}));
            }
            // Models as the calling thread's profile sees them.
            if input["operation"] != "models" {
                return state
                    .with_thread_profile(
                        profile_thread,
                        crate::thread_templates::discovery(
                            state,
                            provider,
                            input["agentId"].as_str(),
                            &cwd,
                            input["operation"] == "capabilities",
                        ),
                    )
                    .await;
            }
            Ok(serde_json::to_value(
                state
                    .with_thread_profile(
                        profile_thread,
                        state.list_models(provider, input["agentId"].as_str(), Some(&cwd)),
                    )
                    .await?,
            )?)
        }
        "create" | "createConfigured" => {
            // A thread credential creates only as itself, like every other
            // operation: an omitted --from is the caller (never a top-level
            // thread that escapes the lineage caps), and a different one is
            // refused. The machine credential acts for the owner and may name any
            // thread, or none.
            let from = match caller.as_deref() {
                Some(caller) => {
                    anyhow::ensure!(
                        from.is_none_or(|from| from == caller),
                        "forbidden: --from cannot override the authenticated caller for create"
                    );
                    Some(caller.to_owned())
                }
                None => from.map(str::to_owned),
            };
            let mut input = input;
            let template: Option<String> = serde_json::from_value(input["template"].clone())?;
            let template = if let Some(name) = &template {
                if let Some(caller) = caller.as_deref() {
                    state.ensure_owner_host_allowed(caller)?;
                }
                anyhow::ensure!(
                    input["role"].is_null(),
                    "choose either a template or a role"
                );
                let revision = input["templateRevision"].as_u64();
                let template = match &plan.template {
                    Some(saved) => serde_json::from_value(saved.clone())?,
                    None => crate::thread_templates::resolve(state, name, revision)?,
                };
                template.apply(&mut input);
                Some(template)
            } else {
                None
            };
            let mut run_mode: Option<String> = serde_json::from_value(input["runMode"].clone())?;
            let mut detached_from = None;
            if input["detach"] == true {
                let creator = from.context(
                    "--detach needs the creating thread's identity; run it from a managed thread or pass --from ID",
                )?;
                anyhow::ensure!(
                    input["name"].is_null(),
                    "--name addresses a thread within a lineage, and a detached thread starts its own; use --title and address it by its thread id"
                );
                let creator_thread = state.get_thread(&creator)?;
                // Its own root: no parent, so no lineage caps, tree entry or
                // ancestor control. The workspace defaults to the creator's (and
                // is still checked below); the approval mode is not inherited.
                input["parentThreadId"] = Value::Null;
                if input.get("workspaceId").is_none() {
                    input["workspaceId"] = json!(creator_thread.workspace_id);
                }
                detached_from = Some(creator);
            } else if let Some(from) = from {
                let caller = state.get_thread(&from)?;
                // Record who asked, so the new thread groups under its lineage root
                // instead of appearing as another top-level entry in the workspace.
                input["parentThreadId"] = json!(from);
                if input.get("workspaceId").is_none() {
                    input["workspaceId"] = json!(caller.workspace_id);
                }
            }
            if let Some(workspace) = input["workspaceId"].as_str() {
                state.ensure_agent_reaches_workspace(requester, workspace)?;
            }
            let name = input["name"].as_str().map(str::to_owned);
            let role_name = input["role"].as_str().map(str::to_owned);
            let worktree = (input["worktree"] == true || input["worktreeBranch"].is_string())
                .then(|| input["worktreeBranch"].as_str().map(str::to_owned));
            let mut create: CreateThreadInput = serde_json::from_value(input)?;
            let cwd = state.get_workspace(&create.workspace_id)?.abs_path;
            // A role supplies defaults; anything the caller set explicitly wins.
            let role = role_name
                .map(|r| load_role(Path::new(&cwd), &r))
                .transpose()?;
            if let Some(role) = &role {
                if create.model == "default" {
                    if let Some(model) = &role.model {
                        create.model = model.clone();
                    }
                }
                if create.reasoning_effort.is_none() {
                    create.reasoning_effort = role.reasoning_effort.clone();
                }
                if create.agent_id.is_none() {
                    create.agent_id = role.agent.clone();
                }
                run_mode = run_mode.or_else(|| role.run_mode.clone());
            }
            let provider = create.provider.unwrap_or_else(|| state.default_provider());
            if let Some(mode) = &run_mode {
                anyhow::ensure!(
                    !mode.trim().is_empty()
                        && provider == Provider::Acp
                        && create.agent_id.as_deref() == Some("deepseek"),
                    "run mode requires DSH (--agent deepseek) and a mode ID"
                );
            }
            // Validated against the models of the profile the new thread
            // inherits from its creator.
            let creator = create
                .parent_thread_id
                .clone()
                .or_else(|| detached_from.clone());
            let models = state
                .with_thread_profile(
                    creator.as_deref(),
                    state.list_models(provider, create.agent_id.as_deref(), Some(&cwd)),
                )
                .await;
            if let Some(template) = &template {
                crate::thread_templates::ensure_usable(
                    state,
                    creator.as_deref(),
                    Path::new(&cwd),
                    template,
                    &models,
                )
                .await?;
            }
            let models = models?;
            let model = models
                .iter()
                .find(|m| m.id == create.model || m.model == create.model);
            anyhow::ensure!(
                create.model == "default" || model.is_some(),
                "model not available; choose a selectionId from `pockymoe model list --agent <agent>`"
            );
            // Discovery only knows a model's efforts once a session on it
            // reported them. A model that lists efforts must include this one;
            // one that lists none (unknown) takes it like the UI would, and
            // its harness applies or refuses it when the session starts.
            let mut effort_unconfirmed = false;
            if let Some(effort) = create.reasoning_effort.as_deref() {
                crate::thread_templates::validate_effort(effort)?;
                let known = model
                    .map(|m| m.supported_reasoning_efforts.as_slice())
                    .unwrap_or_default();
                if known.is_empty() {
                    effort_unconfirmed = true;
                } else {
                    anyhow::ensure!(
                        known.iter().any(|e| e.reasoning_effort == effort),
                        "reasoning effort {effort} not available for this model; it offers {}",
                        known
                            .iter()
                            .map(|e| e.reasoning_effort.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
            if plan.check_only {
                return Ok(json!({"checked":true}));
            }
            let t = state
                .create_thread_with(
                    create,
                    AgentOptions {
                        thread_id: plan.thread_id,
                        worktree_name: plan.worktree_name,
                        name,
                        role,
                        run_mode: run_mode.clone(),
                        template: template.as_ref().map(|template| template.preset()),
                        worktree,
                        detached_from,
                        ..Default::default()
                    },
                )
                .await?;
            let mut receipt = json!({"threadId":t.id,"name":t.agent_name,"role":t.agent_role,"worktreePath":t.worktree_path,"workspaceId":t.workspace_id,"provider":t.provider,"agentId":t.agent_id,"harnessProtocol":t.harness_protocol,"model":t.model,"reasoningEffort":t.reasoning_effort,"status":t.status});
            if let Some(mode) = run_mode {
                receipt["runMode"] = json!(mode);
            }
            if let Some(template) = template {
                receipt["template"] = json!(template.name);
                receipt["templateRevision"] = json!(template.revision);
            }
            if let Some(creator) = &t.created_by_thread_id {
                receipt["detached"] = json!(true);
                receipt["createdByThreadId"] = json!(creator);
                receipt["approvalMode"] = json!(t.approval_mode);
            }
            if effort_unconfirmed {
                receipt["reasoningEffortUnconfirmed"] = json!(true);
                receipt["note"] = json!("Model discovery lists no efforts for this model yet; the harness applies the effort when the session starts.");
            }
            Ok(receipt)
        }
        _ => anyhow::bail!("unknown CLI operation"),
    }
}

#[cfg(test)]
mod tests {
    use crate::isolation_tests::{cli, setup, thread};
    use pockymoe_protocol::{CreateThreadInput, Provider};
    use pockymoe_runtime::Supervisor;
    use serde_json::{json, Value};

    async fn child(state: &Supervisor, workspace: &str, parent: &str) -> String {
        state
            .create_thread(CreateThreadInput {
                workspace_id: workspace.into(),
                title: None,
                provider: Some(Provider::Codex),
                agent_id: None,
                model: "ios-e2e-stream".into(),
                reasoning_effort: None,
                approval_mode: "guarded".into(),
                parent_thread_id: Some(parent.into()),
            })
            .await
            .unwrap()
            .id
    }

    fn ids(listed: &Value) -> Vec<String> {
        let mut ids: Vec<_> = listed["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap().to_owned())
            .collect();
        ids.sort();
        ids
    }

    #[tokio::test]
    async fn an_agent_picks_any_effort_for_a_model_whose_efforts_discovery_does_not_list() {
        let f = setup().await;
        let parent = thread(&f.state, &f.open).await;
        // Discovery has no efforts for the default model: the effort is kept.
        let created = cli(&f, Some(&parent), json!({"operation":"create","workspaceId":f.open,"provider":"codex","model":"default","reasoningEffort":"high"})).await.unwrap();
        assert_eq!(created["reasoningEffort"], "high");
        assert_eq!(created["reasoningEffortUnconfirmed"], true);
        // A model that lists its efforts must include the requested one.
        let listed = cli(&f, Some(&parent), json!({"operation":"create","workspaceId":f.open,"provider":"codex","model":"ios-e2e-stream","reasoningEffort":"high"})).await.unwrap();
        assert_eq!(listed["reasoningEffort"], "high");
        assert!(listed.get("reasoningEffortUnconfirmed").is_none());
        let refused = cli(&f, Some(&parent), json!({"operation":"create","workspaceId":f.open,"provider":"codex","model":"ios-e2e-stream","reasoningEffort":"ultra"})).await.unwrap_err().to_string();
        assert!(refused.contains("low, medium, high"), "{refused}");
        assert!(cli(&f, Some(&parent), json!({"operation":"create","workspaceId":f.open,"provider":"codex","model":"default","reasoningEffort":"high; rm"})).await.is_err());
    }

    #[tokio::test]
    async fn the_failure_breaker_applies_to_thread_credentials_only_and_new_operations_need_the_caller(
    ) {
        let f = setup().await;
        let lead = thread(&f.state, &f.open).await;
        let worker = child(&f.state, &f.open, &lead).await;
        f.state
            .db
            .with(|c| {
                for n in 1..=3 {
                    c.execute(
                        "INSERT INTO thread_turns(id,thread_id,status,ordinal,error) VALUES(?1,?2,'failed',?3,'boom')",
                        rusqlite::params![format!("t{n}"), worker, n],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        let task = json!({"operation":"send","threadId":worker,"delivery":"queue","kind":"task","subject":"again","text":"try again"});
        let refused = cli(&f, Some(&lead), task.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.contains("--retry-failed"), "{refused}");
        let mut retry = task.clone();
        retry["retryFailed"] = json!(true);
        cli(&f, Some(&lead), retry).await.unwrap();
        // The machine credential acts for the owner, even naming the thread.
        let mut owner = task.clone();
        owner["fromThreadId"] = json!(lead);
        cli(&f, None, owner).await.unwrap();
        let status = cli(
            &f,
            Some(&lead),
            json!({"operation":"status","threadId":worker}),
        )
        .await
        .unwrap();
        assert_eq!(status["consecutiveFailures"], 3);
        assert_eq!(status["outcome"]["kind"], "failed");

        // A mail wake watches only the caller's own inbox; ask needs a subject.
        let wake = cli(
            &f,
            Some(&lead),
            json!({"operation":"inboxWake","threadId":lead,"kinds":["result"]}),
        )
        .await
        .unwrap();
        assert_eq!(wake["kind"], "mail");
        let elsewhere = cli(
            &f,
            Some(&lead),
            json!({"operation":"inboxWake","threadId":worker}),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(elsewhere.starts_with("forbidden:"), "{elsewhere}");
        let unnamed = cli(
            &f,
            Some(&worker),
            json!({"operation":"ask","threadId":lead,"text":"?"}),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(unnamed.contains("--subject"), "{unnamed}");
        let asked = cli(&f, Some(&worker), json!({"operation":"ask","threadId":lead,"subject":"Key?","text":"Which key?","timeoutSeconds":0}))
            .await
            .unwrap();
        assert_eq!(asked["answered"], false);
        assert_eq!(asked["promptDelivery"], "prompt");
        let filtered = cli(&f, Some(&lead), json!({"operation":"inboxWait","threadId":lead,"inReplyTo":"nothing","timeoutSeconds":0}))
            .await
            .unwrap();
        assert_eq!(
            filtered["timedOut"], true,
            "only replies to that message count"
        );
    }

    #[tokio::test]
    async fn a_strict_reply_answers_only_the_sender_of_the_message() {
        let f = setup().await;
        let asker = thread(&f.state, &f.open).await;
        let (answerer, other) = (
            thread(&f.state, &f.open).await,
            thread(&f.state, &f.open).await,
        );
        let asked = cli(
            &f,
            Some(&asker),
            json!({"operation":"send","threadId":answerer,"text":"Which year?","kind":"question"}),
        )
        .await
        .unwrap();
        let reply = |to: &str, strict: bool| json!({"operation":"send","threadId":to,"text":"2026","inReplyTo":asked["messageId"],"replyToSender":strict});
        let error = cli(&f, Some(&answerer), reply(&other, true))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(&asker), "{error}");
        assert_eq!(f.state.inbox_unread_count(&other).unwrap(), 0);
        let error = cli(&f, None, reply(&asker, true))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("--from"), "{error}");
        // To another device, the sender's device must match as well; it is
        // checked before the message leaves.
        let mut remote = reply(&asker, true);
        remote["deviceId"] = json!(uuid::Uuid::new_v4());
        let error = crate::peer_send::intercept(&f.state, Some(&answerer), &remote)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("not from that thread"), "{error}");
        let receipt = cli(&f, Some(&answerer), reply(&asker, true)).await.unwrap();
        assert_eq!(receipt["delivery"], "inbox");
        // The older syntax keeps accepting any target.
        assert!(cli(&f, Some(&answerer), reply(&other, false)).await.is_ok());
    }

    fn create(extra: Value) -> Value {
        let mut input = json!({"operation":"create","provider":"codex","model":"default"});
        input
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        input
    }

    fn created(receipt: &Value) -> String {
        receipt["threadId"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn a_thread_credential_creates_only_as_itself_and_the_machine_credential_for_anyone() {
        let f = setup().await;
        let caller = thread(&f.state, &f.open).await;
        let other = thread(&f.state, &f.open).await;
        // Naming another thread is refused, so it cannot graft onto their lineage.
        let refused = cli(&f, Some(&caller), create(json!({"fromThreadId":other})))
            .await
            .unwrap_err()
            .to_string();
        assert!(refused.starts_with("forbidden:"), "{refused}");
        // An empty POCKYMOE_THREAD_ID sends no fromThreadId: still the caller's
        // child, not a top-level thread outside the lineage caps. A raw
        // parentThreadId cannot pick another parent either.
        for extra in [
            json!({}),
            json!({"fromThreadId":""}),
            json!({"parentThreadId":other}),
        ] {
            let id = created(&cli(&f, Some(&caller), create(extra)).await.unwrap());
            let t = f.state.get_thread(&id).unwrap();
            assert_eq!(t.parent_thread_id.as_deref(), Some(caller.as_str()));
            assert_eq!(t.workspace_id, f.open);
        }
        let mine = created(
            &cli(&f, Some(&caller), create(json!({"fromThreadId":caller})))
                .await
                .unwrap(),
        );
        assert_eq!(
            f.state.get_thread(&mine).unwrap().parent_thread_id,
            Some(caller.clone())
        );
        // The machine credential keeps acting for the owner.
        let owners = created(
            &cli(&f, None, create(json!({"fromThreadId":other})))
                .await
                .unwrap(),
        );
        assert_eq!(
            f.state.get_thread(&owners).unwrap().parent_thread_id,
            Some(other.clone())
        );
        let top = created(
            &cli(&f, None, create(json!({"workspaceId":f.open})))
                .await
                .unwrap(),
        );
        assert!(f.state.get_thread(&top).unwrap().parent_thread_id.is_none());
    }

    #[tokio::test]
    async fn a_detached_thread_is_its_own_root_outside_the_creator_s_limits_and_control() {
        let f = setup().await;
        let root = thread(&f.state, &f.open).await;
        let c1 = child(&f.state, &f.open, &root).await;
        let c2 = child(&f.state, &f.open, &c1).await;
        // At the depth limit: a child is refused, a detached thread is not.
        let creator = child(&f.state, &f.open, &c2).await;
        f.state
            .db
            .with(|c| {
                c.execute(
                    "UPDATE threads SET approval_mode='yolo' WHERE id=?1",
                    [&creator],
                )?;
                Ok(())
            })
            .unwrap();
        let nested = cli(&f, Some(&creator), create(json!({})))
            .await
            .unwrap_err()
            .to_string();
        assert!(nested.contains("nesting is limited"), "{nested}");
        let receipt = cli(
            &f,
            Some(&creator),
            create(json!({"detach":true,"title":"release"})),
        )
        .await
        .unwrap();
        assert_eq!(receipt["detached"], true);
        assert_eq!(receipt["createdByThreadId"], creator);
        let id = created(&receipt);
        let t = f.state.get_thread(&id).unwrap();
        assert!(t.parent_thread_id.is_none() && t.root_thread_id.is_none());
        assert_eq!(t.lineage_depth, 0);
        assert_eq!(t.created_by_thread_id.as_deref(), Some(creator.as_str()));
        // The creator's workspace by default; its approval mode is not inherited.
        assert_eq!(t.workspace_id, f.open);
        assert_eq!(t.approval_mode, "yolo");
        let status = cli(
            &f,
            Some(&creator),
            json!({"operation":"show","threadId":id}),
        )
        .await
        .unwrap();
        assert_eq!(status["createdByThreadId"], creator);
        assert!(status["parentThreadId"].is_null());
        // Not in the creator's tree; the creator has no ancestor powers over it.
        let tree = cli(
            &f,
            Some(&creator),
            json!({"operation":"tree","fromThreadId":creator}),
        )
        .await
        .unwrap();
        assert!(tree["threads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["threadId"] != id));
        for input in [
            json!({"operation":"stop","threadId":id,"reason":"no"}),
            json!({"operation":"close","threadId":id}),
            json!({"operation":"delete","threadId":id}),
        ] {
            assert!(
                cli(&f, Some(&creator), input.clone()).await.is_err(),
                "{input}"
            );
        }
        let stop = cli(
            &f,
            Some(&creator),
            json!({"operation":"stop","threadId":id,"reason":"no"}),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(stop.starts_with("forbidden:"), "{stop}");
        // It can still be sent work, with the result in the creator's inbox.
        cli(&f, Some(&creator), json!({"operation":"send","threadId":id,"delivery":"queue","kind":"task","subject":"more","text":"one more","notifyOnComplete":true}))
            .await
            .unwrap();
        // An explicit approval mode and workspace are taken.
        let yolo = created(
            &cli(
                &f,
                Some(&creator),
                create(json!({"detach":true,"approvalMode":"yolo","workspaceId":f.isolated})),
            )
            .await
            .unwrap(),
        );
        let yolo = f.state.get_thread(&yolo).unwrap();
        assert_eq!(
            (yolo.approval_mode.as_str(), yolo.workspace_id.as_str()),
            ("yolo", f.isolated.as_str())
        );
        // Names are lineage addresses; a detached thread starts its own lineage.
        let named = cli(
            &f,
            Some(&creator),
            create(json!({"detach":true,"name":"helper"})),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(named.contains("--name"), "{named}");
        // A detached lineage cannot detach again.
        let chained = cli(&f, Some(&id), create(json!({"detach":true})))
            .await
            .unwrap_err()
            .to_string();
        assert!(chained.starts_with("forbidden:"), "{chained}");
        // The hourly budget is shared by the creator's whole lineage.
        for _ in 2..pockymoe_runtime::service::MAX_DETACHED_PER_HOUR {
            cli(&f, Some(&root), create(json!({"detach":true})))
                .await
                .unwrap();
        }
        let over = cli(&f, Some(&c1), create(json!({"detach":true})))
            .await
            .unwrap_err()
            .to_string();
        assert!(over.starts_with("conflict:"), "{over}");
        // Another lineage has its own.
        let elsewhere = thread(&f.state, &f.open).await;
        cli(&f, Some(&elsewhere), create(json!({"detach":true})))
            .await
            .unwrap();
        // Detaching needs a creator.
        assert!(cli(
            &f,
            None,
            create(json!({"detach":true,"workspaceId":f.open}))
        )
        .await
        .is_err());
    }

    fn sorted<const N: usize>(ids: [&String; N]) -> Vec<String> {
        let mut ids: Vec<_> = ids.into_iter().cloned().collect();
        ids.sort();
        ids
    }

    #[tokio::test]
    async fn a_workspace_listing_includes_agent_threads_working_there_for_a_conversation_elsewhere()
    {
        let f = setup().await;
        let (here, there) = (f.open.clone(), f.isolated.clone());
        let root = thread(&f.state, &here).await;
        let other_root = thread(&f.state, &there).await;
        // Started from `here`, working `there`: top-level there.
        let worker = child(&f.state, &there, &root).await;
        // Its own agent thread there folds into it; one back `here` folds into the root.
        let worker_helper = child(&f.state, &there, &worker).await;
        let back_here = child(&f.state, &here, &worker).await;
        let beside = child(&f.state, &here, &root).await;
        let list = |workspace: &str, all: bool| json!({"operation":"list","workspaceId":workspace,"includeAgentThreads":all});

        let there_listed = cli(&f, None, list(&there, false)).await.unwrap();
        assert_eq!(ids(&there_listed), sorted([&other_root, &worker]));
        assert_eq!(there_listed["totalCount"], 2);
        let here_listed = cli(&f, None, list(&here, false)).await.unwrap();
        assert_eq!(ids(&here_listed), sorted([&root]));
        assert_eq!(here_listed["totalCount"], 1);
        // --all and the device-wide listing are unchanged.
        let everything = cli(&f, None, list(&there, true)).await.unwrap();
        assert_eq!(
            ids(&everything),
            sorted([&other_root, &worker, &worker_helper])
        );
        let everything_here = cli(&f, None, list(&here, true)).await.unwrap();
        assert_eq!(ids(&everything_here), sorted([&root, &back_here, &beside]));
        let roots = cli(&f, None, json!({"operation":"list"})).await.unwrap();
        assert_eq!(ids(&roots), sorted([&root, &other_root]));
        assert_eq!(roots["totalCount"], 2);
    }
}
