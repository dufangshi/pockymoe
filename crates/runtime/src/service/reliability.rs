use super::*;
use crate::actor::ExecutionState;
use sha2::{Digest, Sha256};

/// Seconds to wait after each try to confirm a lost turn: a harness that cannot
/// start now may start later, and one that never does is left to its reader.
const LOST_TURN_RETRIES: [u64; 3] = [60, 600, 0];

/// Tries per lost thread: how many, and when the next is due.
#[derive(Default)]
struct LostTurnTries(HashMap<String, (usize, tokio::time::Instant)>);

impl Supervisor {
    /// Acknowledge receipt only after the complete submission has committed. The
    /// inbox also covers preflight failures and a crash before a turn is started.
    pub async fn accept_prompt(&self, id: &str, input: &SendThreadPromptInput) -> Result<()> {
        self.accept_prompt_from(id, input, None).await
    }

    /// `sender` names someone other than the device owner, from the request's
    /// verified identity; the prompt's history item carries it.
    pub async fn accept_prompt_from(
        &self,
        id: &str,
        input: &SendThreadPromptInput,
        sender: Option<&pockymoe_protocol::MessageSenderDto>,
    ) -> Result<()> {
        self.save_prompt(id, input, sender).await.map(|_| ())
    }

    /// The id of the queued prompt. A receipt that was already accepted keeps
    /// its first row, so the id then names nothing.
    pub(crate) async fn save_prompt(
        &self,
        id: &str,
        input: &SendThreadPromptInput,
        sender: Option<&pockymoe_protocol::MessageSenderDto>,
    ) -> Result<String> {
        self.prepare_thread_prompt(id).await?;
        let thread = self.get_thread(id)?;
        self.ensure_prompt_allowed(&thread)?;
        self.observe_execution(id).await?;
        let raw = serde_json::to_string(input)?;
        let fingerprint = hex::encode(Sha256::digest(raw.as_bytes()));
        let pending_id = Uuid::new_v4().to_string();
        let request_key = input
            .client_request_id
            .as_deref()
            .map(|request| format!("prompt-receipt:{id}:{request}"));
        if input
            .client_request_id
            .as_ref()
            .is_some_and(|id| id.len() > 200)
        {
            bail!("clientRequestId is too long");
        }
        let now = now_rfc3339();
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            if let Some(key) = &request_key {
                if let Some(previous) = tx.query_row("SELECT value FROM kv WHERE key=?1", [key], |r| r.get::<_,String>(0)).optional()? {
                    if previous != fingerprint { bail!("conflict: clientRequestId was already used for another prompt"); }
                    return Ok(());
                }
                tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2)", params![key,fingerprint])?;
            }
            tx.execute(
                "INSERT INTO thread_pending_steers(id,thread_id,turn_id,client_request_id,display_prompt,submitted_prompt,delivery,created_at,updated_at,payload_json)
                 VALUES(?1,?2,?3,?4,?5,?5,'continuation',?6,?6,?7)",
                params![pending_id,id,thread.active_turn_id.as_deref().unwrap_or(""),input.client_request_id,input.prompt,now,raw],
            )?;
            if let Some(sender) = sender {
                tx.execute(
                    "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,?2)",
                    params![thread_summary::prompt_sender_key(&pending_id), serde_json::to_string(sender)?],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        self.notify_interaction();
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated, thread_id: id.into(), timestamp: now,
            payload: json!({"reason":"pending_steer_updated","pendingSteers":self.load_steers(id)?}),
        });
        Ok(pending_id)
    }

    pub fn dispatch_inbox(self: &Arc<Self>, id: String) {
        let state = self.clone();
        tokio::spawn(async move {
            if let Err(error) = state.drain_steers(&id).await {
                // The durable row survives. Do not silently drop it or retry a
                // potentially delivered prompt; expose the failure to the user.
                let message = format!("Message saved, but delivery could not start: {error}");
                let _ = state.db.with(|conn| {
                    conn.execute(
                        "UPDATE threads SET last_error=?1 WHERE id=?2",
                        params![message, id],
                    )?;
                    Ok(())
                });
                state.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
                    event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                    thread_id: id,
                    timestamp: now_rfc3339(),
                    payload: json!({"lastError":message}),
                });
            }
        });
    }

    pub async fn observe_execution(&self, id: &str) -> Result<()> {
        let Some(turn_id) = self
            .live
            .lock()
            .await
            .get(id)
            .filter(|turn| !turn.cancel.is_cancelled())
            .map(|turn| turn.turn_id.clone())
        else {
            return Ok(());
        };
        let thread = self.get_thread(id)?;
        let Some(session) = thread.provider_session_id.as_deref() else {
            return Ok(());
        };
        let observed = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            self.runtime(thread.provider)?.execution_state(session),
        )
        .await
        .unwrap_or(ExecutionState::Unknown);
        let live = self.live.lock().await;
        let Some(owned) = live
            .get(id)
            .filter(|turn| turn.turn_id == turn_id && !turn.cancel.is_cancelled())
        else {
            return Ok(());
        };
        let current = self.get_thread(id)?;
        if current.provider_session_id != thread.provider_session_id {
            return Ok(());
        }
        let status = match observed {
            ExecutionState::Running { turn_id } if turn_id == owned.turn_id => "running",
            ExecutionState::Unknown => "recovering",
            // Idle while admission/settlement is finishing is not a completion
            // event. Only the prompt response is allowed to finish a turn.
            _ => return Ok(()),
        };
        let turn_status = if status == "running" {
            "inProgress"
        } else {
            "recovering"
        };
        let error = (status == "recovering").then_some(
            "Backend status is unconfirmed. Messages are saved and will wait for reconnection.",
        );
        if current.status == status {
            return Ok(());
        }
        let changed = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            if tx.execute("UPDATE thread_turns SET status=?1,error=?2 WHERE id=?3 AND thread_id=?4 AND status IN ('inProgress','recovering') AND completed_at IS NULL", params![turn_status,error,owned.turn_id,id])? == 0 {
                return Ok(false);
            }
            tx.execute("UPDATE threads SET status=?1,last_error=?2,updated_at=?3 WHERE id=?4",params![status,error,now_rfc3339(),id])?;
            tx.commit()?;
            Ok(true)
        })?;
        if !changed {
            return Ok(());
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: id.into(),
            timestamp: now_rfc3339(),
            payload: json!({"status":status,"turnId":owned.turn_id,"lastError":error}),
        });
        Ok(())
    }

    pub fn spawn_inbox_recovery(self: &Arc<Self>) {
        if self
            .update_draining
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let ids = self.db.with(|conn| {
            let mut stmt = conn.prepare("SELECT DISTINCT p.thread_id FROM thread_pending_steers p JOIN threads t ON t.id=p.thread_id WHERE p.delivery='continuation' AND t.status NOT IN ('running','recovering')")?;
            let ids = stmt.query_map([], |r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        });
        if let Ok(ids) = ids {
            for id in ids {
                self.dispatch_inbox(id);
            }
        }
    }

    pub fn spawn_execution_observer(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
            loop {
                tick.tick().await;
                let Some(state) = weak.upgrade() else {
                    break;
                };
                let ids: Vec<_> = state.live.lock().await.keys().cloned().collect();
                for id in ids {
                    if let Err(error) = state.observe_execution(&id).await {
                        tracing::warn!(%id,%error,"backend state reconciliation failed");
                    }
                }
                if let Err(error) = state.refresh_generation_speeds() {
                    tracing::warn!(%error, "generation speed refresh failed");
                }
                state.observe_claude_scheduled_history().await;
            }
        });
    }

    /// Finds out by itself how a lost turn ended, so that a list never waits for
    /// somebody to open the thread (docs/execution-reliability.md).
    pub fn spawn_lost_turn_confirmation(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            let mut tries = LostTurnTries::default();
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let Some(state) = weak.upgrade() else {
                    break;
                };
                if let Err(error) = state.confirm_lost_turns(&mut tries).await {
                    tracing::warn!(%error, "could not look for lost turns");
                }
            }
        });
    }

    /// One pass over the `recovering` threads, one at a time: each may start a
    /// harness. A thread that an update continues is left to that recovery.
    async fn confirm_lost_turns(self: &Arc<Self>, tries: &mut LostTurnTries) -> Result<()> {
        let lost: Vec<(String, bool)> = self.db.with(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, closed_at IS NOT NULL FROM threads t WHERE status='recovering'
                 AND NOT EXISTS(SELECT 1 FROM thread_pending_steers WHERE thread_id=t.id AND delivery='update-resume')
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })?;
        tries
            .0
            .retain(|id, _| lost.iter().any(|(lost, _)| lost == id));
        for (id, closed) in lost {
            if self
                .update_draining
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            if self.live.lock().await.contains_key(&id) || self.integration_thread_paused(&id) {
                continue;
            }
            let now = tokio::time::Instant::now();
            let (count, due) = tries.0.get(&id).copied().unwrap_or((0, now));
            if count >= LOST_TURN_RETRIES.len() || now < due {
                continue;
            }
            let wait = std::time::Duration::from_secs(LOST_TURN_RETRIES[count]);
            let confirmed = if closed && self.settle_closed_execution(&id).await? {
                Ok(())
            } else {
                self.resume_thread(&id).await.map(|_| ())
            };
            tries
                .0
                .insert(id.clone(), (count + 1, tokio::time::Instant::now() + wait));
            if let Err(error) = confirmed {
                tracing::info!(thread_id = %id, %error, "a lost turn is still unconfirmed");
            }
        }
        Ok(())
    }

    /// Closing a thread ended its harness, so its lost turn cannot be running.
    async fn settle_closed_execution(&self, id: &str) -> Result<bool> {
        let live = self.live.lock().await;
        let thread = self.get_thread(id)?;
        if live.contains_key(id)
            || thread.closed_at.is_none()
            || thread.status != "recovering"
            || match thread.provider_session_id.as_deref() {
                Some(session) => self.runtime(thread.provider)?.session_loaded(session),
                None => false,
            }
        {
            return Ok(false);
        }
        self.settle_as_interrupted(id)
    }

    fn settle_as_interrupted(&self, id: &str) -> Result<bool> {
        let turn_id = self.interruptible_turn_id(id)?;
        if self.reconcile_stale_turns(Some(id), true)? == 0 {
            return Ok(false);
        }
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: id.into(),
            timestamp: now_rfc3339(),
            payload: json!({"status":"interrupted","turnId":turn_id,"lastError":null}),
        });
        Ok(true)
    }

    /// Reconnecting settles an unconfirmed turn without its original completion
    /// response. It does not resend that prompt.
    pub(super) async fn settle_reconnected_execution(&self, id: &str) -> Result<()> {
        let live = self.live.lock().await;
        if live.contains_key(id) {
            return Ok(());
        }
        let thread = self.get_thread(id)?;
        if thread.status != "recovering" {
            return Ok(());
        }
        let Some(session) = thread.provider_session_id.as_deref() else {
            return Ok(());
        };
        let turn_id = self.interruptible_turn_id(id)?;
        drop(live);
        if tokio::time::timeout(
            std::time::Duration::from_secs(3),
            self.runtime(thread.provider)?.execution_state(session),
        )
        .await
        .ok()
            != Some(ExecutionState::Idle)
        {
            return Ok(());
        }
        let live = self.live.lock().await;
        let current = self.get_thread(id)?;
        if live.contains_key(id)
            || current.status != "recovering"
            || current.provider_session_id != thread.provider_session_id
            || self.interruptible_turn_id(id)? != turn_id
        {
            return Ok(());
        }
        self.settle_as_interrupted(id)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeRuntime;

    async fn fixture() -> (tempfile::TempDir, Arc<Supervisor>, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut config = crate::config::RuntimeConfig::from_env().unwrap();
        config.database_url = dir.path().join("test.sqlite");
        config.workspace_root = dir.path().into();
        config.fake_runtime = true;
        config.relay_server_url = None;
        config.relay_agent_token = None;
        let state = Arc::new(Supervisor::new(
            config.clone(),
            Database::open(&config.database_url).unwrap(),
            vec![Arc::new(FakeRuntime::new(Provider::Codex))],
        ));
        let workspace = state
            .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into_owned()),
                git_url: None,
                label: None,
            })
            .unwrap()
            .id;
        let input = json!({"workspaceId":workspace,"model":"m","approvalMode":"yolo"});
        let thread = state
            .create_thread(serde_json::from_value(input).unwrap())
            .await
            .unwrap()
            .id;
        state
            .db
            .with(|conn| {
                conn.execute(
                    "INSERT INTO thread_turns(id,thread_id,status,started_at,ordinal)
                     VALUES('lost',?1,'recovering',?2,1)",
                    params![thread, now_rfc3339()],
                )?;
                conn.execute(
                    "UPDATE threads SET status='recovering',last_error='lost' WHERE id=?1",
                    [&thread],
                )?;
                Ok(())
            })
            .unwrap();
        (dir, state, thread)
    }

    #[tokio::test]
    async fn a_lost_turn_is_confirmed_without_anyone_opening_the_thread() {
        let (_dir, state, id) = fixture().await;
        let mut events = state.bus.subscribe();
        let mut tries = LostTurnTries::default();
        state.confirm_lost_turns(&mut tries).await.unwrap();
        let thread = state.get_thread(&id).unwrap();
        assert_eq!(thread.status, "interrupted");
        assert!(thread.last_error.is_none());
        let mut told = false;
        while let Ok(event) = events.try_recv() {
            told |= event.payload["status"] == "interrupted" && event.payload["turnId"] == "lost";
        }
        assert!(told, "pages learn it without reading the list again");
    }

    #[tokio::test]
    async fn a_closed_thread_is_settled_without_starting_its_harness() {
        let (_dir, state, id) = fixture().await;
        state
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE threads SET closed_at=?2,provider_session_id='gone' WHERE id=?1",
                    params![id, now_rfc3339()],
                )?;
                Ok(())
            })
            .unwrap();
        state
            .confirm_lost_turns(&mut LostTurnTries::default())
            .await
            .unwrap();
        let thread = state.get_thread(&id).unwrap();
        assert_eq!(thread.status, "interrupted");
        assert!(!state
            .runtime(thread.provider)
            .unwrap()
            .session_loaded("gone"));
        assert!(thread.closed_at.is_some());
    }

    #[tokio::test]
    async fn an_update_continues_its_own_thread_and_a_refused_try_waits() {
        let (_dir, state, id) = fixture().await;
        let marker =
            |sql: &'static str| state.db.with(|conn| Ok(conn.execute(sql, [&id])?)).unwrap();
        marker("INSERT INTO thread_pending_steers(id,thread_id,turn_id,display_prompt,submitted_prompt,delivery,created_at,updated_at) VALUES('u',?1,'lost','p','p','update-resume','2026-12-28','2026-12-28')");
        let mut tries = LostTurnTries::default();
        state.confirm_lost_turns(&mut tries).await.unwrap();
        assert_eq!(state.get_thread(&id).unwrap().status, "recovering");
        assert!(tries.0.is_empty());
        marker("DELETE FROM thread_pending_steers WHERE thread_id=?1");
        let later = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
        tries.0.insert(id.clone(), (1, later));
        state.confirm_lost_turns(&mut tries).await.unwrap();
        assert_eq!(state.get_thread(&id).unwrap().status, "recovering");
        tries.0.insert(id.clone(), (LOST_TURN_RETRIES.len(), later));
        state.confirm_lost_turns(&mut tries).await.unwrap();
        assert_eq!(state.get_thread(&id).unwrap().status, "recovering");
    }
}
