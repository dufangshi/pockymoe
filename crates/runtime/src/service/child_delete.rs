use super::*;
use crate::interaction::{finish_notification, remote, RemoteSender};
use anyhow::ensure;
use pockymoe_protocol::ThreadEventEnvelope;

/// The direct parent that asks for the deletion.
#[derive(Clone, Copy)]
pub(crate) enum Parent<'a> {
    Local(&'a str),
    /// On another device; its identity was verified by the transport.
    Remote(&'a RemoteSender),
}

impl Supervisor {
    /// Delete one direct child only. Admission/completion and the DB transaction
    /// serialize the check with new work; no subtree or force-delete variant.
    pub async fn delete_child_thread(&self, parent: &str, id: &str) -> Result<Value> {
        Uuid::parse_str(parent)?;
        self.delete_child(Parent::Local(parent), id).await
    }

    pub(crate) async fn delete_child(&self, parent: Parent<'_>, id: &str) -> Result<Value> {
        Uuid::parse_str(id)?;
        let live = self.live.lock().await;
        ensure!(
            !live.contains_key(id),
            "conflict: child is still running; wait for it to finish"
        );
        self.db.with(|conn| validate(conn, parent, id))?;
        let thread = self.get_thread(id)?;
        self.host_before_delete(id)?;
        if let Some(session) = thread.provider_session_id.as_deref() {
            let runtime = self.runtime(thread.provider)?;
            let loaded = runtime
                .loaded_sessions()
                .await
                .iter()
                .any(|loaded| session_ids_match(&loaded.session_id, session));
            if loaded {
                runtime.release_session(session).await?;
                self.emit_released(id, crate::actor::ReleaseReason::Deleted);
            }
        }
        let now = now_rfc3339();
        let root = super::thread_delete::off_worker(|| {
            self.db.with(|conn| {
                let tx = conn.unchecked_transaction()?;
                // A send may have queued work while the harness was shutting down.
                // Recheck inside the delete transaction and preserve that work.
                let root = validate(&tx, parent, id)?;
                // Deliver any already-terminal completion before deleting its transcript.
                // Parent mailbox results remain available after helper cleanup.
                let turns = {
                    let mut stmt =
                        tx.prepare("SELECT id,status FROM thread_turns WHERE thread_id=?1")?;
                    let rows = stmt
                        .query_map([id], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                        })?
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    rows
                };
                for (turn, status) in turns {
                    finish_notification(&tx, id, &turn, &status, &now)?;
                    tx.execute(
                        "DELETE FROM kv WHERE key=?1",
                        [format!("turn-process:{turn}")],
                    )?;
                }
                tx.execute(
                    "DELETE FROM kv WHERE key GLOB ?1 OR key GLOB ?2 OR key GLOB ?3",
                    params![
                        format!("cli:inbox:{id}:*"),
                        format!("cli:request:{id}:*"),
                        format!("prompt-receipt:{id}:*")
                    ],
                )?;
                // The history goes to the deletion job.
                super::thread_delete::queue_thread_deletion(&tx, id)?;
                tx.commit()?;
                Ok(root)
            })
        })?;
        self.continue_thread_deletion(id);
        self.revoke_cli_thread_token(id);
        self.claude_history.forget(id);
        self.context_steps.remove(id);
        drop(live);
        let parent = match parent {
            Parent::Local(parent) => Some(parent),
            Parent::Remote(_) => None,
        };
        for thread_id in [parent, root.as_deref()]
            .into_iter()
            .flatten()
            .collect::<HashSet<_>>()
        {
            self.bus.emit(ThreadEventEnvelope {
                event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
                thread_id: thread_id.into(),
                timestamp: now.clone(),
                payload: json!({"reason":"child_deleted","deletedThreadId":id}),
            });
        }
        Ok(json!({"threadId":id,"parentThreadId":parent,"deleted":true}))
    }
}

fn validate(conn: &Connection, parent: Parent<'_>, id: &str) -> Result<Option<String>> {
    if let Parent::Local(parent) = parent {
        let parent_exists = conn
            .query_row("SELECT 1 FROM threads WHERE id=?1", [parent], |_| Ok(()))
            .optional()?
            .is_some();
        ensure!(parent_exists, "parent thread not found");
    }
    let (owner, status, root): (Option<String>, String, Option<String>) = conn
        .query_row(
            "SELECT parent_thread_id,status,root_thread_id FROM threads WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("child thread not found"))?;
    match parent {
        Parent::Local(parent) => ensure!(
            owner.as_deref() == Some(parent),
            "forbidden: only your own direct child may be deleted"
        ),
        Parent::Remote(sender) => remote::ensure_remote_parent(conn, sender, id)?,
    }
    ensure!(
        matches!(
            status.as_str(),
            "idle" | "completed" | "failed" | "interrupted"
        ),
        "conflict: child is running or recovering; wait for confirmed completion"
    );
    let pending: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM thread_pending_steers WHERE thread_id=?1) OR EXISTS(SELECT 1 FROM thread_turns WHERE thread_id=?1 AND status IN ('inProgress','recovering'))", [id], |r| r.get(0))?;
    ensure!(
        !pending,
        "conflict: child has active or queued work; finish or cancel it first"
    );
    let descendants: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM threads WHERE parent_thread_id=?1)",
        [id],
        |r| r.get(0),
    )?;
    ensure!(
        !descendants && !remote::has_remote_children(conn, id)?,
        "conflict: child still owns child threads; clean them up from their own parent first"
    );
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor::{
        AgentRuntime, EventBus, LoadedSession, ReleaseScope, SharedRuntime, StartSessionInput,
        StartSessionResult, StartTurnInput,
    };
    use crate::fake::FakeRuntime;
    use async_trait::async_trait;
    use chrono::Utc;
    use pockymoe_protocol::{
        AgentBackendDto, AgentBackendInstallationDto, AgentBackendManagementSchemaDto,
        AgentCapabilitySnapshotDto, AgentProviderCapabilitiesDto, AgentRuntimeStatusDto,
        CreateWorkspaceInput, HarnessLoadReason, ModelOptionDto, Provider, ThreadHistoryItemDto,
    };
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio_util::sync::CancellationToken;

    struct StrictReleaseRuntime {
        provider: Provider,
        loaded: StdMutex<HashSet<String>>,
        released: StdMutex<Vec<String>>,
    }

    impl StrictReleaseRuntime {
        fn new(provider: Provider) -> Self {
            Self {
                provider,
                loaded: StdMutex::new(HashSet::new()),
                released: StdMutex::new(Vec::new()),
            }
        }
        fn mark_loaded(&self, session_id: &str) {
            self.loaded.lock().unwrap().insert(session_id.into());
        }
        fn released_sessions(&self) -> Vec<String> {
            self.released.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl AgentRuntime for StrictReleaseRuntime {
        fn provider(&self) -> Provider {
            self.provider
        }
        fn descriptor(&self) -> AgentBackendDto {
            let caps = AgentProviderCapabilitiesDto::conversational();
            AgentBackendDto {
                provider: self.provider,
                display_name: format!("Strict {}", self.provider.as_str()),
                description: "Test runtime".into(),
                enabled: true,
                is_default: self.provider == Provider::Codex,
                status: AgentRuntimeStatusDto {
                    state: "ready".into(),
                    transport: "none".into(),
                    last_started_at: None,
                    last_error: None,
                    restart_count: 0,
                },
                capabilities: caps,
                management_schema: AgentBackendManagementSchemaDto::default(),
                installation: AgentBackendInstallationDto {
                    package_name: None,
                    installed: true,
                    installed_version: Some("test".into()),
                    latest_version: None,
                    install_command: None,
                    update_command: None,
                    busy: false,
                    last_error: None,
                },
            }
        }
        async fn start(&self) -> Result<()> {
            Ok(())
        }
        async fn list_models(
            &self,
            _agent_id: Option<&str>,
            _cwd: Option<&str>,
        ) -> Result<Vec<ModelOptionDto>> {
            Ok(vec![])
        }
        async fn list_agents(&self) -> Result<Vec<ModelOptionDto>> {
            Ok(vec![])
        }
        async fn capabilities(&self, agent_id: Option<&str>) -> Result<AgentCapabilitySnapshotDto> {
            Ok(AgentCapabilitySnapshotDto {
                provider: self.provider,
                agent_id: agent_id.unwrap_or(self.provider.as_str()).into(),
                availability: "ready".into(),
                effective_capabilities: Some(AgentProviderCapabilitiesDto::conversational()),
                toolbox_items: vec![],
                negotiated: None,
            })
        }
        async fn start_session(&self, _input: StartSessionInput) -> Result<StartSessionResult> {
            anyhow::bail!("unused in test")
        }
        async fn resume_session(
            &self,
            _session_id: &str,
            _cwd: Option<&str>,
            _settings: crate::actor::SessionSettings,
        ) -> Result<StartSessionResult> {
            anyhow::bail!("unused in test")
        }
        async fn start_turn(
            &self,
            _input: StartTurnInput,
            _bus: EventBus,
            _cancel: CancellationToken,
        ) -> Result<Vec<ThreadHistoryItemDto>> {
            anyhow::bail!("unused in test")
        }
        async fn interrupt(&self, _session_id: &str, _turn_id: &str) -> Result<()> {
            Ok(())
        }
        async fn respond_permission(
            &self,
            _request_id: &str,
            _allow: bool,
            _answer: Option<&str>,
        ) -> Result<()> {
            Ok(())
        }
        async fn loaded_sessions(&self) -> Vec<LoadedSession> {
            let now = Utc::now();
            self.loaded
                .lock()
                .unwrap()
                .iter()
                .map(|session_id| LoadedSession {
                    session_id: session_id.clone(),
                    thread_id: None,
                    process_id: "proc-1".into(),
                    root_pid: None,
                    load_reason: HarnessLoadReason::Other,
                    requested_at: now,
                    loaded_at: now,
                    last_activity_at: now,
                    prompted: true,
                    baseline: vec![],
                    busy: vec![],
                })
                .collect()
        }
        async fn release_session(&self, session_id: &str) -> Result<()> {
            // Mirrors the old native runtime failure if called on an unloaded session.
            if !self.loaded.lock().unwrap().remove(session_id) {
                anyhow::bail!("session is not loaded: {session_id}");
            }
            self.released.lock().unwrap().push(session_id.into());
            Ok(())
        }
        async fn release_loaded(
            &self,
            session_id: &str,
            _scope: ReleaseScope,
            _process_id: Option<&str>,
        ) -> Result<Vec<LoadedSession>> {
            if !self.loaded.lock().unwrap().remove(session_id) {
                return Ok(vec![]);
            }
            self.released.lock().unwrap().push(session_id.into());
            Ok(vec![])
        }
    }

    fn test_config(dir: &std::path::Path) -> RuntimeConfig {
        RuntimeConfig {
            treer_enabled: false,
            host_mode: Default::default(),
            mode: pockymoe_protocol::Mode::Local,
            host: "127.0.0.1".into(),
            port: 0,
            workspace_root: dir.into(),
            database_url: dir.join("db.sqlite"),
            app_name: "test".into(),
            app_version: "test".into(),
            environment: "test".into(),
            auth_required: false,
            admin_username: None,
            admin_password: None,
            session_secret: None,
            relay_server_url: None,
            web_origin: None,
            relay_agent_token: None,
            enabled_providers: vec![Provider::Codex, Provider::Claude],
            acp_command: None,
            acp_startup_timeout_ms: 1000,
            fake_runtime: true,
            supervisor_restart_strategy: Default::default(),
        }
    }

    fn insert_thread(
        s: &Supervisor,
        ws_id: &str,
        provider: &str,
        parent: Option<&str>,
        session_id: &str,
        status: &str,
    ) -> String {
        let id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let root = parent.unwrap_or(&id);
        let depth = if parent.is_some() { 1 } else { 0 };
        s.db.with(|conn| {
            conn.execute(
                "INSERT INTO threads(id,workspace_id,title,provider,agent_id,harness_protocol,provider_session_id,model,approval_mode,status,parent_thread_id,root_thread_id,lineage_depth,created_at,updated_at)
                 VALUES (?1,?2,'t',?3,?3,'native',?4,'m','yolo',?5,?6,?7,?8,?9,?9)",
                params![id, ws_id, provider, session_id, status, parent, root, depth, now],
            )?;
            let turn_id = Uuid::new_v4().to_string();
            let turn_status = if status == "running" {
                "inProgress"
            } else {
                "completed"
            };
            conn.execute(
                "INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES (?1,?2,?3,1)",
                params![turn_id, id, turn_status],
            )?;
            let item = json!({"id":"msg-1","kind":"agentMessage","text":"done"});
            conn.execute(
                "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                 VALUES (?1,?2,?3,'msg-1',?4,?5,?5)",
                params![Uuid::new_v4().to_string(), id, turn_id, item.to_string(), now],
            )?;
            Ok(())
        })
        .unwrap();
        id
    }

    fn row_counts(s: &Supervisor, thread_id: &str) -> (i64, i64, i64) {
        s.db.with(|conn| {
            let t: i64 = conn.query_row(
                "SELECT count(*) FROM threads WHERE id=?1",
                [thread_id],
                |r| r.get(0),
            )?;
            let turns: i64 = conn.query_row(
                "SELECT count(*) FROM thread_turns WHERE thread_id=?1",
                [thread_id],
                |r| r.get(0),
            )?;
            let items: i64 = conn.query_row(
                "SELECT count(*) FROM thread_history_items WHERE thread_id=?1",
                [thread_id],
                |r| r.get(0),
            )?;
            Ok((t, turns, items))
        })
        .unwrap()
    }

    #[tokio::test]
    async fn delete_child_skips_unloaded_releases_loaded_and_refuses_running_for_codex_and_claude()
    {
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        let db = Database::open(&config.database_url).unwrap();
        let codex = Arc::new(StrictReleaseRuntime::new(Provider::Codex));
        let claude = Arc::new(StrictReleaseRuntime::new(Provider::Claude));
        let runtimes: Vec<SharedRuntime> = vec![codex.clone(), claude.clone()];
        let s = Arc::new(Supervisor::new(config, db, runtimes));
        let ws = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into()),
                git_url: None,
                label: Some("ws".into()),
            })
            .unwrap();
        let parent = insert_thread(&s, &ws.id, "codex", None, "codex::parent", "idle");

        for (provider_name, runtime) in [("codex", &codex), ("claude", &claude)] {
            // 1. Unloaded finished child: deleted without calling release_session.
            let unloaded_session = format!("{provider_name}::unloaded");
            let unloaded = insert_thread(
                &s,
                &ws.id,
                provider_name,
                Some(&parent),
                &unloaded_session,
                "completed",
            );
            let mut events = s.bus.subscribe();
            let receipt = s.delete_child_thread(&parent, &unloaded).await.unwrap();
            assert_eq!(receipt["deleted"], true);
            assert_eq!(row_counts(&s, &unloaded), (0, 0, 0));
            assert!(
                runtime.released_sessions().is_empty(),
                "{provider_name}: unloaded child must not invoke release_session"
            );
            let emitted: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
            assert!(
                !emitted
                    .iter()
                    .any(|e| e.event_type == "thread.runtime.released"),
                "{provider_name}: unloaded child must not emit thread.runtime.released"
            );

            // 2. Loaded idle child: released first, emits released event, then deleted.
            let loaded_session = format!("{provider_name}::loaded");
            runtime.mark_loaded(&loaded_session);
            let loaded = insert_thread(
                &s,
                &ws.id,
                provider_name,
                Some(&parent),
                &loaded_session,
                "completed",
            );
            let mut events = s.bus.subscribe();
            let receipt = s.delete_child_thread(&parent, &loaded).await.unwrap();
            assert_eq!(receipt["deleted"], true);
            assert_eq!(row_counts(&s, &loaded), (0, 0, 0));
            assert_eq!(runtime.released_sessions(), vec![loaded_session.clone()]);
            let emitted: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
            assert_eq!(emitted[0].event_type, "thread.runtime.released");
            assert_eq!(emitted[0].thread_id, loaded);

            // 3. Running child: refused, not released, rows preserved.
            let running_session = format!("{provider_name}::running");
            runtime.mark_loaded(&running_session);
            let running = insert_thread(
                &s,
                &ws.id,
                provider_name,
                Some(&parent),
                &running_session,
                "running",
            );
            let err = s
                .delete_child_thread(&parent, &running)
                .await
                .unwrap_err()
                .to_string();
            assert!(
                err.starts_with("conflict:"),
                "{provider_name}: unexpected running error: {err}"
            );
            assert_eq!(row_counts(&s, &running), (1, 1, 1));
            assert_eq!(runtime.released_sessions(), vec![loaded_session]);
        }
    }

    #[tokio::test]
    async fn real_native_codex_and_claude_runtimes_delete_unloaded_children_and_release_idempotently(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        let db = Database::open(&config.database_url).unwrap();
        let codex_native = Arc::new(crate::native::codex::CodexRuntime::new(
            Provider::Codex,
            Arc::new(FakeRuntime::new(Provider::Codex)),
            dir.path().join("upstreams"),
        ));
        let claude_native = Arc::new(crate::native::claude::ClaudeRuntime::new(
            Arc::new(FakeRuntime::new(Provider::Claude)),
            "claude".into(),
            None,
        ));

        // Direct idempotent release checks on the real native runtimes.
        codex_native
            .release_session("codex::missing")
            .await
            .unwrap();
        assert!(codex_native
            .release_loaded("codex::missing", ReleaseScope::Session, None)
            .await
            .unwrap()
            .is_empty());
        claude_native
            .release_session("claude::missing")
            .await
            .unwrap();
        assert!(claude_native
            .release_loaded("claude::missing", ReleaseScope::Session, None)
            .await
            .unwrap()
            .is_empty());

        let s = Arc::new(Supervisor::new(
            config,
            db,
            vec![
                codex_native as SharedRuntime,
                claude_native as SharedRuntime,
            ],
        ));
        let ws = s
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(dir.path().to_string_lossy().into()),
                git_url: None,
                label: Some("ws".into()),
            })
            .unwrap();
        let parent = insert_thread(&s, &ws.id, "codex", None, "codex::parent", "idle");

        for provider_name in ["codex", "claude"] {
            let child = insert_thread(
                &s,
                &ws.id,
                provider_name,
                Some(&parent),
                &format!("{provider_name}::old-unloaded"),
                "completed",
            );
            let receipt = s.delete_child_thread(&parent, &child).await.unwrap();
            assert_eq!(receipt["deleted"], true);
            assert_eq!(row_counts(&s, &child), (0, 0, 0));

            // Owner thread deletion path also succeeds cleanly without error on unloaded native sessions.
            let standalone = insert_thread(
                &s,
                &ws.id,
                provider_name,
                None,
                &format!("{provider_name}::standalone-unloaded"),
                "completed",
            );
            s.delete_thread_releasing(&standalone).await.unwrap();
            assert_eq!(row_counts(&s, &standalone), (0, 0, 0));
        }
    }

    #[tokio::test]
    async fn deleting_a_workspace_removes_its_threads_context_steps() {
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        let db = Database::open(&config.database_url).unwrap();
        let s = Arc::new(Supervisor::new(config, db, vec![]));
        let workspace = |label: &str| {
            let path = dir.path().join(label);
            std::fs::create_dir_all(&path).unwrap();
            s.create_workspace(CreateWorkspaceInput {
                abs_path: Some(path.to_string_lossy().into()),
                git_url: None,
                label: Some(label.into()),
            })
            .unwrap()
        };
        let (gone, kept) = (workspace("gone"), workspace("kept"));
        let threads = [
            insert_thread(&s, &gone.id, "codex", None, "codex::a", "idle"),
            insert_thread(&s, &kept.id, "codex", None, "codex::b", "idle"),
        ];
        for thread in &threads {
            let usage = crate::context_steps::StepUsage {
                input: 1,
                cached: 0,
                cache_write: 0,
                output: 1,
                reasoning: 0,
            };
            s.context_steps
                .record_step(thread, "turn", &now_rfc3339(), None, usage, 0, 0)
                .unwrap();
        }
        s.delete_workspace_releasing(&gone.id).await.unwrap();
        assert!(s.context_steps.list(&threads[0]).is_empty());
        assert_eq!(s.context_steps.list(&threads[1]).len(), 1);
    }

    #[tokio::test]
    async fn removing_a_workspace_keeps_agent_threads_working_elsewhere_findable() {
        let dir = tempfile::tempdir().unwrap();
        let config = test_config(dir.path());
        let db = Database::open(&config.database_url).unwrap();
        let s = Arc::new(Supervisor::new(config, db, vec![]));
        let workspace = |label: &str| {
            let path = dir.path().join(label);
            std::fs::create_dir_all(&path).unwrap();
            s.create_workspace(CreateWorkspaceInput {
                abs_path: Some(path.to_string_lossy().into()),
                git_url: None,
                label: Some(label.into()),
            })
            .unwrap()
        };
        let (gone, kept) = (workspace("gone"), workspace("kept"));
        let root = insert_thread(&s, &gone.id, "codex", None, "codex::root", "idle");
        let local = insert_thread(&s, &gone.id, "codex", Some(&root), "codex::local", "idle");
        let child = insert_thread(&s, &kept.id, "codex", Some(&root), "codex::child", "idle");
        let grandchild = insert_thread(&s, &kept.id, "codex", Some(&child), "codex::gc", "idle");
        s.db.with(|conn| {
            conn.execute(
                "UPDATE threads SET root_thread_id=?1,lineage_depth=2 WHERE id=?2",
                params![root, grandchild],
            )?;
            conn.execute(
                "INSERT INTO agent_tasks(root_thread_id,number,title,status,owner_thread_id,created_at,updated_at)
                 VALUES(?1,1,'finish','in_progress',?2,'now','now')",
                params![root, child],
            )?;
            Ok(())
        })
        .unwrap();
        let turns_counted = |id: &str| {
            s.db.with(|conn| {
                Ok(conn.query_row(
                    "SELECT COUNT(*) FROM all_turn_accounting WHERE thread_id=?1",
                    [id],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .unwrap()
        };
        assert_eq!(turns_counted(&root), 1);

        s.delete_workspace_releasing(&gone.id).await.unwrap();

        // The workspace's own threads are gone, history included; what they
        // used stays in the statistics, as after deleting one thread.
        for id in [&root, &local] {
            assert!(s.get_thread(id).is_err());
            assert_eq!(row_counts(&s, id), (0, 0, 0));
            assert_eq!(turns_counted(id), 1);
        }
        // The thread working elsewhere is a conversation of its own now, with
        // its transcript, its own agent thread and its task.
        let listed = s.list_threads(Some(&kept.id), false).unwrap();
        assert_eq!(
            listed.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            [child.as_str()]
        );
        assert_eq!(listed[0].root_thread_id, None);
        assert_eq!(listed[0].descendant_count, Some(1));
        assert_eq!(row_counts(&s, &child), (1, 1, 1));
        let below = s.get_thread(&grandchild).unwrap();
        assert_eq!(below.parent_thread_id.as_deref(), Some(child.as_str()));
        assert_eq!(below.root_thread_id.as_deref(), Some(child.as_str()));
        assert_eq!(below.lineage_depth, 1);
        let task =
            s.db.with(|conn| {
                Ok(conn.query_row(
                    "SELECT title FROM agent_tasks WHERE root_thread_id=?1 AND owner_thread_id=?1",
                    [&child],
                    |r| r.get::<_, String>(0),
                )?)
            })
            .unwrap();
        assert_eq!(task, "finish");
        // Files stay.
        assert!(dir.path().join("gone").is_dir());
    }
}
