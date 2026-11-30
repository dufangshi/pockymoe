//! Output throughput from actual usage counters, not text length. Tool and user
//! waits are excluded. Live speed uses the latest confirmed response interval;
//! the legacy rolling minute is retained. Old turns without timing stay unavailable.
//!
//! Each model request is also split the way benchmarks do: the time to its first
//! output (queueing, prefill and any thinking that does not stream), the uncached
//! input it had to prefill in that time, and how fast its answer streamed after
//! that. A request is sent when the turn starts and whenever the last running tool
//! returns; its first output is its first streamed text, thought or tool call.
//!
//! Only requests that visibly streamed are split. Many replies arrive in one burst
//! (thinking that is not shown, then the tool call): their wait is the whole
//! reply, not a first token, and their output has no stream to time. The decode
//! counts the request's own answer tokens (its usage report, reasoning left out)
//! over the time its answer streamed, never the turn's total, which may carry
//! tokens of earlier requests reported late.
use super::*;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::OnceLock;

#[derive(Default)]
pub(super) struct GenerationCache(
    std::sync::Mutex<HashMap<(String, String), Tracker>>,
    std::sync::Mutex<HashMap<(String, String), SavedUsage>>,
);

/// A running turn's usage as last written, so the timing shown while it runs
/// can follow the clock without reading and rewriting the whole record.
pub(super) struct SavedUsage {
    usage: Value,
    model: Option<String>,
    effort: Option<String>,
    /// `None`: the next timing goes to the record (a usage report just
    /// rewrote it, and its timing belongs with it).
    written: Option<std::time::Instant>,
}

/// How often a running turn's timing is written. The record holds every model
/// request of the turn and reaches hundreds of kilobytes; writing it on every
/// tool event and every two seconds was most of what a long turn wrote to disk.
/// The final timing is always written when the turn's tracking ends.
const SPEED_WRITE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(20);

impl GenerationCache {
    /// The usage record of a turn was just written with this content.
    pub(super) fn remember(
        &self,
        key: (String, String),
        usage: &Value,
        model: Option<String>,
        effort: Option<String>,
    ) {
        // Only for turns being timed; nothing else reads it back.
        if !self.0.lock().unwrap().contains_key(&key) {
            return;
        }
        self.1.lock().unwrap().insert(
            key,
            SavedUsage {
                usage: usage.clone(),
                model,
                effort,
                written: None,
            },
        );
    }
}

#[derive(Clone)]
struct Span {
    start: i64,
    end: i64,
    tokens: f64,
}

#[derive(Clone, Copy)]
struct ToolEntry {
    /// Timestamp when this tool started blocking the model, so a delayed
    /// coalesced stream delta from earlier cannot evict a tool that started later.
    started_at: i64,
    /// Highest `usage_epoch` still attributable to the request that launched
    /// this tool (plus any earlier unreported request). A parent usage report
    /// advancing `usage_epoch` past this proves a later model request ran
    /// without blocking on this tool.
    expected_epoch: u64,
}

struct Tracker {
    started_at: i64,
    at: i64,
    llm_ms: i64,
    /// Parent session's confirmed output tokens (sub-agents excluded).
    output: u64,
    /// Sub-agents' output tokens billed to this turn, shown separately.
    subagent_output: u64,
    /// Parent session's uncached input tokens so far (invariant bound for prefill).
    parent_uncached_input: u64,
    /// Exact count of parent API requests when the usage source supplies per-request records.
    reported_parent_requests: Option<u32>,
    /// Last seen UTF-8 byte length per streaming text/reasoning item (for incremental deltas).
    item_bytes: HashMap<String, usize>,
    /// Active parent tool calls blocking the model.
    tools: HashMap<String, ToolEntry>,
    /// Active non-model waits blocking the model (permissions, sleep, background waits),
    /// mapped to the timestamp each wait started.
    waits: HashMap<String, i64>,
    /// Tool IDs already observed in a terminal state (ignores end-of-turn replays).
    seen_completed_tools: HashSet<String>,
    /// Tool IDs evicted because the model resumed without waiting for them
    /// (backgrounded or abandoned streaming tools); late output deltas must not re-pause.
    evicted_tools: HashSet<String>,
    /// Monotonic counter incremented on each new parent request usage report.
    usage_epoch: u64,
    pending: Vec<Span>,
    samples: VecDeque<Span>,
    output_ms: i64,
    latest_rate: Option<f64>,
    latest_ms: i64,
    latest_at: Option<i64>,
    request: Request,
    /// The request before, until this one has output: a report arriving in
    /// between is still its response's.
    previous: Option<Request>,
    /// Earlier requests' share of the split.
    split: Split,
    /// The latest per-request usage report, to tell a new one from a repeat.
    report: Option<Report>,
    /// The latest parent request ID when the harness supplies one.
    last_report_id: Option<String>,
    /// Whether usage reports cover one request or a whole turn/prompt.
    usage_scope: Option<ReportScope>,
    /// When the step before was recorded (the turn's start for the first), and
    /// the model time accumulated by then.
    step_at: i64,
    step_llm_ms: i64,
}

/// A request's output must stream at least this long to be timed: chunks of a
/// reply delivered at once land tens of milliseconds apart, while a fast local
/// model's short answer still streams for a few hundred.
const MIN_STREAM_MS: i64 = 300;
/// Window from the first visible chunk of a stream used to detect server-side
/// buffered bursts (where hundreds of tokens flush immediately and only a short
/// tail streams at real speed).
const INITIAL_BURST_MS: i64 = 300;

/// Whether a usage report's `last` field describes a single parent request or
/// a whole turn/prompt aggregate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ReportScope {
    Request,
    Turn,
}

/// One response's own usage: what the model read and wrote for this request.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Report {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
}

#[derive(Default)]
struct UsageUpdate {
    parent_output: u64,
    subagent_output: u64,
    parent_uncached_input: Option<u64>,
    parent_requests: Option<u32>,
    report: Option<Report>,
    scope: Option<ReportScope>,
    request_id: Option<String>,
}

/// The time a model request took since the step before it: the model's own,
/// and the tools and waits that came first.
pub(super) struct StepTiming {
    pub model_ms: i64,
    pub tool_ms: i64,
}

#[derive(Default, Clone, Copy)]
struct Split {
    /// Model requests that produced output, streamed or not.
    requests: u32,
    first_token_ms: i64,
    first_token_requests: u32,
    prefill_ms: i64,
    prefill_tokens: u64,
    prefill_cached_tokens: u64,
    decode_tokens: u64,
    decode_ms: i64,
    /// Requests whose reply arrived in one burst, left out of the split.
    burst_requests: u32,
}

impl Split {
    fn add(mut self, other: Split) -> Split {
        self.requests += other.requests;
        self.first_token_ms += other.first_token_ms;
        self.first_token_requests += other.first_token_requests;
        self.prefill_ms += other.prefill_ms;
        self.prefill_tokens += other.prefill_tokens;
        self.prefill_cached_tokens += other.prefill_cached_tokens;
        self.decode_tokens += other.decode_tokens;
        self.decode_ms += other.decode_ms;
        self.burst_requests += other.burst_requests;
        self
    }
}

/// The model request in flight.
#[derive(Default)]
struct Request {
    sent: Option<i64>,
    /// False when the request began via stale-tool eviction so we did not
    /// observe when prefill started (avoid emitting a bogus 0ms TTFT).
    sent_known: bool,
    /// Its first and latest output of any kind, thoughts included.
    first: Option<i64>,
    last: Option<i64>,
    /// When its answer (text or a tool call) started, and its latest chunk.
    answer: Option<(i64, i64)>,
    /// When its streamed thinking started, and its latest chunk.
    thought: Option<(i64, i64)>,
    /// Visibly streamed UTF-8 bytes of answer (text + tool input_json_delta).
    answer_bytes: u64,
    /// Answer bytes arriving within `INITIAL_BURST_MS` of `answer.start`.
    answer_initial_bytes: u64,
    /// Visibly streamed UTF-8 bytes of reasoning/thought blocks.
    thought_bytes: u64,
    /// Any output bytes arriving within `INITIAL_BURST_MS` of `first`.
    stream_initial_bytes: u64,
    /// Its own usage report, when one arrived while it ran.
    report: Option<Report>,
    /// Native ID of the attached report, so an updated snapshot updates in place.
    report_id: Option<String>,
    /// True when `report` came from a turn-scope total on a so-far single-request turn.
    report_is_turn_total: bool,
}

impl Request {
    /// The request's share of the split; nothing until it has output. A burst is
    /// only known once the request is over. First-token, prefill and decode come
    /// only from requests that have their own report and visibly streamed.
    fn split(&self, done: bool) -> Split {
        let (Some(sent), Some(first), Some(last)) = (self.sent, self.first, self.last) else {
            return Split::default();
        };
        if last - first < MIN_STREAM_MS {
            return Split {
                requests: 1,
                burst_requests: done.into(),
                ..Split::default()
            };
        }
        let mut split = Split {
            requests: 1,
            ..Split::default()
        };
        if let Some(report) = self.report {
            let wait = (first - sent).max(0);
            let has_bytes = self.answer_bytes > 0 || self.thought_bytes > 0;
            // Thinking that streams raw (as local models' does) is decoded in view:
            // it is timed and counted with the answer. Summarized thinking (a short
            // synopsis of hidden reasoning) has far fewer bytes than reasoning tokens
            // and must not pull hidden reasoning tokens into decode.
            let thought = self.thought.is_some_and(|(start, end)| {
                end - start >= MIN_STREAM_MS
                    && if !has_bytes {
                        true
                    } else if report.reasoning > 0 {
                        self.thought_bytes >= report.reasoning
                    } else {
                        self.thought_bytes >= 256
                            && self.thought_bytes.saturating_add(self.answer_bytes) >= report.output
                    }
            });
            let (window, decode_tokens, streamed_bytes, initial_bytes) = if thought {
                (
                    Some((first, last)),
                    report.output,
                    self.thought_bytes.saturating_add(self.answer_bytes),
                    self.stream_initial_bytes,
                )
            } else {
                (
                    self.answer,
                    report.output.saturating_sub(report.reasoning),
                    self.answer_bytes,
                    self.answer_initial_bytes,
                )
            };
            // Detect server-buffered replies where an upstream gateway holds back
            // hundreds of tokens during `first_token_ms`, then flushes them in an
            // initial burst. Neither first-token/prefill nor decode is valid there.
            if has_bytes {
                if let Some((start, end)) =
                    window.filter(|(start, end)| end - start >= MIN_STREAM_MS)
                {
                    let duration = (end - start) as u64;
                    let tail_bytes = streamed_bytes.saturating_sub(initial_bytes);
                    let tail_ms = (end - start - INITIAL_BURST_MS).max(0) as u64;
                    let front_loaded_tail = initial_bytes >= 600
                        && tail_ms >= 100
                        && initial_bytes.saturating_mul(tail_ms)
                            > tail_bytes
                                .saturating_mul(INITIAL_BURST_MS as u64)
                                .saturating_mul(4);
                    let whole_burst_dump = initial_bytes >= 600
                        && tail_ms < 250
                        && streamed_bytes >= 1200
                        && wait >= 2000
                        && streamed_bytes.saturating_mul(1000) >= duration.saturating_mul(2500);
                    if front_loaded_tail || whole_burst_dump {
                        return Split {
                            requests: 1,
                            burst_requests: done.into(),
                            ..Split::default()
                        };
                    }
                }
            }
            if self.sent_known {
                split.first_token_ms = wait;
                split.first_token_requests = 1;
                split.prefill_ms = wait;
                split.prefill_tokens = report.input.saturating_sub(report.cached);
                split.prefill_cached_tokens = report.cached.min(report.input);
            }
            if let Some((start, end)) = window.filter(|(start, end)| end - start >= MIN_STREAM_MS) {
                // Only count decode when visibly streamed bytes plausibly cover the
                // claimed decode tokens (>= 1 UTF-8 byte/token); otherwise hidden
                // reasoning or unstreamed tool JSON dominates the token count.
                if decode_tokens > 0 && (!has_bytes || streamed_bytes >= decode_tokens) {
                    split.decode_tokens = decode_tokens;
                    split.decode_ms = end - start;
                }
            }
        }
        split
    }
}

impl Tracker {
    fn new(at: i64) -> Self {
        Self {
            started_at: at,
            at,
            llm_ms: 0,
            output: 0,
            subagent_output: 0,
            parent_uncached_input: 0,
            reported_parent_requests: None,
            item_bytes: HashMap::new(),
            tools: HashMap::new(),
            waits: HashMap::new(),
            seen_completed_tools: HashSet::new(),
            evicted_tools: HashSet::new(),
            usage_epoch: 0,
            pending: vec![],
            samples: VecDeque::new(),
            output_ms: 0,
            latest_rate: None,
            latest_ms: 0,
            latest_at: None,
            request: Request {
                sent: Some(at),
                sent_known: true,
                ..Request::default()
            },
            previous: None,
            split: Split::default(),
            report: None,
            last_report_id: None,
            usage_scope: None,
            step_at: at,
            step_llm_ms: 0,
        }
    }

    fn paused(&self) -> bool {
        !self.tools.is_empty() || !self.waits.is_empty()
    }

    /// The model streamed output (text, thought, or streaming tool input).
    /// Any parent tool or background wait still marked active from before `at`
    /// is evicted so a backgrounded or abandoned tool never freezes the clock,
    /// while a delayed coalesced delta from before a tool started cannot evict it.
    fn output(&mut self, at: i64, answer: bool) {
        self.output_bytes(at, answer, 0);
    }

    fn output_bytes(&mut self, at: i64, answer: bool, bytes: u64) {
        self.advance(at);
        let was_paused = self.paused();
        self.waits
            .retain(|w, started_at| !(w.starts_with("native-wait:") && *started_at < at));
        if !self.tools.is_empty() && self.waits.is_empty() {
            let stale: Vec<String> = self
                .tools
                .iter()
                .filter(|(_, entry)| entry.started_at < at)
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale {
                self.tools.remove(&id);
                self.evicted_tools.insert(id);
            }
        }
        if was_paused && !self.paused() {
            // We did not observe when the model actually started prefill after
            // a backgrounded or abandoned tool; resume timing without inventing a 0ms TTFT.
            self.begin_request_with_sent(at, false);
        }
        self.record_output(at, answer, bytes);
    }

    /// A committed tool call started; counts as output of the current request
    /// without evicting sibling parallel tools of the same response.
    fn output_from_tool_start(&mut self, at: i64) {
        self.advance(at);
        self.record_output(at, true, 0);
    }

    fn record_output(&mut self, at: i64, answer: bool, bytes: u64) {
        if self.paused() || self.request.sent.is_none() {
            return;
        }
        if let Some(mut previous) = self.previous.take() {
            // A second request producing output proves any earlier turn-total
            // report was not for a single-request turn.
            if previous.report_is_turn_total {
                previous.report = None;
                previous.report_is_turn_total = false;
            }
            self.split = self.split.add(previous.split(true));
        }
        let first = *self.request.first.get_or_insert(at);
        self.request.last = Some(at);
        if bytes > 0 && at - first <= INITIAL_BURST_MS {
            self.request.stream_initial_bytes =
                self.request.stream_initial_bytes.saturating_add(bytes);
        }
        if answer {
            let start = self.request.answer.map_or(at, |(start, _)| start);
            self.request.answer = Some((start, at));
            if bytes > 0 {
                self.request.answer_bytes = self.request.answer_bytes.saturating_add(bytes);
                if at - start <= INITIAL_BURST_MS {
                    self.request.answer_initial_bytes =
                        self.request.answer_initial_bytes.saturating_add(bytes);
                }
            }
        } else {
            let start = self.request.thought.map_or(at, |(start, _)| start);
            self.request.thought = Some((start, at));
            if bytes > 0 {
                self.request.thought_bytes = self.request.thought_bytes.saturating_add(bytes);
            }
        }
    }

    fn request_end(&mut self, at: i64) {
        self.advance(at);
        if !self.paused() && self.request.first.is_some() {
            self.begin_request(at);
        }
    }

    fn begin_request(&mut self, at: i64) {
        self.begin_request_with_sent(at, true);
    }

    fn begin_request_with_sent(&mut self, at: i64, sent_known: bool) {
        let request = std::mem::replace(
            &mut self.request,
            Request {
                sent: Some(at),
                sent_known,
                ..Request::default()
            },
        );
        if let Some(mut previous) = self.previous.replace(request) {
            if previous.report_is_turn_total {
                previous.report = None;
                previous.report_is_turn_total = false;
            }
            self.split = self.split.add(previous.split(true));
        }
    }

    fn advance(&mut self, at: i64) {
        let at = at.max(self.at);
        if !self.paused() && at > self.at {
            self.llm_ms += at - self.at;
            if let Some(last) = self.pending.last_mut().filter(|s| s.end == self.at) {
                last.end = at;
            } else {
                self.pending.push(Span {
                    start: self.at,
                    end: at,
                    tokens: 0.0,
                });
            }
        }
        self.at = at;
        while self.samples.front().is_some_and(|s| s.end <= at - 60000) {
            self.samples.pop_front();
        }
    }

    fn wait(&mut self, at: i64, id: &str, running: bool) {
        self.advance(at);
        let was_paused = self.paused();
        if running {
            self.waits.entry(id.into()).or_insert(at);
        } else {
            self.waits.remove(id);
        }
        if was_paused && !self.paused() {
            self.begin_request(at);
        }
    }

    fn tool(&mut self, at: i64, id: &str, running: bool) {
        self.advance(at);
        let was_paused = self.paused();
        if running {
            if self.seen_completed_tools.contains(id) || self.evicted_tools.contains(id) {
                return;
            }
            if !self.tools.contains_key(id) {
                let pending_reports = u64::from(self.request.report.is_none())
                    + u64::from(
                        self.previous
                            .as_ref()
                            .is_some_and(|prev| prev.first.is_some() && prev.report.is_none()),
                    );
                self.tools.insert(
                    id.into(),
                    ToolEntry {
                        started_at: at,
                        expected_epoch: self.usage_epoch + pending_reports,
                    },
                );
            }
        } else {
            self.seen_completed_tools.insert(id.into());
            self.evicted_tools.remove(id);
            self.tools.remove(id);
        }
        // Once every tool and wait has returned, the model is asked again.
        if was_paused && !self.paused() {
            self.begin_request(at);
        }
    }

    /// `output` is the parent's output so far; `report` the latest parent
    /// response's own usage, when the harness reports per-request usage.
    #[cfg(test)]
    fn usage(&mut self, at: i64, output: u64, report: Option<Report>) -> Option<StepTiming> {
        self.usage_update(
            at,
            UsageUpdate {
                parent_output: output,
                report,
                scope: report.map(|_| ReportScope::Request),
                ..UsageUpdate::default()
            },
        )
    }

    /// Apply a usage update carrying parent-only totals, optional sub-agent
    /// totals, and an optional `last` report tagged with its scope.
    /// Returns the step's timing when `report` describes a single parent request.
    fn usage_update(&mut self, at: i64, update: UsageUpdate) -> Option<StepTiming> {
        self.advance(at);
        self.subagent_output = self.subagent_output.max(update.subagent_output);
        if let Some(uncached) = update.parent_uncached_input {
            self.parent_uncached_input = self.parent_uncached_input.max(uncached);
        }
        if let Some(reqs) = update.parent_requests {
            self.reported_parent_requests =
                Some(self.reported_parent_requests.unwrap_or(0).max(reqs));
        }
        if let Some(scope) = update.scope {
            if scope == ReportScope::Request || self.usage_scope.is_none() {
                self.usage_scope = Some(scope);
            }
        }
        let mut step = None;
        let report = update
            .report
            .filter(|r| r.input > 0 || r.output > 0 || r.cached > 0);
        let scope = update.scope.unwrap_or(ReportScope::Request);
        if let Some(rep) = report {
            match scope {
                ReportScope::Request => {
                    let is_same_id =
                        update.request_id.is_some() && update.request_id == self.last_report_id;
                    if is_same_id {
                        // A newer snapshot of the same parent request (e.g. Claude
                        // message_delta after message_start or JSONL block updates):
                        // update in place without creating a duplicate context step.
                        if Some(rep) != self.report {
                            self.report = Some(rep);
                            if self.request.report_id == update.request_id {
                                self.request.report = Some(rep);
                            } else if let Some(prev) = self
                                .previous
                                .as_mut()
                                .filter(|p| p.report_id == update.request_id)
                            {
                                prev.report = Some(rep);
                            } else if self.request.first.is_some()
                                && self.request.report_id.is_none()
                            {
                                self.request.report = Some(rep);
                                self.request.report_id = update.request_id.clone();
                                self.request.report_is_turn_total = false;
                            }
                        }
                    } else if update.request_id.is_some() || Some(rep) != self.report {
                        self.usage_epoch += 1;
                        self.report = Some(rep);
                        if update.request_id.is_some() {
                            self.last_report_id = update.request_id.clone();
                        }
                        // A new report belongs to the request with output: this one, or
                        // the one before while this one has none yet.
                        if self.request.first.is_some()
                            && (update.request_id.is_none() || self.request.report_id.is_none())
                        {
                            self.request.report = Some(rep);
                            self.request.report_id = update.request_id.clone();
                            self.request.report_is_turn_total = false;
                        } else if let Some(previous) = self
                            .previous
                            .as_mut()
                            .filter(|p| update.request_id.is_none() || p.report_id.is_none())
                        {
                            previous.report = Some(rep);
                            previous.report_id = update.request_id.clone();
                            previous.report_is_turn_total = false;
                        }
                        // A new parent request report advancing past a tool's expected
                        // epoch proves the model ran again without blocking on it.
                        let was_paused = self.paused();
                        let epoch = self.usage_epoch;
                        let stale: Vec<String> = self
                            .tools
                            .iter()
                            .filter(|(_, entry)| entry.expected_epoch < epoch)
                            .map(|(id, _)| id.clone())
                            .collect();
                        for id in stale {
                            self.tools.remove(&id);
                            self.evicted_tools.insert(id);
                        }
                        if was_paused && !self.paused() {
                            self.begin_request(at);
                        }
                        let model_ms = self.llm_ms - self.step_llm_ms;
                        step = Some(StepTiming {
                            model_ms,
                            tool_ms: (self.at - self.step_at - model_ms).max(0),
                        });
                        self.step_at = self.at;
                        self.step_llm_ms = self.llm_ms;
                    }
                }
                ReportScope::Turn => {
                    // A turn-scope total can only represent a single request's
                    // usage when the turn has had at most one model request.
                    let single_request = self.split.requests == 0 && self.previous.is_none();
                    if single_request && Some(rep) != self.report {
                        self.report = Some(rep);
                        if self.request.first.is_some() {
                            self.request.report = Some(rep);
                            self.request.report_is_turn_total = true;
                        }
                        let model_ms = self.llm_ms - self.step_llm_ms;
                        step = Some(StepTiming {
                            model_ms,
                            tool_ms: (self.at - self.step_at - model_ms).max(0),
                        });
                        self.step_at = self.at;
                        self.step_llm_ms = self.llm_ms;
                    }
                }
            }
        }
        let output = update.parent_output;
        if output <= self.output {
            return step;
        }
        let elapsed: i64 = self.pending.iter().map(|s| s.end - s.start).sum();
        let delta = output - self.output;
        self.output = output;
        if elapsed > 0 {
            // Measure the latest confirmed response instead of dividing old
            // tokens by a new, not-yet-reported request's growing duration.
            // Include latency/reasoning: SDKs may batch streamed chunks and
            // token totals cover hidden output too. Visible chunk timestamps
            // alone cannot establish decoder throughput for those tokens.
            let measured_ms = elapsed;
            self.output_ms += measured_ms;
            self.latest_ms = measured_ms;
            self.latest_rate = Some(delta as f64 * 1000.0 / measured_ms as f64);
            self.latest_at = Some(self.at);
            for mut span in self.pending.drain(..) {
                span.tokens = delta as f64 * (span.end - span.start) as f64 / elapsed as f64;
                if span.end > self.at - 60000 {
                    self.samples.push_back(span);
                }
            }
        }
        step
    }

    fn snapshot(&mut self, at: i64, active: bool) -> Value {
        self.advance(at);
        let mut recent_ms = 0;
        let mut recent_tokens = 0.0;
        // Unreported pending spans have no matching token count yet. Treating
        // them as zero-token samples made the displayed speed collapse mid-reply.
        for span in &self.samples {
            let ms = (span.end - span.start.max(self.at - 60000)).max(0);
            recent_ms += ms;
            recent_tokens += span.tokens * ms as f64 / (span.end - span.start) as f64;
        }
        let mut split = self
            .split
            .add(
                self.previous
                    .as_ref()
                    .map(|previous| previous.split(true))
                    .unwrap_or_default(),
            )
            .add(self.request.split(!active));
        // Enforce hard invariants so mismatched pairs can never be emitted.
        let wall_ms = (self.at - self.started_at).max(0);
        let llm_ms = self.llm_ms.min(wall_ms);
        let output_ms = self.output_ms.min(llm_ms);
        split.decode_ms = split.decode_ms.min(llm_ms);
        split.decode_tokens = split.decode_tokens.min(self.output);
        if split.decode_tokens == 0 {
            split.decode_ms = 0;
        }
        if self.parent_uncached_input > 0 {
            split.prefill_tokens = split.prefill_tokens.min(self.parent_uncached_input);
        }
        let llm_requests = if let Some(reported) = self.reported_parent_requests {
            reported.saturating_add(u32::from(
                active && self.request.first.is_some() && self.request.report.is_none(),
            ))
        } else {
            split
                .requests
                .max(self.usage_epoch.min(u32::MAX as u64) as u32)
        };
        let first_token_requests = split.first_token_requests.min(llm_requests);
        let burst_requests = split
            .burst_requests
            .min(llm_requests.saturating_sub(first_token_requests));
        let usage_scope = match self.usage_scope {
            Some(ReportScope::Request) => json!("request"),
            Some(ReportScope::Turn) => json!("turn"),
            None => Value::Null,
        };
        json!({"outputTokens":self.output,"subagentOutputTokens":self.subagent_output,"llmTimeMs":llm_ms,
            "averageTokensPerSecond":(llm_ms > 0 && self.output > 0).then(||self.output as f64 * 1000.0 / llm_ms as f64),
            "recentTokensPerSecond":(recent_ms > 0 && recent_tokens > 0.0).then(||recent_tokens * 1000.0 / recent_ms as f64),
            "windowSeconds":60,"active":active,"state":if !self.paused() {"llm"} else {"tool"},
            "measurement":"usageIntervals","updatedAt":chrono::DateTime::from_timestamp_millis(self.at).map(|at|at.to_rfc3339()),
            "outputTimeMs":output_ms,
            "averageOutputTokensPerSecond":(output_ms > 0 && self.output > 0).then(||self.output as f64 * 1000.0 / output_ms as f64),
            "latestOutputTokensPerSecond":self.latest_rate,
            "latestOutputTimeMs":self.latest_ms,
            "latestOutputMeasuredAt":self.latest_at.and_then(chrono::DateTime::from_timestamp_millis).map(|at|at.to_rfc3339()),
            "splitMethod":"parentStreamedRequests",
            "usageScope":usage_scope,
            "llmRequests":llm_requests,
            "firstTokenMs":(first_token_requests > 0).then(||split.first_token_ms as f64 / first_token_requests as f64),
            "firstTokenRequests":first_token_requests,
            "burstRequests":burst_requests,
            "prefillTokens":split.prefill_tokens,
            "prefillCachedTokens":split.prefill_cached_tokens,
            "prefillTokensPerSecond":(split.prefill_ms > 0 && split.prefill_tokens > 0).then(||split.prefill_tokens as f64 * 1000.0 / split.prefill_ms as f64),
            "decodeTokens":split.decode_tokens,
            "decodeMs":split.decode_ms,
            "decodeTokensPerSecond":(split.decode_ms > 0 && split.decode_tokens > 0).then(||split.decode_tokens as f64 * 1000.0 / split.decode_ms as f64)})
    }
}

fn millis(at: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|at| at.timestamp_millis())
}

fn timing_log_path() -> Option<&'static std::path::PathBuf> {
    static PATH: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        std::env::var_os("POCKYMOE_TIMING_EVENT_LOG")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
    })
    .as_ref()
}

fn log_timing_event(
    event: &pockymoe_protocol::ThreadEventEnvelope,
    at: i64,
    turn: &str,
    usage: Option<&UsageUpdate>,
) {
    let Some(path) = timing_log_path() else {
        return;
    };
    let item = event.payload.get("item");
    let record = json!({
        "ts": at,
        "threadId": event.thread_id,
        "turnId": turn,
        "eventType": event.event_type,
        "kind": event.payload.get("kind").or_else(|| item.and_then(|i| i.get("kind"))),
        "itemId": event.payload.get("id")
            .or_else(|| event.payload.get("itemId"))
            .or_else(|| event.payload.get("requestId"))
            .or_else(|| event.payload.pointer("/request/id"))
            .or_else(|| item.and_then(|i| i.get("id"))),
        "status": item.and_then(|i| i.get("status")),
        "origin": item.and_then(|i| i.get("origin")),
        "parentToolCallId": item.and_then(|i| i.get("parentToolCallId")),
        "inputStreaming": item.and_then(|i| i.get("inputStreaming")),
        "running": event.payload.get("running"),
        "bytes": event.payload.get("bytes")
            .and_then(Value::as_u64)
            .or_else(|| event.payload.get("delta").and_then(Value::as_str).map(|s| s.len() as u64))
            .or_else(|| item.and_then(|i| i.get("text")).and_then(Value::as_str).map(|s| s.len() as u64)),
        "usage": usage.map(|u| json!({
            "parentOutput": u.parent_output,
            "subagentOutput": u.subagent_output,
            "parentUncachedInput": u.parent_uncached_input,
            "parentRequests": u.parent_requests,
            "scope": u.scope.map(|s| match s { ReportScope::Request => "request", ReportScope::Turn => "turn" }),
            "requestId": u.request_id,
            "report": u.report.map(|r| json!({
                "input": r.input,
                "cached": r.cached,
                "output": r.output,
                "reasoning": r.reasoning,
            })),
        })),
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(file, "{record}");
    }
}

impl Supervisor {
    pub(super) fn observe_generation_event(
        &self,
        event: &pockymoe_protocol::ThreadEventEnvelope,
    ) -> Result<()> {
        let Some(at) = millis(&event.timestamp) else {
            return Ok(());
        };
        let turn = event.payload["turnId"]
            .as_str()
            .or_else(|| {
                event
                    .payload
                    .pointer("/request/turnId")
                    .and_then(Value::as_str)
            })
            .map(str::to_owned)
            .or_else(|| {
                if event.event_type != "thread.request.resolved" {
                    return None;
                }
                let request = format!("request:{}", event.payload["requestId"].as_str()?);
                self.generation
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(key, tracker)| {
                        key.0 == event.thread_id && tracker.waits.contains_key(&request)
                    })
                    .map(|(key, _)| key.1.clone())
            });
        let Some(turn) = turn else {
            return Ok(());
        };
        let key = (event.thread_id.clone(), turn.clone());
        if event.event_type == "thread.turn.started" {
            log_timing_event(event, at, &turn, None);
            self.generation
                .0
                .lock()
                .unwrap()
                .entry(key)
                .or_insert_with(|| Tracker::new(at));
            return Ok(());
        }
        let mut step_extra: (u64, Option<String>) = (0, None);
        let usage_update = if event.event_type == "runtime.usage.updated" {
            let row = self.db.with(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT
                            COALESCE(json_extract(token_usage_json,'$.parentOutputTokens'),json_extract(token_usage_json,'$.total.outputTokens')),
                            COALESCE(json_extract(token_usage_json,'$.subagentOutputTokens'),0),
                            COALESCE(json_extract(token_usage_json,'$.parentUncachedInputTokens'),
                                MAX(0, COALESCE(json_extract(token_usage_json,'$.total.inputTokens'),0) - COALESCE(json_extract(token_usage_json,'$.total.cachedInputTokens'),0))),
                            json_extract(token_usage_json,'$.parentRequests'),
                            json_extract(token_usage_json,'$.last.inputTokens'),
                            json_extract(token_usage_json,'$.last.cachedInputTokens'),
                            json_extract(token_usage_json,'$.last.outputTokens'),
                            json_extract(token_usage_json,'$.last.reasoningOutputTokens'),
                            json_extract(token_usage_json,'$.last.cacheWriteInputTokens'),
                            json_extract(token_usage_json,'$.lastScope'),
                            json_extract(token_usage_json,'$.lastRequestId'),
                            model
                         FROM thread_turns WHERE thread_id=?1 AND id=?2",
                        params![event.thread_id, turn],
                        |row| {
                            Ok((
                                row.get::<_, Option<u64>>(0)?,
                                row.get::<_, Option<u64>>(1)?,
                                row.get::<_, Option<u64>>(2)?,
                                row.get::<_, Option<u32>>(3)?,
                                row.get::<_, Option<u64>>(4)?,
                                row.get::<_, Option<u64>>(5)?,
                                row.get::<_, Option<u64>>(6)?,
                                row.get::<_, Option<u64>>(7)?,
                                row.get::<_, Option<u64>>(8)?,
                                row.get::<_, Option<String>>(9)?,
                                row.get::<_, Option<String>>(10)?,
                                row.get::<_, Option<String>>(11)?,
                            ))
                        },
                    )
                    .optional()?)
            })?;
            row.and_then(
                |(
                    parent_output,
                    subagent_output,
                    parent_uncached_input,
                    parent_requests,
                    input,
                    cached,
                    last_output,
                    reasoning,
                    cache_write,
                    last_scope,
                    last_request_id,
                    model,
                )| {
                    step_extra = (cache_write.unwrap_or(0), model);
                    let parent_output = parent_output?;
                    let report = input.zip(last_output).map(|(input, output)| Report {
                        input,
                        cached: cached.unwrap_or(0),
                        output,
                        reasoning: reasoning.unwrap_or(0),
                    });
                    let scope = match last_scope.as_deref() {
                        Some("turn") => Some(ReportScope::Turn),
                        Some("request") => Some(ReportScope::Request),
                        _ => report.map(|_| ReportScope::Request),
                    };
                    Some(UsageUpdate {
                        parent_output,
                        subagent_output: subagent_output.unwrap_or(0),
                        parent_uncached_input,
                        parent_requests,
                        report,
                        scope,
                        request_id: last_request_id,
                    })
                },
            )
        } else {
            None
        };
        let step_report = usage_update.as_ref().and_then(|u| u.report);
        log_timing_event(event, at, &turn, usage_update.as_ref());
        let mut step = None;
        let speed = {
            let mut cache = self.generation.0.lock().unwrap();
            let Some(tracker) = cache.get_mut(&key) else {
                return Ok(());
            };
            match event.event_type.as_str() {
                "thread.request.created" => {
                    let Some(id) = event.payload.pointer("/request/id").and_then(Value::as_str)
                    else {
                        return Ok(());
                    };
                    tracker.wait(at, &format!("request:{id}"), true);
                }
                "thread.request.resolved" => {
                    let Some(id) = event.payload["requestId"].as_str() else {
                        return Ok(());
                    };
                    tracker.wait(at, &format!("request:{id}"), false);
                }
                "runtime.timing.updated" => match event.payload["kind"].as_str() {
                    Some("answerDelta") => {
                        let bytes = event.payload["bytes"].as_u64().unwrap_or(0);
                        tracker.output_bytes(at, true, bytes);
                        return Ok(());
                    }
                    Some("wait") => {
                        let Some(id) = event.payload["id"].as_str() else {
                            return Ok(());
                        };
                        let running = event.payload["running"].as_bool().unwrap_or(false);
                        tracker.wait(at, id, running);
                    }
                    Some("requestEnd") => {
                        tracker.request_end(at);
                        return Ok(());
                    }
                    _ => return Ok(()),
                },
                // Streamed text and thoughts only mark the request's output; they
                // are too frequent to store a snapshot each.
                "thread.output.delta" => {
                    let bytes = event.payload["delta"].as_str().map_or(0, str::len) as u64;
                    tracker.output_bytes(at, true, bytes);
                    return Ok(());
                }
                "thread.item.started"
                    if matches!(
                        event.payload["item"]["kind"].as_str(),
                        Some("agentMessage" | "reasoning")
                    ) =>
                {
                    // A message or thought opened before its first token carries no
                    // output yet; counting it put the first token at the turn start.
                    let item = &event.payload["item"];
                    if let Some(text) = item["text"].as_str().filter(|text| !text.trim().is_empty())
                    {
                        let delta_bytes = if let Some(id) = item["id"].as_str() {
                            let prev = tracker
                                .item_bytes
                                .insert(id.into(), text.len())
                                .unwrap_or(0);
                            text.len().saturating_sub(prev) as u64
                        } else {
                            text.len() as u64
                        };
                        tracker.output_bytes(at, item["kind"] == "agentMessage", delta_bytes);
                    }
                    return Ok(());
                }
                "thread.item.started" | "thread.item.completed"
                    if event.payload["item"]["kind"].as_str() == Some("generic")
                        && matches!(
                            event.payload["item"]["origin"].as_str(),
                            Some("nativeBackgroundWait" | "nativeTaskNotification")
                        ) =>
                {
                    let item = &event.payload["item"];
                    let Some(id) = item["id"].as_str() else {
                        return Ok(());
                    };
                    let waiting = item["status"].as_str() == Some("waiting");
                    tracker.wait(at, &format!("native-wait:{id}"), waiting);
                }
                "thread.item.started" | "thread.item.completed" => {
                    let item = &event.payload["item"];
                    if !matches!(
                        item["kind"].as_str(),
                        Some(
                            "commandExecution"
                                | "fileChange"
                                | "fileRead"
                                | "webSearch"
                                | "toolCall"
                                | "agentToolCall"
                                | "skillToolCall"
                        )
                    ) {
                        return Ok(());
                    }
                    // Sub-agent tool calls never pause or advance the parent clock.
                    if item["parentToolCallId"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty())
                    {
                        return Ok(());
                    }
                    let Some(id) = item["id"].as_str() else {
                        return Ok(());
                    };
                    let running = !matches!(
                        item["status"].as_str(),
                        Some("completed" | "failed" | "interrupted")
                    );
                    if running && item["inputStreaming"].as_bool() == Some(true) {
                        // Tool input is still streaming from the model; keep the
                        // model clock running until the committed tool call arrives.
                        tracker.output(at, true);
                        return Ok(());
                    }
                    // The model writing a tool call is output of its request.
                    if running
                        && !tracker.tools.contains_key(id)
                        && !tracker.seen_completed_tools.contains(id)
                        && !tracker.evicted_tools.contains(id)
                    {
                        tracker.output_from_tool_start(at);
                    }
                    tracker.tool(at, id, running);
                }
                "runtime.usage.updated" => {
                    if let Some(update) = usage_update {
                        step = tracker.usage_update(at, update);
                    }
                }
                "thread.turn.completed" => {
                    let mut tracker = cache.remove(&key).unwrap();
                    let speed = tracker.snapshot(at, false);
                    drop(cache);
                    return self.save_generation_speed(&key, speed);
                }
                _ => return Ok(()),
            }
            tracker.snapshot(at, true)
        };
        // Each single parent model request of the turn is one step of the thread's context record.
        if let (Some(timing), Some(report)) = (step, step_report) {
            let _ = self.context_steps.record_step(
                &event.thread_id,
                &turn,
                &event.timestamp,
                step_extra.1.as_deref(),
                crate::context_steps::StepUsage {
                    input: report.input,
                    cached: report.cached,
                    cache_write: step_extra.0,
                    output: report.output,
                    reasoning: report.reasoning,
                },
                timing.model_ms,
                timing.tool_ms,
            );
        }
        self.save_generation_speed(&key, speed)
    }

    /// The thread's context record: one step per model request, and the
    /// thread's own totals for cache and time statistics.
    pub fn thread_context_steps(&self, thread_id: &str) -> Result<Value> {
        self.get_thread(thread_id)?;
        let (turns, totals) = self.db.with(|conn| {
            let mut statement = conn.prepare(
                "SELECT id FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal, started_at",
            )?;
            let turns: Vec<String> = statement
                .query_map([thread_id], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            // Turns copied in by a fork ran in another thread.
            let totals = conn.query_row(
                "SELECT COUNT(token_usage_json),
                    SUM(json_extract(token_usage_json,'$.total.inputTokens')),
                    SUM(json_extract(token_usage_json,'$.total.cachedInputTokens')),
                    SUM(json_extract(token_usage_json,'$.total.cacheWriteInputTokens')),
                    SUM(json_extract(token_usage_json,'$.total.outputTokens')),
                    SUM(json_extract(token_usage_json,'$.total.reasoningOutputTokens')),
                    SUM(json_extract(token_usage_json,'$.generationSpeed.llmTimeMs')),
                    SUM(CASE WHEN completed_at IS NOT NULL AND started_at IS NOT NULL
                        THEN (julianday(completed_at)-julianday(started_at))*86400000.0 END),
                    SUM(json_extract(token_usage_json,'$.generationSpeed.outputTimeMs')),
                    SUM(CASE WHEN json_extract(token_usage_json,'$.generationSpeed.outputTimeMs') > 0
                        THEN COALESCE(json_extract(token_usage_json,'$.generationSpeed.outputTokens'),
                                      json_extract(token_usage_json,'$.total.outputTokens')) END)
                 FROM all_turn_accounting WHERE thread_id=?1 AND history_copy_of IS NULL",
                [thread_id],
                |row| {
                    let count = |index: usize| row.get::<_, Option<f64>>(index).map(|v| v.unwrap_or(0.0).max(0.0).round() as u64);
                    Ok(json!({
                        "usageTurns": count(0)?, "inputTokens": count(1)?, "cachedInputTokens": count(2)?,
                        "cacheWriteInputTokens": count(3)?, "outputTokens": count(4)?,
                        "reasoningOutputTokens": count(5)?, "modelTimeMs": count(6)?, "wallTimeMs": count(7)?,
                        "outputTimeMs": count(8)?, "timedOutputTokens": count(9)?,
                    }))
                },
            )?;
            Ok((turns, totals))
        })?;
        let index: HashMap<&str, usize> = turns
            .iter()
            .enumerate()
            .map(|(index, id)| (id.as_str(), index + 1))
            .collect();
        let mut steps = self.context_steps.list(thread_id);
        let mut in_turn: HashMap<String, u64> = HashMap::new();
        for step in &mut steps {
            let turn = step["turnId"].as_str().unwrap_or("").to_owned();
            let number = in_turn.entry(turn.clone()).or_default();
            *number += 1;
            step["step"] = json!(*number);
            step["turn"] = json!(index.get(turn.as_str()));
        }
        Ok(json!({"steps": steps, "turnCount": turns.len(), "totals": totals}))
    }

    pub(super) fn refresh_generation_speeds(&self) -> Result<()> {
        let now = millis(&now_rfc3339()).unwrap();
        let snapshots: Vec<_> = self
            .generation
            .0
            .lock()
            .unwrap()
            .iter_mut()
            .map(|(key, tracker)| (key.clone(), tracker.snapshot(now, true)))
            .collect();
        // A turn whose tracking ended has no use for its remembered record.
        {
            let live = self.generation.0.lock().unwrap();
            self.generation
                .1
                .lock()
                .unwrap()
                .retain(|key, _| live.contains_key(key));
        }
        for (key, speed) in snapshots {
            self.save_generation_speed(&key, speed)?;
        }
        Ok(())
    }

    fn save_generation_speed(&self, key: &(String, String), speed: Value) -> Result<()> {
        // While the turn runs, the timing goes to viewers from memory; the
        // record itself is rewritten only now and then, and at the end.
        if speed["active"] == true {
            let mut saved = self.generation.1.lock().unwrap();
            if let Some(entry) = saved.get_mut(key).filter(|entry| {
                entry
                    .written
                    .is_some_and(|at| at.elapsed() < SPEED_WRITE_INTERVAL)
            }) {
                let known = &entry.usage["generationSpeed"];
                if known["active"] == false
                    || known["updatedAt"].as_str().and_then(millis)
                        > speed["updatedAt"].as_str().and_then(millis)
                    || known["outputTokens"].as_u64() > speed["outputTokens"].as_u64()
                {
                    return Ok(());
                }
                entry.usage["generationSpeed"] = speed;
                let payload = json!({"turnId":key.1,"model":entry.model,"reasoningEffort":entry.effort,"tokenUsage":crate::usage::public_usage(&entry.usage),"priceEstimate":entry.usage["priceEstimate"]});
                drop(saved);
                self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                    event_type: pockymoe_protocol::ThreadEventType::ThreadTurnTokenUpdated,
                    thread_id: key.0.clone(),
                    timestamp: now_rfc3339(),
                    payload,
                });
                return Ok(());
            }
        } else {
            self.generation.1.lock().unwrap().remove(key);
        }
        let payload = self.db.with(|conn| {
            let row = conn.query_row("SELECT token_usage_json,model,reasoning_effort FROM thread_turns WHERE thread_id=?1 AND id=?2", params![key.0,key.1], |r| Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,Option<String>>(2)?))).optional()?;
            let Some((Some(raw),model,effort)) = row else { return Ok(None); };
            let mut usage: Value = serde_json::from_str(&raw)?;
            // An observer snapshot taken before completion must not overwrite the
            // final timing after another callback has removed the tracker.
            if usage["generationSpeed"]["active"] == false && speed["active"] == true { return Ok(None); }
            if usage["generationSpeed"]["updatedAt"].as_str().and_then(millis) > speed["updatedAt"].as_str().and_then(millis)
                || usage["generationSpeed"]["outputTokens"].as_u64() > speed["outputTokens"].as_u64() { return Ok(None); }
            usage["generationSpeed"] = speed;
            conn.execute("UPDATE thread_turns SET token_usage_json=?1 WHERE thread_id=?2 AND id=?3", params![usage.to_string(),key.0,key.1])?;
            if usage["generationSpeed"]["active"] == true && self.generation.0.lock().unwrap().contains_key(key) {
                self.generation.1.lock().unwrap().insert(key.clone(), SavedUsage { usage: usage.clone(), model: model.clone(), effort: effort.clone(), written: Some(std::time::Instant::now()) });
            }
            Ok(Some(json!({"turnId":key.1,"model":model,"reasoningEffort":effort,"tokenUsage":crate::usage::public_usage(&usage),"priceEstimate":usage["priceEstimate"]})))
        })?;
        if let Some(payload) = payload {
            self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadTurnTokenUpdated,
                thread_id: key.0.clone(),
                timestamp: now_rfc3339(),
                payload,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unreported_reply_and_idle_tail_do_not_dilute_confirmed_output_speed() {
        let mut t = Tracker::new(0);
        t.usage(10000, 1000, None);
        let reported = t.snapshot(10000, true);
        let pending = t.snapshot(50000, true);
        assert_eq!(
            pending["recentTokensPerSecond"],
            reported["recentTokensPerSecond"]
        );
        assert_eq!(pending["latestOutputTokensPerSecond"], 100.0);
        let done = t.snapshot(80000, false);
        assert_eq!(done["averageOutputTokensPerSecond"], 100.0);
        assert_eq!(done["outputTimeMs"], 10000);
        assert_eq!(done["recentTokensPerSecond"], Value::Null);
    }

    #[test]
    fn latest_response_is_not_the_turn_average_or_diluted_by_the_previous_response() {
        let mut t = Tracker::new(0);
        t.usage(10000, 1000, None);
        t.tool(10000, "tool", true);
        t.tool(110000, "tool", false);
        t.usage(112000, 2000, None);
        let s = t.snapshot(112000, false);
        assert_eq!(s["latestOutputTokensPerSecond"], 500.0);
        assert_eq!(s["latestOutputTimeMs"], 2000);
        assert_eq!(s["llmTimeMs"], 12000);
        assert!((s["averageOutputTokensPerSecond"].as_f64().unwrap() - 2000.0 / 12.0).abs() < 1e-8);
    }

    #[test]
    fn tool_minute_is_not_llm_time_and_parallel_tools_pause_only_once() {
        let mut t = Tracker::new(0);
        t.usage(10000, 1000, None);
        t.tool(10000, "a", true);
        t.tool(20000, "b", true);
        t.tool(40000, "a", false);
        t.tool(70000, "b", false);
        t.usage(80000, 2000, None);
        let s = t.snapshot(80000, false);
        assert_eq!(s["llmTimeMs"], 20000);
        assert_eq!(s["averageTokensPerSecond"], 100.0);
        assert_eq!(s["recentTokensPerSecond"], 100.0);
        t.usage(80000, 2000, None);
        assert_eq!(
            t.snapshot(80000, false),
            s,
            "duplicate usage must not count twice"
        );
    }
    fn report(input: u64, cached: u64, output: u64, reasoning: u64) -> Option<Report> {
        Some(Report {
            input,
            cached,
            output,
            reasoning,
        })
    }

    #[test]
    fn each_new_request_report_is_a_step_with_its_model_and_tool_time() {
        let mut t = Tracker::new(0);
        // First request: 4s of model time, then its report.
        t.output(1000, true);
        let first = t.usage(4000, 100, report(1000, 0, 100, 0)).unwrap();
        assert_eq!((first.model_ms, first.tool_ms), (4000, 0));
        // The same report again is not another step.
        assert!(t.usage(4500, 100, report(1000, 0, 100, 0)).is_none());
        // A tool runs 10s, the model answers for 2s more.
        t.tool(5000, "tool", true);
        t.tool(15000, "tool", false);
        t.output(16000, true);
        let second = t.usage(17000, 150, report(1200, 1000, 50, 0)).unwrap();
        assert_eq!((second.model_ms, second.tool_ms), (3000, 10000));
        // No report, no step.
        assert!(t.usage(18000, 160, None).is_none());
    }

    #[test]
    fn requests_split_into_first_token_prefill_and_decode() {
        // Sent at 0, answer streams from 2s, tool call at 6s with 400 output tokens
        // from 10k input (8k cached); the tool runs 10s, then the second request
        // streams from 17s to 21s for 200 more tokens on 3k uncached input.
        let mut t = Tracker::new(0);
        t.output(2000, true);
        t.output(4000, true);
        t.output(6000, true);
        t.tool(6000, "edit", true);
        t.usage(6500, 400, report(10000, 8000, 400, 0));
        t.tool(16000, "edit", false);
        t.output(17000, true);
        t.output(21000, true);
        t.usage(21500, 600, report(13000, 10000, 200, 0));
        let s = t.snapshot(21500, false);
        assert_eq!(s["firstTokenRequests"], 2);
        assert_eq!(s["firstTokenMs"], 1500.0);
        assert_eq!(s["prefillTokens"], 5000);
        assert_eq!(s["prefillCachedTokens"], 18000);
        assert!((s["prefillTokensPerSecond"].as_f64().unwrap() - 5000.0 / 3.0).abs() < 1e-8);
        assert_eq!(s["decodeTokens"], 600);
        assert_eq!(s["decodeMs"], 8000);
        assert_eq!(s["decodeTokensPerSecond"], 75.0);
        // A usage report repeated for the same request is not a new first token.
        t.usage(21600, 600, report(13000, 10000, 200, 0));
        assert_eq!(t.snapshot(21600, false)["firstTokenRequests"], 2);
    }

    #[test]
    fn streamed_thinking_is_timed_with_the_answer_as_a_local_model_reports_it() {
        // A local model: sent at 0, first thought token at 0.5 s (prefill of 2000
        // uncached tokens), thinking streams to 3.5 s, the answer to 5.6 s, then a
        // tool call. All 600 output tokens (300 of them reasoning) streamed in view.
        let mut t = Tracker::new(0);
        for at in (500..=3500).step_by(100) {
            t.output(at, false);
        }
        for at in (3600..=5600).step_by(100) {
            t.output(at, true);
        }
        t.tool(5600, "edit", true);
        t.usage(5650, 600, report(2000, 0, 600, 300));
        t.tool(6000, "edit", false);
        let s = t.snapshot(6000, true);
        assert_eq!(s["llmRequests"], 1);
        assert_eq!(s["firstTokenMs"], 500.0);
        assert_eq!(s["prefillTokensPerSecond"], 4000.0);
        assert_eq!(s["decodeTokens"], 600);
        assert_eq!(s["decodeMs"], 5100);
        assert!((s["decodeTokensPerSecond"].as_f64().unwrap() - 600.0 / 5.1).abs() < 1e-9);
    }

    #[test]
    fn a_reply_that_arrives_in_one_burst_is_left_out_of_the_split() {
        // Hidden thinking, then the thought summary and the tool call land 40 ms
        // apart: the 5 s wait is the whole reply, and nothing streamed to time.
        let mut t = Tracker::new(0);
        t.output(5000, false);
        t.output(5040, true);
        t.tool(5040, "edit", true);
        t.usage(5100, 800, report(20000, 15000, 800, 300));
        t.tool(9000, "edit", false);
        let s = t.snapshot(9000, true);
        assert_eq!(s["llmRequests"], 1);
        assert_eq!(s["burstRequests"], 1);
        assert_eq!(s["firstTokenRequests"], 0);
        assert_eq!(s["firstTokenMs"], Value::Null);
        assert_eq!(s["prefillTokensPerSecond"], Value::Null);
        assert_eq!(s["decodeTokensPerSecond"], Value::Null);
    }

    #[test]
    fn decode_counts_the_requests_own_answer_not_the_turn_total() {
        // The first request streams but is never reported on its own; the second
        // one's report (450 out, 150 of them reasoning) comes with the turn total
        // jumping by 1300. Its answer streamed from 10 s to 13 s.
        let mut t = Tracker::new(0);
        t.output(1000, true);
        t.output(4000, true);
        t.tool(4000, "read", true);
        t.tool(8000, "read", false);
        t.output(9000, false);
        t.output(10000, true);
        t.output(13000, true);
        t.usage(13100, 1300, report(30000, 28000, 450, 150));
        let s = t.snapshot(13100, false);
        // Only request 2 has its own report, so first-token, prefill and decode
        // all measure that same reported request.
        assert_eq!(s["firstTokenRequests"], 1);
        assert_eq!(s["prefillTokens"], 2000);
        assert_eq!(s["decodeTokens"], 300);
        assert_eq!(s["decodeMs"], 3000);
        assert_eq!(s["decodeTokensPerSecond"], 100.0);
    }

    #[test]
    fn turn_scope_total_is_not_attributed_to_one_request_in_multi_request_turn() {
        // Reproduces the Antigravity screenshot bug: 3 model calls in one turn,
        // then one whole-turn PromptResponse.usage at the end (lastScope="turn").
        let mut t = Tracker::new(0);
        t.output(1000, true);
        t.output(3000, true);
        t.tool(3000, "t1", true);
        t.tool(5000, "t1", false);
        t.output(6000, true);
        t.output(8000, true);
        t.tool(8000, "t2", true);
        t.tool(10000, "t2", false);
        t.output(11000, true);
        t.output(14000, true);
        let step = t.usage_update(
            14100,
            UsageUpdate {
                parent_output: 2400,
                parent_uncached_input: Some(156000),
                report: report(200000, 44000, 2400, 0),
                scope: Some(ReportScope::Turn),
                ..UsageUpdate::default()
            },
        );
        assert!(
            step.is_none(),
            "multi-request turn total must not record a fake single-request context step"
        );
        let s = t.snapshot(14100, false);
        assert_eq!(s["splitMethod"], "parentStreamedRequests");
        assert_eq!(s["usageScope"], "turn");
        assert_eq!(s["llmRequests"], 3);
        assert_eq!(s["outputTokens"], 2400);
        assert_eq!(s["llmTimeMs"], 10100);
        assert_eq!(s["firstTokenRequests"], 0);
        assert_eq!(s["firstTokenMs"], Value::Null);
        assert_eq!(s["prefillTokens"], 0);
        assert_eq!(s["prefillTokensPerSecond"], Value::Null);
        assert_eq!(s["decodeTokens"], 0);
        assert_eq!(s["decodeMs"], 0);
        assert_eq!(s["decodeTokensPerSecond"], Value::Null);
    }

    #[test]
    fn turn_scope_total_splits_only_when_the_turn_had_one_request() {
        let mut t = Tracker::new(0);
        t.output(2000, true);
        t.output(6000, true);
        let step = t.usage_update(
            6100,
            UsageUpdate {
                parent_output: 400,
                parent_uncached_input: Some(2000),
                report: report(10000, 8000, 400, 0),
                scope: Some(ReportScope::Turn),
                ..UsageUpdate::default()
            },
        );
        assert!(step.is_some());
        let one = t.snapshot(6100, false);
        assert_eq!(one["firstTokenRequests"], 1);
        assert_eq!(one["prefillTokens"], 2000);
        assert_eq!(one["decodeTokens"], 400);
        assert_eq!(one["decodeTokensPerSecond"], 100.0);

        // If a continuation adds a second request, the earlier turn-total report
        // can no longer represent request 1 alone.
        t.tool(6100, "t1", true);
        t.tool(8100, "t1", false);
        t.output(9000, true);
        t.output(11000, true);
        let two = t.snapshot(11100, false);
        assert_eq!(two["firstTokenRequests"], 0);
        assert_eq!(two["decodeTokens"], 0);
        assert_eq!(two["prefillTokens"], 0);
    }

    #[test]
    fn subagent_output_is_excluded_from_parent_speed_and_reported_separately() {
        let mut t = Tracker::new(0);
        t.output(1000, true);
        t.output(5000, true);
        let first = t.usage_update(
            5000,
            UsageUpdate {
                parent_output: 400,
                subagent_output: 0,
                parent_uncached_input: Some(2000),
                report: report(10000, 8000, 400, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        assert!(first.is_some());
        // Agent tool runs for 60s while sub-agent generates 30,000 tokens.
        t.tool(5000, "agent", true);
        let child_only = t.usage_update(
            35000,
            UsageUpdate {
                parent_output: 400,
                subagent_output: 30000,
                parent_uncached_input: Some(2000),
                report: report(10000, 8000, 400, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        assert!(
            child_only.is_none(),
            "child-only update must not create a parent context step"
        );
        t.tool(65000, "agent", false);
        t.output(66000, true);
        t.output(70000, true);
        let second = t.usage_update(
            70000,
            UsageUpdate {
                parent_output: 800,
                subagent_output: 30000,
                parent_uncached_input: Some(3000),
                report: report(12000, 11000, 400, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_2".into()),
                ..UsageUpdate::default()
            },
        );
        assert!(second.is_some());
        let s = t.snapshot(70000, false);
        assert_eq!(s["outputTokens"], 800);
        assert_eq!(s["subagentOutputTokens"], 30000);
        assert_eq!(s["llmTimeMs"], 10000);
        assert_eq!(s["averageOutputTokensPerSecond"], 80.0);
        assert_eq!(s["decodeTokens"], 800);
    }

    #[test]
    fn early_partial_report_updates_in_place_when_final_report_arrives() {
        let mut t = Tracker::new(0);
        // Preliminary report arrives before any output chunks (e.g. early block).
        let preliminary = t.usage_update(
            500,
            UsageUpdate {
                parent_output: 1,
                subagent_output: 0,
                parent_uncached_input: Some(1000),
                report: report(5000, 4000, 1, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        assert!(preliminary.is_some());
        t.output(1000, true);
        t.output(5000, true);
        // Final report for the same request arrives after streaming completes.
        let final_step = t.usage_update(
            5000,
            UsageUpdate {
                parent_output: 400,
                subagent_output: 0,
                parent_uncached_input: Some(1000),
                report: report(5000, 4000, 400, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        assert!(
            final_step.is_none(),
            "same request_id must not create a second context step"
        );
        let s = t.snapshot(5000, false);
        assert_eq!(s["outputTokens"], 400);
        assert_eq!(s["decodeTokens"], 400);
        assert_eq!(s["decodeMs"], 4000);
        assert_eq!(s["prefillTokens"], 1000);
        assert_eq!(s["firstTokenRequests"], 1);
    }

    #[test]
    fn a_report_after_a_quick_tool_still_belongs_to_the_request_that_wrote_it() {
        let mut t = Tracker::new(0);
        t.output(1000, true);
        t.output(3000, true);
        t.tool(3000, "read", true);
        t.tool(3100, "read", false);
        // The reply's usage is read after the next request was sent.
        t.usage(3200, 500, report(9000, 8000, 500, 0));
        t.output(6000, true);
        let s = t.snapshot(6000, true);
        assert_eq!(s["decodeTokens"], 500);
        assert_eq!(s["decodeMs"], 2000);
        assert_eq!(s["prefillTokens"], 1000);
    }

    #[test]
    fn rolling_window_clips_old_requests_and_never_invents_tokens() {
        let mut t = Tracker::new(0);
        assert_eq!(t.snapshot(5000, true)["recentTokensPerSecond"], Value::Null);
        t.usage(10000, 1000, None);
        t.usage(70000, 4000, None);
        assert_eq!(t.snapshot(70000, true)["recentTokensPerSecond"], 50.0);
        t.tool(70000, "wait", true);
        assert_eq!(
            t.snapshot(140000, true)["recentTokensPerSecond"],
            Value::Null
        );
        assert!(
            (t.snapshot(140000, true)["averageTokensPerSecond"]
                .as_f64()
                .unwrap()
                - 4000.0 / 70.0)
                .abs()
                < 1e-8
        );
    }

    #[test]
    fn backgrounded_or_abandoned_tool_is_evicted_without_breaking_parallel_tools() {
        let mut t = Tracker::new(0);
        // Request 1 streams 1s..3s, then launches parallel tools A and B.
        t.output(1000, true);
        t.output(3000, true);
        t.output_from_tool_start(3000);
        t.tool(3000, "a", true);
        t.output_from_tool_start(3010);
        t.tool(3010, "b", true);
        // Response 1's own report arrives while parallel tools A and B are running:
        // neither A nor B may be evicted.
        t.usage_update(
            3050,
            UsageUpdate {
                parent_output: 200,
                report: report(5000, 4000, 200, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        assert_eq!(t.snapshot(10000, true)["state"], "tool");
        assert_eq!(t.snapshot(10000, true)["llmTimeMs"], 3000);

        // Tool A completes at 10s, tool B was backgrounded and never completes.
        t.tool(10000, "a", false);
        // Model starts Request 2 and streams text at 12s: stale tool B is evicted!
        t.output(12000, true);
        // Late stdout delta from backgrounded tool B must NOT re-pause the clock.
        t.tool(13000, "b", true);
        assert_eq!(t.snapshot(14000, true)["state"], "llm");
        t.output(16000, true);
        t.usage_update(
            16000,
            UsageUpdate {
                parent_output: 600,
                report: report(6000, 5000, 400, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_2".into()),
                ..UsageUpdate::default()
            },
        );
        let s = t.snapshot(16000, false);
        // 3s (Req 1) + 4s (Req 2 from 12s..16s) = 7s; 9s tool interval excluded.
        assert_eq!(s["llmTimeMs"], 7000);
        assert_eq!(s["outputTokens"], 600);
        assert_eq!(s["decodeTokens"], 600);
        assert_eq!(s["decodeMs"], 6000);
        // Req 2 began via stale-tool eviction so it must not dilute Req 1's 1s TTFT with 0ms.
        assert_eq!(s["firstTokenRequests"], 1);
        assert_eq!(s["firstTokenMs"], 1000.0);
    }

    #[test]
    fn new_parent_report_evicts_stuck_tool_even_without_streamed_text() {
        let mut t = Tracker::new(0);
        t.output(1000, true);
        t.output(2000, true);
        t.usage_update(
            2000,
            UsageUpdate {
                parent_output: 100,
                report: report(5000, 4000, 100, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        t.tool(2000, "bg", true);
        // Silent Request 2 finishes with a new parent report while "bg" is still open.
        t.usage_update(
            5000,
            UsageUpdate {
                parent_output: 250,
                report: report(6000, 5000, 150, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_2".into()),
                ..UsageUpdate::default()
            },
        );
        // Clock is unfrozen for Request 3!
        assert_eq!(t.snapshot(7000, true)["state"], "llm");
        assert_eq!(t.snapshot(7000, true)["llmTimeMs"], 4000);
    }

    #[test]
    fn non_model_waits_exclude_sleep_and_background_wait_from_model_time() {
        let mut t = Tracker::new(0);
        // Request 1: 1s prefill, 2s stream.
        t.output(1000, true);
        t.output(3000, true);
        t.usage_update(
            3000,
            UsageUpdate {
                parent_output: 200,
                report: report(4000, 3000, 200, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        // 30-minute Codex sleep or Claude nativeBackgroundWait.
        t.wait(3000, "sleep:s1", true);
        t.wait(1_803_000, "sleep:s1", false);
        t.wait(1_803_000, "native-wait:w1", true);
        t.wait(2_403_000, "native-wait:w1", false);
        // Request 2: 1s prefill, 2s stream.
        t.output(2_404_000, true);
        t.output(2_406_000, true);
        t.usage_update(
            2_406_000,
            UsageUpdate {
                parent_output: 400,
                report: report(5000, 4000, 200, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_2".into()),
                ..UsageUpdate::default()
            },
        );
        let s = t.snapshot(2_406_000, false);
        assert_eq!(s["llmTimeMs"], 6000);
        assert_eq!(s["decodeMs"], 4000);
        assert_eq!(s["decodeTokens"], 400);
        assert_eq!(s["decodeTokensPerSecond"], 100.0);
    }

    #[test]
    fn exact_parent_request_count_overrides_tool_boundary_undercount_and_overcount() {
        // Case 1 (undercount): 5 silent/code-mode parent API calls, only 2 tool boundaries.
        let mut under = Tracker::new(0);
        under.output_bytes(1000, true, 400);
        under.output_bytes(2000, true, 400);
        under.usage_update(
            2000,
            UsageUpdate {
                parent_output: 1200,
                parent_uncached_input: Some(5000),
                parent_requests: Some(5),
                report: report(10000, 8000, 200, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("req_5".into()),
                ..UsageUpdate::default()
            },
        );
        let s_under = under.snapshot(2000, false);
        assert_eq!(s_under["llmRequests"], 5);
        assert_eq!(s_under["firstTokenRequests"], 1);
        assert!(
            s_under["firstTokenRequests"].as_u64().unwrap()
                + s_under["burstRequests"].as_u64().unwrap()
                <= s_under["llmRequests"].as_u64().unwrap()
        );

        // Case 2 (overcount): 1 API request spawns 3 sequential sandbox sub-commands.
        let mut over = Tracker::new(0);
        for i in 0..3i64 {
            let base = i * 2000;
            over.output_from_tool_start(base + 100);
            over.tool(base + 100, &format!("cmd_{i}"), true);
            over.tool(base + 1000, &format!("cmd_{i}"), false);
        }
        over.usage_update(
            6100,
            UsageUpdate {
                parent_output: 300,
                parent_uncached_input: Some(1000),
                parent_requests: Some(1),
                report: report(5000, 4000, 300, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("req_1".into()),
                ..UsageUpdate::default()
            },
        );
        let s_over = over.snapshot(6100, false);
        assert_eq!(s_over["llmRequests"], 1);
        assert!(
            s_over["firstTokenRequests"].as_u64().unwrap()
                + s_over["burstRequests"].as_u64().unwrap()
                <= 1
        );
    }

    #[test]
    fn summarized_thinking_does_not_count_hidden_reasoning_in_decode() {
        // Summarized thinking (81 bytes over 558ms for 458 reasoning tokens) followed
        // by a smooth 100 tok/s answer (1200 tokens, 3600 bytes over 12s).
        let mut t = Tracker::new(0);
        t.output_bytes(1000, false, 40);
        t.output_bytes(1558, false, 41);
        for step in 0..=120 {
            t.output_bytes(2000 + step * 100, true, 30);
        }
        t.usage_update(
            14100,
            UsageUpdate {
                parent_output: 1658,
                parent_uncached_input: Some(2000),
                parent_requests: Some(1),
                report: report(10000, 8000, 1658, 458),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        let s = t.snapshot(14100, false);
        assert_eq!(s["decodeTokens"], 1200);
        assert_eq!(s["decodeMs"], 12000);
        assert_eq!(s["decodeTokensPerSecond"], 100.0);

        // Contrast: raw local-model thinking (480 bytes for 120 reasoning tokens) IS timed with decode.
        let mut local = Tracker::new(0);
        for step in 0..=12 {
            local.output_bytes(500 + step * 100, false, 40);
        }
        for step in 0..=12 {
            local.output_bytes(1800 + step * 100, true, 40);
        }
        local.usage_update(
            3100,
            UsageUpdate {
                parent_output: 240,
                parent_uncached_input: Some(2000),
                parent_requests: Some(1),
                report: report(2000, 0, 240, 120),
                scope: Some(ReportScope::Request),
                request_id: Some("local_1".into()),
                ..UsageUpdate::default()
            },
        );
        let sl = local.snapshot(3100, false);
        assert_eq!(sl["decodeTokens"], 240);
        assert_eq!(sl["decodeMs"], 2500);
    }

    #[test]
    fn server_buffered_front_loaded_reply_is_classified_as_burst() {
        // Case 1: Server holds 800 tokens for 9s, flushes 2000 bytes in 100ms, then
        // streams 600 tail bytes over 2.2s (reproduces Claude buffered turns).
        let mut buffered = Tracker::new(0);
        buffered.output_bytes(9000, true, 1000);
        buffered.output_bytes(9100, true, 1000);
        for step in 1..=22 {
            buffered.output_bytes(9100 + step * 100, true, 28);
        }
        buffered.usage_update(
            11400,
            UsageUpdate {
                parent_output: 1092,
                parent_uncached_input: Some(2000),
                parent_requests: Some(1),
                report: report(50000, 48000, 1092, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("buf_1".into()),
                ..UsageUpdate::default()
            },
        );
        let sb = buffered.snapshot(11400, false);
        assert_eq!(sb["burstRequests"], 1);
        assert_eq!(sb["firstTokenRequests"], 0);
        assert_eq!(sb["decodeTokens"], 0);
        assert_eq!(sb["decodeTokensPerSecond"], Value::Null);
        assert_eq!(sb["prefillTokensPerSecond"], Value::Null);

        // Case 2: Entire buffered dump arrives over 398ms after 8.4s wait (reproduces 3efe7fa5).
        let mut dump = Tracker::new(0);
        dump.output_bytes(8405, true, 1500);
        dump.output_bytes(8803, true, 633);
        dump.usage_update(
            8900,
            UsageUpdate {
                parent_output: 912,
                parent_uncached_input: Some(2000),
                parent_requests: Some(1),
                report: report(50000, 48000, 912, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("dump_1".into()),
                ..UsageUpdate::default()
            },
        );
        let sd = dump.snapshot(8900, false);
        assert_eq!(sd["burstRequests"], 1);
        assert_eq!(sd["decodeTokens"], 0);

        // Case 3: Genuine smooth 1000 tok/s fast stream (2800 bytes in 800ms) is NOT a burst.
        let mut fast = Tracker::new(0);
        for step in 0..=8 {
            fast.output_bytes(300 + step * 100, true, 350);
        }
        fast.usage_update(
            1200,
            UsageUpdate {
                parent_output: 800,
                parent_uncached_input: Some(2000),
                parent_requests: Some(1),
                report: report(2000, 0, 800, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("fast_1".into()),
                ..UsageUpdate::default()
            },
        );
        let sf = fast.snapshot(1200, false);
        assert_eq!(sf["burstRequests"], 0);
        assert_eq!(sf["firstTokenRequests"], 1);
        assert_eq!(sf["decodeTokens"], 800);
        assert_eq!(sf["decodeMs"], 800);
        assert_eq!(sf["decodeTokensPerSecond"], 1000.0);
    }

    #[test]
    fn unstreamed_output_mismatch_omits_decode_and_invariants_always_hold() {
        // 100 bytes of visible text streamed over 1s, while report claims 900 output
        // tokens (e.g. unstreamed ACP tool JSON or redacted hidden thinking).
        let mut t = Tracker::new(0);
        t.output_bytes(1000, true, 50);
        t.output_bytes(2000, true, 50);
        t.usage_update(
            2100,
            UsageUpdate {
                parent_output: 900,
                parent_uncached_input: Some(1500),
                parent_requests: Some(1),
                report: report(10000, 8000, 900, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("hidden_1".into()),
                ..UsageUpdate::default()
            },
        );
        let s = t.snapshot(2100, false);
        assert_eq!(s["firstTokenRequests"], 1);
        assert_eq!(s["decodeTokens"], 0);
        assert_eq!(s["decodeMs"], 0);
        assert_eq!(s["decodeTokensPerSecond"], Value::Null);
        // Hard invariants:
        let llm_ms = s["llmTimeMs"].as_i64().unwrap();
        let output_ms = s["outputTimeMs"].as_i64().unwrap();
        let decode_ms = s["decodeMs"].as_i64().unwrap();
        let decode_tokens = s["decodeTokens"].as_u64().unwrap();
        let parent_output = s["outputTokens"].as_u64().unwrap();
        let prefill_tokens = s["prefillTokens"].as_u64().unwrap();
        assert!(output_ms <= llm_ms && llm_ms <= 2100);
        assert!(decode_ms <= llm_ms);
        assert!(decode_tokens <= parent_output);
        assert!(prefill_tokens <= 1500);
    }

    #[test]
    fn request_end_separates_consecutive_responses_without_tool_pause() {
        let mut t = Tracker::new(0);
        // Response 1 streams 1s..2s, ends with no blocking tool (e.g. background launch
        // or text-only reply before a wake), then its usage arrives at 2.1s.
        t.output_bytes(1000, true, 300);
        t.output_bytes(2000, true, 300);
        t.request_end(2000);
        t.usage_update(
            2100,
            UsageUpdate {
                parent_output: 200,
                parent_uncached_input: Some(1000),
                parent_requests: Some(1),
                report: report(5000, 4000, 200, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_1".into()),
                ..UsageUpdate::default()
            },
        );
        // Response 2 starts after 3s of TTFT/hidden thinking (at 5s) and streams 1s..6s.
        t.output_bytes(5000, true, 400);
        t.output_bytes(6000, true, 400);
        t.request_end(6000);
        t.usage_update(
            6100,
            UsageUpdate {
                parent_output: 400,
                parent_uncached_input: Some(2000),
                parent_requests: Some(2),
                report: report(6000, 5000, 200, 0),
                scope: Some(ReportScope::Request),
                request_id: Some("msg_2".into()),
                ..UsageUpdate::default()
            },
        );
        let s = t.snapshot(6100, false);
        assert_eq!(s["llmRequests"], 2);
        assert_eq!(s["firstTokenRequests"], 2);
        assert_eq!(s["firstTokenMs"], 2000.0);
        assert_eq!(s["decodeTokens"], 400);
        assert_eq!(s["decodeMs"], 2000);
        assert_eq!(s["decodeTokensPerSecond"], 200.0);
    }
}
