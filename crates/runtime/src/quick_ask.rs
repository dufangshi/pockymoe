//! Quick ask (docs/quick-ask.md): a side question answered once from a
//! thread's current context, like Claude Code's `/btw`. Nothing enters the
//! thread.
//!
//! The question is the only new content and comes last: everything before it
//! is the thread's own prompt, which the provider has cached. That is why the
//! instruction and the earlier side exchanges ride in the final user message
//! rather than in a system or developer instruction, which sits early and
//! would change the prefix.

use serde::{Deserialize, Serialize};

/// Earlier exchanges replayed with a follow-up, newest kept (as `/btw`).
pub const MAX_HISTORY: usize = 20;

/// One earlier side question and its answer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuickExchange {
    pub question: String,
    pub answer: String,
}

const INSTRUCTION: &str = "<system-reminder>This is a side question from the user. Answer it directly \
in a single response.\n\n- You are a separate, lightweight instance with the conversation's context; \
the main work is not interrupted and continues without you.\n- You have NO tools: do not read files, \
run commands, search or change anything. A tool call that shows as interrupted may still be running \
in the main conversation.\n- Answer only from what the conversation already contains. If you do not \
know, say so; do not offer to look it up.\n- Do not describe being interrupted or what you were \
\"previously doing\".</system-reminder>";

/// The final user message: the instruction, the latest earlier exchanges of
/// this aside (oldest first) and the question.
pub fn prompt(question: &str, history: &[QuickExchange]) -> String {
    let recent = &history[history.len().saturating_sub(MAX_HISTORY)..];
    let mut text = String::from(INSTRUCTION);
    if !recent.is_empty() {
        text.push_str("\n\nEarlier side questions in this aside, oldest first:");
        for exchange in recent {
            text.push_str(&format!(
                "\n\n<side-question>\n{}\n</side-question>\n<side-answer>\n{}\n</side-answer>",
                exchange.question.trim(),
                exchange.answer.trim()
            ));
        }
    }
    text.push_str("\n\n");
    text.push_str(question.trim());
    text
}

/// How a failed quick ask failed, for the log and the panel: the class and
/// the reason without its class prefix. Harness code marks its own errors
/// with a `class: ` prefix; the rest are recognised by their text.
pub fn failure(error: &anyhow::Error) -> (&'static str, String) {
    let text = format!("{error:#}");
    const CLASSES: [&str; 6] = [
        "stopped",
        "timeout",
        "model",
        "no_request",
        "harness_exited",
        "unsupported_quick_ask",
    ];
    for class in CLASSES {
        if let Some(reason) = text
            .strip_prefix(class)
            .and_then(|rest| rest.strip_prefix(": "))
        {
            let class = if class == "unsupported_quick_ask" {
                "unsupported"
            } else {
                class
            };
            return (class, reason.to_owned());
        }
    }
    let lower = text.to_ascii_lowercase();
    let class = if lower.contains("timeout") || lower.contains("timed out") {
        "timeout"
    } else if lower.contains("not installed") || lower.contains("not enabled") {
        "harness_unavailable"
    } else if lower.contains("did not start") || lower.contains("spawn") {
        "start"
    } else if lower.contains("connection closed")
        || lower.contains("request dropped")
        || lower.contains("exited")
    {
        "harness_exited"
    } else {
        "other"
    };
    (class, text)
}

/// The model to show and the saved upstream connection that served it, for
/// a thread's harness (`agent`) and model. A DSH model is a route
/// (`["remote-codex-<profile>","gpt-6.2-sol"]`): its provider names the
/// upstream. Other harnesses go through the upstream applied to them, if any;
/// none means the harness's own account.
pub fn model_and_upstream(
    directory: &std::path::Path,
    agent: Option<&str>,
    model: Option<&str>,
) -> (Option<String>, Option<String>) {
    let model = model.filter(|m| !m.is_empty() && *m != "default");
    let harness = agent.map(|agent| agent.strip_prefix("acp:").unwrap_or(agent));
    if let (Some(harness), Some(model)) = (
        harness,
        model.filter(|name| crate::upstreams::thread_sources::route(name).is_some()),
    ) {
        let upstream = crate::upstreams::thread_sources::resolve(directory, harness, model)
            .ok()
            .map(|connection| connection.name);
        return (
            Some(crate::upstreams::thread_sources::wire(model).into()),
            upstream,
        );
    }
    if let Some((provider, name)) = model.and_then(crate::acp::deepseek_route) {
        let upstream = match provider.strip_prefix("remote-codex-") {
            Some(id) => crate::upstreams::profile_name(directory, id),
            None if provider == "remote-codex" => {
                crate::upstreams::active_profile(directory, "deepseek")
                    .ok()
                    .flatten()
                    .map(|p| p.name)
            }
            None => Some(provider),
        };
        return (Some(name), upstream);
    }
    let upstream = harness.and_then(|harness| {
        crate::upstreams::active_profile(directory, harness)
            .ok()
            .flatten()
            .map(|p| p.name)
    });
    (model.map(str::to_owned), upstream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_keep_the_reason_and_name_the_class() {
        let class = |text: &str| failure(&anyhow::anyhow!(text.to_owned()));
        assert_eq!(
            class("model: API Error: 529"),
            ("model", "API Error: 529".into())
        );
        assert_eq!(class("stopped: the quick ask was stopped").0, "stopped");
        assert_eq!(class("unsupported_quick_ask: no session").0, "unsupported");
        assert_eq!(class("ACP request timeout (thread/sample)").0, "timeout");
        let chained = anyhow::anyhow!("Claude control timeout")
            .context("Claude did not start for the quick ask");
        assert_eq!(failure(&chained).0, "timeout");
        assert_eq!(class("something odd"), ("other", "something odd".into()));
    }

    #[test]
    fn a_dsh_route_names_its_model_and_upstream() {
        let dir = tempfile::tempdir().unwrap();
        let (model, upstream) = model_and_upstream(
            dir.path(),
            Some("deepseek"),
            Some(r#"["deepseek","deepseek-v4.1-flash"]"#),
        );
        assert_eq!(model.as_deref(), Some("deepseek-v4.1-flash"));
        assert_eq!(upstream.as_deref(), Some("deepseek"));
        let (model, upstream) = model_and_upstream(dir.path(), Some("claude"), Some("opus"));
        assert_eq!((model.as_deref(), upstream), (Some("opus"), None));
    }

    #[test]
    fn the_question_is_the_last_thing_the_model_reads() {
        let text = prompt("What is the codeword?", &[]);
        assert!(text.starts_with("<system-reminder>"));
        assert!(text.ends_with("</system-reminder>\n\nWhat is the codeword?"));
        assert!(text.contains("You have NO tools"));
    }

    #[test]
    fn follow_ups_replay_the_latest_twenty_exchanges_before_the_question() {
        let history: Vec<_> = (0..25)
            .map(|i| QuickExchange {
                question: format!("q{i}"),
                answer: format!("a{i}"),
            })
            .collect();
        let text = prompt("next?", &history);
        assert!(!text.contains("<side-question>\nq4\n"));
        assert!(text.contains("<side-question>\nq5\n"));
        assert!(text.find("q5").unwrap() < text.find("q24").unwrap());
        assert!(text.ends_with("</side-answer>\n\nnext?"));
    }
}
