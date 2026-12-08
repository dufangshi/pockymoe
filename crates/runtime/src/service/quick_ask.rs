//! Quick asks (docs/quick-ask.md): side questions answered from a thread's
//! current context, without tools, while the thread may be running. The owner
//! keeps several conversations of them per thread (`quick_ask_conversations`,
//! migration 40) until cleared; they are not part of the thread's history,
//! search or context, and deleting the thread deletes them.
//!
//! An ask runs in the background: `ask` stores the question and returns at
//! once, the answer streams to the owner's pages as `thread.quickAsk.delta`
//! and `thread.quickAsk.updated` events, and the finished answer is stored.
//! Nothing waits on one HTTP request, which a relay would cut off after 30
//! seconds.

use super::*;
use crate::actor::{QuickAnswer, QuickPhase, QuickProgress, QuickStream, QuickUsage};
use crate::quick_ask::QuickExchange;
use anyhow::Context;
use pockymoe_protocol::ThreadEventEnvelope;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::sync::Mutex as StdMutex;
use tokio_util::sync::CancellationToken;

/// The legacy one-shot body (`POST /api/threads/{id}/quick-ask`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskInput {
    pub question: String,
    /// This aside's earlier exchanges, oldest first; the latest
    /// `quick_ask::MAX_HISTORY` are replayed after the thread's context.
    #[serde(default)]
    pub history: Vec<QuickExchange>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskResult {
    #[serde(flatten)]
    pub answer: QuickAnswer,
    pub agent_id: Option<String>,
    pub model: Option<String>,
    /// The thread was running a turn when asked.
    pub parent_running: bool,
    pub seconds: f64,
}

/// A question to ask in a conversation.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskQuestion {
    /// What the person typed.
    pub text: String,
    /// The question as sent: the quoted passage and the text. Defaults to the text.
    #[serde(default)]
    pub question: Option<String>,
    /// The passage asked about, kept for display (`PromptQuote` of the Web).
    #[serde(default)]
    pub quote: Option<Value>,
}

/// `POST /api/threads/{id}/quick-asks`: a new conversation, with its first
/// question when one is given.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskConversationInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub ask: Option<QuickAskQuestion>,
}

/// What answered and what it cost, shown in each answer's footer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskMeta {
    /// The harness (`claude`, `codex`, `deepseek`, `acp:claude`, ...).
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The saved upstream connection that served the model; none is the
    /// harness's own account.
    pub upstream: Option<String>,
    pub method: Option<String>,
    pub usage: Option<QuickUsageDto>,
    pub refused_tools: u32,
    pub parent_running: bool,
    /// From the question to the end of the answer.
    pub seconds: Option<f64>,
    /// From the question to the model being asked (process start, session load, fork).
    pub ready_seconds: Option<f64>,
    /// From the question to the first text of the answer.
    pub first_text_seconds: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuickUsageDto {
    pub requests: u32,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
}

impl From<&QuickUsage> for QuickUsageDto {
    fn from(u: &QuickUsage) -> Self {
        Self {
            requests: u.requests,
            input_tokens: u.input_tokens,
            cached_input_tokens: u.cached_input_tokens,
            cache_write_input_tokens: u.cache_write_input_tokens,
            output_tokens: u.output_tokens,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskExchangeDto {
    pub id: String,
    pub conversation_id: String,
    pub seq: i64,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote: Option<Value>,
    pub question: String,
    /// The answer so far while answering, then the whole answer.
    pub answer: String,
    /// `answering`, `answered`, `failed` or `stopped`.
    pub status: String,
    /// While answering: `starting`, `thinking` or `writing`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// While answering: the last `thread.quickAsk.delta` sequence in `answer`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_class: Option<String>,
    pub meta: QuickAskMeta,
    pub created_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskConversationDto {
    pub id: String,
    pub title: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub exchanges: Vec<QuickAskExchangeDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickAskListDto {
    pub conversations: Vec<QuickAskConversationDto>,
}

/// The answers being written now, by exchange id.
#[derive(Default)]
pub(crate) struct QuickAskRuns {
    runs: StdMutex<HashMap<String, Run>>,
}

struct Run {
    thread_id: String,
    cancel: CancellationToken,
    answer: String,
    phase: QuickPhase,
    seq: u64,
}

impl QuickAskRuns {
    fn live(&self, exchange: &str) -> Option<(String, QuickPhase, u64)> {
        self.runs
            .lock()
            .unwrap()
            .get(exchange)
            .map(|run| (run.answer.clone(), run.phase, run.seq))
    }
    /// Registers an answer before its row says `answering`, so no reader
    /// takes the row for one a restart cut off.
    fn register(&self, exchange: &str, thread_id: &str) -> CancellationToken {
        let cancel = CancellationToken::new();
        self.runs.lock().unwrap().insert(
            exchange.to_owned(),
            Run {
                thread_id: thread_id.to_owned(),
                cancel: cancel.clone(),
                answer: String::new(),
                phase: QuickPhase::Starting,
                seq: 0,
            },
        );
        cancel
    }
    fn forget(&self, exchange: &str) {
        self.runs.lock().unwrap().remove(exchange);
    }
    fn cancel(&self, exchange: &str) -> bool {
        self.runs
            .lock()
            .unwrap()
            .get(exchange)
            .map(|run| run.cancel.cancel())
            .is_some()
    }
    /// Stops every answer being written beside a thread (it is being deleted).
    pub(crate) fn cancel_thread(&self, thread_id: &str) {
        for run in self.runs.lock().unwrap().values() {
            if run.thread_id == thread_id {
                run.cancel.cancel();
            }
        }
    }
}

/// Text that arrives this soon after the last piece goes out together.
const DELTA_BATCH: std::time::Duration = std::time::Duration::from_millis(60);
/// A title is short.
const MAX_TITLE_CHARS: usize = 80;
/// A question is one message; the thread's own prompts are bounded similarly.
const MAX_QUESTION_BYTES: usize = 64 * 1024;

const EXCHANGE_COLUMNS: &str = "id, conversation_id, seq, text, quote, question, answer, status, error, error_class, meta, created_at, finished_at";

fn exchange_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QuickAskExchangeDto> {
    let quote: Option<String> = row.get(4)?;
    let meta: Option<String> = row.get(10)?;
    Ok(QuickAskExchangeDto {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        seq: row.get(2)?,
        text: row.get(3)?,
        quote: quote.and_then(|q| serde_json::from_str(&q).ok()),
        question: row.get(5)?,
        answer: row.get(6)?,
        status: row.get(7)?,
        phase: None,
        stream_seq: None,
        error: row.get(8)?,
        error_class: row.get(9)?,
        meta: meta
            .and_then(|m| serde_json::from_str(&m).ok())
            .unwrap_or_default(),
        created_at: row.get(11)?,
        finished_at: row.get(12)?,
    })
}

fn clean_title(title: Option<&str>) -> Option<String> {
    title
        .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|t| !t.is_empty())
        .map(|t| t.chars().take(MAX_TITLE_CHARS).collect())
}

fn seconds(since: std::time::Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 100.0).round() / 100.0
}

impl Supervisor {
    /// The legacy one-shot quick ask: waits for the answer and stores nothing.
    pub async fn quick_ask(&self, thread_id: &str, input: QuickAskInput) -> Result<QuickAskResult> {
        let question = input.question.trim();
        ensure!(!question.is_empty(), "invalid_request: question is empty");
        let thread = self.get_thread(thread_id)?;
        let started = std::time::Instant::now();
        let prompt = crate::quick_ask::prompt(question, &input.history);
        let (stream, mut progress) = QuickStream::new(CancellationToken::new());
        let drain = tokio::spawn(async move { while progress.recv().await.is_some() {} });
        let answer = self.ask_harness(&thread, &prompt, stream).await;
        drain.abort();
        Ok(QuickAskResult {
            answer: answer?,
            agent_id: thread.agent_key(),
            model: thread.model.clone(),
            parent_running: thread.status == "running",
            seconds: seconds(started),
        })
    }

    /// Loads the session where the harness needs it loaded, checks the
    /// harness offers quick asks, and asks.
    async fn ask_harness(
        &self,
        thread: &ThreadDto,
        prompt: &str,
        stream: QuickStream,
    ) -> Result<QuickAnswer> {
        self.ensure_thread_profile(thread)?;
        let session = thread
            .provider_session_id
            .clone()
            .filter(|s| !s.is_empty())
            .context("unsupported_quick_ask: the thread has no harness session yet")?;
        let cwd = self
            .session_cwd(thread)
            .context("unsupported_quick_ask: the thread has no working directory")?;
        let runtime = self.runtime(thread.provider)?.clone();
        let agent = thread.agent_key();
        // Codex samples its loaded session and DSH forks through the loaded
        // session's bridge: load them as a turn would. Claude reads the
        // session's file in a process of its own.
        let loading = std::time::Instant::now();
        let session = if matches!(agent.as_deref(), Some("codex" | "deepseek"))
            && !runtime.session_loaded(&session)
        {
            let loaded = self
                .resume_thread_session(thread, &session, Some(&cwd), HarnessLoadReason::Turn)
                .await
                .context("the thread's session could not be loaded")?;
            tracing::info!(
                thread_id = %thread.id,
                load_ms = loading.elapsed().as_millis() as u64,
                "quick ask loaded the thread's session"
            );
            loaded
        } else {
            session
        };
        let offered = runtime
            .session_capabilities(thread.agent_id.as_deref(), &session)
            .await?
            .effective_capabilities
            .is_some_and(|caps| caps.controls.quick_ask);
        ensure!(
            offered,
            "unsupported_quick_ask: this thread's harness has no quick ask"
        );
        self.with_thread_profile(
            Some(&thread.id),
            runtime.quick_ask(
                &session,
                &cwd,
                thread_session_settings(thread),
                prompt,
                stream,
            ),
        )
        .await
    }

    /// The owner's quick ask conversations beside a thread, oldest first.
    pub fn list_quick_asks(&self, thread_id: &str) -> Result<QuickAskListDto> {
        self.get_thread(thread_id)?;
        let (conversations, mut exchanges) = self.db.with(|conn| {
            let conversations = conn
                .prepare(
                    "SELECT id, title, created_at, updated_at FROM quick_ask_conversations
                     WHERE thread_id=?1 ORDER BY created_at, rowid",
                )?
                .query_map([thread_id], |row| {
                    Ok(QuickAskConversationDto {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        exchanges: Vec::new(),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let exchanges = conn
                .prepare(&format!(
                    "SELECT {} FROM quick_ask_exchanges e WHERE conversation_id IN
                       (SELECT id FROM quick_ask_conversations WHERE thread_id=?1)
                     ORDER BY conversation_id, seq",
                    EXCHANGE_COLUMNS
                        .split(", ")
                        .map(|c| format!("e.{c}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))?
                .query_map([thread_id], exchange_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((conversations, exchanges))
        })?;
        for exchange in &mut exchanges {
            self.overlay_live(exchange)?;
        }
        let mut conversations = conversations;
        for conversation in &mut conversations {
            conversation.exchanges = exchanges
                .iter()
                .filter(|e| e.conversation_id == conversation.id)
                .cloned()
                .collect();
        }
        Ok(QuickAskListDto { conversations })
    }

    /// An answering exchange shows what has been written so far. One that no
    /// run holds was cut off by a restart.
    fn overlay_live(&self, exchange: &mut QuickAskExchangeDto) -> Result<()> {
        if exchange.status != "answering" {
            return Ok(());
        }
        if let Some((answer, phase, seq)) = self.quick_asks.live(&exchange.id) {
            exchange.answer = answer;
            exchange.phase = Some(phase.as_str().into());
            exchange.stream_seq = Some(seq);
            return Ok(());
        }
        let error = "The Supervisor restarted before the answer finished.";
        let now = now_rfc3339();
        self.db.with(|conn| {
            conn.execute(
                "UPDATE quick_ask_exchanges SET status='failed', error=?2, error_class='interrupted',
                   finished_at=?3 WHERE id=?1 AND status='answering'",
                params![exchange.id, error, now],
            )?;
            Ok(())
        })?;
        exchange.status = "failed".into();
        exchange.error = Some(error.into());
        exchange.error_class = Some("interrupted".into());
        exchange.finished_at = Some(now);
        Ok(())
    }

    fn quick_ask_conversation(
        &self,
        thread_id: &str,
        conversation_id: &str,
    ) -> Result<QuickAskConversationDto> {
        self.list_quick_asks(thread_id)?
            .conversations
            .into_iter()
            .find(|c| c.id == conversation_id)
            .context("quick ask conversation not found")
    }

    /// A new conversation, asking its first question when one is given.
    pub fn create_quick_ask_conversation(
        self: &Arc<Self>,
        thread_id: &str,
        input: QuickAskConversationInput,
    ) -> Result<QuickAskConversationDto> {
        self.get_thread(thread_id)?;
        if let Some(ask) = &input.ask {
            validate_question(ask)?;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_rfc3339();
        self.db.with(|conn| {
            conn.execute(
                "INSERT INTO quick_ask_conversations(id, thread_id, title, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?4)",
                params![id, thread_id, clean_title(input.title.as_deref()), now],
            )?;
            Ok(())
        })?;
        if let Some(ask) = input.ask {
            self.ask_quick(thread_id, &id, ask)?;
        } else {
            self.emit_quick_ask_change(thread_id, Some(&id), "conversation");
        }
        self.quick_ask_conversation(thread_id, &id)
    }

    pub fn rename_quick_ask_conversation(
        &self,
        thread_id: &str,
        conversation_id: &str,
        title: Option<&str>,
    ) -> Result<QuickAskConversationDto> {
        let changed = self.db.with(|conn| {
            Ok(conn.execute(
                "UPDATE quick_ask_conversations SET title=?3, updated_at=?4 WHERE id=?1 AND thread_id=?2",
                params![conversation_id, thread_id, clean_title(title), now_rfc3339()],
            )?)
        })?;
        ensure!(changed == 1, "quick ask conversation not found");
        self.emit_quick_ask_change(thread_id, Some(conversation_id), "conversation");
        self.quick_ask_conversation(thread_id, conversation_id)
    }

    /// Deletes one conversation, or all of the thread's when `conversation_id`
    /// is none. Answers being written stop.
    pub fn delete_quick_asks(&self, thread_id: &str, conversation_id: Option<&str>) -> Result<()> {
        self.get_thread(thread_id)?;
        let running: Vec<String> = self.db.with(|conn| {
            let ids = conn
                .prepare(
                    "SELECT e.id FROM quick_ask_exchanges e JOIN quick_ask_conversations c
                       ON c.id = e.conversation_id
                     WHERE c.thread_id=?1 AND (?2 IS NULL OR c.id=?2) AND e.status='answering'",
                )?
                .query_map(params![thread_id, conversation_id], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            let removed = conn.execute(
                "DELETE FROM quick_ask_conversations WHERE thread_id=?1 AND (?2 IS NULL OR id=?2)",
                params![thread_id, conversation_id],
            )?;
            ensure!(
                conversation_id.is_none() || removed == 1,
                "quick ask conversation not found"
            );
            Ok(ids)
        })?;
        for id in running {
            self.quick_asks.cancel(&id);
        }
        self.emit_quick_ask_change(
            thread_id,
            conversation_id,
            if conversation_id.is_some() {
                "removed"
            } else {
                "cleared"
            },
        );
        Ok(())
    }

    /// Asks a question in a conversation and returns at once; the answer
    /// streams as events and is stored when done. One answer at a time per
    /// conversation, as a follow-up replays the answers before it.
    pub fn ask_quick(
        self: &Arc<Self>,
        thread_id: &str,
        conversation_id: &str,
        input: QuickAskQuestion,
    ) -> Result<QuickAskExchangeDto> {
        validate_question(&input)?;
        let thread = self.get_thread(thread_id)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let question = input
            .question
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .unwrap_or(input.text.trim())
            .to_owned();
        let meta = self.quick_ask_meta(&thread);
        let cancel = self.quick_asks.register(&id, thread_id);
        let stored = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let owner: Option<String> = tx
                .query_row(
                    "SELECT thread_id FROM quick_ask_conversations WHERE id=?1",
                    [conversation_id],
                    |row| row.get(0),
                )
                .optional()?;
            ensure!(
                owner.as_deref() == Some(thread_id),
                "quick ask conversation not found"
            );
            let busy: i64 = tx.query_row(
                "SELECT COUNT(*) FROM quick_ask_exchanges WHERE conversation_id=?1 AND status='answering'",
                [conversation_id],
                |row| row.get(0),
            )?;
            ensure!(
                busy == 0 || !self.conversation_running(&tx, conversation_id)?,
                "conflict: this aside is still answering; stop it or wait"
            );
            let seq: i64 = tx.query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM quick_ask_exchanges WHERE conversation_id=?1",
                [conversation_id],
                |row| row.get(0),
            )?;
            tx.execute(
                "INSERT INTO quick_ask_exchanges(id, conversation_id, seq, text, quote, question,
                   status, meta, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'answering', ?7, ?8)",
                params![
                    id,
                    conversation_id,
                    seq,
                    input.text.trim(),
                    input.quote.as_ref().map(Value::to_string),
                    question,
                    serde_json::to_string(&meta)?,
                    now
                ],
            )?;
            tx.execute(
                "UPDATE quick_ask_conversations SET updated_at=?2 WHERE id=?1",
                params![conversation_id, now],
            )?;
            tx.commit()?;
            Ok(())
        });
        if let Err(error) = stored {
            self.quick_asks.forget(&id);
            return Err(error);
        }
        self.start_quick_ask(thread, conversation_id, &id, cancel)
    }

    /// Asks a failed or stopped question again, in its place.
    pub fn retry_quick_ask(
        self: &Arc<Self>,
        thread_id: &str,
        conversation_id: &str,
        exchange_id: &str,
    ) -> Result<QuickAskExchangeDto> {
        let thread = self.get_thread(thread_id)?;
        let meta = self.quick_ask_meta(&thread);
        if self.quick_asks.live(exchange_id).is_some() {
            anyhow::bail!("conflict: this aside is still answering; stop it or wait");
        }
        let cancel = self.quick_asks.register(exchange_id, thread_id);
        let changed = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            // The retried row is not `answering` yet, so only another answer counts.
            ensure!(
                !self.conversation_running(&tx, conversation_id)?,
                "conflict: this aside is still answering; stop it or wait"
            );
            let changed = tx.execute(
                "UPDATE quick_ask_exchanges SET status='answering', answer='', error=NULL,
                   error_class=NULL, finished_at=NULL, meta=?4
                 WHERE id=?1 AND conversation_id=?2 AND status IN ('failed', 'stopped')
                   AND conversation_id IN (SELECT id FROM quick_ask_conversations WHERE thread_id=?3)",
                params![exchange_id, conversation_id, thread_id, serde_json::to_string(&meta)?],
            )?;
            tx.commit()?;
            Ok(changed)
        });
        if !matches!(changed, Ok(1)) {
            self.quick_asks.forget(exchange_id);
            changed?;
            anyhow::bail!("quick ask not found");
        }
        self.start_quick_ask(thread, conversation_id, exchange_id, cancel)
    }

    /// Stops an answer being written; what was written stays.
    pub fn stop_quick_ask(
        &self,
        thread_id: &str,
        conversation_id: &str,
        exchange_id: &str,
    ) -> Result<()> {
        let exchange = self
            .quick_ask_conversation(thread_id, conversation_id)?
            .exchanges
            .into_iter()
            .find(|e| e.id == exchange_id)
            .context("quick ask not found")?;
        if exchange.status == "answering" {
            self.quick_asks.cancel(exchange_id);
        }
        Ok(())
    }

    /// Whether a conversation has an answer being written by a live run
    /// (an `answering` row without one was cut off by a restart).
    fn conversation_running(
        &self,
        conn: &rusqlite::Connection,
        conversation_id: &str,
    ) -> Result<bool> {
        let ids = conn
            .prepare(
                "SELECT id FROM quick_ask_exchanges WHERE conversation_id=?1 AND status='answering'",
            )?
            .query_map([conversation_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids.iter().any(|id| self.quick_asks.live(id).is_some()))
    }

    /// What will answer: the thread's harness, model and effort, and the
    /// saved upstream connection behind it. A conversation uses the thread's;
    /// another model would not read the thread's cached prompt.
    fn quick_ask_meta(&self, thread: &ThreadDto) -> QuickAskMeta {
        let harness = thread.agent_key();
        let (model, upstream) = crate::quick_ask::model_and_upstream(
            &crate::upstreams::directory(&self.config.database_url),
            harness.as_deref(),
            thread.model.as_deref(),
        );
        QuickAskMeta {
            harness,
            model,
            effort: thread.reasoning_effort.clone().filter(|e| !e.is_empty()),
            upstream,
            parent_running: thread.status == "running",
            ..Default::default()
        }
    }

    fn start_quick_ask(
        self: &Arc<Self>,
        thread: ThreadDto,
        conversation_id: &str,
        exchange_id: &str,
        cancel: CancellationToken,
    ) -> Result<QuickAskExchangeDto> {
        let exchanges = match self.quick_ask_conversation(&thread.id, conversation_id) {
            Ok(conversation) => conversation.exchanges,
            Err(error) => {
                self.quick_asks.forget(exchange_id);
                return Err(error);
            }
        };
        let Some(position) = exchanges.iter().position(|e| e.id == exchange_id) else {
            self.quick_asks.forget(exchange_id);
            anyhow::bail!("quick ask not found");
        };
        let history: Vec<QuickExchange> = exchanges[..position]
            .iter()
            .filter(|e| e.status == "answered" && !e.answer.trim().is_empty())
            .map(|e| QuickExchange {
                question: e.question.clone(),
                answer: e.answer.clone(),
            })
            .collect();
        let prompt = crate::quick_ask::prompt(&exchanges[position].question, &history);
        let mut exchange = exchanges[position].clone();
        exchange.phase = Some(QuickPhase::Starting.as_str().into());
        exchange.stream_seq = Some(0);
        self.emit_quick_exchange(&thread.id, &exchange);
        let supervisor = self.clone();
        let conversation = conversation_id.to_owned();
        let id = exchange_id.to_owned();
        tokio::spawn(async move {
            supervisor
                .run_quick_ask(thread, conversation, id, prompt, cancel)
                .await;
        });
        Ok(exchange)
    }

    async fn run_quick_ask(
        self: Arc<Self>,
        thread: ThreadDto,
        conversation_id: String,
        exchange_id: String,
        prompt: String,
        cancel: CancellationToken,
    ) {
        let started = std::time::Instant::now();
        let (stream, mut progress) = QuickStream::new(cancel.clone());
        let ask = self.ask_harness(&thread, &prompt, stream);
        tokio::pin!(ask);
        let mut ready: Option<f64> = None;
        let mut first_text: Option<f64> = None;
        let mut pending = String::new();
        let mut flush_at: Option<tokio::time::Instant> = None;
        let result = loop {
            let flush = async {
                match flush_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                result = &mut ask => break result,
                Some(item) = progress.recv() => match item {
                    QuickProgress::Phase(phase) => {
                        self.flush_quick_text(&thread.id, &conversation_id, &exchange_id, &mut pending);
                        flush_at = None;
                        if phase == QuickPhase::Thinking && ready.is_none() {
                            ready = Some(seconds(started));
                        }
                        self.set_quick_phase(&thread.id, &conversation_id, &exchange_id, phase);
                    }
                    QuickProgress::Text(text) => {
                        first_text.get_or_insert_with(|| seconds(started));
                        pending.push_str(&text);
                        flush_at.get_or_insert_with(|| tokio::time::Instant::now() + DELTA_BATCH);
                    }
                },
                () = flush => {
                    self.flush_quick_text(&thread.id, &conversation_id, &exchange_id, &mut pending);
                    flush_at = None;
                }
            }
        };
        // Text the harness sent just before it finished.
        while let Ok(item) = progress.try_recv() {
            if let QuickProgress::Text(text) = item {
                pending.push_str(&text);
            }
        }
        self.flush_quick_text(&thread.id, &conversation_id, &exchange_id, &mut pending);
        let streamed = self
            .quick_asks
            .runs
            .lock()
            .unwrap()
            .remove(&exchange_id)
            .map(|run| run.answer)
            .unwrap_or_default();
        let mut meta = self.quick_ask_meta(&thread);
        meta.seconds = Some(seconds(started));
        meta.ready_seconds = ready;
        meta.first_text_seconds = first_text;
        let (status, answer, error, class) = match &result {
            Ok(answer) => {
                meta.method = Some(answer.method.clone());
                meta.usage = Some((&answer.usage).into());
                meta.refused_tools = answer.refused_tools;
                if let Some(model) = &answer.model {
                    meta.model = Some(model.clone());
                }
                let text = if answer.answer.trim().is_empty() {
                    streamed.trim().to_owned()
                } else {
                    answer.answer.trim().to_owned()
                };
                ("answered", text, None, None)
            }
            Err(_) if cancel.is_cancelled() => ("stopped", streamed.trim().to_owned(), None, None),
            Err(error) => {
                let (class, reason) = crate::quick_ask::failure(error);
                (
                    "failed",
                    streamed.trim().to_owned(),
                    Some(reason),
                    Some(class),
                )
            }
        };
        let usage = meta.usage.clone().unwrap_or_default();
        match class {
            None => tracing::info!(
                thread_id = %thread.id,
                exchange_id = %exchange_id,
                harness = meta.harness.as_deref().unwrap_or(""),
                model = meta.model.as_deref().unwrap_or(""),
                upstream = meta.upstream.as_deref().unwrap_or(""),
                method = meta.method.as_deref().unwrap_or(""),
                status,
                parent_running = meta.parent_running,
                ready_ms = ready.map(|s| (s * 1000.0) as u64),
                first_text_ms = first_text.map(|s| (s * 1000.0) as u64),
                total_ms = started.elapsed().as_millis() as u64,
                input_tokens = usage.input_tokens,
                cached_tokens = usage.cached_input_tokens,
                output_tokens = usage.output_tokens,
                refused_tools = meta.refused_tools,
                "quick ask finished"
            ),
            Some(class) => tracing::warn!(
                thread_id = %thread.id,
                exchange_id = %exchange_id,
                harness = meta.harness.as_deref().unwrap_or(""),
                model = meta.model.as_deref().unwrap_or(""),
                upstream = meta.upstream.as_deref().unwrap_or(""),
                error_class = class,
                error = error.as_deref().map(|e| e.chars().take(300).collect::<String>()).unwrap_or_default(),
                ready_ms = ready.map(|s| (s * 1000.0) as u64),
                total_ms = started.elapsed().as_millis() as u64,
                "quick ask failed"
            ),
        }
        let now = now_rfc3339();
        let stored = self.db.with(|conn| {
            Ok(conn.execute(
                "UPDATE quick_ask_exchanges SET status=?2, answer=?3, error=?4, error_class=?5,
                   meta=?6, finished_at=?7 WHERE id=?1",
                params![
                    exchange_id,
                    status,
                    answer,
                    error,
                    class,
                    serde_json::to_string(&meta).unwrap_or_default(),
                    now
                ],
            )?)
        });
        match stored {
            // Deleted while it answered: nothing to show.
            Ok(0) => {}
            Ok(_) => {
                if let Ok(conversation) = self.quick_ask_conversation(&thread.id, &conversation_id)
                {
                    if let Some(exchange) =
                        conversation.exchanges.iter().find(|e| e.id == exchange_id)
                    {
                        self.emit_quick_exchange(&thread.id, exchange);
                    }
                }
            }
            Err(error) => tracing::warn!(%error, "quick ask answer could not be stored"),
        }
    }

    fn set_quick_phase(
        &self,
        thread_id: &str,
        conversation_id: &str,
        exchange_id: &str,
        phase: QuickPhase,
    ) {
        let changed = self
            .quick_asks
            .runs
            .lock()
            .unwrap()
            .get_mut(exchange_id)
            .is_some_and(|run| std::mem::replace(&mut run.phase, phase) != phase);
        if changed {
            if let Ok(conversation) = self.quick_ask_conversation(thread_id, conversation_id) {
                if let Some(exchange) = conversation.exchanges.iter().find(|e| e.id == exchange_id)
                {
                    self.emit_quick_exchange(thread_id, exchange);
                }
            }
        }
    }

    fn flush_quick_text(
        &self,
        thread_id: &str,
        conversation_id: &str,
        exchange_id: &str,
        pending: &mut String,
    ) {
        if pending.is_empty() {
            return;
        }
        let delta = std::mem::take(pending);
        let seq = {
            let mut runs = self.quick_asks.runs.lock().unwrap();
            let Some(run) = runs.get_mut(exchange_id) else {
                return;
            };
            run.answer.push_str(&delta);
            run.seq += 1;
            run.seq
        };
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadQuickAskDelta,
            thread_id: thread_id.into(),
            timestamp: now_rfc3339(),
            payload: json!({
                "conversationId": conversation_id,
                "exchangeId": exchange_id,
                "seq": seq,
                "delta": delta,
            }),
        });
    }

    fn emit_quick_exchange(&self, thread_id: &str, exchange: &QuickAskExchangeDto) {
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadQuickAskUpdated,
            thread_id: thread_id.into(),
            timestamp: now_rfc3339(),
            payload: json!({
                "reason": "exchange",
                "conversationId": exchange.conversation_id,
                "exchange": exchange,
            }),
        });
    }

    /// Conversations were added, renamed or removed: pages read the list again.
    fn emit_quick_ask_change(&self, thread_id: &str, conversation_id: Option<&str>, reason: &str) {
        self.bus.emit(ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadQuickAskUpdated,
            thread_id: thread_id.into(),
            timestamp: now_rfc3339(),
            payload: json!({ "reason": reason, "conversationId": conversation_id }),
        });
    }
}

fn validate_question(input: &QuickAskQuestion) -> Result<()> {
    ensure!(
        !input.text.trim().is_empty(),
        "invalid_request: question is empty"
    );
    ensure!(
        input.text.len() + input.question.as_deref().map_or(0, str::len) <= MAX_QUESTION_BYTES,
        "invalid_request: the question is too long"
    );
    ensure!(
        input
            .quote
            .as_ref()
            .is_none_or(|q| q.to_string().len() <= MAX_QUESTION_BYTES),
        "invalid_request: the quoted passage is too long"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn supervisor(dir: &std::path::Path) -> Arc<Supervisor> {
        let mut config = crate::service::automation::tests::supervisor(&dir.join("base"))
            .config
            .clone();
        config.enabled_providers = vec![Provider::Claude];
        config.workspace_root = dir.into();
        config.database_url = dir.join("quick.sqlite");
        let db = Database::open(&config.database_url).unwrap();
        let s = Arc::new(Supervisor::new(
            config,
            db,
            vec![Arc::new(crate::fake::FakeRuntime::new(Provider::Claude))],
        ));
        s.spawn_live_item_persister();
        s
    }

    async fn thread(s: &Supervisor, dir: &std::path::Path) -> String {
        let workspace = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.to_string_lossy().into()),
                git_url: None,
                label: None,
            })
            .unwrap();
        let id = s
            .create_thread(CreateThreadInput {
                workspace_id: workspace.id,
                title: Some("Login".into()),
                provider: Some(Provider::Claude),
                agent_id: None,
                model: "ios-e2e-stream".into(),
                reasoning_effort: Some("high".into()),
                approval_mode: "yolo".into(),
                parent_thread_id: None,
            })
            .await
            .unwrap()
            .id;
        s.prompt(
            &id,
            SendThreadPromptInput {
                prompt: "first".into(),
                client_request_id: None,
                model: None,
                reasoning_effort: None,
                collaboration_mode: None,
                images: Vec::new(),
            },
        )
        .await
        .unwrap();
        id
    }

    fn question(text: &str) -> QuickAskQuestion {
        QuickAskQuestion {
            text: text.into(),
            ..Default::default()
        }
    }

    /// The exchange once it is no longer answering.
    async fn settled(s: &Supervisor, thread: &str, exchange: &str) -> QuickAskExchangeDto {
        for _ in 0..400 {
            let found = s
                .list_quick_asks(thread)
                .unwrap()
                .conversations
                .into_iter()
                .flat_map(|c| c.exchanges)
                .find(|e| e.id == exchange)
                .unwrap();
            if found.status != "answering" {
                return found;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the quick ask did not finish");
    }

    #[tokio::test]
    async fn an_aside_streams_is_kept_with_its_model_and_goes_with_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        let s = supervisor(dir.path());
        let id = thread(&s, dir.path()).await;
        let mut events = s.bus.subscribe();
        let created = s
            .create_quick_ask_conversation(
                &id,
                QuickAskConversationInput {
                    title: None,
                    ask: Some(QuickAskQuestion {
                        text: "why retries?".into(),
                        question: Some("> the passage\n\nwhy retries?".into()),
                        quote: Some(json!({"text":"the passage"})),
                    }),
                },
            )
            .unwrap();
        assert_eq!(created.exchanges.len(), 1);
        let first = &created.exchanges[0];
        assert_eq!(first.status, "answering");
        assert_eq!(first.meta.model.as_deref(), Some("ios-e2e-stream"));
        assert_eq!(first.meta.effort.as_deref(), Some("high"));
        let done = settled(&s, &id, &first.id).await;
        assert_eq!(done.status, "answered");
        assert_eq!(
            done.answer,
            "Aside: > the passage\n\nwhy retries?"
                .rsplit("\n\n")
                .next()
                .map(|q| format!("Aside: {q}"))
                .unwrap()
        );
        assert_eq!(done.quote, Some(json!({"text":"the passage"})));
        assert_eq!(done.meta.method.as_deref(), Some("fake-quick-ask"));
        assert_eq!(done.meta.usage.as_ref().unwrap().cached_input_tokens, 1000);
        assert!(done.meta.ready_seconds.is_some() && done.meta.first_text_seconds.is_some());

        // The answer streamed in order as deltas, then the stored exchange.
        let mut streamed = String::new();
        let mut last_seq = 0;
        let mut finished = false;
        while let Ok(event) = events.try_recv() {
            match event.event_type.as_str() {
                "thread.quickAsk.delta" => {
                    let seq = event.payload["seq"].as_u64().unwrap();
                    assert_eq!(seq, last_seq + 1);
                    last_seq = seq;
                    streamed.push_str(event.payload["delta"].as_str().unwrap());
                }
                "thread.quickAsk.updated" if event.payload["exchange"]["status"] == "answered" => {
                    finished = true;
                }
                _ => {}
            }
        }
        assert_eq!(streamed, done.answer);
        assert!(finished);

        // A follow-up replays the answered exchange; the thread is untouched.
        let follow = s
            .ask_quick(&id, &created.id, question("and then?"))
            .unwrap();
        settled(&s, &id, &follow.id).await;
        let detail = s.get_thread_detail(&id, None).await.unwrap();
        assert_eq!(detail.turns.len(), 1);
        assert!(!serde_json::to_string(&detail)
            .unwrap()
            .contains("why retries?"));

        // Kept per thread until cleared; deleting the thread deletes them.
        let second = s
            .create_quick_ask_conversation(&id, QuickAskConversationInput::default())
            .unwrap();
        s.rename_quick_ask_conversation(&id, &second.id, Some("  Plan   B "))
            .unwrap();
        let listed = s.list_quick_asks(&id).unwrap().conversations;
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].exchanges.len(), 2);
        assert_eq!(listed[1].title.as_deref(), Some("Plan B"));
        s.delete_quick_asks(&id, Some(&second.id)).unwrap();
        assert_eq!(s.list_quick_asks(&id).unwrap().conversations.len(), 1);
        s.delete_thread_releasing(&id).await.unwrap();
        let left: i64 =
            s.db.with(|c| {
                Ok(c.query_row("SELECT COUNT(*) FROM quick_ask_exchanges", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn stop_keeps_what_was_written_and_a_failure_keeps_its_reason() {
        let dir = tempfile::tempdir().unwrap();
        let s = supervisor(dir.path());
        let id = thread(&s, dir.path()).await;
        let conversation = s
            .create_quick_ask_conversation(&id, QuickAskConversationInput::default())
            .unwrap()
            .id;
        let slow = s
            .ask_quick(&id, &conversation, question("[slow] tell me everything"))
            .unwrap();
        // One answer at a time per conversation.
        let busy = s
            .ask_quick(&id, &conversation, question("next"))
            .unwrap_err();
        assert!(busy.to_string().starts_with("conflict: "), "{busy}");
        for _ in 0..200 {
            let answer = s
                .quick_asks
                .live(&slow.id)
                .map(|(answer, _, _)| answer)
                .unwrap_or_default();
            if !answer.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        s.stop_quick_ask(&id, &conversation, &slow.id).unwrap();
        let stopped = settled(&s, &id, &slow.id).await;
        assert_eq!(stopped.status, "stopped");
        assert!(stopped.answer.starts_with("Aside:"), "{}", stopped.answer);
        assert!(stopped.answer.len() < "Aside: [slow] tell me everything".len());

        let failed = s
            .ask_quick(&id, &conversation, question("[fail] now"))
            .unwrap();
        let failed = settled(&s, &id, &failed.id).await;
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.error_class.as_deref(), Some("model"));
        assert_eq!(
            failed.error.as_deref(),
            Some("API Error: 529 overloaded (fake)")
        );
        // Retry asks it again in its place.
        let again = s.retry_quick_ask(&id, &conversation, &failed.id).unwrap();
        assert_eq!(
            (again.id.as_str(), again.status.as_str()),
            (failed.id.as_str(), "answering")
        );
        assert_eq!(settled(&s, &id, &failed.id).await.status, "failed");
    }

    #[tokio::test]
    async fn an_answer_cut_off_by_a_restart_reads_as_failed() {
        let dir = tempfile::tempdir().unwrap();
        let s = supervisor(dir.path());
        let id = thread(&s, dir.path()).await;
        let conversation = s
            .create_quick_ask_conversation(&id, QuickAskConversationInput::default())
            .unwrap()
            .id;
        s.db.with(|c| {
            c.execute(
                "INSERT INTO quick_ask_exchanges(id, conversation_id, seq, text, question, status, created_at)
                 VALUES('lost', ?1, 1, 'q', 'q', 'answering', '2026-12-08T00:00:00Z')",
                [&conversation],
            )?;
            Ok(())
        })
        .unwrap();
        let lost = settled(&s, &id, "lost").await;
        assert_eq!(lost.error_class.as_deref(), Some("interrupted"));
        // The conversation is not stuck: it takes a new question.
        let next = s
            .ask_quick(&id, &conversation, question("still there?"))
            .unwrap();
        assert_eq!(settled(&s, &id, &next.id).await.status, "answered");
    }
}
