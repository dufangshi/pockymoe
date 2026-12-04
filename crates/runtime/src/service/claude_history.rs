//! Read-only recovery for scheduled Claude turns that never reach the idle ACP stream.
//! Do not submit prompts, pump the SDK scheduler, or manufacture completion while it runs.
use super::*;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::time::{Duration, Instant, SystemTime};

#[derive(Default)]
pub(super) struct HistoryCache(std::sync::Mutex<HashMap<String, CacheEntry>>);
impl HistoryCache {
    pub(super) fn forget(&self, id: &str) {
        self.0.lock().unwrap().remove(id);
    }
}
struct CacheEntry {
    checked: Instant,
    /// The last history read of the thread (Web, CLI, the harness idle check).
    read: Instant,
    /// When the observer last found its native file changed (or it registered).
    changed: Instant,
    /// The native session the last read found; the observer looks at its
    /// file without reading the thread's row.
    session: String,
    reader: Arc<Mutex<ScheduledReader>>,
}

/// How often one thread's native file is looked at.
const RECHECK: Duration = Duration::from_secs(5);
/// A thread nobody read for this long, whose native file did not change in
/// that time either, is no longer observed; its next history read registers
/// it again (and imports what finished meanwhile).
const UNREAD_DROP: Duration = Duration::from_secs(30 * 60);

struct ScheduledTurn {
    id: String,
    prompt: String,
    started: String,
    completed: String,
    items: Vec<ThreadHistoryItemDto>,
    model: Option<String>,
    usage: Option<Value>,
}

struct PendingScheduledTurn {
    id: String,
    prompt: String,
    started: String,
    mapper: crate::acp::TurnMapper,
    model: Option<String>,
    // Claude repeats a message's usage on its thinking/text/tool blocks.
    // Keep the latest snapshot per request, then sum distinct requests once.
    usage: HashMap<String, Value>,
    last_usage: Option<crate::usage::Tokens>,
}

// Only explicit scheduled origins qualify. Keep attribution across polls, including
// tool results and terminal thinking records that precede the final text.
#[derive(Default)]
struct ScheduledReader {
    path: PathBuf,
    session: String,
    since: String,
    stamp: Option<(u64, SystemTime)>,
    identity: Option<FileIdentity>,
    offset: u64,
    partial: Vec<u8>,
    current: Option<PendingScheduledTurn>,
    // Clear only after the import transaction commits (or has no work).
    turns: Vec<ScheduledTurn>,
    /// When `projects` was last searched for a session file that was not
    /// found. Claude deletes old transcripts, and searching every thread's
    /// missing file every few seconds forever is the cost of an idle device.
    searched: Option<Instant>,
    /// A file the last search found that has not been read yet.
    found: Option<PathBuf>,
    #[cfg(test)]
    bytes_read: u64,
}

/// How long a session file that could not be found is not searched for again.
const MISSING_SESSION_RESEARCH: Duration = Duration::from_secs(300);

#[derive(PartialEq, Eq)]
struct FileIdentity {
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    created: Option<SystemTime>,
}
impl FileIdentity {
    fn new(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                device: meta.dev(),
                inode: meta.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                created: meta.created().ok(),
            }
        }
    }
}

impl ScheduledReader {
    /// The session's native file: the one being read, else one found earlier,
    /// else a search of `projects` (at most every `MISSING_SESSION_RESEARCH`).
    fn locate(&mut self, home: &Path, name: &str) -> Option<PathBuf> {
        let named =
            |path: &Path| path.is_file() && path.file_name().is_some_and(|file| file == name);
        if named(&self.path) {
            return Some(self.path.clone());
        }
        if let Some(found) = self.found.clone().filter(|path| named(path)) {
            return Some(found);
        }
        if self
            .searched
            .is_some_and(|at| at.elapsed() < MISSING_SESSION_RESEARCH)
        {
            return None;
        }
        self.searched = Some(Instant::now());
        self.found = walkdir::WalkDir::new(home)
            .max_depth(2)
            .into_iter()
            .filter_map(|e| e.ok())
            .find(|e| e.file_type().is_file() && e.file_name() == name)
            .map(|e| e.into_path());
        self.found.clone()
    }

    /// Whether there is anything to import: completed turns a failed save
    /// kept, or a native file that differs from the one last read. Looks only
    /// at the file system, never at the database.
    fn has_news(&mut self, home: &Path, session: &str) -> bool {
        if !self.turns.is_empty() {
            return true;
        }
        let Some(path) = self.locate(home, &format!("{session}.jsonl")) else {
            return false;
        };
        if path != self.path || self.session != session {
            return true;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            return false;
        };
        let stamp = meta.modified().ok().map(|modified| (meta.len(), modified));
        stamp.is_none()
            || self.stamp != stamp
            || self.identity.as_ref() != Some(&FileIdentity::new(&meta))
    }

    fn poll(
        &mut self,
        path: PathBuf,
        thread: &str,
        session: &str,
        since: &str,
    ) -> std::io::Result<()> {
        let mut file = std::fs::File::open(&path)?;
        let meta = file.metadata()?;
        let stamp = (meta.len(), meta.modified()?);
        let identity = FileIdentity::new(&meta);
        if self.path != path
            || self.session != session
            || self.since != since
            || self.identity.as_ref() != Some(&identity)
            || meta.len() < self.offset
            || (self
                .stamp
                .is_some_and(|old| old.0 == stamp.0 && old != stamp))
        {
            *self = Self {
                path,
                session: session.into(),
                since: since.into(),
                identity: Some(identity),
                ..Self::default()
            };
        }
        if self.stamp == Some(stamp) {
            return Ok(());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        // Bound this read to the observed length: a busy writer cannot keep the
        // import worker chasing an ever-growing tail.
        let prev_turns = self.turns.len();
        let mut reader = BufReader::new(file.take(meta.len() - self.offset));
        loop {
            let count = reader.read_until(b'\n', &mut self.partial)?;
            self.offset += count as u64;
            #[cfg(test)]
            {
                self.bytes_read += count as u64;
            }
            if count == 0 {
                break;
            }
            let complete = self.partial.ends_with(b"\n");
            if let Ok(value) = serde_json::from_slice::<Value>(&self.partial) {
                self.record(value, thread, session, since);
                self.partial.clear();
            } else if complete {
                // Match the old reader's treatment of malformed complete lines.
                self.partial.clear();
            }
        }
        if self.turns.len() > prev_turns {
            attach_scheduled_subagent_usage(&self.path, session, &mut self.turns[prev_turns..]);
        }
        self.stamp = Some(stamp);
        Ok(())
    }

    fn record(&mut self, value: Value, thread: &str, session: &str, since: &str) {
        let current = &mut self.current;
        let turns = &mut self.turns;
        for value in std::iter::once(value) {
            if value["sessionId"] != session || value["isSidechain"] == true {
                continue;
            }
            let at = value["timestamp"].as_str().unwrap_or("");
            let kind = value["type"].as_str().unwrap_or("");
            let content = &value["message"]["content"];
            if kind == "user" && value["turnOrigin"] == "scheduled" && at >= since {
                let Some(uuid) = value["uuid"].as_str().filter(|v| !v.is_empty()) else {
                    continue;
                };
                let prompt = text_content(content);
                let id = format!("{thread}:scheduled:{uuid}");
                *current = Some(PendingScheduledTurn {
                    mapper: crate::acp::TurnMapper::new(id.clone()),
                    id,
                    prompt,
                    started: at.into(),
                    model: None,
                    usage: HashMap::new(),
                    last_usage: None,
                });
                continue;
            }
            let Some(pending) = current.as_mut() else {
                continue;
            };
            if kind == "assistant" {
                if let Some(model) = value["message"]["model"]
                    .as_str()
                    .filter(|v| !v.is_empty() && *v != "<synthetic>")
                {
                    pending.model = Some(model.into());
                }
                if let (Some(message), Some(usage)) = (
                    value["message"]["id"].as_str().filter(|v| !v.is_empty()),
                    crate::usage::Tokens::parse(&value["message"]["usage"]),
                ) {
                    pending.usage.insert(message.into(), json!({"messageId":message,"model":value["message"]["model"],"parent":true,"observedAt":at,"total":usage,"last":usage}));
                    pending.last_usage = Some(usage);
                }
            }
            let blocks = content
                .as_array()
                .cloned()
                .unwrap_or_else(|| vec![json!({"type":"text","text":content})]);
            let mut final_text = false;
            for block in blocks {
                let update = match (kind, block["type"].as_str().unwrap_or("")) {
                    ("assistant", "text") => {
                        final_text |= block["text"]
                            .as_str()
                            .is_some_and(|text| !text.trim().is_empty());
                        json!({"sessionUpdate":"agent_message_chunk","messageId":value["message"]["id"],"content":block})
                    }
                    ("assistant", "thinking") => {
                        json!({"sessionUpdate":"agent_thought_chunk","messageId":value["message"]["id"],"content":{"type":"text","text":block["thinking"]}})
                    }
                    ("assistant", "tool_use") => {
                        json!({"sessionUpdate":"tool_call","toolCallId":block["id"],"title":block["name"],"kind":if block["name"]=="Bash" {"execute"} else {"other"},"status":"pending","rawInput":block["input"]})
                    }
                    ("user", "tool_result") => {
                        json!({"sessionUpdate":"tool_call_update","toolCallId":block["tool_use_id"],"status":if block["is_error"]==true {"failed"} else {"completed"},"rawOutput":block["content"]})
                    }
                    // A new ordinary prompt ends attribution even without a prior terminal.
                    ("user", "text") => {
                        *current = None;
                        break;
                    }
                    _ => continue,
                };
                pending
                    .mapper
                    .apply(&json!({"update":update,"createdAt":at}));
            }
            if final_text
                && matches!(
                    value["message"]["stop_reason"].as_str(),
                    Some("end_turn" | "stop_sequence" | "max_tokens")
                )
            {
                if let Some(pending) = current.take() {
                    let usage = pending.last_usage.map(|last| {
                    let total = pending
                        .usage
                        .values().filter_map(|r|crate::usage::Tokens::parse(&r["total"]))
                        .fold(crate::usage::Tokens::default(), |sum, usage| sum.add(&usage));
                    json!({"total":total,"last":last,"cumulative":false,"requests":pending.usage.into_values().collect::<Vec<_>>(),"source":"claudeScheduledImport"})
                });
                    turns.push(ScheduledTurn {
                        id: pending.id,
                        prompt: pending.prompt,
                        started: pending.started,
                        completed: at.into(),
                        items: pending.mapper.finish(false),
                        model: pending.model,
                        usage,
                    });
                }
            }
        }
    }
}

// Frozen whole-file implementation: differential oracle for the incremental reader.
#[cfg(test)]
// Only explicit scheduled origins qualify. Ordinary user/steer/tool-result
// echoes, subagent logs and replayed history must not become duplicate turns.
fn scheduled_turns(raw: &str, thread: &str, session: &str, since: &str) -> Vec<ScheduledTurn> {
    let mut current: Option<PendingScheduledTurn> = None;
    let mut turns = Vec::new();
    for line in raw.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if value["sessionId"] != session || value["isSidechain"] == true {
            continue;
        }
        let at = value["timestamp"].as_str().unwrap_or("");
        let kind = value["type"].as_str().unwrap_or("");
        let content = &value["message"]["content"];
        if kind == "user" && value["turnOrigin"] == "scheduled" && at >= since {
            let Some(uuid) = value["uuid"].as_str().filter(|v| !v.is_empty()) else {
                continue;
            };
            let prompt = text_content(content);
            let id = format!("{thread}:scheduled:{uuid}");
            current = Some(PendingScheduledTurn {
                mapper: crate::acp::TurnMapper::new(id.clone()),
                id,
                prompt,
                started: at.into(),
                model: None,
                usage: HashMap::new(),
                last_usage: None,
            });
            continue;
        }
        let Some(pending) = current.as_mut() else {
            continue;
        };
        if kind == "assistant" {
            if let Some(model) = value["message"]["model"]
                .as_str()
                .filter(|v| !v.is_empty() && *v != "<synthetic>")
            {
                pending.model = Some(model.into());
            }
            if let (Some(message), Some(usage)) = (
                value["message"]["id"].as_str().filter(|v| !v.is_empty()),
                crate::usage::Tokens::parse(&value["message"]["usage"]),
            ) {
                pending.usage.insert(message.into(), json!({"messageId":message,"model":value["message"]["model"],"parent":true,"observedAt":at,"total":usage,"last":usage}));
                pending.last_usage = Some(usage);
            }
        }
        let blocks = content
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![json!({"type":"text","text":content})]);
        let mut final_text = false;
        for block in blocks {
            let update = match (kind, block["type"].as_str().unwrap_or("")) {
                ("assistant", "text") => {
                    final_text |= block["text"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty());
                    json!({"sessionUpdate":"agent_message_chunk","messageId":value["message"]["id"],"content":block})
                }
                ("assistant", "thinking") => {
                    json!({"sessionUpdate":"agent_thought_chunk","messageId":value["message"]["id"],"content":{"type":"text","text":block["thinking"]}})
                }
                ("assistant", "tool_use") => {
                    json!({"sessionUpdate":"tool_call","toolCallId":block["id"],"title":block["name"],"kind":if block["name"]=="Bash" {"execute"} else {"other"},"status":"pending","rawInput":block["input"]})
                }
                ("user", "tool_result") => {
                    json!({"sessionUpdate":"tool_call_update","toolCallId":block["tool_use_id"],"status":if block["is_error"]==true {"failed"} else {"completed"},"rawOutput":block["content"]})
                }
                // A new ordinary prompt ends attribution even without a prior terminal.
                ("user", "text") => {
                    current = None;
                    break;
                }
                _ => continue,
            };
            pending
                .mapper
                .apply(&json!({"update":update,"createdAt":at}));
        }
        if final_text
            && matches!(
                value["message"]["stop_reason"].as_str(),
                Some("end_turn" | "stop_sequence" | "max_tokens")
            )
        {
            if let Some(pending) = current.take() {
                let usage = pending.last_usage.map(|last| {
                    let total = pending
                        .usage
                        .values().filter_map(|r|crate::usage::Tokens::parse(&r["total"]))
                        .fold(crate::usage::Tokens::default(), |sum, usage| sum.add(&usage));
                    json!({"total":total,"last":last,"cumulative":false,"requests":pending.usage.into_values().collect::<Vec<_>>(),"source":"claudeScheduledImport"})
                });
                turns.push(ScheduledTurn {
                    id: pending.id,
                    prompt: pending.prompt,
                    started: pending.started,
                    completed: at.into(),
                    items: pending.mapper.finish(false),
                    model: pending.model,
                    usage,
                });
            }
        }
    }
    turns
}

fn text_content(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn timestamp_within(at: &str, started: &str, completed: &str) -> bool {
    match (
        chrono::DateTime::parse_from_rfc3339(at),
        chrono::DateTime::parse_from_rfc3339(started),
        chrono::DateTime::parse_from_rfc3339(completed),
    ) {
        (Ok(at), Ok(started), Ok(completed)) => at >= started && at <= completed,
        _ => at >= started && at <= completed,
    }
}

/// Recover child subagent request usage recorded alongside a session while
/// scheduled turns ran, matching `acp/claude_usage.rs`'s `agent-*.jsonl` rules.
fn attach_scheduled_subagent_usage(path: &Path, session: &str, turns: &mut [ScheduledTurn]) {
    let subagents_dir = path.with_extension("").join("subagents");
    let Ok(entries) = std::fs::read_dir(&subagents_dir) else {
        return;
    };
    let child_paths: Vec<(PathBuf, String)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let child = entry.path();
            let id = child
                .file_name()?
                .to_str()?
                .strip_prefix("agent-")?
                .strip_suffix(".jsonl")?
                .to_owned();
            (!id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
            .then_some((child, id))
        })
        .collect();
    if child_paths.is_empty() {
        return;
    }
    let parent_ids: Vec<std::collections::HashSet<String>> = turns
        .iter()
        .map(|turn| {
            turn.usage
                .as_ref()
                .and_then(|u| u["requests"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|r| r["messageId"].as_str().map(str::to_owned))
                .collect()
        })
        .collect();
    let mut per_turn: Vec<HashMap<String, (u64, Value)>> =
        (0..turns.len()).map(|_| HashMap::new()).collect();
    for (child_path, agent) in child_paths {
        let Ok(file) = std::fs::File::open(&child_path) else {
            continue;
        };
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        loop {
            line.clear();
            let Ok(count) = reader.read_line(&mut line) else {
                break;
            };
            if count == 0 {
                break;
            }
            let Ok(entry) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if entry["sessionId"] != session
                || entry["type"] != "assistant"
                || entry["agentId"].as_str().is_some_and(|id| id != agent)
            {
                continue;
            }
            let Some(at) = entry["timestamp"].as_str().filter(|v| !v.is_empty()) else {
                continue;
            };
            let Some(msg_id) = entry["message"]["id"].as_str().filter(|v| !v.is_empty()) else {
                continue;
            };
            let Some(tokens) = crate::usage::Tokens::parse(&entry["message"]["usage"]) else {
                continue;
            };
            let Some(turn_idx) = turns
                .iter()
                .position(|turn| timestamp_within(at, &turn.started, &turn.completed))
            else {
                continue;
            };
            if parent_ids[turn_idx].contains(msg_id) {
                continue;
            }
            let req = json!({
                "messageId": msg_id,
                "model": entry["message"]["model"],
                "parent": false,
                "observedAt": at,
                "total": tokens,
                "last": tokens,
            });
            per_turn[turn_idx]
                .entry(msg_id.to_owned())
                .and_modify(|(prev_out, prev_req)| {
                    if tokens.output_tokens >= *prev_out {
                        *prev_out = tokens.output_tokens;
                        *prev_req = req.clone();
                    }
                })
                .or_insert((tokens.output_tokens, req));
        }
    }
    for (turn, children) in turns.iter_mut().zip(per_turn) {
        if children.is_empty() {
            continue;
        }
        let mut child_requests: Vec<Value> = children.into_values().map(|(_, v)| v).collect();
        child_requests.sort_by(|a, b| a["messageId"].as_str().cmp(&b["messageId"].as_str()));
        if let Some(usage) = turn.usage.as_mut() {
            if let Some(requests) = usage["requests"].as_array_mut() {
                requests.extend(child_requests);
                let total = requests
                    .iter()
                    .filter_map(|r| crate::usage::Tokens::parse(&r["total"]))
                    .fold(crate::usage::Tokens::default(), |sum, u| sum.add(&u));
                usage["total"] = json!(total);
            }
        } else if let Some(last) = child_requests
            .last()
            .and_then(|r| crate::usage::Tokens::parse(&r["total"]))
        {
            let total = child_requests
                .iter()
                .filter_map(|r| crate::usage::Tokens::parse(&r["total"]))
                .fold(crate::usage::Tokens::default(), |sum, u| sum.add(&u));
            turn.usage = Some(json!({
                "total": total,
                "last": last,
                "cumulative": false,
                "requests": child_requests,
                "source": "claudeScheduledImport",
            }));
        }
    }
}

impl Supervisor {
    // History readers register sessions here. Checking their native files also
    // catches completions while an idle Web page has stopped history polling.
    // The check looks at the file first and reads the database only when the
    // file changed, so an idle device's registered threads cost no queries.
    pub(super) async fn observe_claude_scheduled_history(&self) {
        let due: Vec<(String, String, Arc<Mutex<ScheduledReader>>)> = {
            let mut cache = self.claude_history.0.lock().unwrap();
            cache.retain(|_, entry| {
                entry.read.elapsed() < UNREAD_DROP || entry.changed.elapsed() < UNREAD_DROP
            });
            cache
                .iter()
                .filter(|(_, entry)| entry.checked.elapsed() >= RECHECK)
                .map(|(id, entry)| (id.clone(), entry.session.clone(), entry.reader.clone()))
                .collect()
        };
        if due.is_empty() {
            return;
        }
        let home = self.local_session_homes.claude_home.join("projects");
        let (unchanged, changed) = tokio::task::spawn_blocking(move || {
            let mut unchanged = Vec::new();
            let mut changed = Vec::new();
            for (id, session, reader) in due {
                // A history read holds it and imports what it finds itself.
                let Ok(mut reader) = reader.try_lock_owned() else {
                    continue;
                };
                if reader.has_news(&home, &session) {
                    changed.push(id);
                } else {
                    unchanged.push(id);
                }
            }
            (unchanged, changed)
        })
        .await
        .unwrap_or_default();
        {
            let mut cache = self.claude_history.0.lock().unwrap();
            for id in &unchanged {
                if let Some(entry) = cache.get_mut(id) {
                    entry.checked = Instant::now();
                }
            }
            for id in &changed {
                if let Some(entry) = cache.get_mut(id) {
                    entry.changed = Instant::now();
                }
            }
        }
        for id in changed {
            if let Err(error) = self.sync_scheduled_history(&id, false).await {
                if error.to_string().contains("thread not found") {
                    self.claude_history.forget(&id);
                } else {
                    tracing::warn!(%id, %error, "Claude scheduled history recovery failed");
                }
            }
        }
    }

    /// Recover finished native scheduler turns before UI/CLI history reads.
    pub async fn sync_claude_scheduled_history(&self, id: &str) -> Result<()> {
        self.sync_scheduled_history(id, true).await
    }

    /// `read`: a history read, which keeps the thread observed.
    async fn sync_scheduled_history(&self, id: &str, read: bool) -> Result<()> {
        // Decide from memory whether it is this thread's turn before reading
        // anything: the checks below read the database.
        {
            let mut cache = self.claude_history.0.lock().unwrap();
            if let Some(entry) = cache.get_mut(id) {
                if read {
                    entry.read = Instant::now();
                }
                if entry.checked.elapsed() < RECHECK {
                    return Ok(());
                }
            }
        }
        // Never import an in-flight user turn or race its admission/settlement.
        let live = self.live.lock().await;
        if live.contains_key(id) {
            return Ok(());
        }
        drop(live);
        let thread = self.get_thread(id)?;
        if !(thread.provider == Provider::Claude
            || (thread.provider == Provider::Acp && thread.agent_id.as_deref() == Some("claude")))
        {
            return Ok(());
        }
        let Some(session) = thread.provider_session_id.as_deref() else {
            return Ok(());
        };
        let session = parse_session_ref(session).raw_id;
        if Uuid::parse_str(&session).is_err() {
            return Ok(());
        }
        {
            let mut cache = self.claude_history.0.lock().unwrap();
            if cache
                .get(id)
                .is_some_and(|entry| entry.checked.elapsed() < RECHECK)
            {
                return Ok(());
            }
            let now = Instant::now();
            cache
                .entry(id.into())
                .and_modify(|entry| {
                    entry.checked = now;
                    entry.session = session.clone();
                })
                .or_insert(CacheEntry {
                    checked: now,
                    read: now,
                    changed: now,
                    session: session.clone(),
                    reader: Arc::new(Mutex::new(ScheduledReader::default())),
                });
        }
        let home = self.local_session_homes.claude_home.join("projects");
        let name = format!("{session}.jsonl");
        let reader = self
            .claude_history
            .0
            .lock()
            .unwrap()
            .get(id)
            .map(|entry| entry.reader.clone());
        let Some(reader) = reader else { return Ok(()) };
        let thread_id = id.to_owned();
        let since = thread.created_at.clone();
        let mut reader = reader.lock_owned().await;
        reader = tokio::task::spawn_blocking(move || {
            if let Some(path) = reader.locate(&home, &name) {
                if let Err(error) = reader.poll(path, &thread_id, &session, &since) {
                    // Retry from scratch after I/O failure; never checkpoint a
                    // partially consumed line or lose a completed import.
                    *reader = ScheduledReader::default();
                    tracing::debug!(%error, "Claude scheduled history file read deferred");
                }
            }
            reader
        })
        .await?;
        let turns = &reader.turns;
        if turns.is_empty() {
            return Ok(());
        }
        // File I/O must not block admission of unrelated turns. Recheck ownership
        // and session identity under the admission lock before committing.
        let live = self.live.lock().await;
        if live.contains_key(id)
            || self.get_thread(id)?.provider_session_id != thread.provider_session_id
        {
            return Ok(());
        }
        let catalog = self.model_pricing();
        let mut ran = 0;
        let imported = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let mut imported = 0;
            for turn in turns {
                // A timer missed by an older runtime may precede ordinary turns
                // that were already saved. Insert at its native chronological
                // position rather than displaying it as the newest user turn.
                let ordinal: i64 = tx.query_row("SELECT COALESCE(MIN(CASE WHEN started_at>?2 THEN ordinal END),COALESCE(MAX(ordinal),0)+1) FROM thread_turns WHERE thread_id=?1", params![id,turn.started], |r| r.get(0))?;
                let mut usage_val = turn.usage.clone();
                let (resolved_model, pricing_model_key, pricing_tier_key) =
                    crate::usage::resolve_persisted_turn_pricing(
                        usage_val.as_mut(),
                        turn.model.as_deref().or(thread.model.as_deref()),
                        None,
                        thread.fast_mode,
                        None,
                        &catalog,
                        Some(&turn.started),
                    );
                let usage = usage_val.as_ref().map(serde_json::to_string).transpose()?;
                let inserted = tx.execute(
                    "INSERT OR IGNORE INTO thread_turns(id,thread_id,status,model,reasoning_effort,display_prompt,started_at,completed_at,ordinal,token_usage_json,pricing_model_key,pricing_tier_key,origin) VALUES(?1,?2,'completed',?3,?4,?5,?6,?7,?8,?9,?10,?11,'automation')",
                    params![turn.id,id,resolved_model,thread.reasoning_effort,turn.prompt,turn.started,turn.completed,ordinal,usage,pricing_model_key,pricing_tier_key],
                )?;
                if inserted == 0 {
                    // Upgrade already-recovered timers without duplicating their
                    // history or touching active execution/ordinary user turns.
                    if usage.is_some() {
                        let upgraded = tx.execute(
                            "UPDATE thread_turns SET token_usage_json=?1,model=COALESCE(?2,model),pricing_model_key=COALESCE(?3,pricing_model_key),pricing_tier_key=COALESCE(?4,pricing_tier_key) WHERE id=?5 AND thread_id=?6 AND token_usage_json IS NULL",
                            params![usage,resolved_model,pricing_model_key,pricing_tier_key,turn.id,id],
                        )?;
                        imported += upgraded;
                        if upgraded == 0 {
                            imported += tx.execute(
                                "UPDATE thread_turns SET pricing_model_key=COALESCE(pricing_model_key,?1),pricing_tier_key=COALESCE(pricing_tier_key,?2),model=COALESCE(?3,model),token_usage_json=?4 WHERE id=?5 AND thread_id=?6 AND ((?1 IS NOT NULL AND pricing_model_key IS NULL) OR (?2 IS NOT NULL AND pricing_tier_key IS NULL))",
                                params![pricing_model_key,pricing_tier_key,resolved_model,usage,turn.id,id],
                            )?;
                        }
                    } else {
                        imported += tx.execute(
                            "UPDATE thread_turns SET pricing_model_key=COALESCE(pricing_model_key,?1),pricing_tier_key=COALESCE(pricing_tier_key,?2),model=COALESCE(?3,model) WHERE id=?4 AND thread_id=?5 AND ((?1 IS NOT NULL AND pricing_model_key IS NULL) OR (?2 IS NOT NULL AND pricing_tier_key IS NULL))",
                            params![pricing_model_key,pricing_tier_key,resolved_model,turn.id,id],
                        )?;
                    }
                    continue;
                }
                tx.execute("UPDATE thread_turns SET ordinal=ordinal+1 WHERE thread_id=?1 AND id<>?2 AND ordinal>=?3", params![id,turn.id,ordinal])?;
                imported += 1;
                ran += 1;
                let user: ThreadHistoryItemDto = serde_json::from_value(json!({"id":format!("{}:user",turn.id),"kind":"userMessage","text":turn.prompt,"status":"completed","createdAt":turn.started,"sourceTurnId":turn.id,"sequence":0}))?;
                for item in std::iter::once(&user).chain(turn.items.iter()) {
                    tx.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![Uuid::new_v4().to_string(),id,turn.id,item.id,serde_json::to_string(item)?,item.created_at.as_deref().unwrap_or(&turn.started),turn.completed])?;
                }
                tx.execute("UPDATE threads SET updated_at=MAX(updated_at,?1) WHERE id=?2", params![turn.completed,id])?;
            }
            tx.commit()?;
            Ok(imported)
        })?;
        reader.turns.clear();
        drop(reader);
        drop(live);
        if ran > 0 {
            // A scheduled turn is activity, though no Pockymoe prompt started it.
            if let Some(session) = thread.provider_session_id.as_deref() {
                self.runtime(thread.provider)?.touch_session(session).await;
            }
        }
        if imported > 0 {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: id.into(),
                timestamp: now_rfc3339(),
                payload: json!({"reason":"scheduled_history_recovered"}),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(final_reply: bool) -> String {
        let mut rows = vec![
            json!({"type":"user","uuid":"timer-1","turnOrigin":"scheduled","message":{"content":"Timer check"}}),
            json!({"type":"assistant","message":{"id":"progress","content":[{"type":"text","text":"Checking agents."}],"stop_reason":"tool_use"}}),
            json!({"type":"assistant","message":{"id":"tool-request","content":[{"type":"tool_use","id":"tool-1","name":"Bash","input":{"command":"echo checked"}}],"stop_reason":"tool_use"}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"checked","is_error":false}]}}),
            // Claude writes terminal thinking before its final text. Thinking alone
            // must not prematurely complete the turn and drop the later reply.
            json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"Summarize."}],"stop_reason":"end_turn"}}),
        ];
        if final_reply {
            rows.push(json!({"type":"assistant","message":{"id":"final","content":[{"type":"text","text":"All ten agents checked."}],"stop_reason":"end_turn"}}));
        }
        for (n, row) in rows.iter_mut().enumerate() {
            row["sessionId"] = json!("session");
            row["timestamp"] = json!(format!("2030-01-01T00:00:{n:02}Z"));
            if row["type"] == "assistant" {
                row["message"]["model"] = json!("claude-opus-4-6");
                row["message"]["usage"] = json!({"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":20,"cache_creation_input_tokens":30});
            }
        }
        rows.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn snapshots(turns: &[ScheduledTurn]) -> Value {
        Value::Array(
            turns
                .iter()
                .map(|turn| {
                    let mut usage = turn.usage.clone();
                    if let Some(requests) =
                        usage.as_mut().and_then(|u| u["requests"].as_array_mut())
                    {
                        requests.sort_by_key(|r| r["messageId"].as_str().unwrap().to_owned());
                    }
                    let mut items = serde_json::to_value(&turn.items).unwrap();
                    for item in items.as_array_mut().unwrap() {
                        // TurnMapper supplies wall-clock item creation timestamps on
                        // each replay; compare all stable fields and native turn times.
                        item.as_object_mut().unwrap().remove("createdAt");
                    }
                    json!({"id":turn.id,"prompt":turn.prompt,"started":turn.started,
                "completed":turn.completed,"items":items,"model":turn.model,"usage":usage})
                })
                .collect(),
        )
    }

    #[test]
    fn incremental_reader_reads_only_the_append_after_a_large_prefix() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        let row =
            json!({"sessionId":"session","type":"user","message":{"content":"x".repeat(1024)}})
                .to_string()
                + "\n";
        for _ in 0..8192 {
            file.write_all(row.as_bytes()).unwrap();
        }
        file.flush().unwrap();
        let mut reader = ScheduledReader::default();
        reader
            .poll(path.clone(), "thread", "session", "2026")
            .unwrap();
        let initial = reader.bytes_read;
        let appended = records(true);
        file.write_all(appended.as_bytes()).unwrap();
        file.flush().unwrap();
        reader
            .poll(path.clone(), "thread", "session", "2026")
            .unwrap();
        assert_eq!(reader.bytes_read - initial, appended.len() as u64);
        assert_eq!(reader.turns.len(), 1);
        reader.turns.clear();
        reader.poll(path, "thread", "session", "2026").unwrap();
        assert!(reader.turns.is_empty());
        assert_eq!(reader.bytes_read, initial + appended.len() as u64);
        eprintln!(
            "JSONL read bytes: initial={initial}, append={}, unchanged=0",
            appended.len()
        );
    }

    #[test]
    fn incremental_reader_matches_whole_file_across_turns_partial_lines_and_rotation() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let mut reader = ScheduledReader::default();
        let first = records(true);
        let second = records(true).replace("timer-1", "timer-2");
        let third = records(true).replace("timer-1", "timer-3");
        let raw = format!("{first}\n{second}\n{third}\n{{\"truncated\":");
        // Split inside a turn, JSON record, and UTF-8 codepoint as well as at EOF.
        let raw = raw.replace("Timer check", "Timer 检查");
        let unicode = raw.find('检').unwrap() + 1;
        let cuts = [
            unicode,
            first.len() / 2,
            first.len() + 8,
            raw.len() - 2,
            raw.len(),
        ];
        let mut cuts = cuts.to_vec();
        cuts.sort_unstable();
        let mut offset = 0;
        let mut file = std::fs::File::create(&path).unwrap();
        for end in cuts {
            file.write_all(&raw.as_bytes()[offset..end]).unwrap();
            file.flush().unwrap();
            reader
                .poll(path.clone(), "thread", "session", "2026")
                .unwrap();
            // The old read_to_string cannot decode a split UTF-8 character;
            // its next successful read must still produce identical results.
            if let Ok(prefix) = std::str::from_utf8(&raw.as_bytes()[..end]) {
                assert_eq!(
                    snapshots(&reader.turns),
                    snapshots(&scheduled_turns(prefix, "thread", "session", "2026"))
                );
            }
            assert_eq!(reader.bytes_read, end as u64, "never reread the prefix");
            offset = end;
        }
        assert_eq!(reader.turns.len(), 3);
        assert_eq!(reader.partial, b"{\"truncated\":");
        // Complete the invalid EOF line, then append a fourth turn.
        let tail = format!("true}}\n{}", records(true).replace("timer-1", "timer-4"));
        file.write_all(tail.as_bytes()).unwrap();
        file.flush().unwrap();
        reader
            .poll(path.clone(), "thread", "session", "2026")
            .unwrap();
        assert_eq!(
            snapshots(&reader.turns),
            snapshots(&scheduled_turns(
                &(raw.clone() + &tail),
                "thread",
                "session",
                "2026"
            ))
        );
        let bytes = reader.bytes_read;
        reader
            .poll(path.clone(), "thread", "session", "2026")
            .unwrap();
        assert_eq!(reader.bytes_read, bytes, "unchanged file reads no bytes");
        drop(file);

        // Shrink on the same inode, then replace with a larger file: length
        // alone is insufficient to recognize the latter.
        for (replace, content) in [
            (false, first.clone()),
            (true, format!("{second}\n{third}\n")),
        ] {
            if replace {
                let replacement = dir.path().join("replacement");
                std::fs::write(&replacement, &content).unwrap();
                std::fs::remove_file(&path).unwrap();
                std::fs::rename(replacement, &path).unwrap();
            } else {
                std::fs::write(&path, &content).unwrap();
            }
            reader
                .poll(path.clone(), "thread", "session", "2026")
                .unwrap();
            assert_eq!(
                snapshots(&reader.turns),
                snapshots(&scheduled_turns(&content, "thread", "session", "2026"))
            );
            assert_eq!(reader.bytes_read, content.len() as u64);
        }
    }

    #[test]
    fn incremental_reader_keeps_pending_attribution_after_completed_turns_are_acknowledged() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let first = records(true);
        let pending = records(false).replace("timer-1", "timer-2");
        std::fs::write(&path, format!("{first}\n{pending}\n")).unwrap();
        let mut reader = ScheduledReader::default();
        reader
            .poll(path.clone(), "thread", "session", "2026")
            .unwrap();
        assert_eq!(reader.turns.len(), 1);
        reader.turns.clear(); // successful transaction
        let full = records(true).replace("timer-1", "timer-2");
        let tail = full
            .strip_prefix(&pending)
            .unwrap()
            .trim_start_matches('\n');
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(tail.as_bytes())
            .unwrap();
        let before = reader.bytes_read;
        reader.poll(path, "thread", "session", "2026").unwrap();
        assert_eq!(reader.bytes_read - before, tail.len() as u64);
        assert_eq!(
            snapshots(&reader.turns),
            snapshots(&scheduled_turns(&full, "thread", "session", "2026"))
        );
    }

    #[test]
    fn scheduled_usage_counts_requests_once_and_keeps_the_latest_snapshot() {
        let raw = records(true);
        let mut rows: Vec<Value> = raw
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let mut duplicate = rows[2].clone();
        duplicate["message"]["content"] =
            json!([{"type":"thinking","thinking":"Tool preparation"}]);
        duplicate["message"]["usage"]["output_tokens"] = json!(1);
        rows.insert(2, duplicate);
        let raw = rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let turns = scheduled_turns(&raw, "thread", "session", "2026");
        assert_eq!(turns[0].model.as_deref(), Some("claude-opus-4-6"));
        let usage = turns[0].usage.as_ref().unwrap();
        assert_eq!(usage["total"]["inputTokens"], 180);
        assert_eq!(usage["total"]["cachedInputTokens"], 60);
        assert_eq!(usage["total"]["cacheWriteInputTokens"], 90);
        assert_eq!(usage["total"]["outputTokens"], 15);
        assert_eq!(usage["total"]["totalTokens"], 195);
        assert_eq!(usage["last"]["totalTokens"], 65);
        assert_eq!(usage["requests"].as_array().unwrap().len(), 3);
        assert_eq!(usage["source"], "claudeScheduledImport");
        // Missing request IDs cannot be charged once per content block.
        let anonymous = raw.replace("\"id\":\"progress\",", "");
        assert_eq!(
            scheduled_turns(&anonymous, "thread", "session", "2026")[0]
                .usage
                .as_ref()
                .unwrap()["total"]["totalTokens"],
            130
        );
    }

    #[test]
    fn scheduled_replies_progress_and_tools_are_recovered_with_stable_ids() {
        let turns = scheduled_turns(&records(true), "thread", "session", "2026");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].id, "thread:scheduled:timer-1");
        assert_eq!(turns[0].prompt, "Timer check");
        assert_eq!(turns[0].completed, "2030-01-01T00:00:05Z");
        assert!(turns[0]
            .items
            .iter()
            .any(|i| i.kind == "agentMessage" && i.text == "Checking agents."));
        assert!(turns[0]
            .items
            .iter()
            .any(|i| i.kind == "agentMessage" && i.text == "All ten agents checked."));
        let tool = turns[0]
            .items
            .iter()
            .find(|i| i.kind == "commandExecution")
            .unwrap();
        assert!(tool.detail_text.as_deref().unwrap().contains("checked"));
        assert_eq!(tool.status.as_deref(), Some("completed"));
        let again = scheduled_turns(&records(true), "thread", "session", "2026");
        assert_eq!(
            turns[0].items.iter().map(|i| &i.id).collect::<Vec<_>>(),
            again[0].items.iter().map(|i| &i.id).collect::<Vec<_>>()
        );
    }

    #[test]
    fn unfinished_foreign_sidechain_old_and_ordinary_messages_are_not_imported() {
        assert!(scheduled_turns(&records(false), "t", "session", "2026").is_empty());
        assert!(scheduled_turns(&records(true), "t", "different", "2026").is_empty());
        assert!(scheduled_turns(&records(true), "t", "session", "2031").is_empty());
        assert!(scheduled_turns(
            &records(true).replace("\"scheduled\"", "\"user\""),
            "t",
            "session",
            "2026"
        )
        .is_empty());
        let sidechain = records(true)
            .lines()
            .map(|line| {
                let mut row: Value = serde_json::from_str(line).unwrap();
                row["isSidechain"] = json!(true);
                row.to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(scheduled_turns(&sidechain, "t", "session", "2026").is_empty());
    }

    #[test]
    fn ordinary_prompt_cannot_inherit_an_unfinished_timer_and_partial_json_is_safe() {
        let ordinary = json!({"sessionId":"session","timestamp":"2030-01-01T00:01:00Z","type":"user","message":{"content":"New user request"}});
        let final_reply = json!({"sessionId":"session","timestamp":"2030-01-01T00:01:01Z","type":"assistant","message":{"content":[{"type":"text","text":"User reply"}],"stop_reason":"end_turn"}});
        let raw = format!(
            "{}\n{ordinary}\n{final_reply}\n{{\"partial\":",
            records(false)
        );
        assert!(scheduled_turns(&raw, "t", "session", "2026").is_empty());
        assert_eq!(
            scheduled_turns(&(records(true) + "\n{\"partial\":"), "t", "session", "2026").len(),
            1
        );
    }

    /// A deleted transcript is searched for once per `MISSING_SESSION_RESEARCH`,
    /// not on every observer pass for as long as the thread is registered.
    #[tokio::test]
    async fn a_missing_session_file_is_not_searched_for_on_every_pass() {
        use crate::fake::FakeRuntime;
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::from_env().unwrap();
        config.database_url = dir.path().join("isolated.sqlite");
        config.workspace_root = dir.path().join("workspaces");
        config.fake_runtime = true;
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let homes = LocalSessionHomes {
            claude_home: dir.path().join("claude"),
            codex_home: dir.path().join("codex"),
            grok_home: dir.path().join("grok"),
        };
        let supervisor = Supervisor::new(
            config.clone(),
            Database::open(&dir.path().join("isolated.sqlite")).unwrap(),
            vec![Arc::new(FakeRuntime::new(Provider::Claude))],
        )
        .with_local_session_homes(homes.clone());
        let workspace = supervisor
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into_owned()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap();
        let thread = supervisor
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: Some("timer".into()),
                provider: Some(Provider::Claude),
                agent_id: None,
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let session = "6b1f3a52-0c55-4d36-9a2e-6c4f0e4b7d11";
        supervisor
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE threads SET provider_session_id=?1 WHERE id=?2",
                    params![format!("claude::{session}"), thread.id],
                )?;
                Ok(())
            })
            .unwrap();
        let project = homes.claude_home.join("projects/test");
        std::fs::create_dir_all(&project).unwrap();
        let recheck = |supervisor: &Supervisor| {
            supervisor
                .claude_history
                .0
                .lock()
                .unwrap()
                .get_mut(&thread.id)
                .unwrap()
                .checked = Instant::now() - Duration::from_secs(6);
        };
        let imported = |supervisor: &Supervisor| {
            supervisor
                .db
                .with(|conn| {
                    Ok(conn.query_row(
                        "SELECT COUNT(*) FROM thread_turns WHERE thread_id=?1",
                        [&thread.id],
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .unwrap()
        };
        // Not there: searched once.
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        let raw = records(true).replace("\"session\"", &format!("\"{session}\""));
        std::fs::write(project.join(format!("{session}.jsonl")), &raw).unwrap();
        recheck(&supervisor);
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        assert_eq!(imported(&supervisor), 0, "not searched again this soon");
        let reader = supervisor
            .claude_history
            .0
            .lock()
            .unwrap()
            .get(&thread.id)
            .unwrap()
            .reader
            .clone();
        reader.lock().await.searched =
            Some(Instant::now() - MISSING_SESSION_RESEARCH - Duration::from_secs(1));
        recheck(&supervisor);
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        assert_eq!(imported(&supervisor), 1, "found once the pause has passed");
    }

    #[tokio::test]
    async fn the_observer_reads_the_database_only_when_a_session_file_changed() {
        use crate::fake::FakeRuntime;
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::from_env().unwrap();
        config.database_url = dir.path().join("isolated.sqlite");
        config.workspace_root = dir.path().join("workspaces");
        config.fake_runtime = true;
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let homes = LocalSessionHomes {
            claude_home: dir.path().join("claude"),
            codex_home: dir.path().join("codex"),
            grok_home: dir.path().join("grok"),
        };
        let supervisor = Supervisor::new(
            config.clone(),
            Database::open(&dir.path().join("isolated.sqlite")).unwrap(),
            vec![Arc::new(FakeRuntime::new(Provider::Claude))],
        )
        .with_local_session_homes(homes.clone());
        let workspace = supervisor
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into_owned()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap();
        let thread = supervisor
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: Some("timer".into()),
                provider: Some(Provider::Claude),
                agent_id: None,
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let session = "0d8a6c1e-3f4b-4c2a-9e5d-7b6a5c4d3e2f";
        supervisor
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE threads SET provider_session_id=?1 WHERE id=?2",
                    params![format!("claude::{session}"), thread.id],
                )?;
                Ok(())
            })
            .unwrap();
        let project = homes.claude_home.join("projects/test");
        std::fs::create_dir_all(&project).unwrap();
        let path = project.join(format!("{session}.jsonl"));
        std::fs::write(
            &path,
            records(true).replace("\"session\"", &format!("\"{session}\"")),
        )
        .unwrap();
        let age = |checked: Duration, unread: Duration| {
            let mut cache = supervisor.claude_history.0.lock().unwrap();
            let entry = cache.get_mut(&thread.id).unwrap();
            entry.checked = Instant::now() - checked;
            entry.read = Instant::now() - unread;
            entry.changed = Instant::now() - unread;
        };
        let turns = |supervisor: &Supervisor| {
            supervisor
                .db
                .with(|conn| {
                    Ok(conn.query_row(
                        "SELECT COUNT(*) FROM thread_turns WHERE thread_id=?1",
                        [&thread.id],
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .unwrap()
        };
        // A history read registers the thread and imports the finished timer.
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        assert_eq!(turns(&supervisor), 1);

        // Unchanged file: the observer looks at it and reads nothing else.
        age(RECHECK, Duration::ZERO);
        let statements = supervisor.db.count_statements();
        supervisor.observe_claude_scheduled_history().await;
        assert_eq!(statements.load(std::sync::atomic::Ordering::SeqCst), 0);
        let checked = supervisor.claude_history.0.lock().unwrap()[&thread.id].checked;
        assert!(
            checked.elapsed() < Duration::from_secs(1),
            "it was looked at"
        );

        // The file grew: now it reads the thread, and imports the new timer.
        let mut second = records(true)
            .replace("\"session\"", &format!("\"{session}\""))
            .replace("timer-1", "timer-2")
            .replace("2030-01-01T00:00:", "2030-01-01T01:00:");
        second.insert(0, '\n');
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(second.as_bytes())
            .unwrap();
        age(RECHECK, Duration::ZERO);
        supervisor.observe_claude_scheduled_history().await;
        assert!(statements.load(std::sync::atomic::Ordering::SeqCst) > 0);
        assert_eq!(turns(&supervisor), 2);

        // Nobody read it for a long time and its file did not change: dropped,
        // without a query, until the next history read registers it again.
        age(RECHECK, UNREAD_DROP + Duration::from_secs(1));
        let statements = supervisor.db.count_statements();
        supervisor.observe_claude_scheduled_history().await;
        assert_eq!(statements.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(supervisor.claude_history.0.lock().unwrap().is_empty());
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        assert!(supervisor
            .claude_history
            .0
            .lock()
            .unwrap()
            .contains_key(&thread.id));
    }

    #[tokio::test]
    async fn scheduled_history_is_durable_idempotent_and_does_not_change_execution_state() {
        use crate::fake::FakeRuntime;
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::from_env().unwrap();
        config.database_url = dir.path().join("isolated.sqlite");
        config.workspace_root = dir.path().join("workspaces");
        config.fake_runtime = true;
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let homes = LocalSessionHomes {
            claude_home: dir.path().join("claude"),
            codex_home: dir.path().join("codex"),
            grok_home: dir.path().join("grok"),
        };
        let supervisor = Supervisor::new(
            config.clone(),
            Database::open(&dir.path().join("isolated.sqlite")).unwrap(),
            vec![Arc::new(FakeRuntime::new(Provider::Claude))],
        )
        .with_local_session_homes(homes.clone());
        let workspace = supervisor
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into_owned()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap();
        let thread = supervisor
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: Some("timer".into()),
                provider: Some(Provider::Claude),
                agent_id: None,
                model: "default".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let session = "4457ff5e-84aa-4ecd-b698-c0d3098aac34";
        supervisor
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE threads SET provider_session_id=?1 WHERE id=?2",
                    params![format!("claude::{session}"), thread.id],
                )?;
                Ok(())
            })
            .unwrap();
        let project = homes.claude_home.join("projects/test");
        std::fs::create_dir_all(&project).unwrap();
        let path = project.join(format!("{session}.jsonl"));
        std::fs::write(
            &path,
            records(false).replace("\"session\"", &format!("\"{session}\"")),
        )
        .unwrap();
        let first = supervisor
            .get_thread_detail(&thread.id, None)
            .await
            .unwrap();
        assert!(first.turns.is_empty());
        let raw = records(true).replace("\"session\"", &format!("\"{session}\""));
        std::fs::write(&path, &raw).unwrap();
        // The idle page need not issue another read: the observer must persist
        // the completed timer and notify it through the existing Web event.
        let mut events = supervisor.bus.subscribe();
        supervisor
            .claude_history
            .0
            .lock()
            .unwrap()
            .get_mut(&thread.id)
            .unwrap()
            .checked = Instant::now() - Duration::from_secs(6);
        // A failed transaction must retain the completed result even though
        // the file offset has reached EOF. Retrying an unchanged file imports it.
        supervisor.db.with(|conn| {
            conn.execute_batch("CREATE TRIGGER reject_scheduled BEFORE INSERT ON thread_turns BEGIN SELECT RAISE(ABORT, 'injected import failure'); END;")?;
            Ok(())
        }).unwrap();
        assert!(supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .is_err());
        supervisor
            .db
            .with(|conn| {
                conn.execute_batch("DROP TRIGGER reject_scheduled")?;
                Ok(())
            })
            .unwrap();
        supervisor
            .claude_history
            .0
            .lock()
            .unwrap()
            .get_mut(&thread.id)
            .unwrap()
            .checked = Instant::now() - Duration::from_secs(6);
        supervisor.observe_claude_scheduled_history().await;
        let event = events.try_recv().unwrap();
        assert_eq!(event.event_type, "thread.updated");
        assert_eq!(event.payload["reason"], "scheduled_history_recovered");
        for _ in 0..2 {
            supervisor.claude_history.0.lock().unwrap().clear();
            let detail = supervisor
                .get_thread_detail_view(&thread.id, Some(3), true)
                .await
                .unwrap();
            assert_eq!(detail.turns.len(), 1);
            assert_eq!(detail.thread.status, "idle");
            assert_eq!(detail.thread.active_turn_id, None);
            assert_eq!(detail.turns[0].status, "completed");
        }
        assert!(
            events.try_recv().is_err(),
            "duplicates must not notify again"
        );
        let transcript = supervisor
            .transcript(&thread.id, &crate::interaction::TranscriptQuery::default())
            .unwrap();
        assert_eq!(transcript["turns"].as_array().unwrap().len(), 1);
        let detail = supervisor
            .get_thread_turn_detail(&thread.id, &format!("{}:scheduled:timer-1", thread.id))
            .await
            .unwrap();
        assert!(detail
            .items
            .iter()
            .any(|i| i.text == "All ten agents checked."));
        assert_eq!(
            detail.token_usage.as_ref().unwrap()["total"]["totalTokens"],
            195
        );
        assert!(
            detail.price_estimate.as_ref().unwrap()["totalUsd"]
                .as_f64()
                .unwrap()
                > 0.0
        );
        // A runtime upgrade must backfill timers already imported by the old
        // reader, even when the native file has not changed.
        supervisor.db.with(|conn| {
            conn.execute("UPDATE thread_turns SET token_usage_json=NULL,model='default' WHERE thread_id=?1", [&thread.id])?;
            Ok(())
        }).unwrap();
        supervisor.claude_history.0.lock().unwrap().clear();
        let backfilled = supervisor
            .get_thread_detail(&thread.id, None)
            .await
            .unwrap();
        assert_eq!(backfilled.turns.len(), 1);
        assert_eq!(
            backfilled.turns[0].model.as_deref(),
            Some("claude-opus-4-6")
        );
        assert_eq!(backfilled.turns[0].items.len(), detail.items.len());
        assert_eq!(backfilled.turns[0].token_usage, detail.token_usage);
        assert_eq!(backfilled.turns[0].price_estimate, detail.price_estimate);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            raw,
            "native history must remain read-only"
        );
        drop(supervisor);
        let reopened = Supervisor::new(
            config,
            Database::open(&dir.path().join("isolated.sqlite")).unwrap(),
            vec![Arc::new(FakeRuntime::new(Provider::Claude))],
        )
        .with_local_session_homes(homes);
        let detail = reopened.get_thread_detail(&thread.id, None).await.unwrap();
        assert_eq!(
            detail.turns.len(),
            1,
            "restart must preserve history without duplicating it"
        );
        reopened.db.with(|conn| {
            conn.execute("INSERT INTO thread_turns(id,thread_id,status,started_at,ordinal) VALUES('later-user',?1,'completed','2031-01-01T00:00:00Z',2)", [&thread.id])?;
            Ok(())
        }).unwrap();
        let delayed = format!("{raw}\n{}", raw.replace("timer-1", "timer-2"));
        std::fs::write(&path, delayed).unwrap();
        reopened.claude_history.0.lock().unwrap().clear();
        let detail = reopened.get_thread_detail(&thread.id, None).await.unwrap();
        assert_eq!(
            detail
                .turns
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                format!("{}:scheduled:timer-1", thread.id).as_str(),
                format!("{}:scheduled:timer-2", thread.id).as_str(),
                "later-user",
            ],
            "late recovery must not move an older timer after later ordinary turns"
        );
    }

    #[tokio::test]
    async fn scheduled_turn_persists_pricing_keys_subagents_fast_mode_and_prices_cleanly_in_stats()
    {
        use crate::fake::FakeRuntime;
        let dir = tempfile::tempdir().unwrap();
        let mut config = RuntimeConfig::from_env().unwrap();
        config.mode = pockymoe_protocol::Mode::Local;
        config.database_url = dir.path().join("isolated.sqlite");
        config.workspace_root = dir.path().join("workspaces");
        config.fake_runtime = true;
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let homes = LocalSessionHomes {
            claude_home: dir.path().join("claude"),
            codex_home: dir.path().join("codex"),
            grok_home: dir.path().join("grok"),
        };
        let supervisor = Supervisor::new(
            config,
            Database::open(&dir.path().join("isolated.sqlite")).unwrap(),
            vec![Arc::new(FakeRuntime::new(Provider::Claude))],
        )
        .with_local_session_homes(homes.clone());
        // Register a Relay/local custom rate for `claude-fable-5-2` (not in bundled defaults).
        supervisor
            .update_model_pricing(&json!({
                "id": "claude-fable-5-2",
                "rates": {
                    "inputUsdPerMillion": 15.0,
                    "cachedInputUsdPerMillion": 1.5,
                    "cacheWriteInputUsdPerMillion": 18.75,
                    "outputUsdPerMillion": 75.0,
                    "supportsFastMode": true,
                    "fastMultiplier": 2.0
                }
            }))
            .unwrap();
        let workspace = supervisor
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into_owned()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap();
        let thread = supervisor
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: Some("fable-timer".into()),
                provider: Some(Provider::Claude),
                agent_id: None,
                model: "fable".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        let session = "7a29e312-910b-4df0-9339-99b6a69e4a12";
        let base = chrono::Utc::now() - chrono::Duration::minutes(10);
        let ts = |secs: i64| {
            (base + chrono::Duration::seconds(secs))
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
        };
        supervisor
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE threads SET provider_session_id=?1, created_at=?3 WHERE id=?2",
                    params![format!("claude::{session}"), thread.id, ts(-60)],
                )?;
                Ok(())
            })
            .unwrap();
        let project = homes.claude_home.join("projects/test");
        let subagents = project.join(session).join("subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        let path = project.join(format!("{session}.jsonl"));
        let scheduled_rows = [
            json!({"sessionId":session,"timestamp":ts(0),"type":"user","uuid":"sched-fable-1","turnOrigin":"scheduled","message":{"content":"Check cluster"}}),
            json!({"sessionId":session,"timestamp":ts(2),"type":"assistant","message":{"id":"parent-msg-1","model":"claude-fable-5-2","usage":{"input_tokens":1000,"output_tokens":200,"cache_read_input_tokens":500,"cache_creation_input_tokens":100},"content":[{"type":"tool_use","id":"tool-a","name":"Agent","input":{"prompt":"inspect"}}],"stop_reason":"tool_use"}}),
            // Synthetic error record must not overwrite `claude-fable-5-2`.
            json!({"sessionId":session,"timestamp":ts(4),"type":"assistant","message":{"id":"synth-1","model":"<synthetic>","content":[{"type":"thinking","thinking":"retry"}]}}),
            json!({"sessionId":session,"timestamp":ts(6),"type":"assistant","message":{"id":"parent-msg-2","model":"claude-fable-5-2","usage":{"input_tokens":2000,"output_tokens":300,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"content":[{"type":"text","text":"Cluster healthy."}],"stop_reason":"end_turn"}}),
        ];
        let raw = scheduled_rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, &raw).unwrap();
        // Companion subagent log: one in-window record (with duplicate snapshot) + one out-of-window record.
        let child_rows = [
            json!({"sessionId":session,"agentId":"child1","timestamp":ts(-1),"type":"assistant","message":{"id":"old-child","model":"claude-haiku-4-5","usage":{"input_tokens":9999,"output_tokens":999}}}),
            json!({"sessionId":session,"agentId":"child1","timestamp":ts(3),"type":"assistant","message":{"id":"child-msg-1","model":"claude-haiku-4-5","usage":{"input_tokens":500,"output_tokens":10}}}),
            json!({"sessionId":session,"agentId":"child1","timestamp":ts(4),"type":"assistant","message":{"id":"child-msg-1","model":"claude-haiku-4-5","usage":{"input_tokens":500,"output_tokens":50}}}),
        ];
        std::fs::write(
            subagents.join("agent-child1.jsonl"),
            child_rows
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();

        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();

        let turn_id = format!("{}:scheduled:sched-fable-1", thread.id);
        let (db_model, db_price_key, db_tier, db_usage_raw): (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = supervisor
            .db
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT model, pricing_model_key, pricing_tier_key, token_usage_json FROM thread_turns WHERE id=?1",
                    [&turn_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?)
            })
            .unwrap();
        assert_eq!(db_model.as_deref(), Some("claude-fable-5-2"));
        assert_eq!(db_price_key.as_deref(), Some("claude-fable-5-2"));
        assert_eq!(db_tier.as_deref(), Some("standard"));
        let stored_usage: Value = serde_json::from_str(&db_usage_raw.unwrap()).unwrap();
        assert!(
            stored_usage["priceEstimate"]["totalUsd"].as_f64().unwrap() > 0.0,
            "recovered scheduled turn must persist priceEstimate"
        );
        assert_eq!(stored_usage["priceEstimate"]["unpricedTokens"], 0);
        assert_eq!(
            stored_usage["requests"].as_array().unwrap().len(),
            3,
            "2 parent + 1 deduped in-window child request"
        );

        let summary = supervisor.stats_summary("all", "UTC").unwrap();
        assert_eq!(summary["totals"]["turns"], 1);
        assert_eq!(summary["totals"]["unpricedTokens"], 0);
        assert_eq!(summary["totals"]["partialUsageTurns"], 0);
        let standard_cost = summary["totals"]["costUsd"].as_f64().unwrap();
        assert!(standard_cost > 0.0);
        let by_model = summary["byModel"].as_array().unwrap();
        let fable = by_model
            .iter()
            .find(|r| r["model"] == "claude-fable-5-2")
            .unwrap();
        assert_eq!(fable["unpricedTokens"], 0);
        assert_eq!(fable["partialUsageTurns"], 0);
        assert!(fable["costUsd"].as_f64().unwrap() > 0.0);
        let haiku = by_model
            .iter()
            .find(|r| r["model"] == "claude-haiku-4-5")
            .unwrap();
        assert_eq!(haiku["tokens"], 550);
        assert_eq!(haiku["unpricedTokens"], 0);

        // Existing scheduled rows with NULL pricing keys must be backfilled once without duplicate notifications.
        supervisor
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE thread_turns SET pricing_model_key=NULL, pricing_tier_key=NULL WHERE id=?1",
                    [&turn_id],
                )?;
                Ok(())
            })
            .unwrap();
        let mut events = supervisor.bus.subscribe();
        supervisor.claude_history.0.lock().unwrap().clear();
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        assert!(events.try_recv().is_ok(), "backfill emits one update");
        let (re_key, re_tier): (Option<String>, Option<String>) = supervisor
            .db
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT pricing_model_key, pricing_tier_key FROM thread_turns WHERE id=?1",
                    [&turn_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(re_key.as_deref(), Some("claude-fable-5-2"));
        assert_eq!(re_tier.as_deref(), Some("standard"));
        supervisor.claude_history.0.lock().unwrap().clear();
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        assert!(
            events.try_recv().is_err(),
            "already-priced row must not emit duplicate notifications"
        );

        // Fast mode and uncatalogued models follow live tier rules and never invent unknown prices.
        supervisor
            .db
            .with(|conn| {
                conn.execute("UPDATE threads SET fast_mode=1 WHERE id=?1", [&thread.id])?;
                Ok(())
            })
            .unwrap();
        let extra = [
            json!({"sessionId":session,"timestamp":ts(60),"type":"user","uuid":"sched-fable-fast","turnOrigin":"scheduled","message":{"content":"Fast check"}}),
            json!({"sessionId":session,"timestamp":ts(65),"type":"assistant","message":{"id":"fast-msg-1","model":"claude-fable-5-2","usage":{"input_tokens":1000,"output_tokens":200},"content":[{"type":"text","text":"Fast ok."}],"stop_reason":"end_turn"}}),
            json!({"sessionId":session,"timestamp":ts(120),"type":"user","uuid":"sched-unknown-1","turnOrigin":"scheduled","message":{"content":"Unknown model"}}),
            json!({"sessionId":session,"timestamp":ts(125),"type":"assistant","message":{"id":"unk-msg-1","model":"unknown-future-model-99","usage":{"input_tokens":1000,"output_tokens":200},"content":[{"type":"text","text":"Done."}],"stop_reason":"end_turn"}}),
        ];
        std::fs::write(
            &path,
            format!(
                "{raw}{}\n",
                extra
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        )
        .unwrap();
        supervisor.claude_history.0.lock().unwrap().clear();
        supervisor
            .sync_claude_scheduled_history(&thread.id)
            .await
            .unwrap();
        let fast_id = format!("{}:scheduled:sched-fable-fast", thread.id);
        let (fast_tier, fast_usage_raw): (Option<String>, String) = supervisor
            .db
            .with(|conn| {
                Ok(conn.query_row(
                    "SELECT pricing_tier_key, token_usage_json FROM thread_turns WHERE id=?1",
                    [&fast_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(fast_tier.as_deref(), Some("fast"));
        let fast_usage: Value = serde_json::from_str(&fast_usage_raw).unwrap();
        assert_eq!(fast_usage["priceEstimate"]["pricingTierKey"], "fast");
        let fast_usd = fast_usage["priceEstimate"]["totalUsd"].as_f64().unwrap();
        // Fast multiplier = 2.0 on 1000 input ($15/M) + 200 output ($75/M) => 2 * (0.015 + 0.015) = 0.06
        assert!((fast_usd - 0.06).abs() < 1e-9, "got {fast_usd}");

        let summary2 = supervisor.stats_summary("all", "UTC").unwrap();
        let unk_row = summary2["byModel"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["model"] == "unknown-future-model-99")
            .unwrap();
        assert!(unk_row["costUsd"].is_null());
        assert_eq!(unk_row["unpricedTokens"], 1200);
    }
}
