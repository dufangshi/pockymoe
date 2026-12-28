//! What a person answered to an approval or a question, kept with the turn that
//! asked, so a transcript read later still says who decided what.
use super::*;
use pockymoe_protocol::{
    MessageSenderDto, ThreadActionRequestDto, ThreadAnsweredRequestDto, ThreadRequestAnswerDto,
};

/// The longest command, answer or message a record keeps.
const TEXT_LIMIT: usize = 2_000;

fn clip(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(TEXT_LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The longest subject a thread list carries.
const LIST_LIMIT: usize = 160;

/// A list's line about what a thread waits for.
pub(super) fn waiting(
    first: &ThreadActionRequestDto,
    count: usize,
) -> pockymoe_protocol::ThreadPendingRequestDto {
    let whole = subject(first);
    let line = whole.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = line.chars().take(LIST_LIMIT).collect();
    pockymoe_protocol::ThreadPendingRequestDto {
        count,
        kind: first.kind.clone(),
        created_at: first.created_at.clone(),
        id: Some(first.id.clone()),
        operation: first.operation.clone(),
        truncated: cut != whole.trim(),
        subject: (!cut.is_empty()).then_some(cut),
    }
}

/// The operation or question itself: the first question says it, a plan's only
/// repeats that it is a plan.
fn subject(request: &ThreadActionRequestDto) -> String {
    let named = request
        .questions
        .first()
        .map(|question| text(question, "question"))
        .filter(|named| !named.is_empty() && request.kind != "planDecision")
        .unwrap_or_else(|| request.title.trim());
    named.to_owned()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("").trim()
}

/// Whether choosing this option refuses. Its source says so in the option's
/// description ("reject once"); the label decides where it does not.
fn refuses(options: &Value, label: &str) -> bool {
    let kind = options
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| text(option, "label") == label)
        .map(|option| text(option, "description").to_lowercase())
        .unwrap_or_default();
    if kind.starts_with("reject") || kind.starts_with("deny") {
        return true;
    }
    if kind.starts_with("allow") {
        return false;
    }
    let label = label.to_lowercase();
    label == "no"
        || ["no,", "no ", "reject", "deny", "cancel", "decline"]
            .iter()
            .any(|word| label.starts_with(word))
}

/// The record of an answer in the UI's `{question: {answers: [...]}}` envelope.
fn describe(
    request: &ThreadActionRequestDto,
    allow: bool,
    answer: Option<&str>,
    message: Option<&str>,
    sender: Option<&MessageSenderDto>,
) -> ThreadAnsweredRequestDto {
    let given: Value = answer
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or(Value::Null);
    let said = |question: &Value| -> Vec<String> {
        given[text(question, "id")]["answers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|answer| !answer.is_empty())
            .map(clip)
            .collect()
    };
    let first = request.questions.first();
    let mut record = ThreadAnsweredRequestDto {
        id: request.id.clone(),
        item_id: request.item_id.clone(),
        kind: request.kind.clone(),
        operation: request.operation.clone(),
        outcome: String::new(),
        subject: clip(&subject(request)),
        option: None,
        message: message.map(clip).filter(|message| !message.is_empty()),
        answers: Vec::new(),
        created_at: now_rfc3339(),
        sender: sender.cloned(),
    };
    if request.kind == "requestUserInput" {
        record.answers = request
            .questions
            .iter()
            .filter(|_| allow)
            .filter_map(|question| {
                let secret = question["isSecret"].as_bool().unwrap_or(false);
                let answers = said(question);
                (!answers.is_empty()).then(|| ThreadRequestAnswerDto {
                    question: clip(match text(question, "question") {
                        "" => text(question, "header"),
                        question => question,
                    }),
                    answers: if secret { Vec::new() } else { answers },
                    secret,
                })
            })
            .collect();
        record.outcome = if record.answers.is_empty() {
            "dismissed"
        } else {
            "answered"
        }
        .into();
        return record;
    }
    record.option = first.and_then(|question| said(question).into_iter().next());
    let refused = !allow
        || record.message.is_some()
        || record.option.as_deref().is_some_and(|label| {
            refuses(&first.map_or(Value::Null, |q| q["options"].clone()), label)
        });
    record.outcome = if refused { "denied" } else { "allowed" }.into();
    record
}

impl Supervisor {
    pub(super) fn record_answered_request(
        &self,
        thread: &ThreadDto,
        request: &ThreadActionRequestDto,
        allow: bool,
        answer: Option<&str>,
        message: Option<&str>,
        sender: Option<&MessageSenderDto>,
    ) -> Result<()> {
        let record = describe(request, allow, answer, message, sender);
        let note = serde_json::to_string(&record)?;
        self.db.with(|conn| {
            // A harness can name the turn with its own id; the running turn is
            // the one that asked. Without either there is nothing to keep it in.
            conn.execute(
                "INSERT INTO thread_answered_requests(thread_id,turn_id,note)
                 SELECT thread_id,id,?3 FROM thread_turns
                 WHERE thread_id=?1 AND (id=?2 OR ?2 IS NULL OR NOT EXISTS(SELECT 1 FROM thread_turns WHERE thread_id=?1 AND id=?2))
                 ORDER BY ordinal DESC, rowid DESC LIMIT 1",
                params![
                    thread.id,
                    thread.active_turn_id.as_deref().or(request.turn_id.as_deref()),
                    note
                ],
            )?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: &str, questions: Value) -> ThreadActionRequestDto {
        ThreadActionRequestDto {
            id: "r".into(),
            kind: kind.into(),
            title: "Bash".into(),
            description: None,
            turn_id: None,
            item_id: Some("call-1".into()),
            created_at: now_rfc3339(),
            questions: questions.as_array().unwrap().clone(),
            accepts_message: true,
            operation: None,
        }
    }

    #[test]
    fn an_approval_says_what_was_allowed_and_with_which_option() {
        let ask = request(
            "permissionRequest",
            json!([{"id":"permission","question":"npm install","options":[
                {"label":"Always allow","description":"allow always"},
                {"label":"Not now","description":"reject once"}]}]),
        );
        let chose = |label: &str| json!({"permission":{"answers":[label]}}).to_string();
        let allowed = describe(&ask, true, Some(&chose("Always allow")), None, None);
        assert_eq!(
            (allowed.outcome.as_str(), allowed.subject.as_str()),
            ("allowed", "npm install")
        );
        assert_eq!(allowed.option.as_deref(), Some("Always allow"));
        // The option's own kind decides, not the wording and not `allow`.
        let denied = describe(&ask, true, Some(&chose("Not now")), None, None);
        assert_eq!(denied.outcome, "denied");
        let told = describe(&ask, false, None, Some(" keep dist "), None);
        assert_eq!(told.outcome, "denied");
        assert_eq!(told.message.as_deref(), Some("keep dist"));
        assert_eq!(describe(&ask, true, None, None, None).outcome, "allowed");
    }

    #[test]
    fn answers_are_kept_and_secrets_are_not() {
        let ask = request(
            "requestUserInput",
            json!([{"id":"a","question":"Where?"},{"id":"k","question":"Token","isSecret":true},{"id":"n","question":"Notes"}]),
        );
        let answers = json!({"a":{"answers":["Here","There"]},"k":{"answers":["hunter2"]},"n":{"answers":[" "]}}).to_string();
        let record = describe(&ask, true, Some(&answers), None, None);
        assert_eq!(record.outcome, "answered");
        assert_eq!(record.answers.len(), 2);
        assert_eq!(record.answers[0].answers, ["Here", "There"]);
        assert!(record.answers[1].secret && record.answers[1].answers.is_empty());
        assert!(!serde_json::to_string(&record).unwrap().contains("hunter2"));
        assert_eq!(describe(&ask, false, None, None, None).outcome, "dismissed");
    }

    #[test]
    fn lists_say_what_is_asked_in_one_line_and_whether_it_is_all() {
        let ask = |command: &str| request("permissionRequest", json!([{"question":command}]));
        let short = waiting(&ask("npm install"), 2);
        assert_eq!((short.count, short.truncated), (2, false));
        assert_eq!(short.subject.as_deref(), Some("npm install"));
        // Two lines in one, or a cut command, is not all there is to decide on.
        let lines = waiting(&ask("ls\nrm -rf /"), 1);
        assert_eq!(lines.subject.as_deref(), Some("ls rm -rf /"));
        assert!(lines.truncated);
        assert!(waiting(&ask(&"x".repeat(LIST_LIMIT + 1)), 1).truncated);
    }

    #[test]
    fn long_commands_are_cut_at_a_character() {
        let long = "界".repeat(TEXT_LIMIT + 5);
        assert_eq!(clip(&long).chars().count(), TEXT_LIMIT + 1);
    }
}
