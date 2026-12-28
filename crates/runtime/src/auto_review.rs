//! Automatic approval (`approvalMode: "auto"`): the harness's own reviewer
//! answers approvals instead of the owner (docs/auto-approval.md).
//!
//! What a review said is kept on the reviewed row as `extra.autoReview`. A
//! refusal the owner may overrule carries `allow`, which only the runtime that
//! wrote it reads. A review that ended without a verdict is never a silent
//! refusal: the owner gets a card in the request dock.
use crate::actor::EventBus;
use pockymoe_protocol::{now_rfc3339, ThreadActionRequestDto, ThreadEventEnvelope};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex};

/// The thread's `approvalMode` for automatic approval.
pub const MODE: &str = "auto";

pub(crate) const APPROVED: &str = "approved";
/// The reviewer judged the action too risky.
pub(crate) const DENIED: &str = "denied";
/// The reviewer gave no verdict (it failed, timed out or could not look).
pub(crate) const UNCHECKED: &str = "unchecked";

/// The most of a reviewer's reason a row keeps.
const REASON_CHARS: usize = 2_000;

pub(crate) fn record(status: &str, reason: Option<&str>, risk: Option<&str>) -> Value {
    let mut record = json!({ "status": status });
    if let Some(reason) = reason.map(str::trim).filter(|reason| !reason.is_empty()) {
        record["reason"] = json!(reason.chars().take(REASON_CHARS).collect::<String>());
    }
    if let Some(risk) = risk {
        record["risk"] = json!(risk);
    }
    record
}

/// The id a refused row's override and a no-verdict card answer to.
pub(crate) fn request_id(turn: &str, item: &str) -> String {
    format!("review:{turn}:{item}")
}

/// The turn and item a review request id names.
pub(crate) fn parse_request_id(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix("review:")?
        .split_once(':')
        .filter(|(turn, item)| !turn.is_empty() && !item.is_empty())
}

/// The request a review leaves to the owner.
pub(crate) fn request(
    turn: &str,
    item: &str,
    subject: &str,
    operation: &str,
    reason: Option<&str>,
) -> ThreadActionRequestDto {
    ThreadActionRequestDto {
        id: request_id(turn, item),
        kind: "permissionRequest".into(),
        title: subject.into(),
        description: reason.map(str::to_owned),
        turn_id: Some(turn.into()),
        item_id: Some(item.into()),
        created_at: now_rfc3339(),
        questions: vec![json!({
            "id": "permission",
            "header": "Permission",
            "question": subject,
            "isOther": false,
            "isSecret": false,
            "options": [
                {"label": "Yes", "description": "allow once"},
                {"label": "No", "description": "reject once"},
            ],
        })],
        accepts_message: true,
        operation: Some(operation.into()),
    }
}

/// Open no-verdict cards of a runtime's sessions.
#[derive(Default)]
pub(crate) struct Cards {
    open: Mutex<HashMap<String, Card>>,
    changed: tokio::sync::Notify,
}

struct Card {
    session: String,
    thread: String,
    /// What the harness would ask with, to recognise its own later request.
    operation: String,
    dto: ThreadActionRequestDto,
    bus: EventBus,
}

impl Cards {
    pub fn open(
        &self,
        session: &str,
        thread: &str,
        operation: String,
        dto: ThreadActionRequestDto,
        bus: &EventBus,
    ) {
        let card = Card {
            session: session.into(),
            thread: thread.into(),
            operation,
            dto: dto.clone(),
            bus: bus.clone(),
        };
        self.open.lock().unwrap().insert(dto.id.clone(), card);
        bus.emit(ThreadEventEnvelope {
            event_type: "thread.request.created".into(),
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload: json!({"turnId": dto.turn_id, "request": dto}),
        });
    }
    /// Take one card out of the dock; false when it is already gone.
    pub fn close(&self, id: &str) -> bool {
        let Some(card) = self.open.lock().unwrap().remove(id) else {
            return false;
        };
        card.bus.emit(ThreadEventEnvelope {
            event_type: "thread.request.resolved".into(),
            thread_id: card.thread,
            timestamp: now_rfc3339(),
            payload: json!({"requestId": id, "turnId": card.dto.turn_id}),
        });
        self.changed.notify_waiters();
        true
    }
    /// The agent asked for the same thing again, now of the owner: that request
    /// takes the card's place.
    pub fn replaced(&self, session: &str, operation: &str) {
        self.close_where(|card| card.session == session && card.operation == operation);
    }
    pub fn close_session(&self, session: &str) {
        self.close_where(|card| card.session == session);
    }
    fn close_where(&self, matches: impl Fn(&Card) -> bool) {
        let ids: Vec<String> = self
            .open
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, card)| matches(card))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.close(&id);
        }
    }
    pub fn waiting(&self, session: &str) -> bool {
        self.open
            .lock()
            .unwrap()
            .values()
            .any(|card| card.session == session)
    }
    pub fn of_thread(&self, thread: &str) -> Vec<ThreadActionRequestDto> {
        self.open
            .lock()
            .unwrap()
            .values()
            .filter(|card| card.thread == thread)
            .map(|card| card.dto.clone())
            .collect()
    }
    /// Until the owner has answered every card of a session.
    pub async fn answered(&self, session: &str) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if !self.waiting(session) {
                return;
            }
            changed.await;
        }
    }
}

/// Actions the owner allowed after a refusal: each runs once without asking
/// again, and only when it is exactly the same action.
#[derive(Default)]
pub(crate) struct Grants(Mutex<Vec<(String, Option<String>)>>);

impl Grants {
    /// `turn`: the one running when the owner answered.
    pub fn add(&self, action: String, turn: Option<String>) {
        self.0.lock().unwrap().push((action, turn));
    }
    pub fn take(&self, action: &str) -> bool {
        let mut grants = self.0.lock().unwrap();
        match grants.iter().position(|(given, _)| given == action) {
            Some(index) => {
                grants.remove(index);
                true
            }
            None => false,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap().is_empty()
    }
    /// A grant given during a turn may be used by the next one; no later.
    pub fn expire(&self, turn: &str) {
        self.0
            .lock()
            .unwrap()
            .retain(|(_, given)| given.as_deref() == Some(turn));
    }
}

/// One action's identity: a digest of its name and input, whatever the order of
/// the input's keys.
pub(crate) fn action(name: &str, input: &Value) -> String {
    fn canonical(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                let mut keys: Vec<_> = map.keys().collect();
                keys.sort();
                out.push('{');
                for key in keys {
                    out.push_str(&json!(key).to_string());
                    out.push(':');
                    canonical(&map[key], out);
                    out.push(',');
                }
                out.push('}');
            }
            Value::Array(list) => {
                out.push('[');
                for value in list {
                    canonical(value, out);
                    out.push(',');
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut text = json!(name).to_string();
    canonical(input, &mut text);
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// A tool call's input without what the agent may word differently next time.
pub(crate) fn without_remarks(input: &Value) -> Value {
    let mut input = input.clone();
    if let Some(input) = input.as_object_mut() {
        input.remove("description");
        input.remove("timeout");
    }
    input
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_covers_the_same_action_once() {
        let grants = Grants::default();
        let run = action("Bash", &json!({"command":"make","description":"Build"}));
        assert_eq!(
            run,
            action("Bash", &json!({"description":"Build","command":"make"}))
        );
        grants.add(run.clone(), Some("t1".into()));
        assert!(!grants.take(&action("Bash", &json!({"command":"make install"}))));
        assert!(!grants.take(&action(
            "Write",
            &json!({"command":"make","description":"Build"})
        )));
        // It survives the turn it was given in, for the turn the answer starts.
        grants.expire("t1");
        assert!(grants.take(&run));
        assert!(!grants.take(&run));
        grants.add(run.clone(), Some("t1".into()));
        grants.expire("t2");
        assert!(grants.is_empty());
    }

    #[test]
    fn request_ids_name_the_turn_and_the_item() {
        let id = request_id("turn", "exec:1");
        assert_eq!(parse_request_id(&id), Some(("turn", "exec:1")));
        assert_eq!(parse_request_id("perm-1"), None);
        assert_eq!(parse_request_id("review::x"), None);
    }

    #[tokio::test]
    async fn a_card_is_answered_replaced_or_closed_with_its_session() {
        let bus = EventBus::new();
        let cards = Cards::default();
        let open = |item: &str| {
            cards.open(
                "s",
                "thread",
                format!("op-{item}"),
                request("turn", item, "make", "command", None),
                &bus,
            )
        };
        open("a");
        assert_eq!(cards.of_thread("thread").len(), 1);
        assert!(!cards.waiting("other"));
        cards.replaced("s", "op-b");
        assert!(cards.waiting("s"));
        assert!(cards.close(&request_id("turn", "a")));
        assert!(!cards.close(&request_id("turn", "a")));
        cards.answered("s").await;
        open("b");
        cards.replaced("s", "op-b");
        open("c");
        cards.close_session("s");
        assert!(!cards.waiting("s"));
    }
}
