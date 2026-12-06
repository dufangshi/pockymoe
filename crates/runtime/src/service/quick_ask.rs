//! Experimental quick ask (`POST /api/threads/{id}/quick-ask`): a side question
//! answered once from a thread's current context, without tools, while the
//! thread may be running. Nothing is written to the thread, its turns or its
//! harness session; the answer and its token usage are returned
//! (`crate::quick_ask`, docs/quick-ask.md).

use super::*;
use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskInput {
    pub question: String,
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
        // Codex samples the loaded session itself, so its prompt (tools
        // included) is the session's own; load it as a turn would.
        let session = if thread.agent_key().as_deref() == Some("codex")
            && !runtime.session_loaded(&session)
        {
            self.resume_thread_session(&thread, &session, Some(&cwd), HarnessLoadReason::Turn)
                .await?
        } else {
            session
        };
        let answer = self
            .with_thread_profile(
                Some(&thread.id),
                runtime.quick_ask(&session, &cwd, thread_session_settings(&thread), question),
            )
            .await?;
        Ok(QuickAskResult {
            answer,
            agent_id: thread.agent_key(),
            model: thread.model.clone(),
            parent_running: thread.status == "running",
            seconds: (started.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        })
    }
}
