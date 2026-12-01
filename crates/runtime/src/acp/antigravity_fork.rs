//! Fork Antigravity (`agy`) conversations by safely cloning their SQLite
//! trajectory store (`<app-data-dir>/conversations/<uuid>.db`) into a new
//! session ID that `agy acp` resumes via `session/load`.
//!
//! `agy acp` (verified on 1.5.20) exposes `session/load` and `session/resume`,
//! not `session/fork` (which returns `-32601 Method not found`). Its local
//! trajectory files are unencrypted WAL-mode SQLite databases holding protobuf
//! blobs (`step_format = 0`). Cloning via SQLite's online backup API safely
//! snapshots live conversations even while an `agy acp` process holds the
//! source session open, rewrites the 36-byte ASCII `cascade_id` and
//! `trajectory_id` UUIDs in place without disturbing protobuf length prefixes,
//! truncates steps and turn metadata for fork-at-turn requests, and copies
//! `brain/<id>` artifacts into an isolated directory for the fork.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
#[cfg(test)]
use rusqlite::OptionalExtension;
use rusqlite::{params, Connection, OpenFlags};
use uuid::Uuid;

use crate::actor::{ForkPoint, ForkReply};

/// `CORTEX_STEP_TYPE_USER_INPUT` in `agy`'s trajectory protobuf enum.
pub(crate) const STEP_TYPE_USER_INPUT: i64 = 14;
/// `CORTEX_STEP_TYPE_PLANNER_RESPONSE` in `agy`'s trajectory protobuf enum.
pub(crate) const STEP_TYPE_PLANNER_RESPONSE: i64 = 15;

const REQUIRED_TABLES: &[&str] = &[
    "trajectory_meta",
    "steps",
    "gen_metadata",
    "executor_metadata",
    "trajectory_metadata_blob",
];

const OPTIONAL_BLOB_TABLES: &[&str] = &["parent_references"];

/// Resolve `agy`'s application data directory (`<gemini-dir>/<app-data-dir>`),
/// honoring `--gemini-dir` / `--gemini_dir` and `--app-data-dir` / `--app_data_dir`
/// flags in `server_command` and defaulting to `<home_dir>/.gemini/antigravity-cli`.
pub(crate) fn resolve_app_data_dir(server_command: &str, home_dir: &Path) -> PathBuf {
    let args = shell_words::split(server_command).unwrap_or_default();
    let gemini_flag = find_flag_value(&args, &["--gemini-dir", "--gemini_dir"]);
    let app_data_flag = find_flag_value(&args, &["--app-data-dir", "--app_data_dir"]);

    let gemini_dir = match gemini_flag {
        Some(raw) if Path::new(&raw).is_absolute() => PathBuf::from(raw),
        Some(raw) => home_dir.join(raw),
        None => home_dir.join(".gemini"),
    };

    match app_data_flag {
        Some(raw) if Path::new(&raw).is_absolute() => PathBuf::from(raw),
        Some(raw) => gemini_dir.join(raw),
        None => gemini_dir.join("antigravity-cli"),
    }
}

fn find_flag_value(args: &[String], names: &[&str]) -> Option<String> {
    let mut found = None;
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        for name in names {
            if arg == name {
                if let Some(value) = args.get(idx + 1).filter(|v| !v.is_empty()) {
                    found = Some(value.clone());
                }
                idx += 1;
                break;
            }
            if let Some(rest) = arg.strip_prefix(name).and_then(|s| s.strip_prefix('=')) {
                if !rest.is_empty() {
                    found = Some(rest.to_string());
                }
                break;
            }
        }
        idx += 1;
    }
    found
}

struct StagingCleanup {
    db_path: PathBuf,
    brain_path: Option<PathBuf>,
    armed: bool,
}

impl StagingCleanup {
    fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            brain_path: None,
            armed: true,
        }
    }

    fn track_brain(&mut self, path: PathBuf) {
        self.brain_path = Some(path);
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StagingCleanup {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let _ = std::fs::remove_file(&self.db_path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = self.db_path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
        if let Some(brain) = &self.brain_path {
            let _ = std::fs::remove_dir_all(brain);
        }
    }
}

/// Clone `source_session_id`'s Antigravity SQLite conversation store into a new
/// UUID session ID, optionally truncating history to the turn described by
/// `point`.
pub(crate) fn fork_conversation(
    app_data_dir: &Path,
    source_session_id: &str,
    point: &ForkPoint,
) -> Result<String> {
    ensure!(
        is_hyphenated_uuid(source_session_id),
        "Antigravity session id `{source_session_id}` is not a standard UUID"
    );

    let conversations_dir = app_data_dir.join("conversations");
    let source_db = conversations_dir.join(format!("{source_session_id}.db"));
    ensure!(
        source_db.is_file(),
        "Antigravity conversation store not found for session {source_session_id}"
    );

    let new_session_id = Uuid::new_v4().to_string();
    let new_trajectory_id = Uuid::new_v4().to_string();
    let final_db = conversations_dir.join(format!("{new_session_id}.db"));
    let staging_db = conversations_dir.join(format!(".{new_session_id}.db.tmp"));

    let mut cleanup = StagingCleanup::new(staging_db.clone());

    let mut dst = Connection::open_with_flags(
        &staging_db,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("create staging Antigravity db {}", staging_db.display()))?;
    dst.busy_timeout(Duration::from_secs(5))?;

    backup_source_db(&source_db, &mut dst)?;
    validate_schema(&dst)?;

    let (old_trajectory_id, old_cascade_id) = read_trajectory_meta(&dst)?;
    ensure!(
        old_cascade_id == source_session_id,
        "Antigravity store cascade_id `{old_cascade_id}` does not match session `{source_session_id}`"
    );
    ensure!(
        is_hyphenated_uuid(&old_trajectory_id),
        "Antigravity trajectory_id `{old_trajectory_id}` is not a standard UUID"
    );

    let unsupported_formats: i64 = dst.query_row(
        "SELECT COUNT(*) FROM steps WHERE step_format != 0",
        [],
        |row| row.get(0),
    )?;
    ensure!(
        unsupported_formats == 0,
        "unsupported Antigravity step_format in conversation store; cannot safely fork"
    );

    {
        let tx = dst.transaction()?;
        if point.rollback_count > 0 {
            let cutoff = resolve_cutoff_step_idx(&tx, point)?;
            truncate_to_cutoff(&tx, cutoff)?;
        }

        tx.execute(
            "UPDATE trajectory_meta SET trajectory_id = ?1, cascade_id = ?2",
            params![new_trajectory_id, new_session_id],
        )?;

        if table_exists(&tx, "battle_mode_infos")? {
            tx.execute("DELETE FROM battle_mode_infos", [])?;
        }

        let old_sid_bytes = source_session_id.as_bytes();
        let new_sid_bytes = new_session_id.as_bytes();
        let old_tid_bytes = old_trajectory_id.as_bytes();
        let new_tid_bytes = new_trajectory_id.as_bytes();
        rewrite_all_uuids(
            &tx,
            old_sid_bytes,
            new_sid_bytes,
            old_tid_bytes,
            new_tid_bytes,
        )?;
        tx.commit()?;
    }

    // Ensure the staged file is a clean self-contained SQLite DB with no sidecars.
    let _: String = dst.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    dst.close().map_err(|(_, err)| err)?;

    // Copy brain/<source_session_id> into an isolated brain/<new_session_id>
    // when present so artifact edits in the fork never mutate the source.
    let source_brain = app_data_dir.join("brain").join(source_session_id);
    if source_brain.is_dir() {
        let target_brain = app_data_dir.join("brain").join(&new_session_id);
        cleanup.track_brain(target_brain.clone());
        copy_brain_dir(&source_brain, &target_brain)?;
    }

    std::fs::rename(&staging_db, &final_db).with_context(|| {
        format!(
            "finalize forked Antigravity conversation {}",
            final_db.display()
        )
    })?;
    cleanup.disarm();

    Ok(new_session_id)
}

fn is_hyphenated_uuid(value: &str) -> bool {
    value.len() == 36 && Uuid::parse_str(value).is_ok()
}

/// Snapshot `source_db` into `dst` using SQLite's online backup API.
/// Opens `source_db` strictly read-only so a live `agy acp` writer is never
/// disturbed. If an uncheckpointed `-wal` exists without a `-shm` index (for
/// example after an abrupt exit), copies the source files into a private temp
/// directory for recovery instead of opening the real source writable.
fn backup_source_db(source_db: &Path, dst: &mut Connection) -> Result<()> {
    match run_readonly_backup(source_db, dst) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            let wal = sidecar_path(source_db, "-wal");
            if !wal.is_file() {
                return Err(first_err);
            }
            let tmp = tempfile::tempdir().context("create temp dir for WAL recovery snapshot")?;
            let copy_db = tmp.path().join("source.db");
            std::fs::copy(source_db, &copy_db)
                .with_context(|| format!("copy {} for WAL snapshot", source_db.display()))?;
            let _ = std::fs::copy(&wal, tmp.path().join("source.db-wal"));
            let shm = sidecar_path(source_db, "-shm");
            if shm.is_file() {
                let _ = std::fs::copy(&shm, tmp.path().join("source.db-shm"));
            }
            let src = Connection::open_with_flags(
                &copy_db,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .context("open temporary WAL snapshot copy")?;
            src.busy_timeout(Duration::from_secs(5))?;
            let backup = rusqlite::backup::Backup::new(&src, dst)
                .context("initialize backup from recovered WAL copy")?;
            backup
                .run_to_completion(256, Duration::from_millis(10), None)
                .context("backup recovered Antigravity conversation db")?;
            Ok(())
        }
    }
}

fn run_readonly_backup(source_db: &Path, dst: &mut Connection) -> Result<()> {
    let src = Connection::open_with_flags(
        source_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("open Antigravity db read-only {}", source_db.display()))?;
    src.busy_timeout(Duration::from_secs(5))?;
    let backup = rusqlite::backup::Backup::new(&src, dst)
        .context("initialize Antigravity online SQLite backup")?;
    backup
        .run_to_completion(256, Duration::from_millis(10), None)
        .context("copy Antigravity conversation db")?;
    Ok(())
}

fn sidecar_path(db: &Path, suffix: &str) -> PathBuf {
    let mut os = db.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    Ok(exists)
}

fn validate_schema(conn: &Connection) -> Result<()> {
    for table in REQUIRED_TABLES {
        ensure!(
            table_exists(conn, table)?,
            "unsupported Antigravity conversation schema: missing table `{table}`"
        );
    }
    Ok(())
}

fn read_trajectory_meta(conn: &Connection) -> Result<(String, String)> {
    let mut stmt = conn.prepare("SELECT trajectory_id, cascade_id FROM trajectory_meta")?;
    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    ensure!(
        rows.len() == 1,
        "unexpected Antigravity trajectory_meta row count: {}",
        rows.len()
    );
    Ok(rows.into_iter().next().unwrap())
}

struct StepRow {
    idx: i64,
    step_type: i64,
    invocation_id: Option<String>,
    planner_texts: Vec<String>,
}

fn resolve_cutoff_step_idx(conn: &Connection, point: &ForkPoint) -> Result<i64> {
    let mut stmt =
        conn.prepare("SELECT idx, step_type, metadata, step_payload FROM steps ORDER BY idx ASC")?;
    let steps: Vec<StepRow> = stmt
        .query_map([], |row| {
            let idx: i64 = row.get(0)?;
            let step_type: i64 = row.get(1)?;
            let metadata: Option<Vec<u8>> = row.get(2)?;
            let payload: Option<Vec<u8>> = row.get(3)?;
            let invocation_id = metadata.as_deref().and_then(pb::step_invocation_id);
            let planner_texts = if step_type == STEP_TYPE_PLANNER_RESPONSE {
                payload
                    .as_deref()
                    .map(pb::planner_response_texts)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Ok(StepRow {
                idx,
                step_type,
                invocation_id,
                planner_texts,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;

    // Primary strategy: match the selected turn's final assistant reply text
    // (immune to mid-turn steers, retries, and tool-only steps).
    if let Some(reply) = point
        .reply
        .as_ref()
        .filter(|reply| !reply.text.trim().is_empty())
    {
        if let Some(cutoff) = cutoff_from_reply(&steps, reply) {
            return Ok(cutoff);
        }
    }

    // Fallback: group `USER_INPUT` steps by distinct `invocation_id` (merging
    // concurrent mid-turn steers that share the parent turn's invocation_id)
    // and drop the last `rollback_count` user turns.
    let turn_starts = distinct_turn_starts(&steps);
    let rollback = usize::try_from(point.rollback_count).unwrap_or(usize::MAX);
    if rollback > turn_starts.len() {
        bail!("The selected Antigravity turn was not found.");
    }
    if rollback == turn_starts.len() {
        return Ok(0);
    }
    Ok(turn_starts[turn_starts.len() - rollback])
}

fn cutoff_from_reply(steps: &[StepRow], reply: &ForkReply) -> Option<i64> {
    let wanted_occurrence = reply.occurrence.max(1) as usize;
    let matched_pos = find_reply_step_pos(steps, &reply.text, wanted_occurrence, false)
        .or_else(|| find_reply_step_pos(steps, &reply.text, wanted_occurrence, true))?;

    let matched_inv = steps[matched_pos].invocation_id.as_deref();
    // Advance past any remaining steps belonging to the matched turn's
    // invocation; the first step outside it (or the next USER_INPUT when
    // invocation_id is absent) is the start of the dropped suffix.
    for step in &steps[matched_pos + 1..] {
        if let Some(inv) = matched_inv {
            if step.invocation_id.as_deref() != Some(inv) {
                return Some(step.idx);
            }
        } else if step.step_type == STEP_TYPE_USER_INPUT {
            return Some(step.idx);
        }
    }
    None
}

fn find_reply_step_pos(
    steps: &[StepRow],
    target: &str,
    wanted_occurrence: usize,
    trimmed: bool,
) -> Option<usize> {
    let target_cmp = if trimmed { target.trim() } else { target };
    let mut seen = 0usize;
    for (pos, step) in steps.iter().enumerate() {
        if step.step_type != STEP_TYPE_PLANNER_RESPONSE {
            continue;
        }
        let matches = step.planner_texts.iter().any(|candidate| {
            let cmp = if trimmed {
                candidate.trim()
            } else {
                candidate.as_str()
            };
            cmp == target_cmp
        });
        if matches {
            seen += 1;
            if seen == wanted_occurrence {
                return Some(pos);
            }
        }
    }
    None
}

fn distinct_turn_starts(steps: &[StepRow]) -> Vec<i64> {
    let mut starts = Vec::new();
    let mut last_user_invocation: Option<&str> = None;
    for step in steps {
        if step.step_type != STEP_TYPE_USER_INPUT {
            continue;
        }
        let same_as_previous = match (step.invocation_id.as_deref(), last_user_invocation) {
            (Some(curr), Some(prev)) => curr == prev,
            _ => false,
        };
        if !same_as_previous {
            starts.push(step.idx);
            last_user_invocation = step.invocation_id.as_deref();
        }
    }
    starts
}

fn truncate_to_cutoff(conn: &Connection, cutoff: i64) -> Result<()> {
    conn.execute("DELETE FROM steps WHERE idx >= ?1", [cutoff])?;

    let mut kept_invocations: HashSet<String> = HashSet::new();
    {
        let mut stmt = conn.prepare("SELECT metadata FROM steps WHERE metadata IS NOT NULL")?;
        let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
        for row in rows {
            if let Some(inv) = pb::step_invocation_id(&row?) {
                kept_invocations.insert(inv);
            }
        }
    }

    // Filter and compact `gen_metadata` (0..M-1) so indices remain contiguous.
    let kept_gen: Vec<(Vec<u8>, i64)> = {
        let mut stmt = conn.prepare("SELECT data, size FROM gen_metadata ORDER BY idx ASC")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut kept = Vec::new();
        for row in rows {
            let (data, size) = row?;
            if cutoff <= 0 {
                continue;
            }
            let (step_indices, inv) = pb::gen_metadata_step_indices_and_invocation(&data);
            let keep = if !step_indices.is_empty() {
                step_indices
                    .iter()
                    .all(|&idx| i64::try_from(idx).is_ok_and(|idx| idx < cutoff))
            } else if let Some(inv) = inv {
                kept_invocations.contains(&inv)
            } else {
                false
            };
            if keep {
                kept.push((data, size));
            }
        }
        kept
    };
    conn.execute("DELETE FROM gen_metadata", [])?;
    for (new_idx, (data, size)) in kept_gen.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO gen_metadata(idx, data, size) VALUES (?1, ?2, ?3)",
            params![new_idx as i64, data, size],
        )?;
    }

    // Filter and compact `executor_metadata` (0..K-1) so indices remain contiguous.
    let kept_exec: Vec<Vec<u8>> = {
        let mut stmt = conn.prepare("SELECT data FROM executor_metadata ORDER BY idx ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
        let mut kept = Vec::new();
        for row in rows {
            let data = row?;
            if cutoff <= 0 {
                continue;
            }
            let (end_step, inv) = pb::executor_metadata_end_step_and_invocation(&data);
            let keep = if let Some(end) = end_step {
                i64::try_from(end).is_ok_and(|end| end < cutoff)
            } else if let Some(inv) = inv {
                kept_invocations.contains(&inv)
            } else {
                false
            };
            if keep {
                kept.push(data);
            }
        }
        kept
    };
    conn.execute("DELETE FROM executor_metadata", [])?;
    for (new_idx, data) in kept_exec.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO executor_metadata(idx, data) VALUES (?1, ?2)",
            params![new_idx as i64, data],
        )?;
    }

    Ok(())
}

fn rewrite_all_uuids(
    conn: &Connection,
    old_sid: &[u8],
    new_sid: &[u8],
    old_tid: &[u8],
    new_tid: &[u8],
) -> Result<()> {
    debug_assert_eq!(old_sid.len(), new_sid.len());
    debug_assert_eq!(old_tid.len(), new_tid.len());

    // Rewrite blob columns in `steps`.
    struct StepBlobs {
        idx: i64,
        cols: [Option<Vec<u8>>; 6],
    }
    let step_rows: Vec<StepBlobs> = {
        let mut stmt = conn.prepare(
            "SELECT idx, metadata, error_details, permissions, task_details, render_info, step_payload FROM steps",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(StepBlobs {
                    idx: row.get(0)?,
                    cols: [
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ],
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    for mut row in step_rows {
        let mut changed = false;
        for col in &mut row.cols {
            if let Some(bytes) = col.as_mut() {
                changed |= replace_same_len_in_place(bytes, old_sid, new_sid);
                changed |= replace_same_len_in_place(bytes, old_tid, new_tid);
            }
        }
        if changed {
            let [m, e, p, t, r, sp] = row.cols;
            conn.execute(
                "UPDATE steps SET metadata=?1, error_details=?2, permissions=?3, task_details=?4, render_info=?5, step_payload=?6 WHERE idx=?7",
                params![m, e, p, t, r, sp, row.idx],
            )?;
        }
    }

    for table in ["gen_metadata", "executor_metadata"]
        .into_iter()
        .chain(OPTIONAL_BLOB_TABLES.iter().copied())
    {
        if !table_exists(conn, table)? {
            continue;
        }
        let rows: Vec<(i64, Option<Vec<u8>>)> = {
            let mut stmt = conn.prepare(&format!("SELECT idx, data FROM [{table}]"))?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        for (idx, mut data) in rows {
            if let Some(bytes) = data.as_mut() {
                let mut changed = replace_same_len_in_place(bytes, old_sid, new_sid);
                changed |= replace_same_len_in_place(bytes, old_tid, new_tid);
                if changed {
                    conn.execute(
                        &format!("UPDATE [{table}] SET data = ?1 WHERE idx = ?2"),
                        params![bytes.as_slice(), idx],
                    )?;
                }
            }
        }
    }

    let meta_rows: Vec<(String, Option<Vec<u8>>)> = {
        let mut stmt = conn.prepare("SELECT id, data FROM trajectory_metadata_blob")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    for (id, mut data) in meta_rows {
        if let Some(bytes) = data.as_mut() {
            let mut changed = replace_same_len_in_place(bytes, old_sid, new_sid);
            changed |= replace_same_len_in_place(bytes, old_tid, new_tid);
            if changed {
                conn.execute(
                    "UPDATE trajectory_metadata_blob SET data = ?1 WHERE id = ?2",
                    params![bytes.as_slice(), id],
                )?;
            }
        }
    }

    Ok(())
}

fn replace_same_len_in_place(buf: &mut [u8], needle: &[u8], replacement: &[u8]) -> bool {
    if needle.is_empty() || needle.len() != replacement.len() || buf.len() < needle.len() {
        return false;
    }
    let mut changed = false;
    let mut i = 0;
    while i + needle.len() <= buf.len() {
        if &buf[i..i + needle.len()] == needle {
            buf[i..i + needle.len()].copy_from_slice(replacement);
            changed = true;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    changed
}

/// Copy regular files inside `brain/<old_id>` to `brain/<new_id>`, skipping
/// symlinks and `.system_generated/logs` (the source session's append-only log
/// transcripts).
fn copy_brain_dir(src: &Path, dst: &Path) -> Result<()> {
    copy_brain_dir_inner(src, dst, Path::new(""))
}

fn copy_brain_dir_inner(src_root: &Path, dst_root: &Path, rel: &Path) -> Result<()> {
    let src_dir = src_root.join(rel);
    let dst_dir = dst_root.join(rel);
    std::fs::create_dir_all(&dst_dir)?;
    for entry in std::fs::read_dir(&src_dir)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let child_rel = rel.join(entry.file_name());
        if child_rel == Path::new(".system_generated/logs") {
            continue;
        }
        if meta.is_dir() {
            copy_brain_dir_inner(src_root, dst_root, &child_rel)?;
        } else if meta.is_file() {
            std::fs::copy(entry.path(), dst_root.join(&child_rel))?;
        }
    }
    Ok(())
}

/// Read the `cascade_id` stored in `trajectory_meta` (helper for diagnostics/tests).
#[cfg(test)]
pub(crate) fn read_store_cascade_id(db_path: &Path) -> Result<Option<String>> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(conn
        .query_row(
            "SELECT cascade_id FROM trajectory_meta LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

/// Minimal zero-dependency protobuf wire-format reader for `agy` trajectory
/// metadata and planner response fields.
mod pb {
    #[derive(Debug, Clone, Copy)]
    pub enum Value<'a> {
        Varint(u64),
        Fixed64,
        Bytes(&'a [u8]),
        Fixed32,
    }

    pub fn parse_fields(data: &[u8]) -> Option<Vec<(u32, Value<'_>)>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            let (tag, next) = read_varint(data, i)?;
            i = next;
            let field = u32::try_from(tag >> 3).ok()?;
            if field == 0 {
                return None;
            }
            match tag & 0x7 {
                0 => {
                    let (v, next) = read_varint(data, i)?;
                    i = next;
                    out.push((field, Value::Varint(v)));
                }
                1 => {
                    if i + 8 > data.len() {
                        return None;
                    }
                    i += 8;
                    out.push((field, Value::Fixed64));
                }
                2 => {
                    let (len, next) = read_varint(data, i)?;
                    i = next;
                    let len = usize::try_from(len).ok()?;
                    if i + len > data.len() {
                        return None;
                    }
                    let slice = &data[i..i + len];
                    i += len;
                    out.push((field, Value::Bytes(slice)));
                }
                5 => {
                    if i + 4 > data.len() {
                        return None;
                    }
                    i += 4;
                    out.push((field, Value::Fixed32));
                }
                _ => return None,
            }
        }
        Some(out)
    }

    fn read_varint(data: &[u8], mut i: usize) -> Option<(u64, usize)> {
        let mut value = 0u64;
        let mut shift = 0u32;
        while i < data.len() {
            let byte = data[i];
            i += 1;
            if shift >= 64 {
                return None;
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some((value, i));
            }
            shift += 7;
        }
        None
    }

    fn decode_packed_varints(data: &[u8]) -> Option<Vec<u64>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            let (v, next) = read_varint(data, i)?;
            i = next;
            out.push(v);
        }
        Some(out)
    }

    /// `CortexStepMetadata.execution_id` (field 12): shared across all steps
    /// belonging to one turn execution, including mid-turn steers.
    pub fn step_invocation_id(metadata: &[u8]) -> Option<String> {
        let fields = parse_fields(metadata)?;
        for (field, value) in fields {
            if field == 12 {
                if let Value::Bytes(bytes) = value {
                    if let Ok(text) = std::str::from_utf8(bytes) {
                        if !text.is_empty() {
                            return Some(text.to_string());
                        }
                    }
                }
            }
        }
        None
    }

    /// Extract display (`modified_response`, field 8) and raw (`response`,
    /// field 1) text from `CortexStep.planner_response` (field 20).
    pub fn planner_response_texts(step_payload: &[u8]) -> Vec<String> {
        let Some(fields) = parse_fields(step_payload) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (field, value) in fields {
            if field != 20 {
                continue;
            }
            let Value::Bytes(planner_bytes) = value else {
                continue;
            };
            let Some(inner) = parse_fields(planner_bytes) else {
                continue;
            };
            let mut modified = None;
            let mut raw = None;
            for (sub_field, sub_val) in inner {
                if let Value::Bytes(bytes) = sub_val {
                    if let Ok(text) = std::str::from_utf8(bytes) {
                        if !text.is_empty() {
                            match sub_field {
                                8 => modified = Some(text.to_string()),
                                1 => raw = Some(text.to_string()),
                                _ => {}
                            }
                        }
                    }
                }
            }
            if let Some(text) = modified {
                out.push(text);
            }
            if let Some(text) = raw {
                if !out.contains(&text) {
                    out.push(text);
                }
            }
        }
        out
    }

    /// `CortexStepGeneratorMetadata`: `step_indices` (field 2, packed or
    /// repeated varint) and `invocation_id` (field 4).
    pub fn gen_metadata_step_indices_and_invocation(data: &[u8]) -> (Vec<u64>, Option<String>) {
        let Some(fields) = parse_fields(data) else {
            return (Vec::new(), None);
        };
        let mut indices = Vec::new();
        let mut inv = None;
        for (field, value) in fields {
            match (field, value) {
                (2, Value::Bytes(bytes)) => {
                    if let Some(vals) = decode_packed_varints(bytes) {
                        indices.extend(vals);
                    }
                }
                (2, Value::Varint(v)) => indices.push(v),
                (4, Value::Bytes(bytes)) => {
                    if let Ok(text) = std::str::from_utf8(bytes) {
                        if !text.is_empty() {
                            inv = Some(text.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        (indices, inv)
    }

    /// `CortexStepExecutorMetadata`: `end_step_index` (field 3) and
    /// `execution_id` (field 9).
    pub fn executor_metadata_end_step_and_invocation(data: &[u8]) -> (Option<u64>, Option<String>) {
        let Some(fields) = parse_fields(data) else {
            return (None, None);
        };
        let mut end_step = None;
        let mut inv = None;
        for (field, value) in fields {
            match (field, value) {
                (3, Value::Varint(v)) => end_step = Some(v),
                (9, Value::Bytes(bytes)) => {
                    if let Ok(text) = std::str::from_utf8(bytes) {
                        if !text.is_empty() {
                            inv = Some(text.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        (end_step, inv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn pb_varint(field: u32, val: u64) -> Vec<u8> {
        let mut out = Vec::new();
        encode_varint(u64::from(field) << 3, &mut out);
        encode_varint(val, &mut out);
        out
    }

    fn pb_bytes(field: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        encode_varint((u64::from(field) << 3) | 2, &mut out);
        encode_varint(payload.len() as u64, &mut out);
        out.extend_from_slice(payload);
        out
    }

    fn pb_packed_varints(field: u32, vals: &[u64]) -> Vec<u8> {
        let mut packed = Vec::new();
        for &v in vals {
            encode_varint(v, &mut packed);
        }
        pb_bytes(field, &packed)
    }

    fn make_step_meta(inv: &str, tid: &str, sid: &str) -> Vec<u8> {
        let mut out = pb_bytes(12, inv.as_bytes());
        let mut ref_msg = pb_bytes(1, tid.as_bytes());
        ref_msg.extend(pb_bytes(4, sid.as_bytes()));
        out.extend(pb_bytes(20, &ref_msg));
        out
    }

    fn make_planner_payload(text: &str, sid: &str) -> Vec<u8> {
        let mut planner = pb_bytes(1, text.as_bytes());
        planner.extend(pb_bytes(8, text.as_bytes()));
        let mut out = pb_varint(1, STEP_TYPE_PLANNER_RESPONSE as u64);
        out.extend(pb_bytes(5, sid.as_bytes()));
        out.extend(pb_bytes(20, &planner));
        out
    }

    fn make_user_payload(text: &str, sid: &str) -> Vec<u8> {
        let user = pb_bytes(2, text.as_bytes());
        let mut out = pb_varint(1, STEP_TYPE_USER_INPUT as u64);
        out.extend(pb_bytes(5, sid.as_bytes()));
        out.extend(pb_bytes(19, &user));
        out
    }

    fn make_gen_meta(step_indices: &[u64], inv: &str, sid: &str) -> Vec<u8> {
        let mut out = pb_packed_varints(2, step_indices);
        out.extend(pb_bytes(4, inv.as_bytes()));
        out.extend(pb_bytes(8, sid.as_bytes()));
        out
    }

    fn make_exec_meta(end_step: u64, inv: &str) -> Vec<u8> {
        let mut out = pb_varint(3, end_step);
        out.extend(pb_bytes(9, inv.as_bytes()));
        out
    }

    fn create_fixture_db(app_data_dir: &Path, sid: &str, tid: &str) -> PathBuf {
        let dir = app_data_dir.join("conversations");
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join(format!("{sid}.db"));
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE trajectory_meta (
                 trajectory_id TEXT PRIMARY KEY,
                 cascade_id TEXT,
                 trajectory_type INTEGER,
                 source INTEGER
             );
             CREATE TABLE steps (
                 idx INTEGER PRIMARY KEY,
                 step_type INTEGER NOT NULL DEFAULT 0,
                 status INTEGER NOT NULL DEFAULT 0,
                 has_subtrajectory NUMERIC NOT NULL DEFAULT false,
                 metadata BLOB,
                 error_details BLOB,
                 permissions BLOB,
                 task_details BLOB,
                 render_info BLOB,
                 step_payload BLOB,
                 step_format INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE gen_metadata (
                 idx INTEGER PRIMARY KEY,
                 data BLOB,
                 size INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE executor_metadata (
                 idx INTEGER PRIMARY KEY,
                 data BLOB
             );
             CREATE TABLE parent_references (
                 idx INTEGER PRIMARY KEY,
                 data BLOB
             );
             CREATE TABLE trajectory_metadata_blob (
                 id TEXT PRIMARY KEY DEFAULT 'main',
                 data BLOB
             );
             CREATE TABLE battle_mode_infos (
                 idx INTEGER PRIMARY KEY,
                 data BLOB
             );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO trajectory_meta(trajectory_id, cascade_id, trajectory_type, source) VALUES (?1, ?2, 4, 17)",
            params![tid, sid],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO trajectory_metadata_blob(id, data) VALUES ('main', ?1)",
            params![pb_bytes(6, sid.as_bytes())],
        )
        .unwrap();
        db_path
    }

    #[test]
    fn resolves_app_data_dir_defaults_and_flags() {
        let home = Path::new("/home/tester");
        assert_eq!(
            resolve_app_data_dir("agy acp", home),
            PathBuf::from("/home/tester/.gemini/antigravity-cli")
        );
        assert_eq!(
            resolve_app_data_dir(
                "agy acp --gemini-dir /tmp/iso-gem --app-data-dir custom-agy",
                home
            ),
            PathBuf::from("/tmp/iso-gem/custom-agy")
        );
        assert_eq!(
            resolve_app_data_dir(
                "agy acp --gemini_dir=alt-gem --app_data_dir=/var/agy-data",
                home
            ),
            PathBuf::from("/var/agy-data")
        );
    }

    #[test]
    fn forks_whole_conversation_and_rewrites_ids_while_source_stays_open_in_wal() {
        let dir = tempfile::tempdir().unwrap();
        let sid = Uuid::new_v4().to_string();
        let tid = Uuid::new_v4().to_string();
        let db_path = create_fixture_db(dir.path(), &sid, &tid);

        // Keep an open WAL writer simulating a running `agy acp` process.
        let live_writer = Connection::open(&db_path).unwrap();
        let inv1 = Uuid::new_v4().to_string();
        let inv2 = Uuid::new_v4().to_string();
        live_writer
            .execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (0, 14, 3, ?1, ?2)",
                params![make_step_meta(&inv1, &tid, &sid), make_user_payload("MANGO42", &sid)],
            )
            .unwrap();
        live_writer
            .execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (1, 15, 3, ?1, ?2)",
                params![make_step_meta(&inv1, &tid, &sid), make_planner_payload("OK1", &sid)],
            )
            .unwrap();
        live_writer
            .execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (2, 14, 3, ?1, ?2)",
                params![make_step_meta(&inv2, &tid, &sid), make_user_payload("QUARTZ99", &sid)],
            )
            .unwrap();
        live_writer
            .execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (3, 15, 3, ?1, ?2)",
                params![make_step_meta(&inv2, &tid, &sid), make_planner_payload("OK2", &sid)],
            )
            .unwrap();
        live_writer
            .execute(
                "INSERT INTO gen_metadata(idx, data, size) VALUES (0, ?1, 0), (1, ?2, 0)",
                params![
                    make_gen_meta(&[1], &inv1, &sid),
                    make_gen_meta(&[3], &inv2, &sid)
                ],
            )
            .unwrap();
        live_writer
            .execute(
                "INSERT INTO executor_metadata(idx, data) VALUES (0, ?1), (1, ?2)",
                params![make_exec_meta(1, &inv1), make_exec_meta(3, &inv2)],
            )
            .unwrap();

        // Populate brain/<sid> with an artifact and a log file (logs skipped).
        let src_brain = dir.path().join("brain").join(&sid);
        std::fs::create_dir_all(src_brain.join(".system_generated/logs")).unwrap();
        std::fs::write(src_brain.join("plan.md"), "Keep me").unwrap();
        std::fs::write(
            src_brain.join(".system_generated/logs/transcript.jsonl"),
            "source log",
        )
        .unwrap();

        let new_sid = fork_conversation(dir.path(), &sid, &ForkPoint::default()).unwrap();
        assert_ne!(new_sid, sid);

        let fork_db = dir
            .path()
            .join("conversations")
            .join(format!("{new_sid}.db"));
        assert!(fork_db.is_file());
        assert!(!sidecar_path(&fork_db, "-wal").exists());

        let conn = Connection::open(&fork_db).unwrap();
        let (fork_tid, fork_cid): (String, String) = conn
            .query_row(
                "SELECT trajectory_id, cascade_id FROM trajectory_meta",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(fork_cid, new_sid);
        assert_ne!(fork_tid, tid);

        let step_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM steps", [], |row| row.get(0))
            .unwrap();
        assert_eq!(step_count, 4);

        // Old UUIDs must no longer appear in rewritten metadata blobs.
        let meta_blob: Vec<u8> = conn
            .query_row("SELECT data FROM trajectory_metadata_blob", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(!meta_blob.windows(sid.len()).any(|w| w == sid.as_bytes()));
        assert!(meta_blob
            .windows(new_sid.len())
            .any(|w| w == new_sid.as_bytes()));

        // Brain artifact copied; source logs skipped.
        let fork_brain = dir.path().join("brain").join(&new_sid);
        assert_eq!(
            std::fs::read_to_string(fork_brain.join("plan.md")).unwrap(),
            "Keep me"
        );
        assert!(!fork_brain.join(".system_generated/logs").exists());

        // Source remains completely untouched.
        assert_eq!(
            read_store_cascade_id(&db_path).unwrap().as_deref(),
            Some(sid.as_str())
        );
        drop(live_writer);
    }

    #[test]
    fn forks_at_steered_turn_with_tool_calls_and_filters_gen_and_exec_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let sid = Uuid::new_v4().to_string();
        let tid = Uuid::new_v4().to_string();
        let db_path = create_fixture_db(dir.path(), &sid, &tid);
        let conn = Connection::open(&db_path).unwrap();

        let inv1 = Uuid::new_v4().to_string();
        let inv2 = Uuid::new_v4().to_string();
        // Turn 1: prompt (0) -> tool-call planner (1) -> tool (2) -> steered prompt (3, SAME inv1!) -> final reply (4)
        // Turn 2: prompt (5, inv2) -> reply (6, inv2)
        let rows: Vec<(i64, i64, &str, Vec<u8>)> = vec![
            (
                0,
                STEP_TYPE_USER_INPUT,
                &inv1,
                make_user_payload("start", &sid),
            ),
            (
                1,
                STEP_TYPE_PLANNER_RESPONSE,
                &inv1,
                make_planner_payload("", &sid),
            ),
            (2, 132, &inv1, pb_varint(1, 132)),
            (
                3,
                STEP_TYPE_USER_INPUT,
                &inv1,
                make_user_payload("steer", &sid),
            ),
            (
                4,
                STEP_TYPE_PLANNER_RESPONSE,
                &inv1,
                make_planner_payload("ALPHA1 BETA2", &sid),
            ),
            (
                5,
                STEP_TYPE_USER_INPUT,
                &inv2,
                make_user_payload("turn2", &sid),
            ),
            (
                6,
                STEP_TYPE_PLANNER_RESPONSE,
                &inv2,
                make_planner_payload("GAMMA3", &sid),
            ),
        ];
        for (idx, st, inv, payload) in rows {
            conn.execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (?1, ?2, 3, ?3, ?4)",
                params![idx, st, make_step_meta(inv, &tid, &sid), payload],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO gen_metadata(idx, data, size) VALUES (0, ?1, 0), (1, ?2, 0), (2, ?3, 0)",
            params![
                make_gen_meta(&[1, 2], &inv1, &sid),
                make_gen_meta(&[4], &inv1, &sid),
                make_gen_meta(&[6], &inv2, &sid),
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO executor_metadata(idx, data) VALUES (0, ?1), (1, ?2)",
            params![make_exec_meta(4, &inv1), make_exec_meta(6, &inv2)],
        )
        .unwrap();
        drop(conn);

        // Both reply-matched fork and count-only fallback must cut at idx 5.
        for point in [
            ForkPoint {
                rollback_count: 1,
                reply: Some(ForkReply {
                    message_id: None,
                    text: "ALPHA1 BETA2".into(),
                    occurrence: 1,
                }),
            },
            ForkPoint {
                rollback_count: 1,
                reply: None,
            },
        ] {
            let fork_sid = fork_conversation(dir.path(), &sid, &point).unwrap();
            let fork_conn = Connection::open(
                dir.path()
                    .join("conversations")
                    .join(format!("{fork_sid}.db")),
            )
            .unwrap();
            let step_idxs: Vec<i64> = fork_conn
                .prepare("SELECT idx FROM steps ORDER BY idx")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(step_idxs, vec![0, 1, 2, 3, 4]);
            let gen_idxs: Vec<i64> = fork_conn
                .prepare("SELECT idx FROM gen_metadata ORDER BY idx")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(gen_idxs, vec![0, 1]);
            let exec_idxs: Vec<i64> = fork_conn
                .prepare("SELECT idx FROM executor_metadata ORDER BY idx")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(exec_idxs, vec![0]);
        }
    }

    #[test]
    fn fork_at_turn_distinguishes_duplicate_replies_by_occurrence() {
        let dir = tempfile::tempdir().unwrap();
        let sid = Uuid::new_v4().to_string();
        let tid = Uuid::new_v4().to_string();
        let db_path = create_fixture_db(dir.path(), &sid, &tid);
        let conn = Connection::open(&db_path).unwrap();

        let invs = [
            Uuid::new_v4().to_string(),
            Uuid::new_v4().to_string(),
            Uuid::new_v4().to_string(),
        ];
        for (turn, inv) in invs.iter().enumerate() {
            let base = (turn * 2) as i64;
            conn.execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (?1, 14, 3, ?2, ?3)",
                params![base, make_step_meta(inv, &tid, &sid), make_user_payload(&format!("prompt {turn}"), &sid)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO steps(idx, step_type, status, metadata, step_payload) VALUES (?1, 15, 3, ?2, ?3)",
                params![base + 1, make_step_meta(inv, &tid, &sid), make_planner_payload("OK", &sid)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO gen_metadata(idx, data, size) VALUES (?1, ?2, 0)",
                params![turn as i64, make_gen_meta(&[(base + 1) as u64], inv, &sid)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO executor_metadata(idx, data) VALUES (?1, ?2)",
                params![turn as i64, make_exec_meta((base + 1) as u64, inv)],
            )
            .unwrap();
        }
        drop(conn);

        // Fork at the 2nd "OK" (turn index 2, dropping turn 3).
        let fork_sid = fork_conversation(
            dir.path(),
            &sid,
            &ForkPoint {
                rollback_count: 1,
                reply: Some(ForkReply {
                    message_id: None,
                    text: "OK".into(),
                    occurrence: 2,
                }),
            },
        )
        .unwrap();
        let fork_conn = Connection::open(
            dir.path()
                .join("conversations")
                .join(format!("{fork_sid}.db")),
        )
        .unwrap();
        let kept: Vec<i64> = fork_conn
            .prepare("SELECT idx FROM steps ORDER BY idx")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(kept, vec![0, 1, 2, 3]);
    }

    #[test]
    fn refuses_unsupported_step_format_and_cleans_up_staging_file() {
        let dir = tempfile::tempdir().unwrap();
        let sid = Uuid::new_v4().to_string();
        let tid = Uuid::new_v4().to_string();
        let db_path = create_fixture_db(dir.path(), &sid, &tid);
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO steps(idx, step_type, status, step_format) VALUES (0, 14, 3, 2)",
            [],
        )
        .unwrap();
        drop(conn);

        let err = fork_conversation(dir.path(), &sid, &ForkPoint::default()).unwrap_err();
        assert!(err.to_string().contains("step_format"), "{err:#}");
        let entries: Vec<_> = std::fs::read_dir(dir.path().join("conversations"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(entries.is_empty(), "staging temp files leaked: {entries:?}");
    }

    #[test]
    fn forks_zero_turn_session_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let sid = Uuid::new_v4().to_string();
        let tid = Uuid::new_v4().to_string();
        create_fixture_db(dir.path(), &sid, &tid);

        let fork_sid = fork_conversation(dir.path(), &sid, &ForkPoint::default()).unwrap();
        assert_eq!(
            read_store_cascade_id(
                &dir.path()
                    .join("conversations")
                    .join(format!("{fork_sid}.db"))
            )
            .unwrap()
            .as_deref(),
            Some(fork_sid.as_str())
        );
    }
}
