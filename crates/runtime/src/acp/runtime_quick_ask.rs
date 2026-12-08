//! Quick ask (docs/quick-ask.md) on DSH: the bridge forks the session at its
//! last finished turn (a running turn is left out and keeps running), a DSH
//! process of its own answers one hidden prompt on that fork, and the fork's
//! session files are removed. The fork's prompt repeats the session's own
//! (same system prompt, tools and messages), so the provider's cache answers
//! most of it. Other ACP agents have no quick ask.
use super::*;
use crate::actor::{QuickAnswer, QuickPhase, QuickStream, QuickUsage};
use std::collections::HashMap;

/// Item kinds a side answer may produce; anything else is a tool call.
const ANSWER_ITEMS: [&str; 4] = ["agentMessage", "reasoning", "userMessage", "plan"];

impl AcpRuntime {
    pub(super) async fn dsh_quick_ask(
        &self,
        session_id: &str,
        cwd: &str,
        settings: SessionSettings,
        prompt: &str,
        stream: QuickStream,
    ) -> Result<QuickAnswer> {
        let started = std::time::Instant::now();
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
        tracing::debug!(
            fork_ms = started.elapsed().as_millis() as u64,
            "quick ask: DSH session forked"
        );
        let answer = tokio::time::timeout(
            Duration::from_secs(300),
            self.ask_fork(&child, cwd, settings, prompt, &stream, started),
        )
        .await
        .unwrap_or_else(|_| {
            Err(anyhow!(
                "timeout: DSH did not answer the quick ask within 5 minutes"
            ))
        });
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
        stream: &QuickStream,
        started: std::time::Instant,
    ) -> Result<QuickAnswer> {
        self.resume_session(child, Some(cwd), settings.clone())
            .await?;
        tracing::debug!(
            ready_ms = started.elapsed().as_millis() as u64,
            "quick ask: DSH fork loaded"
        );
        let bus = EventBus::new();
        let mut events = bus.subscribe();
        // Stop ends the fork's turn; so does the first tool call.
        let cancel = stream.cancel.child_token();
        let watcher = {
            let cancel = cancel.clone();
            let stream = stream.clone();
            tokio::spawn(async move {
                let mut usage = QuickUsage::default();
                let mut refused = 0u32;
                let mut text = AnswerText::default();
                while let Ok(event) = events.recv().await {
                    match event.event_type {
                        pockymoe_protocol::ThreadEventType::ThreadOutputDelta => {
                            if let (Some(item), Some(delta)) = (
                                event.payload["itemId"].as_str(),
                                event.payload["delta"].as_str(),
                            ) {
                                text.delta(item, delta, &stream);
                            }
                        }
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
                        pockymoe_protocol::ThreadEventType::ThreadItemStarted
                        | pockymoe_protocol::ThreadEventType::ThreadItemCompleted => {
                            if let (Some(item), Some(kind)) = (
                                event.payload["item"]["id"].as_str(),
                                event.payload["item"]["kind"].as_str(),
                            ) {
                                text.kind(item, kind, &stream);
                            }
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
        stream.phase(QuickPhase::Thinking);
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
        if stream.cancel.is_cancelled() {
            anyhow::bail!("stopped: the quick ask was stopped");
        }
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
            model: None,
            usage,
            refused_tools,
        })
    }
}

/// Streams the fork's answer text: deltas of its agent messages, in order,
/// separate messages as paragraphs. The ACP mapper streams a message's text
/// before it emits the message item, under ids `<turn>:assistant:<n>`
/// (reasoning is `<turn>:thought:<n>`); a delta of an item it cannot place
/// yet waits for that item's event. Reasoning and anything else is dropped.
#[derive(Default)]
struct AnswerText {
    kinds: HashMap<String, bool>,
    waiting: HashMap<String, String>,
    last: Option<String>,
}

impl AnswerText {
    fn kind(&mut self, item: &str, kind: &str, stream: &QuickStream) {
        let answer = kind == "agentMessage";
        if self.kinds.insert(item.to_owned(), answer).is_none() {
            if let Some(text) = self.waiting.remove(item).filter(|_| answer) {
                self.send(item, &text, stream);
            }
        }
    }
    fn delta(&mut self, item: &str, delta: &str, stream: &QuickStream) {
        let known = self.kinds.get(item).copied().or_else(|| {
            if item.contains(":assistant:") {
                Some(true)
            } else if item.contains(":thought:") {
                Some(false)
            } else {
                None
            }
        });
        match known {
            Some(true) => self.send(item, delta, stream),
            Some(false) => {}
            None => self
                .waiting
                .entry(item.to_owned())
                .or_default()
                .push_str(delta),
        }
    }
    fn send(&mut self, item: &str, text: &str, stream: &QuickStream) {
        if text.is_empty() {
            return;
        }
        match self.last.as_deref() {
            None => stream.phase(QuickPhase::Writing),
            Some(last) if last != item => stream.text("\n\n"),
            Some(_) => {}
        }
        self.last = Some(item.to_owned());
        stream.text(text);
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
    use crate::actor::{QuickPhase, QuickProgress, QuickStream};

    #[test]
    fn only_answer_text_streams_as_it_comes() {
        let (stream, mut progress) = QuickStream::new(Default::default());
        let mut text = super::AnswerText::default();
        text.delta("t1:thought:1", "hmm", &stream);
        text.delta("t1:assistant:1", "Hel", &stream);
        text.delta("t1:assistant:1", "lo", &stream);
        // An item placed only by its event.
        text.delta("other", "later", &stream);
        text.kind("other", "agentMessage", &stream);
        text.delta("tool-1", "output", &stream);
        text.kind("tool-1", "commandExecution", &stream);
        drop(stream);
        let mut got = Vec::new();
        while let Ok(item) = progress.try_recv() {
            got.push(item);
        }
        assert_eq!(
            got,
            vec![
                QuickProgress::Phase(QuickPhase::Writing),
                QuickProgress::Text("Hel".into()),
                QuickProgress::Text("lo".into()),
                QuickProgress::Text("\n\n".into()),
                QuickProgress::Text("later".into()),
            ]
        );
    }

    #[test]
    fn only_a_plain_session_id_names_a_directory() {
        assert!(super::dsh_session_dirs("../x").is_empty());
        assert!(super::dsh_session_dirs("").is_empty());
        assert!(super::dsh_session_dirs("a/b").is_empty());
    }
}
