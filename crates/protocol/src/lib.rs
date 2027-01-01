pub mod access;
pub mod environments;
pub mod org;
pub mod preview;
pub use environments::*;
pub mod sandbox_provider;
pub use sandbox_provider::*;
mod notifications;
pub mod pricing;
pub use notifications::*;
mod thread_summary;
pub use thread_summary::*;
mod thread_schema;
pub use thread_schema::*;
mod automation;
pub use automation::*;
mod harness_resources;
pub use harness_resources::*;
mod storage;
pub use storage::*;
mod interaction;
mod metrics;
pub use interaction::{
    ThreadSendInput, ThreadTranscriptQuery, MESSAGE_KINDS, THREAD_INTERACTION_GUIDES,
    THREAD_INTERACTION_SKILL,
};
pub use metrics::*;
pub mod treer;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Reported by `/api/version`. Native apps released before the rename may
/// identify a Supervisor by this value, so it keeps the pre-rename name.
pub const APP_NAME: &str = "remote-codex";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Local,
    Server,
    Relay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Codex,
    Claude,
    Opencode,
    Acp,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Opencode => "opencode",
            Self::Acp => "acp",
        }
    }

    pub fn from_name(raw: &str) -> Option<Self> {
        match raw {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "opencode" => Some(Self::Opencode),
            "acp" => Some(Self::Acp),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            details: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthDto {
    pub status: String,
    pub timestamp: String,
    pub active_turn_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDto {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeConfigDto {
    pub app_name: String,
    pub app_version: String,
    pub mode: Mode,
    pub host: String,
    pub port: u16,
    pub workspace_root: String,
    pub environment: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub architecture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<PlatformCapabilitiesDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCapabilitiesDto {
    pub terminal: bool,
    pub tmux: bool,
    pub managed_signals: bool,
    pub windows_task_scheduler: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthSessionDto {
    pub authenticated: bool,
    pub username: Option<String>,
    pub expires_at: Option<String>,
    pub mode: Mode,
    pub auth_required: bool,
    /// Local mode with a passcode: browsers sign in with the passcode alone.
    #[serde(default)]
    pub passcode: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDto {
    pub id: String,
    pub host_id: String,
    pub label: String,
    pub abs_path: String,
    pub is_favorite: bool,
    pub created_at: String,
    pub last_opened_at: Option<String>,
    /// Agents outside this workspace cannot reach its threads or files.
    #[serde(default)]
    pub agent_isolated: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorkspaceInput {
    #[serde(default)]
    pub abs_path: Option<String>,
    #[serde(default)]
    pub git_url: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSettingsDto {
    pub workspace_root: String,
    pub dev_home: String,
    pub default_backend: Provider,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWorkspaceSettingsInput {
    #[serde(default)]
    pub dev_home: Option<String>,
    #[serde(default)]
    pub default_backend: Option<Provider>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorkspaceTreeNodeDto {
    pub name: String,
    pub path: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// When the entry was last modified, created (where the file system records
    /// it) and last read, as RFC 3339; for the explorer's Properties.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accessed_at: Option<String>,
    /// Unix permission bits such as "rw-r--r--"; absent where there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readonly: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symlink: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_children: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children_loaded: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<ThreadWorkspaceTreeNodeDto>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWorkspaceFilePreviewDto {
    pub path: String,
    pub name: String,
    pub content: String,
    pub language: String,
    pub size: u64,
    pub truncated: bool,
    pub next_offset: u64,
}

/// One thread's activity for the thread map: how many turns it has had, how long
/// they ran in all and inside the requested window, and its latest prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadActivityDto {
    pub thread_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_origin: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_coverage: Option<Value>,
    pub turns: u32,
    /// Running time inside the window.
    pub active_ms: u64,
    /// Running time of every turn the thread ever ran.
    pub total_ms: u64,
    /// The window's running time hour by hour, oldest first; empty when none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hourly_ms: Vec<u64>,
    /// The person's latest prompt, whitespace collapsed and cut to 240 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<String>,
    /// Tokens of every turn, summed like a turn's `tokenUsage.total`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<Value>,
    /// The API price of those tokens in USD, by kind, like a turn's `priceEstimate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_estimate: Option<Value>,
    /// Some turns used a model without a known price; the price leaves them out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub price_partial: bool,
}

/// Agents that run natively by default and through their ACP adapter when the
/// thread was created under the ACP agent.
pub const NATIVE_AGENTS: [&str; 2] = ["codex", "claude"];
const ACP_AGENT_PREFIX: &str = "acp:";

/// Split an agent key (`codex`, `acp:codex`, `opencode`) into the agent id and,
/// for an agent with a native runtime, its protocol (`native` or `acp`).
pub fn split_agent_key(key: &str) -> (&str, Option<&'static str>) {
    match key.strip_prefix(ACP_AGENT_PREFIX) {
        Some(agent) if NATIVE_AGENTS.contains(&agent) => (agent, Some("acp")),
        _ if NATIVE_AGENTS.contains(&key) => (key, Some("native")),
        _ => (key, None),
    }
}

/// The agent key a runtime routes on: `acp:codex` for an ACP Codex thread.
pub fn agent_key(agent_id: &str, harness_protocol: Option<&str>) -> String {
    if harness_protocol == Some("acp") && NATIVE_AGENTS.contains(&agent_id) {
        format!("{ACP_AGENT_PREFIX}{agent_id}")
    } else {
        agent_id.to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDto {
    pub id: String,
    pub workspace_id: String,
    pub provider: Provider,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// `native` or `acp` for an agent with a native runtime (Codex, Claude):
    /// pinned when the thread is created. Absent for ACP-only agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_protocol: Option<String>,
    pub provider_session_id: Option<String>,
    pub source: String,
    pub title: String,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub fast_mode: bool,
    pub collaboration_mode: String,
    pub approval_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox_mode: Option<String>,
    pub status: ThreadStatus,
    pub summary_text: Option<String>,
    pub last_error: Option<String>,
    pub active_turn_id: Option<String>,
    pub is_loaded: bool,
    pub is_pinned: bool,
    pub created_at: String,
    pub updated_at: String,
    pub last_turn_started_at: Option<String>,
    pub last_turn_completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<Value>,
    /// Immediate creator. None means a person started this thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_thread_id: Option<String>,
    /// Top-level ancestor, denormalised so grouping is one indexed lookup.
    /// None on a root; every descendant carries the root's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_thread_id: Option<String>,
    /// 0 for a root, parent + 1 otherwise. Bounded by MAX_LINEAGE_DEPTH.
    #[serde(default)]
    pub lineage_depth: i64,
    /// Number of threads anywhere beneath this one. Only populated for roots in
    /// list responses, so a client can render "N agent threads" without a second call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub descendant_count: Option<i64>,
    /// Address unique among the open threads of one lineage (`reviewer`), so
    /// agents need not juggle UUIDs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    /// Role template the thread was started from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_role: Option<String>,
    /// Isolated git worktree this thread works in instead of the workspace root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Set when the delegate was closed; it then holds no slot and no name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<String>,
    /// The thread that created this one with `thread create --detach`. Recorded
    /// for audit only: it is not a parent and has no control over this thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by_thread_id: Option<String>,
    /// The person whose profile (sign-ins, git identity, keys) the thread runs
    /// with, pinned when it was created (docs/device-profiles.md). None is the
    /// device owner's own profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_user_id: Option<String>,
    /// Which creation of that profile the thread belongs to. Device-internal:
    /// a thread of a deleted and re-created profile stays read-only.
    #[serde(skip)]
    pub profile_generation: Option<i64>,
    /// Set on a side chat: the thread it was forked beside. A side chat is
    /// listed under that thread, not on its own (docs/side-chats.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_of_thread_id: Option<String>,
    /// Set in lists while the thread waits for an approval or an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_request: Option<ThreadPendingRequestDto>,
    /// How many side chats this thread has; absent when none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chat_count: Option<i64>,
}

impl ThreadDto {
    /// The agent key its runtime routes on (`acp:codex` for an ACP Codex thread).
    pub fn agent_key(&self) -> Option<String> {
        self.agent_id
            .as_deref()
            .or(match self.provider {
                Provider::Codex => Some("codex"),
                Provider::Claude => Some("claude"),
                _ => None,
            })
            .map(|agent| agent_key(agent, self.harness_protocol.as_deref()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadHistoryItemDto {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub kind: ThreadItemKind,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Value>,
    #[serde(flatten, default)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTurnDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    pub status: TurnStatus,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_estimate: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_deferred_items: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_item_count: Option<u32>,
    /// Number of earlier non-user items omitted when a turn detail response was
    /// requested with `?tail=N`; clients can load the full turn on demand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier_item_count: Option<u32>,
    /// Per-kind operation counts of a summarized turn, so a folded turn can say
    /// what it did without loading its deferred items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Value>,
    /// What people answered to the requests of this turn, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answered_requests: Vec<ThreadAnsweredRequestDto>,
    pub items: Vec<ThreadHistoryItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkTurnOptionDto {
    pub turn_id: String,
    pub turn_index: u32,
    pub started_at: Option<String>,
    pub status: TurnStatus,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkThreadInput {
    pub mode: String,
    #[serde(default)]
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadActionRequestDto {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub description: Option<String>,
    pub turn_id: Option<String>,
    pub item_id: Option<String>,
    pub created_at: String,
    pub questions: Vec<Value>,
    /// A refusal can carry a message (`message` in the respond body): the words
    /// reach the agent as the person's next message. Absent on older devices.
    #[serde(default)]
    pub accepts_message: bool,
    /// What the agent wants to do: `command`, `edit`, `read`, `network`, `plan`
    /// or `tool`. Absent for questions, and on older devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
}

/// That a running thread waits for a person, for lists: how many requests, and
/// the first of them in one line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPendingRequestDto {
    pub count: usize,
    pub kind: String,
    pub created_at: String,
    /// The first request's id, so a list can answer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// The command, file or question; cut to one short line when `truncated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

/// One question of an answered request and what was said. A secret's answer is
/// never kept; `secret` only says that there was one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRequestAnswerDto {
    pub question: String,
    pub answers: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
}

/// What a person answered to a request, kept with the turn that asked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadAnsweredRequestDto {
    pub id: String,
    /// The timeline item the request was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    pub kind: String,
    /// As in the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// `allowed`, `denied`, `answered`, or `dismissed` for questions left unanswered.
    pub outcome: String,
    /// The command, file or tool that was decided on.
    pub subject: String,
    /// The option that was chosen, in the harness's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    /// The words that went with a refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<ThreadRequestAnswerDto>,
    pub created_at: String,
    /// Set when someone other than the device owner answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<MessageSenderDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPendingSteerDto {
    pub id: String,
    pub client_request_id: Option<String>,
    pub turn_id: String,
    pub prompt: String,
    pub delivery: String,
    pub created_at: String,
    /// Set when someone other than the device owner sent it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<MessageSenderDto>,
    /// Why a `paused` message waits: the task before it was `stopped`, `failed`
    /// or ended at a usage `limit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_reason: Option<String>,
}

/// The latest turn ended because the account's allowance ran out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadUsageLimitDto {
    pub turn_id: String,
    pub at: String,
    /// When the allowance comes back, if the harness or the account says.
    #[serde(default)]
    pub resets_at: Option<String>,
    /// Continue the task once it is back.
    #[serde(default)]
    pub resume: bool,
}

/// A `thread wait --wake` registration: one report reaches the thread when
/// every member settles or one blocks. An `inbox wait --wake` registration
/// (`kind: "mail"`) fires when matching mail arrives; its `members` repeat the
/// local sender threads so clients that predate `kind` still list them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPendingWakeDto {
    pub id: String,
    pub created_at: Option<String>,
    pub members: Vec<ThreadWakeMemberDto>,
    /// `threads` (delegates settling) or `mail`.
    #[serde(default = "thread_wake_kind")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mail: Option<ThreadPendingMailWakeDto>,
}

fn thread_wake_kind() -> String {
    "threads".into()
}

/// What a mail wake waits for. Empty lists match any sender or kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPendingMailWakeDto {
    /// Senders, with a name when the thread is on this device.
    pub from: Vec<ThreadWakeMemberDto>,
    pub kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadWakeMemberDto {
    pub thread_id: String,
    pub name: Option<String>,
    pub status: Option<String>,
}

/// A native subagent currently managed by the provider harness.
/// Native Claude/Codex agents run inside the provider session and do not have
/// their own Pockymoe thread id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSubagentDto {
    pub id: String,
    pub name: Option<String>,
    pub status: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub parent_tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_background: Option<bool>,
}

/// Read-only native agent observability. Missing usage is unknown, never zero.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSubagentDto {
    #[serde(flatten)]
    pub agent: ThreadSubagentDto,
    pub provider: String,
    pub native_session_id: Option<String>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub updated_at: Option<String>,
    pub latest_activity: Option<String>,
    pub token_usage: Option<Value>,
    pub price_estimate: Option<Value>,
    pub activity_count: usize,
    pub details_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSubagentDetailDto {
    pub agent: NativeSubagentDto,
    pub items: Vec<ThreadHistoryItemDto>,
    pub has_earlier_items: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGoalDto {
    pub thread_id: String,
    pub local_goal_id: Option<String>,
    pub objective: String,
    pub status: String,
    pub token_budget: Option<u64>,
    pub tokens_used: u64,
    pub time_used_seconds: u64,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDetailDto {
    #[serde(default)]
    pub harness_switches: Vec<ThreadHistoryItemDto>,
    pub thread: ThreadDto,
    pub workspace: WorkspaceDto,
    pub workspace_path_status: String,
    pub turns: Vec<ThreadTurnDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_turn_count: Option<u32>,
    pub pending_requests: Vec<ThreadActionRequestDto>,
    pub pending_steers: Vec<ThreadPendingSteerDto>,
    #[serde(default)]
    pub active_subagents: Vec<ThreadSubagentDto>,
    /// Delegate wakes this thread registered that have not fired yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_wakes: Vec<ThreadPendingWakeDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<ThreadUsageLimitDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity_notes: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<Value>,
    /// The running turn's checklist (`ThreadLivePlanDto`), while there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_plan: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateThreadInput {
    pub workspace_id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub provider: Option<Provider>,
    #[serde(default)]
    pub agent_id: Option<String>,
    pub model: String,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default = "default_approval")]
    pub approval_mode: String,
    /// Thread that asked for this one. Set by the CLI bridge from the caller's
    /// identity; a user-created thread leaves it None and becomes a lineage root.
    #[serde(default)]
    pub parent_thread_id: Option<String>,
}

fn default_approval() -> String {
    "yolo".into()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportThreadInput {
    pub session_id: String,
    #[serde(default)]
    pub provider: Option<Provider>,
    #[serde(default)]
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportThreadCandidateDto {
    pub provider: Provider,
    pub agent_id: Option<String>,
    pub session_id: String,
    pub cwd: String,
    pub title: String,
    pub preview: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub history_status: String,
}

/// Who sent a prompt when it was not the device owner. The device records it
/// from the request's verified identity, never from the request body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageSenderDto {
    /// The sender's relay account ID.
    pub user_id: String,
    /// The account name the device knows for it, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendThreadPromptInput {
    pub prompt: String,
    #[serde(default)]
    pub client_request_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub collaboration_mode: Option<String>,
    #[serde(default)]
    pub images: Vec<PromptImageDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptImageDto {
    pub mime_type: String,
    pub data: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptTurnInput {
    #[serde(default)]
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCaps {
    pub list: bool,
    pub read: bool,
    pub resume: bool,
    pub import_local: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub close: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnCaps {
    pub start: bool,
    pub stream_input: bool,
    pub steer: bool,
    pub interrupt: bool,
    pub compact: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCaps {
    pub fork: bool,
    #[serde(default)]
    pub fork_at: bool,
    pub hard_rollback: bool,
    pub resume_at: bool,
    pub rewind_files: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlCaps {
    pub plan_mode: bool,
    pub permission_requests: bool,
    pub sandbox_mode: bool,
    pub performance_mode: bool,
    pub goals: bool,
    /// A model or effort changed during a turn applies from that turn's next
    /// model call; otherwise from the next turn.
    #[serde(default)]
    pub live_model_switch: bool,
    /// A side question can be answered once from the thread's context without
    /// entering it (`POST /api/threads/{id}/quick-ask`, docs/quick-ask.md).
    #[serde(default)]
    pub quick_ask: bool,
    /// Quick asks are kept per thread in conversations and stream
    /// (`/api/threads/{id}/quick-asks`); older Supervisors have only the
    /// one-shot route.
    #[serde(default)]
    pub quick_ask_conversations: bool,
    /// Automatic approval (`approvalMode: "auto"`) works in this session with
    /// its current model: the harness's own reviewer answers approvals. False
    /// where it does not or is not known (docs/auto-approval.md).
    #[serde(default)]
    pub auto_approval: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagementCaps {
    pub models: bool,
    pub mcp_status: bool,
    pub skills: bool,
    pub hooks: bool,
    pub hook_trust: bool,
    pub host_config_files: bool,
    pub provider_settings: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageCaps {
    pub context_window: bool,
    pub token_usage: bool,
    pub cost_usd: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentProviderCapabilitiesDto {
    pub sessions: SessionCaps,
    pub turns: TurnCaps,
    pub branching: BranchCaps,
    pub controls: ControlCaps,
    pub management: ManagementCaps,
    pub usage: UsageCaps,
}

impl AgentProviderCapabilitiesDto {
    pub fn conversational() -> Self {
        Self {
            sessions: SessionCaps {
                list: true,
                read: true,
                resume: true,
                import_local: false,
                load: Some(true),
                close: Some(true),
                delete: Some(false),
            },
            turns: TurnCaps {
                start: true,
                stream_input: false,
                steer: false,
                interrupt: true,
                compact: false,
            },
            branching: BranchCaps {
                fork: false,
                fork_at: false,
                hard_rollback: false,
                resume_at: false,
                rewind_files: false,
            },
            controls: ControlCaps {
                plan_mode: true,
                permission_requests: true,
                sandbox_mode: true,
                performance_mode: false,
                goals: false,
                live_model_switch: false,
                quick_ask: false,
                quick_ask_conversations: false,
                auto_approval: false,
            },
            management: ManagementCaps {
                models: true,
                mcp_status: false,
                skills: false,
                hooks: false,
                hook_trust: false,
                host_config_files: false,
                provider_settings: false,
            },
            usage: UsageCaps {
                context_window: true,
                token_usage: true,
                cost_usd: false,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRuntimeStatusDto {
    pub state: String,
    pub transport: String,
    pub last_started_at: Option<String>,
    pub last_error: Option<String>,
    pub restart_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentBackendInstallationDto {
    pub package_name: Option<String>,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub install_command: Option<String>,
    pub update_command: Option<String>,
    pub busy: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolboxItemDto {
    pub action: String,
    pub command: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentBackendManagementSchemaDto {
    pub host_config_files: Vec<Value>,
    pub toolbox_items: Vec<ToolboxItemDto>,
    pub hook_command_templates: Vec<Value>,
    pub provider_config_format: String,
    pub mcp_config_format: String,
    pub config_archives: bool,
    pub build_restart: bool,
}

pub fn toolbox_from_capabilities(caps: &AgentProviderCapabilitiesDto) -> Vec<ToolboxItemDto> {
    let mut items = Vec::new();
    if caps.controls.performance_mode {
        items.push(ToolboxItemDto {
            action: "fast".into(),
            command: "/fast".into(),
            label: "Fast mode".into(),
            description: Some("Toggle fast / performance mode.".into()),
            panel: None,
        });
    }
    if caps.turns.compact {
        items.push(ToolboxItemDto {
            action: "compact".into(),
            command: "/compact".into(),
            label: "Compact context".into(),
            description: Some("Compact the current session.".into()),
            panel: None,
        });
    }
    if caps.controls.goals {
        items.push(ToolboxItemDto {
            action: "goal".into(),
            command: "/goal".into(),
            label: "Goal".into(),
            description: Some("Set or pause the session goal.".into()),
            panel: None,
        });
    }
    if caps.branching.fork {
        items.push(ToolboxItemDto {
            action: "fork".into(),
            command: "/fork".into(),
            label: "Fork".into(),
            description: Some("Fork this session.".into()),
            panel: Some("fork".into()),
        });
    }
    if caps.management.skills {
        items.push(ToolboxItemDto {
            action: "skills".into(),
            command: "/skills".into(),
            label: "Skills".into(),
            description: None,
            panel: Some("skills".into()),
        });
    }
    if caps.management.mcp_status {
        items.push(ToolboxItemDto {
            action: "mcp".into(),
            command: "/mcp".into(),
            label: "MCP".into(),
            description: None,
            panel: Some("mcp".into()),
        });
    }
    if caps.management.hooks {
        items.push(ToolboxItemDto {
            action: "hooks".into(),
            command: "/hooks".into(),
            label: "Hooks".into(),
            description: None,
            panel: Some("hooks".into()),
        });
    }
    items
}

impl Default for AgentBackendManagementSchemaDto {
    fn default() -> Self {
        Self {
            host_config_files: vec![],
            toolbox_items: Vec::new(),
            hook_command_templates: vec![],
            provider_config_format: "none".into(),
            mcp_config_format: "none".into(),
            config_archives: false,
            build_restart: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentBackendDto {
    pub provider: Provider,
    pub display_name: String,
    pub description: String,
    pub enabled: bool,
    pub is_default: bool,
    pub status: AgentRuntimeStatusDto,
    pub capabilities: AgentProviderCapabilitiesDto,
    pub management_schema: AgentBackendManagementSchemaDto,
    pub installation: AgentBackendInstallationDto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOptionDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<i64>,
    pub id: String,
    pub model: String,
    pub display_name: String,
    pub description: String,
    pub is_default: bool,
    pub hidden: bool,
    pub supported_reasoning_efforts: Vec<ReasoningEffortOptionDto>,
    pub default_reasoning_effort: Option<String>,
    /// Input modalities the model accepts (`text`, `image`, `audio`, `pdf`).
    /// Absent or empty means unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input: Vec<String>,
    /// Whether the harness's own reviewer can answer approvals with this model.
    /// Absent means the harness did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_approval: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acp_agent: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningEffortOptionDto {
    pub reasoning_effort: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilitySnapshotDto {
    pub provider: Provider,
    pub agent_id: String,
    pub availability: String,
    pub negotiated: Option<Value>,
    pub effective_capabilities: Option<AgentProviderCapabilitiesDto>,
    #[serde(default)]
    pub toolbox_items: Vec<ToolboxItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub remote_codex: String,
    pub capabilities: Value,
    pub enabled: bool,
    pub source: Option<String>,
    pub available: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    /// Whether a conversation that follows the device's setting has it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadEventEnvelope {
    #[serde(rename = "type")]
    pub event_type: ThreadEventType,
    pub thread_id: String,
    pub timestamp: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorConnectedEnvelope {
    #[serde(rename = "type")]
    pub event_type: String,
    pub timestamp: String,
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A provisional thread title from a prompt or session preview: whitespace
/// collapsed, at most `TITLE_LIMIT` characters, cut at a word end with an
/// ellipsis when longer (a single long word is cut inside it).
pub const TITLE_LIMIT: usize = 60;
pub fn truncate_title(value: &str) -> String {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= TITLE_LIMIT {
        return normalized;
    }
    let head: String = normalized.chars().take(TITLE_LIMIT - 1).collect();
    let cut = match head.rfind(' ') {
        Some(space) if head[..space].chars().count() >= TITLE_LIMIT / 2 => &head[..space],
        _ => head.as_str(),
    };
    format!(
        "{}…",
        cut.trim_end_matches(|c: char| c.is_whitespace() || ",.;:".contains(c))
    )
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn short_titles_stay_whole_and_long_ones_end_at_a_word() {
        assert_eq!(
            truncate_title("  Fix the   login bug "),
            "Fix the login bug"
        );
        let long = "Split prompt-queue.ts into a durable queue and keep the order of every prompt";
        let title = truncate_title(long);
        assert!(title.chars().count() <= TITLE_LIMIT, "{title}");
        assert_eq!(
            title,
            "Split prompt-queue.ts into a durable queue and keep the…"
        );
        let word = "x".repeat(100);
        assert_eq!(truncate_title(&word).chars().count(), TITLE_LIMIT);
        assert!(truncate_title(&word).ends_with('…'));
    }
}

#[cfg(test)]
mod agent_key_tests {
    use super::*;

    #[test]
    fn agent_keys_round_trip_and_leave_acp_only_agents_alone() {
        assert_eq!(split_agent_key("codex"), ("codex", Some("native")));
        assert_eq!(split_agent_key("acp:claude"), ("claude", Some("acp")));
        assert_eq!(split_agent_key("opencode"), ("opencode", None));
        assert_eq!(split_agent_key("acp:opencode"), ("acp:opencode", None));
        assert_eq!(agent_key("codex", Some("acp")), "acp:codex");
        assert_eq!(agent_key("codex", Some("native")), "codex");
        assert_eq!(agent_key("opencode", Some("acp")), "opencode");
    }
}
