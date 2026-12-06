//! Quick ask (`POST /api/threads/{id}/quick-ask`, docs/quick-ask.md): a side
//! question answered once from a thread's current context, without tools,
//! while the thread may be running. Nothing is written to the thread, its
//! turns or its harness session; the answer and its token usage are returned.

use super::*;
use crate::quick_ask::QuickExchange;
use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskInput {
    pub question: String,
    /// This aside's earlier exchanges, oldest first; the latest
    /// `quick_ask::MAX_HISTORY` are replayed after the thread's context.
    #[serde(default)]
    pub history: Vec<QuickExchange>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskResult {
    #[serde(flatten)]
    pub answer: crate::actor::QuickAnswer,
    pub agent_id: Option<String>,
    pub model: Option<String>,
    /// The thread was running a turn when asked.
    pub parent_running: bool,
    pub seconds: f64,
}

impl Supervisor {
    pub async fn quick_ask(&self, thread_id: &str, input: QuickAskInput) -> Result<QuickAskResult> {
        let question = input.question.trim();
        ensure!(!question.is_empty(), "invalid_request: question is empty");
        let thread = self.get_thread(thread_id)?;
        self.ensure_thread_profile(&thread)?;
        let session = thread
            .provider_session_id
            .clone()
            .filter(|s| !s.is_empty())
            .context("unsupported_quick_ask: the thread has no harness session yet")?;
        let cwd = self
            .session_cwd(&thread)
            .context("unsupported_quick_ask: the thread has no working directory")?;
        let runtime = self.runtime(thread.provider)?.clone();
        let started = std::time::Instant::now();
        let agent = thread.agent_key();
        // Codex samples its loaded session and DSH forks through the loaded
        // session's bridge: load them as a turn would. Claude reads the
        // session's file in a process of its own.
        let session = if matches!(agent.as_deref(), Some("codex" | "deepseek"))
            && !runtime.session_loaded(&session)
        {
            self.resume_thread_session(&thread, &session, Some(&cwd), HarnessLoadReason::Turn)
                .await?
        } else {
            session
        };
        let offered = runtime
            .session_capabilities(thread.agent_id.as_deref(), &session)
            .await?
            .effective_capabilities
            .is_some_and(|caps| caps.controls.quick_ask);
        ensure!(
            offered,
            "unsupported_quick_ask: this thread's harness has no quick ask"
        );
        let prompt = crate::quick_ask::prompt(question, &input.history);
        let answer = self
            .with_thread_profile(
                Some(&thread.id),
                runtime.quick_ask(&session, &cwd, thread_session_settings(&thread), &prompt),
            )
            .await?;
        Ok(QuickAskResult {
            answer,
            agent_id: agent,
            model: thread.model.clone(),
            parent_running: thread.status == "running",
            seconds: (started.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        })
    }
}
