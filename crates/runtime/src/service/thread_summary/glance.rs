//! What a thread list's hover card shows: bounded reads of the journal and of
//! one `HEAD` file. No harness is started and no git process runs.
use super::*;
use crate::history::{turn_activity, ActivityRow};
use pockymoe_protocol::{ThreadGlanceChanges, ThreadGlanceDto};
use std::path::Path;

/// How far back the newest answer and the newest file changes are looked for.
const GLANCE_TURNS: u32 = 5;
const ANSWER_CHARS: usize = 1200;
/// A `HEAD` or `.git` file is one short line.
const HEAD_BYTES: u64 = 4096;

fn small_file(path: &Path) -> Option<String> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    file.take(HEAD_BYTES).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The branch checked out at `dir` or the nearest folder above it that is a
/// checkout. A linked worktree's `.git` is a file that names its git folder.
fn checked_out_branch(dir: &Path) -> Option<String> {
    let dot_git = dir
        .ancestors()
        .map(|folder| folder.join(".git"))
        .find(|path| path.exists())?;
    let git_dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = small_file(&dot_git)?;
        dot_git
            .parent()?
            .join(text.trim().strip_prefix("gitdir:")?.trim())
    };
    let head = small_file(&git_dir.join("HEAD"))?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?;
    (!branch.is_empty()).then(|| branch.to_string())
}

impl Supervisor {
    pub fn thread_glance(&self, id: &str) -> Result<ThreadGlanceDto> {
        let thread = self.get_thread(id)?;
        let query = ThreadSummaryQuery {
            turns: Some(GLANCE_TURNS),
            max_chars: Some(ANSWER_CHARS as u64 * 8),
            ..Default::default()
        };
        let answer = self
            .thread_summary(id, &query)?
            .messages
            .into_iter()
            .rev()
            .find(|message| message.role == ThreadSummaryRole::Assistant)
            .map(|message| {
                let skip = message.text.chars().count().saturating_sub(ANSWER_CHARS);
                message.text.chars().skip(skip).collect::<String>()
            })
            .filter(|text| !text.trim().is_empty());
        let changes = self.db.with(|conn| {
            let turns = conn
                .prepare_cached(
                    "SELECT id FROM thread_turns WHERE thread_id=?1
                     ORDER BY ordinal DESC,rowid DESC LIMIT ?2",
                )?
                .query_map(params![id, GLANCE_TURNS], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut edits = conn.prepare_cached(
                "SELECT item_id,lower(COALESCE(json_extract(item_json,'$.status'),'')),
                   json_extract(item_json,'$.text'),
                   COALESCE(json_extract(item_json,'$.changedFiles'),0),
                   COALESCE(json_extract(item_json,'$.addedLines'),0),
                   COALESCE(json_extract(item_json,'$.removedLines'),0)
                 FROM thread_history_items WHERE thread_id=?1 AND turn_id=?2
                   AND json_extract(item_json,'$.kind')='fileChange'
                 ORDER BY created_at,rowid",
            )?;
            for turn in turns {
                let rows = edits
                    .query_map(params![id, turn], |row| {
                        Ok(ActivityRow {
                            item_id: row.get(0)?,
                            kind: Some("fileChange".into()),
                            status: row.get(1)?,
                            anchor: false,
                            paths: row.get(2)?,
                            changed_files: row.get(3)?,
                            added: row.get(4)?,
                            removed: row.get(5)?,
                            started_at: None,
                            ended_at: None,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                // An edit that has not finished may still wait for an approval.
                let rows: Vec<_> = rows
                    .into_iter()
                    .filter(|row| {
                        !matches!(row.status.as_str(), "running" | "inprogress" | "pending")
                    })
                    .collect();
                let activity = turn_activity(&rows);
                let count = |key: &str| activity.get(key).and_then(Value::as_u64).unwrap_or(0);
                if count("fileCount") > 0 {
                    return Ok(Some(ThreadGlanceChanges {
                        changed_files: count("fileCount"),
                        added_lines: count("addedLines"),
                        removed_lines: count("removedLines"),
                    }));
                }
            }
            Ok(None)
        })?;
        let branch = self
            .session_cwd(&thread)
            .and_then(|cwd| checked_out_branch(Path::new(&cwd)));
        Ok(ThreadGlanceDto {
            model: thread.model,
            reasoning_effort: thread.reasoning_effort,
            branch,
            answer,
            changes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::checked_out_branch;

    #[test]
    fn reads_the_branch_of_a_checkout_a_subfolder_and_a_linked_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git/worktrees/fix")).unwrap();
        std::fs::create_dir_all(repo.join("web/src")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(checked_out_branch(&repo).as_deref(), Some("main"));
        assert_eq!(
            checked_out_branch(&repo.join("web/src")).as_deref(),
            Some("main")
        );
        let linked = dir.path().join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/fix").display()),
        )
        .unwrap();
        std::fs::write(
            repo.join(".git/worktrees/fix/HEAD"),
            "ref: refs/heads/fix/rounding\n",
        )
        .unwrap();
        assert_eq!(checked_out_branch(&linked).as_deref(), Some("fix/rounding"));
        std::fs::write(repo.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(checked_out_branch(&repo), None);
    }
}
