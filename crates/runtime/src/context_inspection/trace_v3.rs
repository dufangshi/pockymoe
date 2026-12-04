//! Codex rollout traces of schema 3 (codex-cli 0.172 and later).
//!
//! A bundle holds `trace.jsonl`, whose events name payload records by
//! `raw_payload:N` and shard, and `payloads/NNNNNN.zst`. Each shard is one
//! Zstandard frame of records, `u16` id length, `u64` body length (both little
//! endian), the id, then the body. Codex flushes after every record and writes
//! a record before the event that names it; ids grow across shards. It keeps
//! one shard open for large shared strings and one for everything else, each
//! closed (its frame sealed) before the next shard of its kind starts.
//!
//! A request is its prepared prompt: JSON fragments with the request's input
//! items (`model_item` records) between them. Items are written once and named
//! again by every later request, so each is summarized when it is decoded and
//! only the summary is kept. Nothing else is stored: a shard is decoded as it
//! grows, records no request needs are skipped as they stream past, and a
//! shard read to its sealed end is deleted.
use super::{CodexAnalyzer, ItemSummary, ResponseSummary, ToolPart};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use zstd::stream::raw::{Decoder, InBuffer, Operation, OutBuffer};

/// A record larger than this is skipped, not read into memory.
const MAX_RECORD: u64 = 16 * 1024 * 1024;
/// Compressed bytes read from a shard file at a time.
const READ_CHUNK: usize = 256 * 1024;
/// Decoded bytes produced at a time.
const DECODE_CHUNK: usize = 128 * 1024;
const RECORD_HEADER: usize = 10;
/// Item summaries kept beyond those the newest request uses, before older
/// ones are dropped.
const SPARE_ITEMS: usize = 4096;

/// What a record is needed as.
#[derive(Clone, Copy, Debug)]
enum Want {
    Item,
    Prompt,
    Response,
}

/// An event of this session's thread, applied once its records are decoded.
pub(super) enum Action {
    Started {
        call: Value,
        turn: Value,
        model: String,
        prompt: Option<u64>,
        parts: Vec<Option<u64>>,
    },
    Completed {
        call: String,
        response: Option<u64>,
    },
    /// A compaction replaced the history: no earlier reading is current.
    Reset,
}

fn payload_id(value: &Value) -> Option<u64> {
    value["raw_payload_id"]
        .as_str()?
        .strip_prefix("raw_payload:")?
        .parse()
        .ok()
}

/// Every payload reference in an event, parts included.
fn references<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            if map.get("raw_payload_id").is_some_and(Value::is_string) {
                out.push(value);
            }
            for child in map.values() {
                references(child, out);
            }
        }
        Value::Array(values) => {
            for child in values {
                references(child, out);
            }
        }
        _ => {}
    }
}

/// A record's JSON. A record with parts holds the JSON text around them as
/// an array of fragments; the parts (input items, media) read as `null`.
fn record_json(body: &[u8]) -> Option<Value> {
    let first = body.iter().find(|b| !b.is_ascii_whitespace())?;
    if *first != b'[' {
        return serde_json::from_slice(body).ok();
    }
    let fragments: Vec<String> = serde_json::from_slice(body).ok()?;
    serde_json::from_str(&fragments.join("null")).ok()
}

/// A prepared prompt keeps reasoning `content` that the request leaves out
/// unless it holds reasoning text (Codex `should_serialize_reasoning_content`).
fn as_sent(mut item: Value) -> Value {
    if item["type"] == "reasoning"
        && !item["content"].as_array().is_some_and(|content| {
            content
                .iter()
                .any(|block| block["type"] == "reasoning_text")
        })
    {
        if let Some(object) = item.as_object_mut() {
            object.remove("content");
        }
    }
    item
}

pub(super) struct Bundle {
    payloads: PathBuf,
    /// The highest record id an event read so far names. Records after it
    /// wait in their shard until an event says what they are.
    referenced: u64,
    wanted: HashMap<u64, Want>,
    shards: BTreeMap<u64, Shard>,
    items: HashMap<u64, ItemSummary>,
    prompts: HashMap<u64, Vec<ToolPart>>,
    responses: HashMap<u64, ResponseSummary>,
    /// The items of this session's newest request, which later ones repeat.
    live: HashSet<u64>,
    newest: u64,
    /// Shards read to their sealed end that another reader of this trace
    /// root may still be reading.
    finished: Vec<PathBuf>,
    #[cfg(test)]
    pub(super) kept_bytes: usize,
}

impl Bundle {
    pub(super) fn new(dir: &Path) -> Self {
        Self {
            payloads: dir.join("payloads"),
            referenced: 0,
            wanted: HashMap::new(),
            shards: BTreeMap::new(),
            items: HashMap::new(),
            prompts: HashMap::new(),
            responses: HashMap::new(),
            live: HashSet::new(),
            newest: 0,
            finished: Vec::new(),
            #[cfg(test)]
            kept_bytes: 0,
        }
    }

    /// Notes what an event names, and queues what this session must do with it.
    pub(super) fn note(&mut self, event: &Value, session: &str, actions: &mut Vec<Action>) {
        let payload = &event["payload"];
        let kind = payload["type"].as_str().unwrap_or("");
        let thread = event["thread_id"].as_str() == Some(session);
        let started = kind == "inference_started" && payload["thread_id"].as_str() == Some(session);
        let completed = kind == "inference_completed" && thread;
        let mut refs = Vec::new();
        references(payload, &mut refs);
        // Records up to here were read before this event: what they were
        // needed as is already summarized or was never needed.
        let read = self.referenced;
        for reference in refs {
            let Some(id) = payload_id(reference) else {
                continue;
            };
            self.referenced = self.referenced.max(id);
            if let Some(shard) = reference["shard"].as_u64() {
                self.shards
                    .entry(shard)
                    .or_insert_with(|| Shard::new(&self.payloads, shard));
            }
            let want = match reference.pointer("/kind/type").and_then(Value::as_str) {
                // Items are shared between requests, so every one is kept.
                Some("model_item") => Want::Item,
                Some("prepared_prompt") if started => Want::Prompt,
                Some("inference_response") if completed => Want::Response,
                _ => continue,
            };
            if id > read {
                self.wanted.insert(id, want);
            }
        }
        if started {
            let prompt = &payload["prepared_prompt_payload"];
            actions.push(Action::Started {
                call: payload["inference_call_id"].clone(),
                turn: payload["codex_turn_id"].clone(),
                model: payload["model"].as_str().unwrap_or("").to_string(),
                prompt: payload_id(prompt),
                parts: prompt["parts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(payload_id)
                    .collect(),
            });
        } else if completed {
            if let Some(call) = payload["inference_call_id"].as_str() {
                actions.push(Action::Completed {
                    call: call.to_string(),
                    response: payload_id(&payload["response_payload"]),
                });
            }
        } else if kind == "compaction_installed" && thread {
            actions.push(Action::Reset);
        }
    }

    /// Decodes every shard up to the newest named record and summarizes what
    /// requests need. `sole` says no other reader shares this trace root, so
    /// a finished shard can be deleted.
    pub(super) fn advance(&mut self, analyzer: &mut CodexAnalyzer, sole: bool) {
        let Self {
            referenced,
            wanted,
            shards,
            items,
            prompts,
            responses,
            finished,
            ..
        } = self;
        #[cfg(test)]
        let kept = &mut self.kept_bytes;
        for (number, shard) in shards.iter_mut() {
            let result = shard.advance(*referenced, wanted, |id, want, body| {
                #[cfg(test)]
                {
                    *kept += body.len();
                }
                let Some(value) = record_json(&body) else {
                    return;
                };
                match want {
                    Want::Item => {
                        items.insert(id, analyzer.summarize(&as_sent(value)));
                    }
                    Want::Prompt => {
                        prompts.insert(id, analyzer.request_tools(&value));
                    }
                    Want::Response => {
                        responses.insert(id, analyzer.summarize_response(&value));
                    }
                }
            });
            match result {
                Ok(true) => {
                    tracing::debug!(shard = number, "Context trace shard consumed");
                    finished.push(shard.path.clone());
                }
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%error, path = %shard.path.display(), "Context trace shard is unreadable; requests that need it are not inspected");
                }
            }
        }
        // Whatever is still wanted is in no shard that can be read.
        wanted.clear();
        self.remove_finished(sole);
    }

    pub(super) fn remove_finished(&mut self, sole: bool) {
        if sole {
            for path in self.finished.drain(..) {
                if let Err(error) = std::fs::remove_file(&path) {
                    if error.kind() != std::io::ErrorKind::NotFound {
                        tracing::debug!(%error, path = %path.display(), "Context trace shard not removed");
                    }
                }
            }
        }
    }

    pub(super) fn has_finished(&self) -> bool {
        !self.finished.is_empty()
    }

    /// The tool definitions and item summaries of a request, when all of them
    /// were read.
    pub(super) fn request(
        &mut self,
        prompt: Option<u64>,
        parts: &[Option<u64>],
    ) -> Option<(Vec<ToolPart>, Vec<&ItemSummary>)> {
        let prompt = prompt?;
        self.newest = self.newest.max(prompt);
        self.live = parts.iter().flatten().copied().collect();
        let tools = self.prompts.remove(&prompt)?;
        let items = parts
            .iter()
            .map(|id| id.and_then(|id| self.items.get(&id)))
            .collect::<Option<Vec<_>>>()?;
        Some((tools, items))
    }

    pub(super) fn response(&mut self, id: Option<u64>) -> Option<ResponseSummary> {
        self.responses.remove(&id?)
    }

    /// Drops what this poll's events did not use, and item summaries no
    /// request is likely to name again: those older than the newest request
    /// and not in it.
    pub(super) fn settle(&mut self) {
        self.prompts.clear();
        self.responses.clear();
        if self.items.len() > self.live.len() + SPARE_ITEMS {
            let (live, newest) = (&self.live, self.newest);
            self.items.retain(|id, _| *id > newest || live.contains(id));
        }
    }

    #[cfg(test)]
    pub(super) fn item_count(&self) -> usize {
        self.items.len()
    }
}

struct Shard {
    path: PathBuf,
    /// `None` once the shard was read to its sealed end, or cannot be read.
    reading: Option<Box<Decoding>>,
}

struct Decoding {
    decoder: Decoder<'static>,
    /// Compressed bytes read from the file.
    read: u64,
    input: Vec<u8>,
    input_at: usize,
    /// Decoded bytes not yet taken as records.
    output: Vec<u8>,
    record: Option<Record>,
    /// The decoder ended a frame and nothing followed it.
    frame_done: bool,
    /// Stopped before a record no event names yet.
    held: bool,
}

/// The record being read: its id, the body bytes still to come and, when it
/// is needed, what for and the body so far.
struct Record {
    id: Option<u64>,
    left: u64,
    keep: Option<(Want, Vec<u8>)>,
}

impl Shard {
    fn new(payloads: &Path, number: u64) -> Self {
        let path = payloads.join(format!("{number:06}.zst"));
        let reading = match Decoder::new() {
            Ok(decoder) => Some(Box::new(Decoding {
                decoder,
                read: 0,
                input: Vec::new(),
                input_at: 0,
                output: Vec::new(),
                record: None,
                frame_done: false,
                held: false,
            })),
            Err(error) => {
                tracing::warn!(%error, "Zstandard decoder unavailable");
                None
            }
        };
        Self { path, reading }
    }

    /// Reads what the shard gained. Returns whether it is now read to its
    /// sealed end, every record taken: then it is never read again.
    fn advance(
        &mut self,
        referenced: u64,
        wanted: &mut HashMap<u64, Want>,
        mut take: impl FnMut(u64, Want, Vec<u8>),
    ) -> std::io::Result<bool> {
        let Some(state) = self.reading.as_mut() else {
            return Ok(false);
        };
        let result = state.advance(&self.path, referenced, wanted, &mut take);
        match result {
            Ok(done) => {
                if done {
                    self.reading = None;
                }
                Ok(done)
            }
            Err(error) => {
                self.reading = None;
                // A shard deleted earlier (by a previous reader of this trace)
                // holds nothing this reader can still get.
                if error.kind() == std::io::ErrorKind::NotFound {
                    Ok(false)
                } else {
                    Err(error)
                }
            }
        }
    }
}

impl Decoding {
    fn advance(
        &mut self,
        path: &Path,
        referenced: u64,
        wanted: &mut HashMap<u64, Want>,
        take: &mut impl FnMut(u64, Want, Vec<u8>),
    ) -> std::io::Result<bool> {
        self.held = false;
        let mut file: Option<std::fs::File> = None;
        let mut at_end = false;
        loop {
            self.take_records(referenced, wanted, take);
            if self.held {
                return Ok(false);
            }
            if self.input_at == self.input.len() && !at_end {
                self.input.clear();
                self.input_at = 0;
                let file = match file.as_mut() {
                    Some(file) => file,
                    None => {
                        let mut opened = std::fs::File::open(path)?;
                        opened.seek(SeekFrom::Start(self.read))?;
                        file.insert(opened)
                    }
                };
                self.input.resize(READ_CHUNK, 0);
                let n = file.read(&mut self.input)?;
                self.input.truncate(n);
                self.read += n as u64;
                at_end = n == 0;
            }
            let start = self.output.len();
            self.output.resize(start + DECODE_CHUNK, 0);
            let mut input = InBuffer::around(&self.input[self.input_at..]);
            let mut output = OutBuffer::around(&mut self.output[start..]);
            let hint = self.decoder.run(&mut input, &mut output)?;
            let (consumed, written) = (input.pos(), output.pos());
            self.output.truncate(start + written);
            self.input_at += consumed;
            if consumed > 0 || written > 0 {
                self.frame_done = hint == 0;
            } else if at_end || self.input_at < self.input.len() {
                // Nothing more for now; never spin on input it will not take.
                break;
            }
        }
        // Sealed: the frame ended with nothing after it, and every record in
        // it was taken.
        Ok(self.frame_done
            && self.input_at == self.input.len()
            && self.record.is_none()
            && self.output.is_empty())
    }

    /// Takes the complete records decoded so far, up to the first one no
    /// event names yet.
    fn take_records(
        &mut self,
        referenced: u64,
        wanted: &mut HashMap<u64, Want>,
        take: &mut impl FnMut(u64, Want, Vec<u8>),
    ) {
        let mut at = 0;
        loop {
            if let Some(record) = self.record.as_mut() {
                let n = (self.output.len() - at).min(record.left.min(usize::MAX as u64) as usize);
                if let Some((_, body)) = record.keep.as_mut() {
                    body.extend_from_slice(&self.output[at..at + n]);
                }
                at += n;
                record.left -= n as u64;
                if record.left > 0 {
                    break;
                }
                if let Some(Record {
                    id: Some(id),
                    keep: Some((want, body)),
                    ..
                }) = self.record.take()
                {
                    take(id, want, body);
                }
                continue;
            }
            let rest = &self.output[at..];
            if rest.len() < RECORD_HEADER {
                break;
            }
            let id_len = u16::from_le_bytes([rest[0], rest[1]]) as usize;
            let body_len = u64::from_le_bytes(rest[2..RECORD_HEADER].try_into().unwrap());
            let Some(id) = rest.get(RECORD_HEADER..RECORD_HEADER + id_len) else {
                break;
            };
            let id = std::str::from_utf8(id)
                .ok()
                .and_then(|id| id.strip_prefix("raw_payload:"))
                .and_then(|n| n.parse::<u64>().ok());
            if id.is_some_and(|id| id > referenced) {
                self.held = true;
                break;
            }
            at += RECORD_HEADER + id_len;
            let keep = id
                .and_then(|id| wanted.remove(&id))
                .filter(|_| body_len <= MAX_RECORD)
                .map(|want| (want, Vec::with_capacity(body_len as usize)));
            self.record = Some(Record {
                id,
                left: body_len,
                keep,
            });
        }
        self.output.drain(..at);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CodexTraceReader, TraceFormat};
    use serde_json::{json, Value};
    use std::{
        io::Write,
        path::{Path, PathBuf},
    };

    type Encoder = zstd::stream::write::Encoder<'static, std::fs::File>;

    /// Writes a bundle the way Codex 0.172 does: records flushed one by one
    /// into a main and a shared-value stream of numbered shards, each record
    /// before the event naming it.
    struct Codex {
        bundle: PathBuf,
        next_id: u64,
        last_shard: u64,
        streams: [Option<(u64, Encoder)>; 2],
        items: std::collections::HashMap<String, Value>,
        seq: u64,
        /// Bytes of records a reader needs: items, prompts and responses.
        needed: usize,
    }

    const MAIN: usize = 0;
    const SHARED: usize = 1;

    impl Codex {
        fn new(bundle: PathBuf, version: u64) -> Self {
            std::fs::create_dir_all(bundle.join("payloads")).unwrap();
            std::fs::write(bundle.join("trace.jsonl"), "").unwrap();
            std::fs::write(
                bundle.join("manifest.json"),
                json!({"schema_version":version,"trace_id":"t","rollout_id":"r","root_thread_id":"session",
                    "raw_event_log":"trace.jsonl","payloads_dir":"payloads"})
                .to_string(),
            )
            .unwrap();
            Self {
                bundle,
                next_id: 1,
                last_shard: 0,
                streams: [None, None],
                items: Default::default(),
                seq: 1,
                needed: 0,
            }
        }
        fn shard_path(&self, number: u64) -> PathBuf {
            self.bundle.join(format!("payloads/{number:06}.zst"))
        }
        /// Appends raw record bytes to a stream's open shard, without flushing.
        fn raw(&mut self, stream: usize, bytes: &[u8]) -> u64 {
            if self.streams[stream].is_none() {
                self.last_shard += 1;
                let file = std::fs::File::create_new(self.shard_path(self.last_shard)).unwrap();
                let mut encoder = Encoder::new(file, 3).unwrap();
                encoder.window_log(23).unwrap();
                encoder.include_checksum(true).unwrap();
                self.streams[stream] = Some((self.last_shard, encoder));
            }
            let (number, encoder) = self.streams[stream].as_mut().unwrap();
            encoder.write_all(bytes).unwrap();
            *number
        }
        fn flush(&mut self, stream: usize) {
            self.streams[stream].as_mut().unwrap().1.flush().unwrap();
        }
        fn framed(id: u64, body: &[u8]) -> Vec<u8> {
            let id = format!("raw_payload:{id}");
            let mut bytes = (id.len() as u16).to_le_bytes().to_vec();
            bytes.extend((body.len() as u64).to_le_bytes());
            bytes.extend(id.as_bytes());
            bytes.extend(body);
            bytes
        }
        fn record(&mut self, stream: usize, kind: &str, body: &[u8]) -> Value {
            let id = self.next_id;
            self.next_id += 1;
            let shard = self.raw(stream, &Self::framed(id, body));
            self.flush(stream);
            if matches!(
                kind,
                "model_item" | "prepared_prompt" | "inference_response"
            ) {
                self.needed += body.len();
            }
            json!({"raw_payload_id":format!("raw_payload:{id}"),"kind":{"type":kind},"shard":shard})
        }
        /// Seals a stream's shard; its next record starts a new one.
        fn rotate(&mut self, stream: usize) {
            if let Some((_, encoder)) = self.streams[stream].take() {
                encoder.finish().unwrap();
            }
        }
        fn event(&mut self, payload: Value) {
            let line = json!({"schema_version":3,"seq":self.seq,"thread_id":"session","codex_turn_id":"turn","payload":payload});
            self.seq += 1;
            std::fs::OpenOptions::new()
                .append(true)
                .open(self.bundle.join("trace.jsonl"))
                .unwrap()
                .write_all(format!("{line}\n").as_bytes())
                .unwrap();
        }
        /// An input item, written once; inline media goes to the shared
        /// stream and the item keeps the JSON around it.
        fn item(&mut self, item: &Value) -> Value {
            let text = item.to_string();
            if let Some(known) = self.items.get(&text) {
                return known.clone();
            }
            let media = item["content"].as_array().and_then(|blocks| {
                blocks.iter().find_map(|b| {
                    b["image_url"]
                        .as_str()
                        .filter(|u| u.starts_with("data:image/"))
                })
            });
            let reference = match media {
                Some(url) => {
                    let encoded = serde_json::to_string(url).unwrap();
                    let (before, after) = text.split_once(&encoded).unwrap();
                    let part = self.record(SHARED, "content_value", encoded.as_bytes());
                    let layout = serde_json::to_vec(&[before, after]).unwrap();
                    let mut reference = self.record(MAIN, "model_item", &layout);
                    reference["parts"] = json!([part]);
                    reference
                }
                None => self.record(MAIN, "model_item", text.as_bytes()),
            };
            self.items.insert(text, reference.clone());
            reference
        }
        fn started(&mut self, call: &str, model: &str, request: &Value) {
            let wire = self.record(MAIN, "inference_request", request.to_string().as_bytes());
            let input = request["input"].as_array().unwrap();
            let parts: Vec<Value> = input.iter().map(|item| self.item(item)).collect();
            let mut fragments = vec![r#"{"input":["#.to_string()];
            fragments.extend((1..input.len()).map(|_| ",".to_string()));
            fragments.push(format!(
                r#"],"tools":{},"parallel_tool_calls":true,"base_instructions":{{"text":""}}}}"#,
                request.get("tools").cloned().unwrap_or(json!([]))
            ));
            let mut prompt = self.record(
                MAIN,
                "prepared_prompt",
                &serde_json::to_vec(&fragments).unwrap(),
            );
            prompt["parts"] = json!(parts);
            self.event(json!({"type":"inference_started","inference_call_id":call,"thread_id":"session",
                "codex_turn_id":"turn","model":model,"provider_name":"p","request_payload":wire,"prepared_prompt_payload":prompt}));
        }
        fn completed(&mut self, call: &str, response: &Value) {
            let reference =
                self.record(MAIN, "inference_response", response.to_string().as_bytes());
            self.event(json!({"type":"inference_completed","inference_call_id":call,"response_payload":reference}));
        }
        /// A tool's own output record: never part of a request breakdown.
        fn tool_output(&mut self, size: usize) {
            let body = json!({"output":"x".repeat(size)}).to_string();
            let reference = self.record(MAIN, "tool_result", body.as_bytes());
            self.event(json!({"type":"tool_call_ended","tool_call_id":"t","status":"completed","result_payload":reference}));
        }
    }

    /// Writes the same request and response as schema-2 payload files.
    struct Files {
        bundle: PathBuf,
        next: u64,
    }

    impl Files {
        fn new(bundle: PathBuf) -> Self {
            std::fs::create_dir_all(bundle.join("payloads")).unwrap();
            std::fs::write(bundle.join("trace.jsonl"), "").unwrap();
            Self { bundle, next: 1 }
        }
        fn payload(&mut self, body: &Value) -> String {
            let path = format!("payloads/{}.json", self.next);
            self.next += 1;
            std::fs::write(self.bundle.join(&path), body.to_string()).unwrap();
            path
        }
        fn event(&self, payload: Value) {
            let line = json!({"thread_id":"session","payload":payload});
            std::fs::OpenOptions::new()
                .append(true)
                .open(self.bundle.join("trace.jsonl"))
                .unwrap()
                .write_all(format!("{line}\n").as_bytes())
                .unwrap();
        }
        fn started(&mut self, call: &str, model: &str, request: &Value) {
            let path = self.payload(request);
            self.event(json!({"type":"inference_started","thread_id":"session","inference_call_id":call,
                "codex_turn_id":"turn","model":model,"request_payload":{"raw_payload_id":"r","path":path}}));
        }
        fn completed(&mut self, call: &str, response: &Value) {
            let path = self.payload(response);
            self.event(
                json!({"type":"inference_completed","inference_call_id":call,
                "response_payload":{"raw_payload_id":"r","path":path}}),
            );
        }
    }

    fn reader(root: &Path) -> CodexTraceReader {
        let mut reader = CodexTraceReader::new(root.into(), "session".into());
        reader.native_usage(&json!({"modelContextWindow":200_000}));
        reader
    }

    fn without_time(mut snapshots: Vec<Value>) -> Vec<Value> {
        for snapshot in &mut snapshots {
            snapshot.as_object_mut().unwrap().remove("updatedAt");
        }
        snapshots
    }

    fn shards(bundle: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(bundle.join("payloads"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn user(text: &str) -> Value {
        json!({"type":"message","role":"user","id":format!("msg_{text}"),"content":[{"type":"input_text","text":text}]})
    }

    /// Three requests of one conversation, each with what the model wrote
    /// before it; the third carries an image.
    fn conversation() -> Vec<(Value, Value)> {
        let developer = json!({"type":"message","role":"developer","id":"msg_dev","content":[{"type":"input_text","text":"Work carefully in this repository."}]});
        let tools = json!({"type":"additional_tools","role":"developer","id":"at_1","tools":[
            {"type":"function","name":"exec","description":"Run a command","parameters":{"type":"object"}},
            {"type":"function","name":"mcp__docs__read","description":"Read docs","defer_loading":true}]});
        let environment = json!({"type":"message","role":"user","id":"msg_env","content":[{"type":"input_text","text":"<environment_context>\ncwd: /repo\n</environment_context>"}]});
        let first = vec![
            developer,
            tools,
            environment,
            user("count the lines in notes.txt"),
        ];
        let reasoning = json!({"type":"reasoning","id":"rs_1","summary":[],"content":[],"encrypted_content":"e".repeat(5000)});
        let call = json!({"type":"custom_tool_call","id":"ctc_1","status":"completed","call_id":"c1","name":"exec","input":"wc -l notes.txt"});
        let said = json!({"type":"message","id":"msg_a1","role":"assistant","content":[{"type":"output_text","text":"Counting now."}]});
        let output = json!({"type":"custom_tool_call_output","id":"out_1","call_id":"c1","output":"7 notes.txt"});
        let mut second = first.clone();
        second.extend([reasoning.clone(), said.clone(), call.clone(), output]);
        let answer = json!({"type":"message","id":"msg_a2","role":"assistant","content":[{"type":"output_text","text":"Seven lines."}]});
        let mut third = second.clone();
        third.extend([
            answer.clone(),
            json!({"type":"message","role":"user","id":"msg_img","content":[{"type":"input_text","text":"and this?"},
                {"type":"input_image","image_url":format!("data:image/png;base64,{}","A".repeat(3000))}]}),
        ]);
        let usage = |input: u64, output: u64, reasoning: u64| json!({"input_tokens":input,"cached_input_tokens":0,"output_tokens":output,"reasoning_output_tokens":reasoning,"total_tokens":input + output});
        vec![
            (
                json!({"tools":[{"type":"function","name":"apply_patch","parameters":{"type":"object"}}],"input":first}),
                json!({"response_id":"r1","token_usage":usage(4000, 240, 200),"output_items":[reasoning, said, call]}),
            ),
            (
                json!({"input":second}),
                json!({"response_id":"r2","token_usage":usage(4300, 5, 0),"output_items":[answer]}),
            ),
            (
                json!({"input":third}),
                json!({"response_id":"r3","token_usage":usage(5600, 3, 0),"output_items":[]}),
            ),
        ]
    }

    #[test]
    fn shards_give_the_same_breakdowns_as_payload_files_and_are_deleted_once_read() {
        let model = "v3-equivalence-model";
        let files_dir = tempfile::tempdir().unwrap();
        let shards_dir = tempfile::tempdir().unwrap();
        let mut files = Files::new(files_dir.path().join("bundle"));
        let mut codex = Codex::new(shards_dir.path().join("bundle"), 3);
        let mut old = reader(files_dir.path());
        let mut new = reader(shards_dir.path());
        for (step, (request, response)) in conversation().into_iter().enumerate() {
            let call = format!("call-{step}");
            files.started(&call, model, &request);
            codex.started(&call, model, &request);
            assert!(old.poll().is_empty() && new.poll().is_empty());
            files.completed(&call, &response);
            codex.completed(&call, &response);
            codex.tool_output(50_000);
            let expected = without_time(old.poll());
            assert_eq!(expected.len(), 1, "step {step}");
            assert_eq!(without_time(new.poll()), expected, "step {step}");
            // Every request's items are in an earlier shard from here on.
            codex.rotate(MAIN);
        }
        codex.tool_output(10);
        new.poll();
        // Sealed shards were read and deleted. The shared-value shard the
        // image went to (4) is still open, though newer main shards followed
        // it, and so is the newest main shard.
        assert_eq!(shards(&codex.bundle), ["000004.zst", "000005.zst"]);
        let TraceFormat::Shards(bundle) = &new.traces[0].format else {
            panic!("not read as shards");
        };
        // Only what requests need was ever held, never tool output or the
        // transport copy of each request.
        assert_eq!(bundle.kept_bytes, codex.needed);
        assert!(bundle.item_count() <= 16);
    }

    #[test]
    fn records_are_held_until_named_and_read_across_decoder_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let mut codex = Codex::new(dir.path().join("bundle"), 3);
        let mut reader = reader(dir.path());
        // A long tool result spans several decoded chunks.
        let request = json!({"input":[user("read the log"),
            {"type":"function_call_output","id":"out_long","call_id":"c","output":"line\n".repeat(80_000)}]});
        codex.started("call", "m", &request);
        // A record no event names yet, half written: it waits, whole or not.
        let response = json!({"token_usage":{"input_tokens":90_000,"output_tokens":1,"total_tokens":90_001},"output_items":[]}).to_string();
        let framed = Codex::framed(codex.next_id, response.as_bytes());
        let (head, tail) = framed.split_at(framed.len() / 2);
        codex.raw(MAIN, head);
        codex.flush(MAIN);
        assert!(reader.poll().is_empty());
        assert!(reader.latest.is_some(), "the named request was read");
        codex.raw(MAIN, tail);
        codex.flush(MAIN);
        let reference = json!({"raw_payload_id":format!("raw_payload:{}",codex.next_id),"kind":{"type":"inference_response"},"shard":1});
        codex.next_id += 1;
        assert!(reader.poll().is_empty(), "complete but still unnamed");
        codex.event(json!({"type":"inference_completed","inference_call_id":"call","response_payload":reference}));
        let snapshots = reader.poll();
        assert_eq!(snapshots.len(), 1);
        assert_eq!(snapshots[0]["usedTokens"], 90_001);
        let results = snapshots[0]["categories"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "tool_results")
            .unwrap()["tokens"]
            .as_u64()
            .unwrap();
        assert!(results > 50_000, "{results}");
        assert!(!snapshots[0].to_string().contains("read the log"));
        // The open shard is kept until Codex seals it.
        assert_eq!(shards(&codex.bundle), ["000001.zst"]);
        codex.rotate(MAIN);
        codex.tool_output(10);
        reader.poll();
        assert_eq!(shards(&codex.bundle), ["000002.zst"]);
    }

    #[test]
    fn a_shard_is_kept_while_another_reader_shares_the_trace() {
        let dir = tempfile::tempdir().unwrap();
        let mut codex = Codex::new(dir.path().join("bundle"), 3);
        let mut first = reader(dir.path());
        let second = reader(dir.path());
        codex.tool_output(10);
        codex.rotate(MAIN);
        codex.tool_output(10);
        first.poll();
        assert_eq!(shards(&codex.bundle).len(), 2);
        drop(second);
        first.poll();
        assert_eq!(shards(&codex.bundle), ["000002.zst"]);
    }

    #[test]
    fn an_unknown_trace_schema_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut codex = Codex::new(dir.path().join("bundle"), 4);
        let (request, response) = conversation().remove(0);
        codex.started("call", "m", &request);
        codex.completed("call", &response);
        codex.rotate(MAIN);
        let mut reader = reader(dir.path());
        assert!(reader.poll().is_empty());
        assert!(matches!(reader.traces[0].format, TraceFormat::Unsupported));
        assert_eq!(reader.progress(), 0);
        assert_eq!(shards(&codex.bundle), ["000001.zst"]);
        // Without a manifest, the events' own version decides.
        std::fs::remove_file(codex.bundle.join("manifest.json")).unwrap();
        let mut fresh = super::super::CodexTraceReader::new(dir.path().into(), "session".into());
        fresh.poll();
        assert!(matches!(fresh.traces[0].format, TraceFormat::Shards(_)));
    }
}
