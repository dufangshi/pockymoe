//! Quick ask (docs/quick-ask.md) on native Codex: the app-server's own
//! `thread/sample` on the loaded session. One response from the thread's exact
//! prompt (same instructions, tools, history and `prompt_cache_key`) plus the
//! question: nothing recorded, allowed while a turn runs, and no text when the
//! model reaches for a tool. It is a plain request on the session's process
//! and sends no notifications, so a running turn's reader is not disturbed.
//!
//! Codex added `thread/sample` in 0.169; older releases have no quick ask
//! (`controls.quickAsk` is false) rather than a different, uncached path.
use super::*;
use crate::actor::{QuickAnswer, QuickUsage};

/// The first Codex release with `thread/sample`.
const SAMPLE_SINCE: (u64, u64) = (0, 169);

impl CodexRuntime {
    pub(super) async fn quick_ask_sample(
        &self,
        session_id: &str,
        prompt: &str,
    ) -> Result<QuickAnswer> {
        let session = self
            .session(session_id)
            .map_err(|_| anyhow!("unsupported_quick_ask: the Codex session is not loaded"))?;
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
                json!({"threadId":raw,"expectedTurnId":turn,"allowInProgressTurn":true,"prompt":prompt}),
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

    /// Whether the Codex this runtime starts has `thread/sample`, from its
    /// `--version` (cached per binary by `management::inspect`).
    pub(super) async fn sample_supported(&self, command: &str) -> bool {
        crate::management::inspect(command, "codex")
            .await
            .ok()
            .and_then(|installation| installation.version)
            .and_then(|version| parse_version(&version))
            .is_some_and(|version| version >= SAMPLE_SINCE)
    }
}

/// `codex-cli 0.169.0` → (0, 169).
fn parse_version(text: &str) -> Option<(u64, u64)> {
    let token = text
        .split_whitespace()
        .find(|part| part.chars().next().is_some_and(|c| c.is_ascii_digit()))?;
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sample_needs_codex_0_169() {
        let at_least =
            |text: &str| super::parse_version(text).is_some_and(|v| v >= super::SAMPLE_SINCE);
        assert!(at_least("codex-cli 0.169.0"));
        assert!(at_least("codex-cli 0.170.0-alpha.1"));
        assert!(at_least("codex-cli 1.0.0"));
        assert!(!at_least("codex-cli 0.154.0"));
        assert!(!at_least("codex-cli"));
    }
}
