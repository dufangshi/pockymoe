//! Experimental quick ask (Claude Code's `/btw`): one answer from a session's
//! context in a short-lived process beside it.
//!
//! The process is the session's own command line (`launch_args`) resumed as an
//! unsaved fork (`--fork-session --no-session-persistence`), so its request has
//! the session's system prompt (Claude records it per conversation), tool list
//! and messages byte for byte and reads the session's cached prefix. Tools stay
//! on the wire and are refused client-side: removing them (`--tools`,
//! `--disallowedTools`) changes the tool block and misses the cache.
use super::*;
use crate::actor::{QuickAnswer, QuickUsage};

const DENY_HOOK: &str = "pockymoe-quick-ask-deny";
const REFUSAL: &str = "This is a side question: no tools are available.";

impl ClaudeRuntime {
    pub(super) async fn quick_ask_fork(
        &self,
        session_id: &str,
        cwd: &str,
        settings: SessionSettings,
        question: &str,
    ) -> Result<QuickAnswer> {
        let parent = raw_id(session_id)?;
        let fork = uuid::Uuid::new_v4().to_string();
        let (mut args, _, clean) = self.launch_args(&fork, &settings, Some(parent), Some(None))?;
        args.extend(["--no-session-persistence", "--max-turns", "1"].map(String::from));
        let process = Process::spawn(&self.command, cwd, &args, clean).await?;
        let answer =
            tokio::time::timeout(std::time::Duration::from_secs(300), ask(&process, question))
                .await
                .unwrap_or_else(|_| {
                    Err(anyhow::anyhow!(
                        "Claude did not answer the quick ask in time"
                    ))
                });
        process.stop().await;
        answer
    }
}

async fn ask(process: &Process, question: &str) -> Result<QuickAnswer> {
    process
        .request(json!({"subtype":"initialize",
            "hooks":{"PreToolUse":[{"matcher":"*","hookCallbackIds":[DENY_HOOK]}]},
            "sdkMcpServers":[],"agents":{},"forwardSubagentText":false}))
        .await?;
    process
        .write(json!({"type":"user","uuid":uuid::Uuid::new_v4().to_string(),"session_id":"",
            "parent_tool_use_id":null,
            "message":{"role":"user","content":[{"type":"text","text":crate::quick_ask::wrap(question)}]}}))
        .await?;
    let mut events = process.events.lock().await;
    let mut answer = QuickAnswer {
        method: "claude-fork-no-persistence".into(),
        ..Default::default()
    };
    let mut texts = Vec::new();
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
            Some("stream_event") if frame["event"]["type"] == "message_start" => {
                add_request(&mut answer.usage, &frame["event"]["message"]["usage"]);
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
                // A resumed conversation can end without asking the model; that
                // is no answer, not an empty one.
                ensure!(
                    answer.usage.requests > 0,
                    "Claude answered the quick ask without a model request ({})",
                    frame["subtype"].as_str().unwrap_or("unknown")
                );
                answer.answer = texts.join("\n\n");
                return Ok(answer);
            }
            _ => {}
        }
    }
    anyhow::bail!("Claude ended before answering the quick ask")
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
