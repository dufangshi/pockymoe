//! What an ACP adapter reports about its harness's automatic review.
//!
//! codex-acp sends each review as a tool call of its own
//! (`guardian_assessment:<id>`) whose raw output is Codex's whole event;
//! claude-agent-acp fails the refused call and names the classifier in its
//! metadata, and says nothing about calls the classifier let through. An adapter
//! has no way to overrule a review, so allowing one means: the session asks the
//! owner, and the same action is then answered for them.
use super::modes::SessionMode;
use crate::auto_review::{action, record, request_id, without_remarks, DENIED, UNCHECKED};
use serde_json::{json, Value};

/// The advertised mode that really is an automatic review. Modes are looked up
/// per adapter: `auto` and `agent` mean other things elsewhere.
pub(super) fn mode(adapter: &str, available: &[SessionMode]) -> Option<String> {
    available
        .iter()
        .find(|mode| match adapter {
            "claude" => mode.id == "auto",
            "codex" => {
                mode.id == "agent"
                    && mode
                        .name
                        .as_deref()
                        .is_some_and(|name| name.to_lowercase().contains("auto review"))
            }
            _ => false,
        })
        .map(|mode| mode.id.clone())
}

pub(super) struct Reviewed {
    pub item: String,
    pub record: Value,
    /// For a review that belongs to no row.
    pub title: Option<String>,
    /// Codex's own turn, which has to change its reviewer by itself.
    pub turn: Option<String>,
    /// Set when the owner has to decide: subject, operation and identity.
    pub ask: Option<(String, &'static str, String)>,
}

const CODEX: &str = "guardian_assessment:";

/// The review in one `session/update`. `call`: the merged tool call it names.
pub(super) fn read(
    adapter: &str,
    turn: &str,
    update: &Value,
    call: impl Fn(&str) -> Option<Value>,
) -> Option<Reviewed> {
    let body = &update["update"];
    let id = body["toolCallId"].as_str()?;
    match adapter {
        "codex" => {
            let event = codex_event(body)?;
            let review = crate::native::codex::reviews::completed(turn, event)?;
            let mut record = review.record;
            let key = action(
                "command",
                &json!({ "command": review.title, "cwd": event["action"]["cwd"] }),
            );
            if record.get("allow").is_some() {
                record["allow"] = json!({ "action": key });
            }
            Some(Reviewed {
                title: review
                    .item
                    .starts_with("auto-review-")
                    .then(|| review.title.clone()),
                item: review.item,
                turn: event["turnId"].as_str().map(str::to_owned),
                record,
                ask: review
                    .unchecked
                    .then_some((review.title, review.operation, key)),
            })
        }
        "claude" => {
            let response = body.pointer("/_meta/claudeCode/toolResponse");
            if response.is_some_and(|r| r["decisionReasonType"] == "classifier") {
                let response = response?;
                let message = response["message"].as_str().unwrap_or("");
                let judged = crate::native::claude::judged_refusal(message);
                let reason = response["decisionReason"]
                    .as_str()
                    .unwrap_or(message)
                    .trim();
                let call = call(id).unwrap_or(Value::Null);
                let key = identity("claude", &call);
                let mut record = record(
                    if judged { DENIED } else { UNCHECKED },
                    Some(crate::native::claude::refusal_reason(reason, judged)),
                    None,
                );
                record["requestId"] = json!(request_id(turn, id));
                record["allow"] = json!({ "action": key });
                let subject = call["rawInput"]["command"]
                    .as_str()
                    .or(call["title"].as_str())
                    .unwrap_or("Tool")
                    .to_owned();
                let operation = super::modes::permission_operation(&json!({ "toolCall": call }));
                return Some(Reviewed {
                    item: id.into(),
                    record,
                    title: None,
                    turn: None,
                    ask: (!judged).then_some((subject, operation, key)),
                });
            }
            None
        }
        _ => None,
    }
}

/// Codex's review event, which the adapter sends as input or as output.
fn codex_event(body: &Value) -> Option<&Value> {
    body["toolCallId"].as_str()?.strip_prefix(CODEX)?;
    [&body["rawOutput"], &body["rawInput"]]
        .into_iter()
        .find(|event| event["review"].is_object())
}

/// The update is only about a review, which belongs on the row it reviewed.
pub(super) fn is_review(adapter: &str, update: &Value) -> bool {
    adapter == "codex" && codex_event(&update["update"]).is_some()
}

/// A tool call's identity, the same for the refused call and for the permission
/// request of its repetition.
pub(super) fn identity(adapter: &str, call: &Value) -> String {
    let input = &call["rawInput"];
    match (adapter, input["command"].as_str()) {
        // A request that also wants more access is another action.
        ("codex", Some(command))
            if input["url"].is_null() && input["additionalPermissions"].is_null() =>
        {
            let command = crate::native::codex::strip_shell_prefix(command);
            action(
                "command",
                &json!({ "command": command, "cwd": input["cwd"] }),
            )
        }
        _ => action("tool", &without_remarks(input)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes(list: &[(&str, &str)]) -> Vec<SessionMode> {
        list.iter()
            .map(|(id, name)| SessionMode {
                id: (*id).into(),
                name: Some((*name).into()),
            })
            .collect()
    }

    #[test]
    fn only_a_mode_known_to_review_counts() {
        let codex = modes(&[("workspace-write", "Default"), ("agent", "Auto review")]);
        assert_eq!(mode("codex", &codex).as_deref(), Some("agent"));
        assert_eq!(mode("codex", &modes(&[("agent", "Agent")])), None);
        let claude = modes(&[("default", "Manual"), ("auto", "Auto")]);
        assert_eq!(mode("claude", &claude).as_deref(), Some("auto"));
        assert_eq!(mode("opencode", &claude), None);
        assert_eq!(mode("claude", &codex), None);
    }

    #[test]
    fn a_codex_review_moves_onto_its_command() {
        let update = |review: Value| {
            json!({"update":{"toolCallId":"guardian_assessment:r","rawOutput":{"reviewId":"r","targetItemId":"c1",
                "review":review,"action":{"type":"command","command":"/bin/bash -lc 'make'","cwd":"/w"}}}})
        };
        let none = |_: &str| None;
        let denied = read(
            "codex",
            "turn",
            &update(json!({"status":"denied","riskLevel":"high","rationale":"No."})),
            none,
        )
        .unwrap();
        assert!(denied.ask.is_none());
        assert_eq!(denied.item, "c1");
        // The permission request of the retry is recognised.
        let asked = identity("codex", &json!({"rawInput":{"command":"make","cwd":"/w"}}));
        assert_eq!(denied.record["allow"]["action"], json!(asked));
        let failed = read("codex", "turn", &update(json!({"status":"timedOut"})), none).unwrap();
        assert_eq!(failed.ask.unwrap().0, "make");
        let wider = json!({"rawInput":{"command":"make","cwd":"/w","additionalPermissions":{}}});
        assert_ne!(identity("codex", &wider), asked);
        let running = json!({"update":{"toolCallId":"guardian_assessment:r","rawInput":{"review":{"status":"inProgress"}}}});
        assert!(is_review("codex", &running) && read("codex", "turn", &running, none).is_none());
    }

    #[test]
    fn a_claude_refusal_names_its_call() {
        let update = json!({"update":{"toolCallId":"t","status":"failed","_meta":{"claudeCode":{"toolResponse":{
            "decisionReasonType":"classifier","decisionReason":"Auto mode could not evaluate this action",
            "message":"This is not a judgment that the action is unsafe."}}}}});
        let call =
            |_: &str| Some(json!({"kind":"execute","title":"make","rawInput":{"command":"make"}}));
        let review = read("claude", "turn", &update, call).unwrap();
        assert_eq!(review.record["status"], UNCHECKED);
        assert_eq!(review.ask.unwrap().1, "command");
        assert!(!is_review("claude", &update));
    }
}
