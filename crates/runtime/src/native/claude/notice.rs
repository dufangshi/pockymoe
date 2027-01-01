//! Collaboration notices during a native Claude turn: a user message with
//! priority `next`, which Claude reads with its next tool result.
use super::ClaudeRuntime;
use crate::actor::NoticeInsertion;
use serde_json::json;
use std::sync::atomic::Ordering;

impl ClaudeRuntime {
    /// The turn itself, while Claude's main agent works on it. While it is idle
    /// and only background tasks or subagents hold the turn, a message would
    /// wake it: that is left to registered wakes and explicit messages.
    pub(super) async fn open_notice_slot(&self, id: &str, turn: &str) -> Option<String> {
        let session = self.session(id).await.ok()?;
        let ours = session
            .active
            .lock()
            .await
            .as_ref()
            .is_some_and(|(_, active)| active == turn);
        let open = ours
            && session.process.alive.load(Ordering::SeqCst)
            && !session.interrupting.load(Ordering::SeqCst)
            && session.completion.lock().unwrap().working();
        (open && crate::native::notice::CLAUDE.covers(&self.command).await).then(|| turn.to_owned())
    }

    pub(super) async fn write_notice(&self, id: &str, slot: &str, text: &str) -> NoticeInsertion {
        let session = match self.session(id).await {
            Ok(session) => session,
            Err(error) => return NoticeInsertion::Refused(error.to_string()),
        };
        // Held until it is written: the turn cannot end and another begin.
        let active = session.active.lock().await;
        if active.as_ref().is_none_or(|(_, active)| active != slot)
            || session.interrupting.load(Ordering::SeqCst)
        {
            return NoticeInsertion::Refused("the Claude turn is over".into());
        }
        let uuid = uuid::Uuid::new_v4().to_string();
        if !session.completion.lock().unwrap().add_notice(&uuid) {
            return NoticeInsertion::Refused("Claude finished its answer".into());
        }
        let message = json!({"type":"user","uuid":uuid,"session_id":session.raw,"parent_tool_use_id":null,"priority":"next","message":{"role":"user","content":[{"type":"text","text":text}]}});
        match session.process.write(message).await {
            Ok(()) => NoticeInsertion::Inserted,
            Err(error) => NoticeInsertion::Uncertain(error.to_string()),
        }
    }
}
