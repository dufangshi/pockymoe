//! A device template's preset prompt: read by the harness with the first prompt
//! that starts work, never stored as what the person or agent typed.
//!
//! Unlike a role it is bound to the turn that carried it instead of being
//! consumed, so a first turn that never reached the harness carries it again on
//! the retry, and one that did reach it never repeats it.
use crate::Supervisor;
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// The template a thread is created from, at the revision that was resolved.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplatePrompt {
    pub template_id: String,
    pub name: String,
    pub revision: u64,
    pub prompt: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(flatten)]
    template: TemplatePrompt,
    /// The turn whose prompt carried it, and the session that turn ran in.
    #[serde(default)]
    turn_id: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

impl Record {
    fn text(&self) -> String {
        format!(
            "[Pockymoe template instructions: {}]\n{}\n[End of template instructions]",
            self.template.name, self.template.prompt
        )
    }
}

pub(crate) fn key(thread: &str) -> String {
    format!("cli:template-prompt:{thread}")
}

fn load(conn: &Connection, thread: &str) -> Result<Option<Record>> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM kv WHERE key=?1", [key(thread)], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw.and_then(|raw| serde_json::from_str(&raw).ok()))
}

fn save(conn: &Connection, thread: &str, record: &Record) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
        params![key(thread), serde_json::to_string(record)?],
    )?;
    Ok(())
}

pub(crate) fn stage(conn: &Connection, thread: &str, template: &TemplatePrompt) -> Result<()> {
    if template.prompt.is_empty() {
        return Ok(());
    }
    let record = Record {
        template: template.clone(),
        turn_id: None,
        session_id: None,
    };
    save(conn, thread, &record)
}

fn session(conn: &Connection, thread: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT provider_session_id FROM threads WHERE id=?1",
            [thread],
            |r| r.get(0),
        )
        .optional()?
        .flatten())
}

/// Whether the harness has the prompt. A rewound turn took it along. A failed
/// one counts only if the harness answered, or refused for its usage limit, in
/// the session the thread still uses.
fn delivered(conn: &Connection, thread: &str, record: &Record) -> Result<bool> {
    let Some(turn) = &record.turn_id else {
        return Ok(false);
    };
    let state: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT status,error FROM thread_turns WHERE id=?1 AND thread_id=?2",
            params![turn, thread],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((status, error)) = state else {
        return Ok(false);
    };
    if status != "failed" {
        return Ok(true);
    }
    if session(conn, thread)? != record.session_id {
        return Ok(false);
    }
    if error
        .as_deref()
        .is_some_and(crate::service::is_usage_limit_error)
    {
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM thread_history_items WHERE thread_id=?1 AND turn_id=?2
           AND COALESCE(json_extract(item_json,'$.kind'),'')<>'userMessage')",
        params![thread, turn],
        |r| r.get(0),
    )?)
}

/// A harness command (`/compact`, `/review …`) must stay the first thing in the
/// prompt and is not the task, so it leaves the instructions for the next one.
fn is_command(prompt: &str) -> bool {
    prompt
        .trim_start()
        .strip_prefix('/')
        .and_then(|rest| rest.split_whitespace().next())
        .is_some_and(|name| {
            name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
        })
}

/// The text `turn` must carry, bound to it in the transaction that records the
/// turn; `None` when the harness already has it or the thread has no template.
pub(crate) fn bind(
    conn: &Connection,
    thread: &str,
    turn: &str,
    prompt: &str,
) -> Result<Option<String>> {
    let Some(mut record) = load(conn, thread)? else {
        return Ok(None);
    };
    if is_command(prompt) || delivered(conn, thread, &record)? {
        return Ok(None);
    }
    record.turn_id = Some(turn.to_owned());
    record.session_id = session(conn, thread)?;
    save(conn, thread, &record)?;
    Ok(Some(record.text()))
}

/// A fork holds the instructions only when it copied the turn that carried them;
/// otherwise its own first task carries them.
pub(crate) fn copy_to_fork(
    conn: &Connection,
    source: &str,
    fork: &str,
    copied_turns: &std::collections::HashMap<String, String>,
) -> Result<()> {
    let Some(mut record) = load(conn, source)? else {
        return Ok(());
    };
    let kept = delivered(conn, source, &record)?;
    record.turn_id = record
        .turn_id
        .filter(|_| kept)
        .and_then(|turn| copied_turns.get(&turn).cloned());
    record.session_id = session(conn, fork)?;
    save(conn, fork, &record)
}

/// For a handoff to another harness: the delivered instructions, which that
/// harness has not seen. Undelivered ones come with the next prompt instead.
pub(crate) fn for_handoff(state: &Supervisor, thread: &str, room: usize) -> Result<Option<String>> {
    state.db.with(|conn| {
        let Some(record) = load(conn, thread)? else {
            return Ok(None);
        };
        if !delivered(conn, thread, &record)? {
            return Ok(None);
        }
        let mut text = record.text();
        if text.len() > room {
            const NOTE: &str = "\n[Template instructions shortened to fit the handoff]";
            let mut end = room.saturating_sub(NOTE.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text.push_str(NOTE);
        }
        Ok(Some(text))
    })
}

#[cfg(test)]
mod tests {
    use super::is_command;

    #[test]
    fn harness_commands_are_told_from_prompts_that_start_with_a_path() {
        for command in ["/compact", " /review the diff", "/plugin:do now"] {
            assert!(is_command(command), "{command}");
        }
        for prompt in ["fix /compact", "/srv/app is slow", "/", "// note", "研究"] {
            assert!(!is_command(prompt), "{prompt}");
        }
    }
}
