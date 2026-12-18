use anyhow::{ensure, Result};
use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, value::RawValue, Value};

pub(super) const WIRE_LIMIT: usize = 72 * 1024 * 1024;
const PREVIEW_LIMIT: usize = 128 * 1024;
const TEXT_CHUNK: usize = 512 * 1024;

#[derive(Deserialize)]
struct Notification<'a> {
    method: &'a str,
    #[serde(borrow)]
    id: Option<&'a RawValue>,
    #[serde(borrow)]
    params: Params<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Params<'a> {
    session_id: &'a str,
    #[serde(borrow)]
    update: Update<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update<'a> {
    session_update: &'a str,
    tool_call_id: Option<&'a str>,
    status: Option<&'a str>,
    title: Option<&'a str>,
    kind: Option<&'a str>,
    message_id: Option<&'a str>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Block<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(rename = "mimeType")]
    mime: Option<&'a str>,
    #[serde(borrow)]
    text: Option<&'a RawValue>,
}

impl Block<'_> {
    fn image_label(&self) -> String {
        let mime = self
            .mime
            .filter(|mime| mime.len() <= 128)
            .unwrap_or("image");
        format!("Image: {mime} [inline data omitted]")
    }
}

struct ToolPreview;

impl<'de> Visitor<'de> for ToolPreview {
    type Value = String;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DSH tool content array")
    }

    fn visit_seq<Access: SeqAccess<'de>>(
        self,
        mut entries: Access,
    ) -> Result<String, Access::Error> {
        #[derive(Deserialize)]
        struct Entry<'a> {
            #[serde(borrow)]
            content: Block<'a>,
        }
        let mut preview = String::new();
        while let Some(entry) = entries.next_element::<Entry>()? {
            if preview.len() >= PREVIEW_LIMIT {
                preview.push_str("\n[Remaining tool output omitted]");
                while entries.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                break;
            }
            let block = entry.content;
            if !preview.is_empty() {
                preview.push_str("\n\n");
            }
            match (block.kind, block.text) {
                ("image", _) => preview.push_str(&block.image_label()),
                ("text", Some(raw)) if raw.get().len() + preview.len() <= PREVIEW_LIMIT => {
                    let text: String =
                        serde_json::from_str(raw.get()).map_err(serde::de::Error::custom)?;
                    preview.push_str(&text);
                }
                _ => preview.push_str("[Oversized tool content omitted]"),
            }
        }
        Ok(preview)
    }
}

pub(super) fn decode(frame: &[u8]) -> Result<Vec<Value>> {
    let invalid = || {
        anyhow::anyhow!(
            "ACP frame exceeds transport limit ({} bytes; not a supported DSH display update)",
            frame.len()
        )
    };
    let notification: Notification = serde_json::from_slice(frame).map_err(|_| invalid())?;
    let Params { session_id, update } = notification.params;
    let event = update.session_update;
    ensure!(
        notification.method == "session/update" && notification.id.is_none(),
        invalid()
    );
    ensure!(
        !session_id.is_empty()
            && [
                Some(session_id),
                update.tool_call_id,
                update.message_id,
                update.title,
                update.kind,
                update.status
            ]
            .into_iter()
            .flatten()
            .all(|field| field.len() <= 4096),
        invalid()
    );
    let wrap = |body: Value| json!({"jsonrpc":"2.0", "method":"session/update", "params":{"sessionId":session_id,"update":body}});
    tracing::debug!(bytes = frame.len(), "reducing large DSH display update");
    match event {
        "tool_call" | "tool_call_update" => {
            let tool = update
                .tool_call_id
                .filter(|id| !id.is_empty())
                .ok_or_else(invalid)?;
            let mut body = json!({"sessionUpdate":event,"toolCallId":tool,"status":update.status});
            if event == "tool_call" {
                body["title"] = json!(update.title);
                body["kind"] = json!(update.kind);
                body["rawInput"] = json!("[Oversized tool input omitted]");
            } else {
                let content = update.content.ok_or_else(invalid)?;
                let preview = serde_json::Deserializer::from_str(content.get())
                    .deserialize_seq(ToolPreview)
                    .map_err(|_| invalid())?;
                body["content"] =
                    json!([{"type":"content","content":{"type":"text","text":preview}}]);
            }
            Ok(vec![wrap(body)])
        }
        "agent_message_chunk" | "agent_thought_chunk" => {
            let content = update.content.ok_or_else(invalid)?;
            let block: Block = serde_json::from_str(content.get()).map_err(|_| invalid())?;
            #[derive(Deserialize)]
            struct Text<'a>(#[serde(borrow)] std::borrow::Cow<'a, str>);
            let text = match block.kind {
                "text" => {
                    serde_json::from_str::<Text>(block.text.ok_or_else(invalid)?.get())
                        .map_err(|_| invalid())?
                        .0
                }
                "image" => block.image_label().into(),
                _ => return Err(invalid()),
            };
            let mut rest = text.as_ref();
            let mut messages = Vec::new();
            while !rest.is_empty() {
                let mut end = rest.len().min(TEXT_CHUNK);
                while !rest.is_char_boundary(end) {
                    end -= 1;
                }
                messages.push(wrap(json!({
                    "sessionUpdate": event, "messageId": update.message_id,
                    "content": {"type":"text", "text": &rest[..end]}
                })));
                rest = &rest[end..];
            }
            Ok(messages)
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notification(update: Value) -> Value {
        json!({"jsonrpc":"2.0", "method":"session/update", "params":{"sessionId":"source", "update":update}})
    }

    #[test]
    fn split_committed_text_preserves_unicode_escapes_and_identity() {
        let text = format!(
            "{}中文🙂\n{}",
            "x".repeat(TEXT_CHUNK - 1),
            "\0".repeat(TEXT_CHUNK)
        );
        for event in ["agent_message_chunk", "agent_thought_chunk"] {
            let frame = notification(json!({"sessionUpdate":event,"messageId":"msg",
                "content":{"type":"text","text":text}}));
            let messages = decode(&serde_json::to_vec(&frame).unwrap()).unwrap();
            assert!(messages.len() > 1);
            let mut joined = String::new();
            for message in messages {
                assert!(serde_json::to_vec(&message).unwrap().len() <= 4 * 1024 * 1024);
                let params = &message["params"];
                assert_eq!(params["sessionId"], "source");
                assert_eq!(params["update"]["messageId"], "msg");
                assert_eq!(params["update"]["sessionUpdate"], event);
                joined.push_str(params["update"]["content"]["text"].as_str().unwrap());
            }
            assert_eq!(joined, text);
        }
    }

    #[test]
    fn compact_tool_call_never_rewrites_a_request_or_control_message() {
        let mut frame = notification(json!({"sessionUpdate":"tool_call", "toolCallId":"call",
            "title":"Write", "kind":"other", "status":"in_progress", "rawInput":{"data":"private"}}));
        let messages = decode(&serde_json::to_vec(&frame).unwrap()).unwrap();
        let tool = &messages[0]["params"]["update"];
        assert_eq!(tool["toolCallId"], "call");
        assert_eq!(tool["title"], "Write");
        assert!(!tool.to_string().contains("private"));
        frame["id"] = json!("request-id");
        assert!(decode(&serde_json::to_vec(&frame).unwrap()).is_err());
        frame.as_object_mut().unwrap().remove("id");
        frame["method"] = json!("session/request_permission");
        assert!(decode(&serde_json::to_vec(&frame).unwrap()).is_err());
        frame["method"] = json!("session/update");
        frame["params"]["update"]["sessionUpdate"] = json!("config_option_update");
        assert!(decode(&serde_json::to_vec(&frame).unwrap()).is_err());
        assert!(decode(br#"{"id":1,"result":{"stopReason":"end_turn"}}"#).is_err());
    }
}
