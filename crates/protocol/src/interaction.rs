use serde::{Deserialize, Serialize};

pub const THREAD_INTERACTION_SKILL: &str =
    include_str!("../../../skills/thread-interaction/SKILL.md");

/// Navigation for old CLI clients. Command help owns the instructions.
pub const THREAD_INTERACTION_GUIDES: &[(&str, &str, &str)] = &[
    (
        "preview",
        "Web previews",
        "See pockymoe preview --help and pockymoe preview share --help.\n",
    ),
    (
        "delegate",
        "Delegate and wait",
        "See pockymoe thread create --help and pockymoe thread wait --help.\n",
    ),
    (
        "messaging",
        "Send work or ask",
        "See pockymoe thread send --help and pockymoe thread ask --help.\n",
    ),
    (
        "inbox",
        "Read and acknowledge mail",
        "See pockymoe inbox --help and pockymoe inbox wait --help.\n",
    ),
    ("tasks", "Task board", "See pockymoe task --help.\n"),
    (
        "worktrees",
        "Working copies",
        "See pockymoe worktree --help. Use its returned path as cwd.\n",
    ),
    (
        "devices",
        "Cross-device collaboration",
        "See pockymoe device --help and pockymoe thread create --help.\n",
    ),
    ("transcript", "History", "See pockymoe transcript --help.\n"),
    (
        "connection",
        "Local connection",
        "See pockymoe help admin.\n",
    ),
    (
        "models",
        "Upstream access",
        "See pockymoe model --help and pockymoe model list --help.\n",
    ),
    ("plane", "Work items", "See pockymoe plane --help.\n"),
    (
        "slack-triage",
        "Slack reports",
        "See pockymoe plane --help and docs/plane.md.\n",
    ),
    (
        "automation",
        "Triggers",
        "See pockymoe automation --help.\n",
    ),
];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSendInput {
    pub text: String,
    #[serde(default = "inbox_delivery")]
    pub delivery: String,
    #[serde(default = "inbox_delivery")]
    pub notify_delivery: String,
    #[serde(default)]
    pub from_thread_id: Option<String>,
    #[serde(default)]
    pub notify_on_complete: bool,
    #[serde(default)]
    pub client_request_id: Option<String>,
    /// One-line summary. Lets a receiver triage from a listing or an unread notice
    /// without opening the message, and gives a sender something to name work by.
    #[serde(default)]
    pub subject: Option<String>,
    /// What the message is for: result, question, status or task. Freeform text
    /// alone forces the receiver to read everything to find out whether anything is
    /// expected of it. Defaults to `status` - the least demanding reading.
    #[serde(default)]
    pub kind: Option<String>,
    /// Message this answers, so an exchange correlates instead of relying on prose.
    #[serde(default)]
    pub in_reply_to: Option<String>,
    /// Why handling this at the next checkpoint would cause harm or wasted work.
    /// Required for peer direct/steer; omitted fields preserve legacy retry hashes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_reason: Option<String>,
    /// Opt in to replacing older full status snapshots from this sender on this
    /// topic. Never used to merge results, questions, tasks or incremental patches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic_key: Option<String>,
    /// Send a task to a delegate whose last turns all failed anyway. Without it
    /// a thread credential is refused after 3 failed turns in a row.
    #[serde(default, skip_serializing_if = "is_false")]
    pub retry_failed: bool,
    /// The sender named no timing for a task (`thread send --kind task` without
    /// `--now`, `--after-turn` or `--delivery`). A thread's untimed task to a
    /// thread that is running a turn is refused, so a correction to active work
    /// is never queued behind that work by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub timing_unspecified: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Accepted `kind` values. `question` is the only one that implies the sender is
/// waiting on the receiver; the rest are informational, which keeps the passive
/// inbox the right default rather than something to escalate around.
pub const MESSAGE_KINDS: [&str; 4] = ["result", "question", "status", "task"];

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTranscriptQuery {
    pub limit: Option<u32>,
    pub before_turn_id: Option<String>,
    pub turn_id: Option<String>,
    pub item_id: Option<String>,
    pub view: Option<String>,
    pub offset: Option<u32>,
    pub text_offset: Option<u32>,
    #[serde(default)]
    pub raw: bool,
}

fn inbox_delivery() -> String {
    "inbox".into()
}
