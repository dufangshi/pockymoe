//! Quick ask (docs/quick-ask.md) on DSH: the bridge forks the session at its
//! last finished turn (a running turn is left out and keeps running), a DSH
//! process of its own answers one hidden prompt on that fork, and the fork's
//! session files are removed. The fork's prompt repeats the session's own
//! (same system prompt, tools and messages), so the provider's cache answers
//! most of it. Other ACP agents have no quick ask.
use super::*;
use crate::actor::{QuickAnswer, QuickUsage};

/// Item kinds a side answer may produce; anything else is a tool call.
const ANSWER_ITEMS: [&str; 4] = ["agentMessage", "reasoning", "userMessage", "plan"];

impl AcpRuntime {
    pub(super) async fn dsh_quick_ask(
        &self,
        session_id: &str,
        cwd: &str,
        settings: SessionSettings,
        prompt: &str,
    ) -> Result<QuickAnswer> {
        let (bridge, raw) = {
            let sessions = self.inner.sessions.lock().await;
            let live = sessions
                .iter()
                .find(|(key, live)| {
                    session_ids_match(key, session_id)
                        || session_ids_match(&live.session_id, session_id)
                })
                .map(|(_, live)| live)
                .ok_or_else(|| anyhow!("unsupported_quick_ask: the DSH session is not loaded"))?;
            let bridge = live
                .dsh
                .clone()
                .filter(|_| live.negotiated.fork)
                .ok_or_else(|| anyhow!("unsupported_quick_ask: this DSH cannot fork sessions"))?;
            (bridge, live.session_id.clone())
        };
        // The bridge keeps a turn only once it has ended, so a running turn
        // is not part of the fork and goes on untouched.
        let forked = bridge
            .call("fork", json!({"sessionId": raw, "rollbackCount": 0}))
            .await?;
        let child = Self::scoped_id(
            "deepseek",
            forked["sessionId"]
                .as_str()
                .ok_or_else(|| anyhow!("DSH fork returned no session id"))?,
        );
        let answer = tokio::time::timeout(
            Duration::from_secs(300),
            self.ask_fork(&child, cwd, settings, prompt),
        )
        .await
        .unwrap_or_else(|_| Err(anyhow!("DSH did not answer the quick ask in time")));
        if let Err(error) = self.release_session(&child).await {
            tracing::warn!(%error, "quick ask could not release its DSH fork");
        }
        if let Err(error) = self.discard_session_store(&child).await {
            tracing::warn!(%error, "quick ask could not remove its DSH fork");
        }
        answer
    }

    async fn ask_fork(
        &self,
        child: &str,
        cwd: &str,
        settings: SessionSettings,
        prompt: &str,
    ) -> Result<QuickAnswer> {
        self.resume_session(child, Some(cwd), settings.clone())
            .await?;
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        let cancel = CancellationToken::new();
        let watcher = {
            let cancel = cancel.clone();
            tokio::spawn(async move {
                let mut usage = QuickUsage::default();
                let mut refused = 0u32;
                while let Ok(event) = events.recv().await {
                    match event.event_type {
                        pockymoe_protocol::ThreadEventType::RuntimeUsageUpdated => {
                            if let Some(tokens) =
                                crate::usage::normalize_usage(&event.payload["usage"])
                            {
                                let n = |key: &str| tokens["total"][key].as_u64().unwrap_or(0);
                                usage.requests += 1;
                                usage.input_tokens += n("inputTokens");
                                usage.cached_input_tokens += n("cachedInputTokens");
                                usage.cache_write_input_tokens += n("cacheWriteInputTokens");
                                usage.output_tokens += n("outputTokens");
                            }
                        }
                        pockymoe_protocol::ThreadEventType::ThreadItemStarted
                            if !event.payload["item"]["kind"]
                                .as_str()
                                .is_some_and(|kind| ANSWER_ITEMS.contains(&kind)) =>
                        {
                            // A side question has no tools: stop at the first attempt.
                            refused += 1;
                            cancel.cancel();
                        }
                        pockymoe_protocol::ThreadEventType::ThreadRequestCreated => {
                            refused += 1;
                            cancel.cancel();
                        }
                        _ => {}
                    }
                }
                (usage, refused)
            })
        };
        let id = uuid::Uuid::new_v4().to_string();
        let items = self
            .start_turn(
                StartTurnInput {
                    provider_session_id: child.into(),
                    prompt: prompt.into(),
                    model: settings.model,
                    reasoning_effort: settings.effort,
                    sandbox_mode: settings.sandbox_mode,
                    collaboration_mode: None,
                    approval_mode: settings.approval_mode,
                    performance_mode: settings.performance_mode,
                    thread_id: format!("quick-ask:{id}"),
                    turn_id: id,
                    // Not hidden: the private bus must carry the usage reports.
                    hidden: false,
                    images: Vec::new(),
                    title: None,
                    context_delivered: true,
                },
                bus.clone(),
                cancel,
            )
            .await;
        drop(bus);
        let (usage, refused_tools) = watcher.await.unwrap_or_default();
        let answer = items?
            .iter()
            .filter(|item| item.kind == "agentMessage")
            .map(|item| item.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        Ok(QuickAnswer {
            answer,
            method: "dsh-fork".into(),
            usage,
            refused_tools,
        })
    }
}

/// The directories DSH keeps a session in: `sessions/<project>/<id>` under
/// `DSH_HOME` (default `~/.dsh`), as the bridge's own launch resolves it.
pub(super) fn dsh_session_dirs(raw: &str) -> Vec<PathBuf> {
    if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Vec::new();
    }
    let Some(home) = std::env::var_os("DSH_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".dsh")))
    else {
        return Vec::new();
    };
    std::fs::read_dir(home.join("sessions"))
        .into_iter()
        .flatten()
        .filter_map(|project| Some(project.ok()?.path().join(raw)))
        .filter(|dir| dir.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_plain_session_id_names_a_directory() {
        assert!(super::dsh_session_dirs("../x").is_empty());
        assert!(super::dsh_session_dirs("").is_empty());
        assert!(super::dsh_session_dirs("a/b").is_empty());
    }
}
