//! Compact persisted public conversation, separate from the tool transcript.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadSummaryQuery {
    pub since: Option<String>,
    pub recent_seconds: Option<u64>,
    pub turns: Option<u32>,
    pub max_chars: Option<u64>,
    /// `glance`: a [`ThreadGlanceDto`] instead of messages; the rest is ignored.
    pub view: Option<String>,
}

/// What a list says about one thread beyond its row, read from the journal and
/// one small file: no harness, no git process.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGlanceDto {
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    /// The branch checked out where the thread works; absent when detached or
    /// not a git checkout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The end of the newest answer, at most 1200 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// The file changes of the newest turn that has any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changes: Option<ThreadGlanceChanges>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGlanceChanges {
    pub changed_files: u64,
    pub added_lines: u64,
    pub removed_lines: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThreadSummaryRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummaryMessage {
    /// First public emission/acceptance, or null when the saved item lacks it.
    pub time: Option<String>,
    pub role: ThreadSummaryRole,
    pub text: String,
    /// True only when maxChars removed the beginning of this message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// The turn this message belongs to, for reading that turn in detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadSummaryDto {
    pub messages: Vec<ThreadSummaryMessage>,
    /// maxChars removed text; selection by time/turn filters is not truncation.
    pub truncated: bool,
}
