//! Automatic turn checkpoints were removed (docs/git.md). What is left of them:
//! their historical migrations, the migration that drops their table, and a
//! one-time background cleanup of the hidden refs they wrote under
//! `refs/pockymoe/checkpoints/` in every repository a thread worked in.
//!
//! The cleanup runs in the thread-deletion job (`service::thread_delete`), off
//! the async workers: per repository one `for-each-ref` and one
//! `update-ref --stdin` per 2,000 refs. It never deletes files under `.git`
//! by hand and never runs `git gc`; Git prunes the unreachable objects later.
use super::*;

/// The `kv` key of the pending cleanup. Absent once it has finished.
const CLEANUP_KEY: &str = "legacy-checkpoint-refs";
/// The hidden ref namespace the checkpoints used.
const PREFIX: &str = "refs/pockymoe/checkpoints/";
/// Refs per `update-ref --stdin` transaction: one Git process and one
/// packed-refs rewrite per batch instead of per ref.
const REF_BATCH: usize = 2000;
/// A repository that still fails after this many runs is left alone.
const MAX_ATTEMPTS: u32 = 5;

/// Migration 27 (historical).
pub(crate) fn migrate(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS turn_checkpoints(
        thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
        turn_id TEXT NOT NULL, copy_id TEXT NOT NULL, phase TEXT NOT NULL,
        commit_oid TEXT, head_oid TEXT, branch TEXT, status TEXT NOT NULL, error TEXT,
        created_at TEXT NOT NULL, PRIMARY KEY(thread_id,turn_id,copy_id,phase));",
    )?;
    Ok(())
}

/// Migration 28 (historical). The rewound-turn accounting it creates is still
/// used by conversation rewind and statistics.
pub(crate) fn migrate_review(c: &Connection) -> Result<()> {
    for column in ["files", "additions", "deletions"] {
        let exists: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('turn_checkpoints') WHERE name=?1)",
            [column],
            |r| r.get(0),
        )?;
        if !exists {
            c.execute(
                &format!("ALTER TABLE turn_checkpoints ADD COLUMN {column} INTEGER"),
                [],
            )?;
        }
    }
    c.execute_batch("CREATE TABLE IF NOT EXISTS rewound_turn_accounting AS SELECT id,thread_id,status,started_at,completed_at,model,token_usage_json,pricing_model_key,pricing_tier_key,origin,history_copy_of FROM thread_turns WHERE 0;
    CREATE UNIQUE INDEX IF NOT EXISTS rewound_accounting_id ON rewound_turn_accounting(id);
    CREATE INDEX IF NOT EXISTS rewound_accounting_date ON rewound_turn_accounting(julianday(started_at));
    CREATE VIEW IF NOT EXISTS all_turn_accounting AS SELECT id,thread_id,status,started_at,completed_at,model,token_usage_json,pricing_model_key,pricing_tier_key,origin,history_copy_of FROM thread_turns UNION ALL SELECT * FROM rewound_turn_accounting;
    CREATE TRIGGER IF NOT EXISTS rewound_accounting_thread_delete AFTER DELETE ON threads BEGIN DELETE FROM rewound_turn_accounting WHERE thread_id=OLD.id; END;")?;
    Ok(())
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Cleanup {
    /// Git directories that may still hold checkpoint refs.
    #[serde(default)]
    git_dirs: Vec<String>,
    /// Workspaces whose repositories are found by a scan: a checkpointed copy
    /// without a stored row, or a deletion queued before this migration.
    #[serde(default)]
    workspaces: Vec<String>,
    #[serde(default)]
    attempts: u32,
    #[serde(default)]
    last_error: Option<String>,
}

/// Migration 39: drops the table and records, in one row, where the refs can
/// be. Bounded by the number of repositories and workspaces, not by refs.
pub(crate) fn migrate_drop(c: &Connection) -> Result<()> {
    let has_table: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='turn_checkpoints')",
        [],
        |r| r.get(0),
    )?;
    let mut cleanup = Cleanup::default();
    if has_table {
        let had_rows: bool =
            c.query_row("SELECT EXISTS(SELECT 1 FROM turn_checkpoints)", [], |r| {
                r.get(0)
            })?;
        // Rows of deleted threads are gone already, so every registered
        // repository is a candidate; one `for-each-ref` each finds out.
        if had_rows || deletions_pending(c)? {
            cleanup.git_dirs = c
                .prepare(
                    "SELECT DISTINCT common_dir FROM working_copies WHERE common_dir<>'' ORDER BY 1",
                )?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?;
            cleanup.workspaces = c
                .prepare(
                    "SELECT DISTINCT w.abs_path FROM turn_checkpoints t
                     JOIN threads h ON h.id=t.thread_id JOIN workspaces w ON w.id=h.workspace_id
                     WHERE NOT EXISTS(SELECT 1 FROM working_copies c WHERE c.id=t.copy_id)
                     ORDER BY 1",
                )?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<_>>()?;
        }
    }
    // Deletions queued before this version named their repositories in the
    // job; the job no longer reads them, so the cleanup takes them over.
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    struct OldJob {
        #[serde(default)]
        git_dirs: Vec<String>,
        #[serde(default)]
        workspace: Option<String>,
    }
    let jobs = c
        .prepare("SELECT value FROM kv WHERE key GLOB 'thread-deletion:*'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for raw in jobs {
        let job: OldJob = serde_json::from_str(&raw).unwrap_or_default();
        cleanup.git_dirs.extend(job.git_dirs);
        cleanup.workspaces.extend(job.workspace);
    }
    cleanup.git_dirs.sort();
    cleanup.git_dirs.dedup();
    cleanup.workspaces.sort();
    cleanup.workspaces.dedup();
    if !cleanup.git_dirs.is_empty() || !cleanup.workspaces.is_empty() {
        c.execute(
            "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![CLEANUP_KEY, serde_json::to_string(&cleanup)?],
        )?;
    }
    c.execute_batch("DROP TABLE IF EXISTS turn_checkpoints;")?;
    Ok(())
}

fn deletions_pending(c: &Connection) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv WHERE key GLOB 'thread-deletion:*')",
        [],
        |r| r.get(0),
    )?)
}

/// Deletes `refs` from the repository whose Git directory is `git_dir`. A ref
/// that is already gone is not an error.
fn delete_refs(git_dir: &Path, refs: &[String]) -> Result<()> {
    use std::io::{Seek, Write};
    let dir = git_dir.to_string_lossy();
    let mut input = tempfile::tempfile()?;
    for reference in refs {
        ensure!(
            !reference.contains(['\n', '\r', '\0']),
            "invalid checkpoint ref"
        );
        writeln!(input, "delete {reference}")?;
    }
    input.rewind()?;
    git_options_input(
        git_dir,
        &["--git-dir", &dir, "update-ref", "--stdin"],
        Duration::from_secs(60),
        &[],
        Some(input),
    )?;
    Ok(())
}

/// Deletes every ref under `refs/pockymoe/checkpoints/` in the repository at
/// `git_dir`, in batches.
pub(crate) fn delete_checkpoint_refs(git_dir: &Path) -> Result<()> {
    let dir = git_dir.to_string_lossy();
    let count = format!("--count={REF_BATCH}");
    loop {
        let out = git_text(
            git_dir,
            &[
                "--git-dir",
                &dir,
                "for-each-ref",
                &count,
                "--format=%(refname)",
                PREFIX,
            ],
        )?;
        let refs: Vec<String> = out
            .lines()
            .filter(|line| line.starts_with(PREFIX))
            .map(str::to_owned)
            .collect();
        if refs.is_empty() {
            return Ok(());
        }
        delete_refs(git_dir, &refs)?;
        if refs.len() < REF_BATCH {
            return Ok(());
        }
    }
}

impl Supervisor {
    fn save_checkpoint_cleanup(&self, cleanup: &Cleanup) -> Result<()> {
        let value = serde_json::to_string(cleanup)?;
        self.db.with(|c| {
            c.execute(
                "UPDATE kv SET value=?2 WHERE key=?1",
                params![CLEANUP_KEY, value],
            )?;
            Ok(())
        })
    }

    /// Runs the pending one-time cleanup, if any. Blocking. Progress is saved
    /// after each repository, so a restart resumes where it stopped.
    pub(crate) fn finish_checkpoint_ref_cleanup(&self) -> Result<()> {
        let Some(raw) = self.db.get_kv(CLEANUP_KEY)? else {
            return Ok(());
        };
        let mut cleanup: Cleanup = serde_json::from_str(&raw).unwrap_or_default();
        if !cleanup.workspaces.is_empty() {
            for workspace in std::mem::take(&mut cleanup.workspaces) {
                cleanup.git_dirs.extend(
                    super::workspace_scan::scan_workspace_repos(Path::new(&workspace))
                        .into_iter()
                        .map(|copy| copy.common_dir)
                        .filter(|dir| !dir.is_empty()),
                );
            }
            cleanup.git_dirs.sort();
            cleanup.git_dirs.dedup();
            self.save_checkpoint_cleanup(&cleanup)?;
        }
        let dirs = std::mem::take(&mut cleanup.git_dirs);
        let mut failed = Vec::new();
        let mut last_error = None;
        for (index, dir) in dirs.iter().enumerate() {
            let path = Path::new(dir);
            // A repository that was removed since holds no refs any more.
            if path.is_dir() {
                if let Err(error) = delete_checkpoint_refs(path) {
                    tracing::warn!(%error, git_dir = dir, "could not delete checkpoint refs");
                    last_error = Some(format!("{dir}: {error}"));
                    failed.push(dir.clone());
                }
            }
            cleanup.git_dirs = failed.iter().chain(&dirs[index + 1..]).cloned().collect();
            self.save_checkpoint_cleanup(&cleanup)?;
        }
        cleanup.attempts = cleanup.attempts.saturating_add(1);
        cleanup.last_error = last_error.clone();
        if failed.is_empty() || cleanup.attempts >= MAX_ATTEMPTS {
            if !failed.is_empty() {
                tracing::warn!(
                    repositories = failed.len(),
                    "giving up on checkpoint refs in some repositories"
                );
            }
            self.db.with(|c| {
                c.execute("DELETE FROM kv WHERE key=?1", [CLEANUP_KEY])?;
                Ok(())
            })?;
            return Ok(());
        }
        self.save_checkpoint_cleanup(&cleanup)?;
        Err(anyhow::anyhow!(
            "{}",
            last_error.unwrap_or_else(|| "checkpoint ref cleanup failed".into())
        ))
    }
}
