//! Quick ask (docs/quick-ask.md, Claude Code's `/btw`): one answer from a
//! session's context in a short-lived process beside it.
//!
//! The process is the session's own command line (`launch_args`) resumed as an
//! unsaved fork (`--fork-session --no-session-persistence`), so its request has
//! the session's system prompt (Claude records it per conversation), tool list
//! and messages byte for byte and reads the session's cached prefix. Tools stay
//! on the wire and are refused client-side: removing them (`--tools`,
//! `--disallowedTools`) changes the tool block and misses the cache.
use super::*;
use crate::actor::{QuickAnswer, QuickPhase, QuickStream, QuickUsage};

const DENY_HOOK: &str = "pockymoe-quick-ask-deny";
const REFUSAL: &str = "This is a side question: no tools are available.";

impl ClaudeRuntime {
    pub(super) async fn quick_ask_fork(
        &self,
        session_id: &str,
        cwd: &str,
        settings: SessionSettings,
        prompt: &str,
        stream: QuickStream,
    ) -> Result<QuickAnswer> {
        let parent = raw_id(session_id)?;
        let fork = uuid::Uuid::new_v4().to_string();
        let (mut args, _, clean) = self.launch_args(&fork, &settings, Some(parent), Some(None))?;
        args.extend(["--no-session-persistence", "--max-turns", "1"].map(String::from));
        let started = std::time::Instant::now();
        let process = Process::spawn(
            &self.command,
            cwd,
            &args,
            clean,
            self.upstream_directory.as_deref(),
            settings.model.as_deref(),
        )
        .await?;
        tracing::debug!(
            spawn_ms = started.elapsed().as_millis() as u64,
            "quick ask: Claude process started"
        );
        let cancel = stream.cancel.clone();
        let answer = tokio::select! {
            answer = tokio::time::timeout(
                std::time::Duration::from_secs(300),
                ask(&process, prompt, &stream, started),
            ) => answer.unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "timeout: Claude did not answer the quick ask within 5 minutes"
                ))
            }),
            () = cancel.cancelled() => Err(anyhow::anyhow!("stopped: the quick ask was stopped")),
        };
        process.stop().await;
        answer
    }
}

async fn ask(
    process: &Process,
    prompt: &str,
    stream: &QuickStream,
    started: std::time::Instant,
) -> Result<QuickAnswer> {
    process
        .request(json!({"subtype":"initialize",
            "hooks":{"PreToolUse":[{"matcher":"*","hookCallbackIds":[DENY_HOOK]}]},
            "sdkMcpServers":[],"agents":{},"forwardSubagentText":false}))
        .await
        .context("Claude did not start for the quick ask")?;
    tracing::debug!(
        ready_ms = started.elapsed().as_millis() as u64,
        "quick ask: Claude initialized"
    );
    process
        .write(
            json!({"type":"user","uuid":uuid::Uuid::new_v4().to_string(),"session_id":"",
            "parent_tool_use_id":null,
            "message":{"role":"user","content":[{"type":"text","text":prompt}]}}),
        )
        .await?;
    stream.phase(QuickPhase::Thinking);
    let mut events = process.events.lock().await;
    let mut answer = QuickAnswer {
        method: "claude-fork-no-persistence".into(),
        ..Default::default()
    };
    let mut texts = Vec::new();
    let mut streamed = false;
    while let Some(frame) = events.recv().await {
        match frame["type"].as_str() {
            Some("control_request") => {
                let id = frame["request_id"].clone();
                let response = match frame["request"]["subtype"].as_str() {
                    Some("can_use_tool") => {
                        answer.refused_tools += 1;
                        json!({"subtype":"success","request_id":id,"response":{"behavior":"deny","message":REFUSAL}})
                    }
                    Some("hook_callback") => {
                        answer.refused_tools += 1;
                        json!({"subtype":"success","request_id":id,"response":{"hookSpecificOutput":{
                            "hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":REFUSAL}}})
                    }
                    _ => {
                        json!({"subtype":"error","request_id":id,"error":"Unsupported in a quick ask"})
                    }
                };
                process
                    .write(json!({"type":"control_response","response":response}))
                    .await?;
            }
            Some("stream_event") => {
                let event = &frame["event"];
                match event["type"].as_str() {
                    Some("message_start") => {
                        add_request(&mut answer.usage, &event["message"]["usage"]);
                        if let Some(model) = event["message"]["model"].as_str() {
                            answer.model = Some(model.to_owned());
                        }
                    }
                    // Text blocks after the first are separate paragraphs, as
                    // the final answer joins them.
                    Some("content_block_start")
                        if event["content_block"]["type"] == "text" && streamed =>
                    {
                        stream.text("\n\n");
                    }
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        if let Some(text) = event["delta"]["text"].as_str() {
                            if !streamed && !text.is_empty() {
                                streamed = true;
                                stream.phase(QuickPhase::Writing);
                            }
                            stream.text(text);
                        }
                    }
                    _ => {}
                }
            }
            Some("assistant") => texts.extend(
                frame["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "text")
                    .filter_map(|b| b["text"].as_str().map(str::to_owned)),
            ),
            Some("result") => {
                answer.usage.output_tokens = frame["usage"]["output_tokens"].as_u64().unwrap_or(0);
                if let Some(reason) = result_error(&frame) {
                    anyhow::bail!("{reason}");
                }
                // A resumed conversation can end without asking the model; that
                // is no answer, not an empty one.
                ensure!(
                    answer.usage.requests > 0,
                    "no_request: Claude ended the quick ask without asking the model ({})",
                    frame["subtype"].as_str().unwrap_or("unknown")
                );
                answer.answer = texts.join("\n\n");
                return Ok(answer);
            }
            _ => {}
        }
    }
    anyhow::bail!("harness_exited: Claude exited before answering the quick ask")
}

/// The reason a `result` frame reports a failure: Claude's own message
/// ("API Error: 529 …", a login problem) rather than an empty answer. Hitting
/// the one-turn limit after a refused tool is not a failure.
fn result_error(frame: &Value) -> Option<String> {
    if frame["is_error"] != true || frame["subtype"] == "error_max_turns" {
        return None;
    }
    let text = frame["result"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            frame["errors"].as_array().map(|errors| {
                errors
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("; ")
            })
        })
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| frame["subtype"].as_str().unwrap_or("error").to_owned());
    Some(format!("model: {}", text.trim()))
}

fn add_request(usage: &mut QuickUsage, request: &Value) {
    let n = |key: &str| request[key].as_u64().unwrap_or(0);
    usage.requests += 1;
    usage.input_tokens +=
        n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens");
    usage.cached_input_tokens += n("cache_read_input_tokens");
    usage.cache_write_input_tokens += n("cache_creation_input_tokens");
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failed_result_carries_claude_s_own_reason() {
        let failed = serde_json::json!({"type":"result","subtype":"success","is_error":true,
            "result":"API Error: 529 {\"type\":\"overloaded_error\"}"});
        assert_eq!(
            super::result_error(&failed).as_deref(),
            Some("model: API Error: 529 {\"type\":\"overloaded_error\"}")
        );
        let limited =
            serde_json::json!({"type":"result","subtype":"error_max_turns","is_error":true});
        assert_eq!(super::result_error(&limited), None);
        let fine =
            serde_json::json!({"type":"result","subtype":"success","is_error":false,"result":"ok"});
        assert_eq!(super::result_error(&fine), None);
        let bare =
            serde_json::json!({"type":"result","subtype":"error_during_execution","is_error":true});
        assert_eq!(
            super::result_error(&bare).as_deref(),
            Some("model: error_during_execution")
        );
    }

    #[test]
    fn usage_counts_every_prompt_token_and_the_cached_share() {
        let mut usage = super::QuickUsage::default();
        super::add_request(
            &mut usage,
            &serde_json::json!({"input_tokens":2,"cache_read_input_tokens":41069,"cache_creation_input_tokens":1099}),
        );
        assert_eq!(usage.requests, 1);
        assert_eq!(usage.input_tokens, 42170);
        assert_eq!(usage.cached_input_tokens, 41069);
        assert_eq!(usage.cache_write_input_tokens, 1099);
    }
}
