//! Side chats: a conversation forked beside a thread to ask about it, listed
//! under that thread rather than on its own (docs/side-chats.md).

use super::*;
use serde::{Deserialize, Serialize};

const SIDE_INSTRUCTION_START: &str = "[Pockymoe side chat]";
/// A side chat's title until its first question names it (`question_title`).
pub(super) const SIDE_TITLE: &str = "Side chat";

/// `POST /api/threads/{id}/side-chats`. Every field is optional: by default the
/// side chat runs on the parent's harness and model.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideChatInput {
    /// Provider of `agent_id` when it names another harness (ACP by default).
    pub provider: Option<Provider>,
    /// Agent key (`codex`, `claude`, `acp:codex`, `deepseek` …).
    pub agent_id: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    /// A quick ask turned into this side chat (docs/quick-ask.md): its
    /// exchanges, oldest first, become the side chat's first turns.
    #[serde(default)]
    pub quick_asks: Vec<crate::quick_ask::QuickExchange>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SideChatCreated {
    pub thread: ThreadDto,
    /// How it knows the parent: `fork` (the harness forked its own session) or
    /// `handoff` (the saved conversation as text, for a harness that could not).
    pub context: &'static str,
    /// The parent's turns it knows: those finished when it was asked.
    pub turns: usize,
}

impl Supervisor {
    /// Forks `parent_id` as a side chat. A running parent is not interrupted:
    /// the side chat knows its finished turns. The parent's own harness forks
    /// its session where it can; otherwise, and for another harness, the saved
    /// conversation is handed over as text (portable history).
    pub async fn create_side_chat(
        self: &Arc<Self>,
        parent_id: &str,
        input: SideChatInput,
    ) -> Result<SideChatCreated> {
        let parent = self.get_thread(parent_id)?;
        ensure!(
            parent.side_of_thread_id.is_none(),
            "conflict: A side chat cannot have side chats of its own"
        );
        self.ensure_thread_profile(&parent)?;
        let turns = self.load_turns_meta(parent_id)?;
        let known = turns
            .iter()
            .position(|turn| turn.status == "inProgress")
            .unwrap_or(turns.len());
        let running = parent.status == "running" || known < turns.len();
        let through = known.checked_sub(1).map(|index| turns[index].id.clone());
        let target = input
            .agent_id
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .filter(|key| Some(*key) != parent.agent_key().as_deref())
            .map(|key| HarnessSwitchInput {
                provider: input.provider.unwrap_or(Provider::Acp),
                agent_id: key.to_string(),
                model: input.model.clone(),
                reasoning_effort: input.reasoning_effort.clone(),
            });
        let same_harness = target.is_none();
        let (thread, context) = match (target, through) {
            (Some(target), _) => (
                self.fork_portable(parent_id, known, Some(target)).await?,
                "handoff",
            ),
            // Nothing to know yet: a new session, as for a new thread.
            (None, None) => (self.fork_portable(parent_id, 0, None).await?, "fork"),
            (None, Some(through)) => {
                let native = if running {
                    self.fork_thread_snapshot(parent_id, "turn", Some(&through), true)
                        .await
                } else {
                    self.fork_thread_snapshot(parent_id, "latest", None, false)
                        .await
                };
                match native {
                    Ok((thread, _, _)) if thread.provider_session_id.is_none() => {
                        (thread, "handoff")
                    }
                    Ok((thread, _, _)) => (thread, "fork"),
                    Err(error) => {
                        tracing::info!(%error, thread = parent_id, "side chat hands the conversation over as text");
                        (self.fork_portable(parent_id, known, None).await?, "handoff")
                    }
                }
            }
        };
        let mut quick_asks: Vec<_> = input
            .quick_asks
            .iter()
            .filter(|e| !e.question.trim().is_empty())
            .cloned()
            .collect();
        quick_asks.drain(
            ..quick_asks
                .len()
                .saturating_sub(crate::quick_ask::MAX_HISTORY),
        );
        let instruction = side_instruction(&parent, &quick_asks);
        let title = SIDE_TITLE;
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "UPDATE threads SET side_of_thread_id=?2, title=?3 WHERE id=?1",
                params![thread.id, parent_id, title],
            )?;
            // Read with its first prompt, like a delegate's role (`take_role`),
            // and carried by a later handoff to another harness.
            tx.execute(
                "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
                params![format!("cli:role:{}", thread.id), instruction],
            )?;
            record_quick_asks(&tx, &thread, &quick_asks)?;
            tx.commit()?;
            Ok(())
        })?;
        if same_harness && (input.model.is_some() || input.reasoning_effort.is_some()) {
            if let Err(error) = self
                .update_settings(
                    &thread.id,
                    input.model.clone(),
                    input.reasoning_effort.clone(),
                    None,
                    None,
                    None,
                    None,
                )
                .await
            {
                // The side chat stands on the parent's model; the picker can retry.
                tracing::warn!(%error, thread = thread.id, "side chat kept the parent's model");
            }
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: parent_id.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"side_chats_changed","sideChatId":thread.id}),
        });
        Ok(SideChatCreated {
            thread: self.get_thread(&thread.id)?,
            context,
            turns: known,
        })
    }

    /// The side chats of a thread, newest activity first.
    pub fn list_side_chats(&self, parent_id: &str) -> Result<Vec<ThreadDto>> {
        self.get_thread(parent_id)?;
        let mut rows = self.db.with(|conn| {
            let sql =
                format!("{THREAD_SELECT} WHERE t.side_of_thread_id=?1 ORDER BY t.updated_at DESC");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map([parent_id], |row| Ok(thread_from_row(row)))?
                .filter_map(|row| row.ok())
                .collect::<Vec<_>>();
            Ok(rows)
        })?;
        for thread in &mut rows {
            self.apply_loaded_flag(thread);
        }
        Ok(rows)
    }

    /// A deleted side chat's session belonged to it alone: remove what the
    /// harness keeps of it on disk (DSH keeps every fork until removed).
    pub(crate) async fn discard_side_chat_store(&self, thread: &ThreadDto) {
        if thread.side_of_thread_id.is_none() {
            return;
        }
        let Some(session) = thread
            .provider_session_id
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let Ok(runtime) = self.runtime(thread.provider) else {
            return;
        };
        if let Err(error) = runtime.discard_session_store(session).await {
            tracing::warn!(%error, thread = thread.id, "side chat's harness session was not removed");
        }
    }

    /// The ids of a thread's side chats, for deleting them with it.
    pub(crate) fn side_chat_ids(&self, parent_id: &str) -> Result<Vec<String>> {
        self.db.with(|conn| {
            let mut stmt = conn.prepare("SELECT id FROM threads WHERE side_of_thread_id=?1")?;
            let ids = stmt
                .query_map([parent_id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
    }

    /// A copy of the first `count` turns with no session of its own: the next
    /// prompt starts one and hands the copied conversation over as text
    /// (`stage_portable_session`), on `target` when given.
    async fn fork_portable(
        &self,
        parent_id: &str,
        count: usize,
        target: Option<HarnessSwitchInput>,
    ) -> Result<ThreadDto> {
        let detail = self.get_thread_detail(parent_id, None).await?;
        let count = count.min(detail.turns.len());
        self.fork_portable_snapshot(&detail, count, target).await
    }

    pub(super) async fn fork_portable_snapshot(
        &self,
        detail: &ThreadDetailDto,
        count: usize,
        target: Option<HarnessSwitchInput>,
    ) -> Result<ThreadDto> {
        ensure!(
            count <= detail.turns.len(),
            "conflict: Fork history changed"
        );
        let through = count
            .checked_sub(1)
            .and_then(|index| detail.turns.get(index))
            .map(|turn| turn.id.clone());
        let empty = crate::actor::StartSessionResult {
            provider_session_id: String::new(),
            model: None,
            reasoning_effort: None,
        };
        let (thread, _, _) = self.persist_forked_thread(
            detail,
            empty,
            count,
            through,
            Some(u32::try_from(count).unwrap_or(u32::MAX)),
        )?;
        let staged = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "UPDATE thread_turns SET status='interrupted', completed_at=COALESCE(completed_at,?1)
                 WHERE thread_id=?2 AND status='recovering'",
                params![now_rfc3339(),thread.id],
            )?;
            tx.execute(
                "UPDATE threads SET provider_session_id=NULL WHERE id=?1",
                [&thread.id],
            )?;
            if count > 0 && target.is_none() {
                handoff::stage_portable_session(&tx, &thread.id, count)?;
            }
            tx.commit()?;
            Ok(())
        });
        if let Err(error) = staged {
            let _ = self.delete_thread(&thread.id);
            return Err(error);
        }
        if let Some(target) = target {
            if let Err(error) = self.switch_thread_harness(&thread.id, target).await {
                let _ = self.delete_thread(&thread.id);
                return Err(error);
            }
        }
        let thread = self.get_thread(&thread.id)?;
        self.host_thread_created(
            &thread,
            crate::host_hooks::ThreadOrigin::Fork {
                source_thread_id: detail.thread.id.clone(),
            },
        )
        .await?;
        Ok(thread)
    }
}

/// A side chat is named after its first question: the words typed, without the
/// quoted passages (`<pockymoe-quotes>`); a bare quote names it by its text.
pub(super) fn question_title(prompt: &str) -> String {
    let (quotes, body) = match prompt.trim_start().strip_prefix("<pockymoe-quotes>") {
        Some(rest) => rest.split_once("</pockymoe-quotes>").unwrap_or(("", rest)),
        None => ("", prompt),
    };
    let mut typed = body.to_string();
    while let Some(start) = typed.find("[QUOTE ") {
        let Some(end) = typed[start..].find(']') else {
            break;
        };
        typed.replace_range(start..start + end + 1, " ");
    }
    if !typed.trim().is_empty() {
        return truncate_title(&typed);
    }
    let quoted = quotes
        .split_once("<quote")
        .and_then(|(_, rest)| rest.split_once('>'))
        .map(|(_, rest)| rest.split("</quote>").next().unwrap_or(rest))
        .unwrap_or_default();
    let title = truncate_title(quoted);
    if title.is_empty() {
        SIDE_TITLE.into()
    } else {
        title
    }
}

/// What the side chat's harness reads before its first prompt, like Codex's
/// side-conversation instruction: answer, explore lightly, leave the work to
/// the thread it came from. Never shown as the person's words.
/// The quick-ask exchanges as finished turns of the side chat, after the
/// turns it knows from its thread.
fn record_quick_asks(
    conn: &Connection,
    thread: &ThreadDto,
    exchanges: &[crate::quick_ask::QuickExchange],
) -> Result<()> {
    let now = now_rfc3339();
    let mut ordinal: i64 = conn.query_row(
        "SELECT COALESCE(MAX(ordinal),0) FROM thread_turns WHERE thread_id=?1",
        [&thread.id],
        |row| row.get(0),
    )?;
    for exchange in exchanges {
        ordinal += 1;
        let turn = Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO thread_turns(id, thread_id, status, model, reasoning_effort, display_prompt, started_at, completed_at, ordinal)
             VALUES (?1,?2,'completed',?3,?4,?5,?6,?6,?7)",
            params![turn, thread.id, thread.model, thread.reasoning_effort, exchange.question.trim(), now, ordinal],
        )?;
        conn.execute(
            "UPDATE thread_turns SET provider=?2,agent_id=?3 WHERE id=?1",
            params![turn, thread.provider.as_str(), thread.agent_id],
        )?;
        upsert_legacy_turn_metadata(
            conn,
            &thread.id,
            &turn,
            thread.model.as_deref(),
            thread.reasoning_effort.as_deref(),
            Some(exchange.question.trim()),
            Some(&now),
            &now,
        )?;
        for (kind, text) in [
            ("userMessage", &exchange.question),
            ("agentMessage", &exchange.answer),
        ] {
            let item = Uuid::new_v4().to_string();
            conn.execute(
                "INSERT INTO thread_history_items(id, thread_id, turn_id, item_id, item_json, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?6)",
                params![
                    Uuid::new_v4().to_string(),
                    thread.id,
                    turn,
                    item,
                    json!({"id":item,"kind":kind,"text":text.trim(),"status":"completed","sourceTurnId":turn}).to_string(),
                    now
                ],
            )?;
        }
    }
    Ok(())
}

fn side_instruction(parent: &ThreadDto, quick_asks: &[crate::quick_ask::QuickExchange]) -> String {
    let title: String = parent
        .title
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    format!(
        "{SIDE_INSTRUCTION_START}\nThis is a side conversation forked from the thread \"{title}\" ({id}) so the person can ask about it. You are not that thread: its work continues there without you. Answer, and explore only lightly (read files, search, run short read-only commands). Do not change files, commit, push, or start long-running work unless the person explicitly asks for it here.",
        title = title.trim(),
        id = parent.id,
    ) + &carried(quick_asks)
}

/// The quick-ask exchanges the side chat continues, for the harness: its
/// session holds only the thread's turns.
fn carried(quick_asks: &[crate::quick_ask::QuickExchange]) -> String {
    if quick_asks.is_empty() {
        return String::new();
    }
    let mut text = String::from(
        "\n\nBefore this side chat the person asked these quick side questions about the thread (shown as its first turns here):",
    );
    for exchange in quick_asks {
        text.push_str(&format!(
            "\n\n<side-question>\n{}\n</side-question>\n<side-answer>\n{}\n</side-answer>",
            exchange.question.trim(),
            exchange.answer.trim()
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fake Claude forks its session; the fake Codex cannot, so its side
    /// chats take the handoff path.
    fn supervisor_for(dir: &std::path::Path, provider: Provider) -> Arc<Supervisor> {
        let mut config = automation::tests::supervisor(&dir.join("base"))
            .config
            .clone();
        config.enabled_providers = vec![provider];
        config.workspace_root = dir.into();
        config.database_url = dir.join("side.sqlite");
        let db = Database::open(&config.database_url).unwrap();
        let s = Arc::new(Supervisor::new(
            config,
            db,
            vec![Arc::new(crate::fake::FakeRuntime::new(provider))],
        ));
        s.spawn_live_item_persister();
        s
    }

    async fn parent(s: &Supervisor, dir: &std::path::Path) -> String {
        let provider = s.config.enabled_providers[0];
        let workspace = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.to_string_lossy().into()),
                git_url: None,
                label: None,
            })
            .unwrap();
        s.create_thread(CreateThreadInput {
            workspace_id: workspace.id,
            title: Some("Login".into()),
            provider: Some(provider),
            agent_id: None,
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap()
        .id
    }

    async fn ask(s: &Supervisor, id: &str, text: &str) {
        s.prompt(
            id,
            SendThreadPromptInput {
                prompt: text.into(),
                client_request_id: None,
                model: None,
                reasoning_effort: None,
                collaboration_mode: None,
                images: Vec::new(),
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_side_chat_forks_beside_its_thread_and_goes_with_it() {
        for (provider, context) in [(Provider::Claude, "fork"), (Provider::Codex, "handoff")] {
            side_chat_round(provider, context).await;
        }
    }

    async fn side_chat_round(provider: Provider, context: &str) {
        let dir = tempfile::tempdir().unwrap();
        let s = supervisor_for(dir.path(), provider);
        let id = parent(&s, dir.path()).await;
        ask(&s, &id, "first").await;
        let created = s
            .create_side_chat(&id, SideChatInput::default())
            .await
            .unwrap();
        let side = created.thread;
        assert_eq!((created.turns, created.context), (1, context));
        assert_eq!(side.side_of_thread_id.as_deref(), Some(id.as_str()));
        assert_eq!(side.title, SIDE_TITLE);
        assert!(side.parent_thread_id.is_none() && side.root_thread_id.is_none());
        assert_eq!(s.get_thread(&id).unwrap().side_chat_count, Some(1));
        let listed = s.list_side_chats(&id).unwrap();
        assert_eq!(listed.iter().map(|t| &t.id).collect::<Vec<_>>(), [&side.id]);
        assert!(s
            .create_side_chat(&side.id, SideChatInput::default())
            .await
            .is_err());

        // The instruction reaches the harness once, before the first prompt only.
        ask(&s, &side.id, "what did it do?").await;
        ask(&s, &side.id, "and then?").await;
        assert_eq!(s.get_thread(&side.id).unwrap().title, "what did it do?");
        let prompts = crate::fake::model_prompts(&side.id);
        assert_eq!(prompts.len(), 2);
        // A handoff's saved conversation comes first, then the instruction.
        assert_eq!(prompts[0].matches(SIDE_INSTRUCTION_START).count(), 1);
        assert_eq!(
            prompts[0].starts_with(SIDE_INSTRUCTION_START),
            context == "fork",
            "{}",
            prompts[0]
        );
        assert!(prompts[0].ends_with("what did it do?"));
        assert_eq!(prompts[1], "and then?");
        let detail = s.get_thread_detail(&side.id, None).await.unwrap();
        assert_eq!(detail.turns.len(), 3);
        let shown = detail.turns[1]
            .items
            .iter()
            .find(|item| item.kind == "userMessage")
            .unwrap();
        assert_eq!(shown.text, "what did it do?");
        assert_eq!(s.get_thread_detail(&id, None).await.unwrap().turns.len(), 1);

        s.delete_thread_releasing(&id).await.unwrap();
        assert!(s.get_thread(&side.id).is_err());
    }

    #[tokio::test]
    async fn a_quick_ask_becomes_a_side_chat_that_shows_and_knows_its_exchanges() {
        let dir = tempfile::tempdir().unwrap();
        let s = supervisor_for(dir.path(), Provider::Claude);
        let id = parent(&s, dir.path()).await;
        ask(&s, &id, "first").await;
        let exchange = |q: &str, a: &str| crate::quick_ask::QuickExchange {
            question: q.into(),
            answer: a.into(),
        };
        let created = s
            .create_side_chat(
                &id,
                SideChatInput {
                    quick_asks: vec![exchange("Which codeword?", "MAPLE38"), exchange("  ", "")],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let side = created.thread.id;
        let detail = s.get_thread_detail(&side, None).await.unwrap();
        assert_eq!(detail.turns.len(), 2);
        let texts: Vec<_> = detail.turns[1]
            .items
            .iter()
            .map(|item| (item.kind.to_string(), item.text.clone()))
            .collect();
        assert_eq!(
            texts,
            [
                ("userMessage".to_string(), "Which codeword?".to_string()),
                ("agentMessage".to_string(), "MAPLE38".to_string())
            ]
        );
        ask(&s, &side, "and why?").await;
        let prompts = crate::fake::model_prompts(&side);
        assert!(prompts[0].contains("<side-question>\nWhich codeword?\n</side-question>"));
        assert!(prompts[0].ends_with("and why?"));
        assert_eq!(s.get_thread_detail(&id, None).await.unwrap().turns.len(), 1);
    }

    #[tokio::test]
    async fn a_running_thread_is_forked_at_its_finished_turns() {
        let dir = tempfile::tempdir().unwrap();
        let s = supervisor_for(dir.path(), Provider::Claude);
        let id = parent(&s, dir.path()).await;
        ask(&s, &id, "first").await;
        // A turn in progress, as a running harness leaves it.
        s.db.with(|c| {
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,ordinal,started_at) VALUES('running-turn',?1,'inProgress',2,'2026-12-05T00:00:00Z')",
                [&id],
            )?;
            c.execute("UPDATE threads SET status='running' WHERE id=?1", [&id])?;
            Ok(())
        })
        .unwrap();
        let created = s
            .create_side_chat(&id, SideChatInput::default())
            .await
            .unwrap();
        assert_eq!(created.turns, 1);
        let detail = s.get_thread_detail(&created.thread.id, None).await.unwrap();
        assert_eq!(detail.turns.len(), 1);
        assert_eq!(detail.turns[0].status, "completed");
        let after = s.get_thread(&id).unwrap();
        assert_eq!(after.status, "running");
        assert_eq!(s.load_turns_meta(&id).unwrap().len(), 2);
    }

    #[test]
    fn a_side_chat_is_named_after_its_question_not_its_quotes() {
        let quoted = "<pockymoe-quotes>\n<quote id=\"1\" from=\"assistant\" turn=\"3\" ref=\"t/i\">\nThe cache is   cold\n</quote>\n</pockymoe-quotes>\n\n";
        assert_eq!(
            question_title(&format!("{quoted}Why is [QUOTE 1] slow?")),
            "Why is slow?"
        );
        assert_eq!(
            question_title(&format!("{quoted}[QUOTE 1]")),
            "The cache is cold"
        );
        assert_eq!(question_title("plain question"), "plain question");
        assert_eq!(question_title(""), SIDE_TITLE);
    }

    #[test]
    fn the_instruction_names_the_parent_and_keeps_to_one_preamble() {
        let mut parent: ThreadDto = serde_json::from_value(json!({
            "id": "p-1", "workspaceId": "w", "provider": "codex", "providerSessionId": null,
            "source": "supervisor", "title": "Fix\nlogin", "model": null, "reasoningEffort": null,
            "collaborationMode": "default", "approvalMode": "guarded", "status": "idle",
            "summaryText": null, "lastError": null, "activeTurnId": null, "isLoaded": false,
            "isPinned": false, "createdAt": "", "updatedAt": "", "lastTurnStartedAt": null,
            "lastTurnCompletedAt": null
        }))
        .unwrap();
        let text = side_instruction(&parent, &[]);
        assert!(text.starts_with(SIDE_INSTRUCTION_START));
        assert!(text.contains("\"Fixlogin\" (p-1)"));
        assert!(!text.contains("\n\n"));
        parent.title = "x".repeat(500);
        assert!(side_instruction(&parent, &[]).len() < 600);
    }
}
