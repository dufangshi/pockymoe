use crate::actor::ImportSessionMeta;
use pockymoe_protocol::{ThreadHistoryItemDto, ThreadTurnDto};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

tokio::task_local!(pub(crate) static IMPORT: Capture);

#[derive(Clone)]
pub(crate) struct Capture {
    id: String,
    messages: Arc<Mutex<Messages>>,
}

#[derive(Default)]
struct Messages {
    chunks: Vec<(bool, String)>,
    size: usize,
}

pub(super) fn pending(method: &str, params: &Value) -> Option<Capture> {
    if method != "session/load" {
        return None;
    }
    IMPORT
        .try_with(Clone::clone)
        .ok()
        .filter(|capture| params["sessionId"] == capture.id)
}

impl Capture {
    pub(crate) fn new(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            messages: Default::default(),
        }
    }

    pub(super) fn record(&self, params: &Value) {
        let update = &params["update"];
        if params["sessionId"] != self.id || update["content"]["type"] != "text" {
            return;
        }
        let user = match update["sessionUpdate"].as_str() {
            Some("user_message_chunk") => true,
            Some("agent_message_chunk") => false,
            _ => return,
        };
        let Some(text) = update["content"]["text"]
            .as_str()
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        let mut messages = self.messages.lock().unwrap();
        messages.size = messages.size.saturating_add(text.len());
        if messages.size > 64 * 1024 * 1024 {
            messages.chunks.clear();
            return;
        }
        if let Some((_, previous)) = messages.chunks.last_mut().filter(|(role, _)| *role == user) {
            previous.push_str(text);
        } else if user || !messages.chunks.is_empty() {
            messages.chunks.push((user, text.to_owned()));
        }
    }

    pub(crate) fn finish(self, agent: &str) -> anyhow::Result<ImportSessionMeta> {
        let mut turns: Vec<ThreadTurnDto> = Vec::new();
        let mut messages = self.messages.lock().unwrap();
        anyhow::ensure!(
            messages.size <= 64 * 1024 * 1024,
            "ACP replay exceeds 64 MiB"
        );
        let chunks = std::mem::take(&mut messages.chunks);
        for (user, text) in chunks {
            if user {
                let id = format!("imported-{agent}-{}-{}", self.id, turns.len() + 1);
                turns.push(serde_json::from_value(json!({"id":id,"agentId":agent,"provider":"acp","status":"completed","items":[]}))?);
            }
            if let Some(turn) = turns.last_mut() {
                let role = if user { "userMessage" } else { "agentMessage" };
                let item: ThreadHistoryItemDto = serde_json::from_value(
                    json!({"id":format!("{}:{role}",turn.id),"kind":role,"text":text,"status":"completed","sequence":turn.items.len(),"sourceTurnId":turn.id}),
                )?;
                turn.items.push(item);
            }
        }
        Ok(ImportSessionMeta {
            agent_id: agent.into(),
            session_id: self.id,
            turns,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn captures_only_matching_load_text_and_coalesces_chunks() {
        for agent in [
            "antigravity",
            "copilot",
            "gemini",
            "cursor",
            "opencode",
            "deepseek",
            "custom",
        ] {
            let capture = Capture::new("example");
            IMPORT.scope(capture.clone(),async {
                let params=json!({"sessionId":"example"});
                assert!(pending("session/new",&params).is_none());
                assert!(pending("session/load",&json!({"sessionId":"other"})).is_none());
                let replay=pending("session/load",&params).unwrap();
                for (session,kind,text) in [("example","user_message_chunk","prompt"),("other","agent_message_chunk","wrong"),("example","agent_thought_chunk","hidden"),("example","agent_message_chunk","one "),("example","agent_message_chunk","two"),("example","user_message_chunk","next")] {
                    replay.record(&json!({"sessionId":session,"update":{"sessionUpdate":kind,"content":{"type":"text","text":text}}}));
                }
            }).await;
            let session = capture.finish(agent).unwrap();
            assert_eq!(session.turns.len(), 2);
            assert_eq!(session.turns[0].items[1].text, "one two");
            assert_eq!(session.turns[1].items[0].text, "next");
        }
    }
}
