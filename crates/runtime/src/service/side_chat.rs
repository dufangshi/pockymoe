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
        &self,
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
                    Ok((thread, _, _)) => (thread, "fork"),
                    Err(error) => {
                        tracing::info!(%error, thread = parent_id, "side chat hands the conversation over as text");
                        (self.fork_portable(parent_id, known, None).await?, "handoff")
                    }
                }
            }
        };
        let instruction = side_instruction(&parent);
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
            tx.commit()?;
            Ok(())
        })?;
        if context == "fork" && (input.model.is_some() || input.reasoning_effort.is_some()) {
            if let Err(error) = self
                .update_settings(
                    &thread.id,
                    input.model.clone(),
                    input.reasoning_effort.clone(),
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
            &detail,
            empty,
            count,
            through,
            Some(u32::try_from(count).unwrap_or(u32::MAX)),
        )?;
        let staged = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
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
                source_thread_id: parent_id.into(),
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
fn side_instruction(parent: &ThreadDto) -> String {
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
    )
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
        let text = side_instruction(&parent);
        assert!(text.starts_with(SIDE_INSTRUCTION_START));
        assert!(text.contains("\"Fixlogin\" (p-1)"));
        assert!(!text.contains("\n\n"));
        parent.title = "x".repeat(500);
        assert!(side_instruction(&parent).len() < 600);
    }
}
