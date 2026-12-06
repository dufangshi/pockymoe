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

#[cfg(test)]
mod tests {
    use super::*;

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
