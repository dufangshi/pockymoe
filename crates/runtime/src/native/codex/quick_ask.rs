//! Experimental quick ask (`/btw`): one answer from a thread's context.
//!
//! A loaded session is asked with the app-server's own `thread/sample`: one
//! response from the thread's exact prompt (same instructions, tools, history
//! and `prompt_cache_key`) plus the question, nothing recorded, allowed while a
//! turn runs, and no text when the model reaches for a tool. It is a plain
//! request on the session's process and sends no notifications, so a running
//! turn's reader is not disturbed.
//!
//! Without a loaded session an ephemeral fork in a short-lived app-server
//! answers instead. It keeps the history but not the prefix: ephemeral threads
//! have no goal tools, so the tool block differs and only the base
//! instructions are cached. The Supervisor loads the session first
//! (`Supervisor::quick_ask`); the fork remains for a session that cannot be.
//! Codex `/side` passes its policy as `developerInstructions`; on a fork with
//! history (0.169) that field does not reach the request, so the instruction
//! goes in the question (`crate::quick_ask::wrap`).
use super::*;
use crate::actor::{QuickAnswer, QuickUsage};

impl CodexRuntime {
    pub(super) async fn quick_ask_fork(
        &self,
        session_id: &str,
        cwd: &str,
        settings: SessionSettings,
        question: &str,
    ) -> Result<QuickAnswer> {
        if let Ok(session) = self.session(session_id) {
            match sample(&session, session_id, question).await {
                // Codex releases before `thread/sample` (0.154) refuse the method.
                Err(error)
                    if error
                        .to_string()
                        .contains("unknown variant `thread/sample`") => {}
                other => return other,
            }
        }
        let (process, mut updates, mut requests) = self.spawn(cwd).await?;
        let answer = tokio::time::timeout(
            Duration::from_secs(300),
            ask(
                &process,
                &mut updates,
                &mut requests,
                session_id,
                cwd,
                &settings,
                question,
            ),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow!("Codex did not answer the quick ask in time")));
        let _ = process.shutdown().await;
        answer
    }
}

async fn sample(session: &Session, session_id: &str, question: &str) -> Result<QuickAnswer> {
    let raw = native_raw(session_id);
    let latest = session
        .request(
            "thread/turns/list",
            json!({"threadId":raw,"limit":1,"sortDirection":"desc","itemsView":"summary"}),
        )
        .await?;
    let turn = latest["data"][0]["id"]
        .as_str()
        .context("unsupported_quick_ask: the Codex thread has no turn yet")?;
    let response = session
        .request(
            "thread/sample",
            json!({"threadId":raw,"expectedTurnId":turn,"allowInProgressTurn":true,
                "prompt":crate::quick_ask::wrap(question)}),
        )
        .await?;
    let n = |key: &str| response[key].as_u64().unwrap_or(0);
    let text = response["text"].as_str();
    Ok(QuickAnswer {
        answer: text.unwrap_or_default().to_owned(),
        method: "codex-thread-sample".into(),
        usage: QuickUsage {
            requests: 1,
            input_tokens: n("inputTokens"),
            cached_input_tokens: n("cachedInputTokens"),
            cache_write_input_tokens: 0,
            output_tokens: n("outputTokens"),
        },
        // `text` is null when the model reached for a tool instead of answering.
        refused_tools: u32::from(text.is_none()),
    })
}

async fn ask(
    process: &AcpProcess,
    updates: &mut Notifications,
    requests: &mut tokio::sync::mpsc::Receiver<(i64, String, Value)>,
    session_id: &str,
    cwd: &str,
    settings: &SessionSettings,
    question: &str,
) -> Result<QuickAnswer> {
    let fork = updates
        .request(
            process,
            "thread/fork",
            json!({"threadId":native_raw(session_id),"ephemeral":true,"excludeTurns":true,"cwd":cwd,
                "model":settings.model,"approvalPolicy":"never","sandbox":"read-only"}),
        )
        .await?;
    let thread = fork["thread"]["id"]
        .as_str()
        .context("Codex fork id missing")?
        .to_owned();
    let started = updates
        .request(
            process,
            "turn/start",
            json!({"threadId":thread,"input":[{"type":"text","text":crate::quick_ask::wrap(question)}],
                "model":settings.model,"effort":settings.effort,
                "approvalPolicy":"never","sandboxPolicy":{"type":"readOnly"}}),
        )
        .await?;
    let turn = started["turn"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let mut answer = QuickAnswer {
        method: "codex-ephemeral-fork".into(),
        ..Default::default()
    };
    let mut texts = Vec::new();
    let mut interrupted = false;
    loop {
        tokio::select! {
            request = requests.recv() => {
                let Some((rpc_id, method, _)) = request else { bail!("Codex closed during the quick ask") };
                if method == "currentTime/read" {
                    process.respond(rpc_id, json!({"currentTimeAt":chrono::Utc::now().timestamp()})).await?;
                } else {
                    answer.refused_tools += 1;
                    process.respond_error(rpc_id, "This is a side question: no tools are available.").await?;
                }
            }
            update = updates.recv() => {
                let Some(update) = update else { bail!("Codex closed during the quick ask") };
                if update["threadId"].as_str() != Some(thread.as_str()) { continue; }
                match update["_remoteMethod"].as_str() {
                    Some("thread/tokenUsage/updated") => add_request(&mut answer.usage, &update["tokenUsage"]["last"]),
                    Some("item/started") if !matches!(update["item"]["type"].as_str(), Some("userMessage" | "agentMessage" | "reasoning")) && !interrupted => {
                        // A side question has no tools: stop at the first attempt.
                        answer.refused_tools += 1;
                        interrupted = true;
                        process.request("turn/interrupt", json!({"threadId":thread,"turnId":turn})).await?;
                    }
                    Some("item/completed") if update["item"]["type"] == "agentMessage" => {
                        if let Some(text) = update["item"]["text"].as_str() { texts.push(text.to_owned()); }
                    }
                    Some("turn/completed") => {
                        anyhow::ensure!(answer.usage.requests > 0, "Codex answered the quick ask without a model request");
                        answer.answer = texts.join("\n\n");
                        return Ok(answer);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn add_request(usage: &mut QuickUsage, last: &Value) {
    let n = |key: &str| last[key].as_u64().unwrap_or(0);
    usage.requests += 1;
    usage.input_tokens += n("inputTokens");
    usage.cached_input_tokens += n("cachedInputTokens");
    usage.cache_write_input_tokens += n("cacheWriteInputTokens");
    usage.output_tokens += n("outputTokens");
}
