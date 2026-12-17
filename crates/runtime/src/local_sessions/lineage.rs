use super::*;
use anyhow::{ensure, Context, Result};
use std::io::{BufRead, BufReader, Read};

fn reader(path: &Path) -> Result<BufReader<Box<dyn Read>>> {
    let file = fs::File::open(path)?;
    let input: Box<dyn Read> = if path.extension().is_some_and(|ext| ext == "zst") {
        Box::new(zstd::stream::read::Decoder::new(file)?)
    } else {
        Box::new(file)
    };
    Ok(BufReader::new(input))
}

fn meta(path: &Path) -> Option<Value> {
    let line = reader(path).ok()?.lines().next()?.ok()?;
    let mut value: Value = serde_json::from_str(&line).ok()?;
    (value["type"] == "session_meta").then(|| value["payload"].take())
}

fn stem(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    name.strip_suffix(".zst")
        .unwrap_or(name)
        .strip_suffix(".jsonl")
}

fn matches_id(path: &Path, id: &str) -> bool {
    stem(path)
        .and_then(|name| name.strip_suffix(id))
        .is_some_and(|prefix| {
            prefix.is_empty()
                || prefix == "rollout-"
                || (prefix.starts_with("rollout-")
                    && prefix.ends_with('-')
                    && uuid::Uuid::parse_str(id).is_ok())
        })
}

fn files(home: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    ["sessions", "archived_sessions"]
        .into_iter()
        .flat_map(move |dir| {
            walkdir::WalkDir::new(home.join(dir))
                .into_iter()
                .flatten()
                .filter(|entry| entry.file_type().is_file() && stem(entry.path()).is_some())
                .map(|entry| entry.into_path())
        })
}

pub(super) fn named_rollout(home: &Path, id: &str) -> Option<PathBuf> {
    files(home)
        .filter(|path| matches_id(path, id))
        .max_by_key(|path| path.metadata().and_then(|meta| meta.modified()).ok())
}

pub(super) fn fallback(home: &Path, id: &str) -> Option<PathBuf> {
    let mut paths = files(home).collect::<Vec<_>>();
    paths.sort_by_cached_key(|path| {
        std::cmp::Reverse((
            path.metadata().and_then(|meta| meta.modified()).ok(),
            path.clone(),
        ))
    });
    paths.into_iter().find(|path| {
        let owner = meta(path);
        match owner
            .as_ref()
            .and_then(|data| data["id"].as_str().or_else(|| data["session_id"].as_str()))
        {
            Some(owner) => owner == id,
            None => matches_id(path, id),
        }
    })
}

fn rollout_id(path: &Path, owner: &str) -> String {
    if matches_id(path, owner) {
        return owner.to_owned();
    }
    let name = stem(path).unwrap_or_default();
    name.get(name.len().saturating_sub(36)..)
        .filter(|id| uuid::Uuid::parse_str(id).is_ok())
        .or_else(|| name.strip_prefix("rollout-"))
        .unwrap_or(owner)
        .to_owned()
}

struct Segment {
    path: PathBuf,
    id: String,
    start: u64,
    end: Option<u64>,
    bytes: Option<u64>,
}

fn resolve(home: &Path, head: &Path, owner: &str) -> Result<Vec<Segment>> {
    let mut path = head.to_owned();
    let mut segments = Vec::new();
    let mut seen = HashSet::new();
    let mut paths = None;
    let mut end = None;
    let mut bytes = None;
    let mut id = rollout_id(head, owner);
    loop {
        ensure!(seen.insert(path.clone()), "Cyclic Codex rollout history");
        let data = meta(&path).context("Missing Codex rollout metadata")?;
        if segments.is_empty() {
            ensure!(
                data["id"].as_str().or_else(|| data["session_id"].as_str()) == Some(owner),
                "Codex rollout belongs to another thread"
            );
        }
        let base = &data["history_base"];
        let start = base["end_ordinal_exclusive"].as_u64().unwrap_or(0);
        ensure!(
            end.is_none_or(|limit| limit >= start),
            "Invalid Codex history range"
        );
        segments.push(Segment {
            path,
            id,
            start,
            end,
            bytes,
        });
        if base.is_null()
            || (data["attached_thread"] == true
                && data["forked_from_ordinal_exclusive"]
                    .as_u64()
                    .is_some_and(|cutoff| start <= cutoff))
        {
            break;
        }
        let parent = base["thread_id"]
            .as_str()
            .filter(|value| !value.is_empty())
            .context("Invalid Codex history base")?;
        end = base["end_ordinal_exclusive"].as_u64();
        bytes = base["end_byte_offset"].as_u64();
        ensure!(end.is_some(), "Missing Codex history boundary");
        if end == Some(0) {
            ensure!(bytes.unwrap_or(0) == 0, "Invalid Codex byte boundary");
            break;
        }
        let candidates = paths.get_or_insert_with(|| files(home).collect::<Vec<_>>());
        path = candidates
            .iter()
            .filter(|candidate| matches_id(candidate, parent) && !seen.contains(*candidate))
            .max_by_key(|candidate| {
                (
                    candidate.extension().is_some_and(|ext| ext == "jsonl"),
                    candidate.as_path(),
                )
            })
            .cloned()
            .context("Missing or cyclic Codex parent rollout")?;
        id = parent.to_owned();
    }
    segments.reverse();
    Ok(segments)
}

pub(super) fn read(
    home: &Path,
    head: &Path,
    owner: &str,
    usage_only: bool,
) -> Result<ImportSessionMeta> {
    let segments = resolve(home, head, owner)?;
    let mut entries = Vec::new();
    let mut projected = Vec::new();
    let mut branch = None;
    for segment in &segments {
        let mut input = reader(&segment.path)?;
        let mut ordinal = segment.start;
        let mut offset = 0u64;
        let mut line = String::new();
        while segment.bytes.is_none_or(|end| offset < end)
            && segment.end.is_none_or(|end| ordinal < end)
        {
            line.clear();
            let count = input.read_line(&mut line)?;
            if count == 0 {
                break;
            }
            offset += count as u64;
            if line.trim().is_empty() {
                continue;
            }
            ordinal += 1;
            if usage_only && !usage_line(&line) {
                continue;
            }
            match serde_json::from_str::<Value>(&line) {
                Ok(entry) => {
                    ensure!(
                        entry["ordinal"]
                            .as_u64()
                            .is_none_or(|actual| actual == ordinal - 1),
                        "Inconsistent Codex rollout ordinal"
                    );
                    if (entry["type"] == "event_msg"
                        && entry["payload"]["type"] == "thread_rolled_back"
                        && entry["payload"]["num_turns"].as_u64().unwrap_or(0) > 0)
                        || (entry["type"] == "session_meta"
                            && !entry["payload"]["history_base"].is_null())
                    {
                        branch = Some(format!("{}-{ordinal}", segment.id));
                    }
                    entries.push(entry);
                }
                Err(error) => return Err(error.into()),
            }
        }
        ensure!(
            segment.bytes.is_none_or(|end| end == offset)
                && segment.end.is_none_or(|end| end == ordinal),
            "Truncated or inconsistent Codex history base"
        );
        if !usage_only {
            if let Some(turns) = load_codex_paginated_history(home, &segment.id, segment.end) {
                projected.extend(turns);
            }
        }
    }
    let mut session = parse_codex_rollout_entries(entries).context("Invalid Codex rollout")?;
    ensure!(
        session.session_id == owner,
        "Codex rollout changed during import"
    );
    session.history_branch = branch;
    if !usage_only {
        if session.history_branch.is_some() {
            let mut by_id: HashMap<_, _> = projected
                .into_iter()
                .map(|turn| (turn.id.clone(), turn))
                .collect();
            for turn in &mut session.turns {
                if let Some(row) = by_id.remove(&turn.id) {
                    *turn = merge_codex_turns(vec![row], vec![turn.clone()]).remove(0);
                }
            }
        } else {
            session.turns = merge_codex_turns(projected, session.turns);
        }
    }
    Ok(session)
}

fn usage_line(line: &str) -> bool {
    [
        "session_meta",
        "turn_context",
        "task_started",
        "task_complete",
        "token_count",
        "user_message",
        "turn_aborted",
        "task_cancelled",
        "thread_rolled_back",
        "\"user\"",
    ]
    .iter()
    .any(|kind| {
        line.as_bytes()[..line.len().min(512)]
            .windows(kind.len())
            .any(|window| window == kind.as_bytes())
    })
}
