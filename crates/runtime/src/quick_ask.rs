//! Experimental quick ask: a side question answered once from a thread's
//! current context, like Claude Code's `/btw`. Nothing enters the thread.
//!
//! The question is the only new content and comes last: everything before it
//! is the thread's own prompt, which the provider has cached. That is why the
//! instruction rides in the final user message rather than in a system or
//! developer instruction, which sits early and would change the prefix.

/// The question as the final user message.
pub fn wrap(question: &str) -> String {
    format!(
        "<system-reminder>This is a side question from the user. Answer it directly in a single \
response.\n\n- You are a separate, lightweight instance with the conversation's context; the main \
work is not interrupted and continues without you.\n- You have NO tools: do not read files, run \
commands, search or change anything. A tool call that shows as interrupted may still be running in \
the main conversation.\n- Answer only from what the conversation already contains. If you do not \
know, say so; do not offer to look it up.\n- Do not describe being interrupted or what you were \
\"previously doing\".</system-reminder>\n\n{question}"
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_question_is_the_last_thing_the_model_reads() {
        let text = super::wrap("What is the codeword?");
        assert!(text.starts_with("<system-reminder>"));
        assert!(text.ends_with("</system-reminder>\n\nWhat is the codeword?"));
        assert!(text.contains("You have NO tools"));
    }
}
