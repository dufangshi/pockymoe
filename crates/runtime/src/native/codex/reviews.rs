//! Codex's automatic approval review (`approvalsReviewer: "auto_review"`).
//!
//! Its notifications are marked unstable, so every field may be missing: a
//! review that cannot be read as a judgement counts as one without a verdict,
//! which leaves the decision to the owner.
use crate::auto_review::{action, record, request_id, APPROVED, DENIED, UNCHECKED};
use serde_json::{json, Map, Value};

/// The approval reviewer for the thread, in the field Codex takes it in.
pub(super) const FIELD: &str = "approvalsReviewer";
pub(super) const OWNER: &str = "user";
pub(super) const REVIEWER: &str = "auto_review";

const FEATURE: &str = "guardian_approval";
/// Codex marks a review that broke down as denied and says so in its reason.
const FAILED: &str = "Automatic approval review failed";

/// One finished review.
pub(crate) struct Review {
    /// The row it belongs to, or the review's own id when it names none.
    pub item: String,
    /// What to call that row when it has none (a network request).
    pub title: String,
    pub operation: &'static str,
    pub record: Value,
    /// The action's identity, as an approval request for it has.
    pub action: String,
    pub unchecked: bool,
}

pub(crate) fn completed(turn: &str, params: &Value) -> Option<Review> {
    let review = &params["review"];
    let asked = &params["action"];
    let reason = review["rationale"].as_str();
    let risk = review["riskLevel"].as_str();
    let status = match review["status"].as_str() {
        // The turn was stopped: nothing is left to decide.
        Some("aborted" | "inProgress") => return None,
        Some("approved") => APPROVED,
        Some("denied") if risk.is_some() && !reason.is_some_and(|r| r.starts_with(FAILED)) => {
            DENIED
        }
        _ => UNCHECKED,
    };
    let review_id = params["reviewId"].as_str().unwrap_or("review");
    let item = params["targetItemId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("auto-review-{review_id}"));
    let action = command_action(asked);
    // The status already says that much; what follows is why.
    let why = reason.map(|r| match r.strip_prefix(FAILED) {
        Some(rest) => rest.trim_start_matches([':', ' ']),
        None => r,
    });
    let mut record = record(status, why, risk);
    if status != APPROVED {
        record["requestId"] = json!(request_id(turn, &item));
        record["allow"] = if status == DENIED {
            json!({ "event": event(params) })
        } else {
            json!({ "action": action })
        };
    }
    let (title, operation) = title(asked);
    Some(Review {
        item,
        title,
        operation,
        record,
        action,
        unchecked: status == UNCHECKED,
    })
}

/// A command's identity: the review and the approval request both carry its
/// text and directory.
pub(super) fn command_action(value: &Value) -> String {
    action(
        "command",
        &json!({"command": value["command"], "cwd": value["cwd"]}),
    )
}

fn title(action: &Value) -> (String, &'static str) {
    let text = |key: &str| action[key].as_str().unwrap_or("").to_owned();
    match action["type"].as_str().unwrap_or("") {
        "command" => (
            super::mapping::strip_shell_prefix(&text("command")),
            "command",
        ),
        "execve" => (
            action["argv"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
            "command",
        ),
        "writeStdin" => (text("stdin"), "command"),
        "applyPatch" => (
            format!(
                "Edit {}",
                action["files"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            "edit",
        ),
        "networkAccess" => (format!("Connect to {}", text("target")), "network"),
        "mcpToolCall" => (format!("{}: {}", text("server"), text("toolName")), "tool"),
        "requestPermissions" => ("Use more permissions".into(), "tool"),
        _ => ("Run an action".into(), "tool"),
    }
}

/// The refused review as `thread/approveGuardianDeniedAction` takes it back:
/// Codex's own event, whose names are in snake case.
fn event(params: &Value) -> Value {
    let review = &params["review"];
    json!({
        "id": params["reviewId"],
        "target_item_id": params["targetItemId"],
        "turn_id": params["turnId"],
        "started_at_ms": params["startedAtMs"],
        "completed_at_ms": params["completedAtMs"],
        "status": "denied",
        "risk_level": review["riskLevel"],
        "user_authorization": review["userAuthorization"],
        "rationale": review["rationale"],
        "decision_source": "agent",
        "action": params["action"].as_object().map(snake_action),
    })
}

fn snake_action(action: &Map<String, Value>) -> Value {
    action
        .iter()
        .map(|(key, value)| {
            let value = match (key.as_str(), value.as_str()) {
                ("type" | "source" | "protocol", Some(name)) => json!(snake(name)),
                _ => value.clone(),
            };
            (snake(key), value)
        })
        .collect::<Map<_, _>>()
        .into()
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// Whether this Codex can review approvals itself: the feature is on, and no
/// administrator's requirement keeps the reviewer out.
pub(super) fn supported(features: &Value, requirements: &Value) -> bool {
    let offered = features["data"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|feature| feature["name"] == FEATURE && feature["enabled"] == true);
    let allowed = requirements["requirements"]["allowedApprovalsReviewers"]
        .as_array()
        .is_none_or(|allowed| allowed.iter().any(|name| name == REVIEWER));
    offered && allowed
}

/// Codex repeats every outcome as a warning. The row already shows it; what
/// else the reviewer warns about is worth a notice.
pub(super) fn repeats_a_review(message: &str) -> bool {
    message
        .trim_start()
        .starts_with("Automatic approval review")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(review: Value) -> Value {
        json!({"threadId":"t","turnId":"n","reviewId":"r1","targetItemId":"call_1","startedAtMs":1,"completedAtMs":2,
            "decisionSource":"agent","review":review,
            "action":{"type":"command","source":"unifiedExec","command":"/bin/bash -lc 'touch /x'","cwd":"/w"}})
    }

    #[test]
    fn a_judged_refusal_differs_from_one_without_a_verdict() {
        let denied = completed(
            "turn",
            &params(json!({"status":"denied","riskLevel":"high","userAuthorization":"low","rationale":"Outside."})),
        )
        .unwrap();
        assert!(!denied.unchecked);
        assert_eq!(
            (denied.item.as_str(), denied.title.as_str()),
            ("call_1", "touch /x")
        );
        assert_eq!(denied.record["status"], DENIED);
        assert_eq!(denied.record["risk"], "high");
        assert_eq!(denied.record["requestId"], "review:turn:call_1");
        let event = &denied.record["allow"]["event"];
        assert_eq!(event["action"]["source"], "unified_exec");
        assert_eq!(event["risk_level"], "high");
        for review in [
            json!({"status":"denied","riskLevel":null,"rationale":"Automatic approval review failed: x"}),
            json!({"status":"denied","riskLevel":"high","rationale":"Automatic approval review failed: x"}),
            json!({"status":"timedOut"}),
            json!({"status":"something new"}),
            json!(null),
        ] {
            let review = completed("turn", &params(review)).unwrap();
            assert!(review.unchecked);
            assert_eq!(review.record["status"], UNCHECKED);
            assert_eq!(review.record["allow"]["action"], json!(review.action));
        }
        let approved = completed("turn", &params(json!({"status":"approved"}))).unwrap();
        assert!(approved.record.get("allow").is_none());
        assert!(completed("turn", &params(json!({"status":"aborted"}))).is_none());
    }

    #[test]
    fn a_network_review_has_its_own_row() {
        let mut network = params(json!({"status":"timedOut"}));
        network["targetItemId"] = Value::Null;
        network["action"] = json!({"type":"networkAccess","target":"example.com:443"});
        let review = completed("turn", &network).unwrap();
        assert_eq!(review.item, "auto-review-r1");
        assert_eq!(review.title, "Connect to example.com:443");
        assert_eq!(review.operation, "network");
    }

    #[test]
    fn support_needs_the_feature_and_no_rule_against_it() {
        let on = json!({"data":[{"name":FEATURE,"enabled":true}]});
        assert!(supported(&on, &json!({"requirements":null})));
        assert!(supported(
            &on,
            &json!({"requirements":{"allowedApprovalsReviewers":["user","auto_review"]}})
        ));
        assert!(!supported(
            &on,
            &json!({"requirements":{"allowedApprovalsReviewers":["user"]}})
        ));
        assert!(!supported(&Value::Null, &Value::Null));
    }
}
