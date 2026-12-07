use super::*;
use crate::{fake::FakeRuntime, local_sessions::LocalSessionHomes, Database, RuntimeConfig};
use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Mode, Provider};
use std::sync::Arc;

struct Fixture {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    state: Arc<Supervisor>,
    workspace: String,
    thread: String,
}

fn run_git(root: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "user.name=Worktree Test",
            "-c",
            "user.email=worktree@example.invalid",
        ])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_CONFIG_COUNT",
    ] {
        command.env_remove(key);
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("project with spaces");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let repo = std::fs::canonicalize(repo).unwrap();
        run_git(&repo, &["init", "-q", "-b", "main"]);
        run_git(&repo, &["config", "status.renames", "true"]);
        std::fs::write(repo.join("tracked.txt"), "initial\n").unwrap();
        std::fs::write(repo.join("old name.txt"), "rename me\n").unwrap();
        std::fs::write(repo.join("src/file.rs"), "fn initial() {}\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "ignored.env\n").unwrap();
        run_git(
            &repo,
            &[
                "add",
                "tracked.txt",
                "old name.txt",
                "src/file.rs",
                ".gitignore",
            ],
        );
        run_git(&repo, &["commit", "-qm", "initial"]);

        let config = RuntimeConfig {
            treer_enabled: false,
            host_mode: Default::default(),
            mode: Mode::Local,
            host: "127.0.0.1".into(),
            port: 0,
            workspace_root: dir.path().into(),
            database_url: dir.path().join("db.sqlite"),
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
            enabled_providers: vec![Provider::Codex],
            acp_command: None,
            acp_startup_timeout_ms: 1000,
            fake_runtime: true,
            supervisor_restart_strategy: Default::default(),
        };
        let db = Database::open(&config.database_url).unwrap();
        let state = Arc::new(
            Supervisor::new(
                config,
                db,
                vec![Arc::new(FakeRuntime::new(Provider::Codex))],
            )
            .with_local_session_homes(LocalSessionHomes {
                codex_home: dir.path().join("codex"),
                grok_home: dir.path().join("grok"),
                claude_home: dir.path().join("claude"),
            }),
        );
        let workspace = state
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(repo.to_string_lossy().into_owned()),
                git_url: None,
                label: None,
            })
            .unwrap()
            .id;
        let thread = new_thread(&state, &workspace).await;
        Self {
            _dir: dir,
            repo,
            state,
            workspace,
            thread,
        }
    }

    fn create(&self, name: &str) -> WorkingCopy {
        let result = self
            .state
            .worktree_create(&self.thread, &json!({"name":name,"cwd":self.repo}))
            .unwrap();
        serde_json::from_value(result["workingCopy"].clone()).unwrap()
    }

    fn write_commit(&self, content: &str, subject: &str) -> String {
        std::fs::write(self.repo.join("tracked.txt"), content).unwrap();
        run_git(&self.repo, &["add", "tracked.txt"]);
        run_git(&self.repo, &["commit", "-qm", subject]);
        run_git(&self.repo, &["rev-parse", "HEAD"])
    }
}

async fn new_thread(state: &Supervisor, workspace: &str) -> String {
    state
        .create_thread(CreateThreadInput {
            workspace_id: workspace.into(),
            title: None,
            provider: Some(Provider::Codex),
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

#[tokio::test]
async fn creation_retries_keep_one_checkout_and_reject_changed_request_input() {
    let f = Fixture::new().await;
    let request = json!({"name":"fix","cwd":f.repo,"clientRequestId":"checkout-once"});
    let first = f.state.worktree_create(&f.thread, &request).unwrap();
    let id = first["workingCopy"]["id"].as_str().unwrap();
    let path = first["workingCopy"]["path"].as_str().unwrap();
    assert_eq!(first["created"], true);
    assert_eq!(first["sessionCwdUpdated"], false);
    assert!(!Path::new(path).starts_with(&f.repo));
    assert!(Path::new(path).join("tracked.txt").exists());
    assert!(f
        .state
        .get_thread(&f.thread)
        .unwrap()
        .worktree_path
        .is_none());

    let retry = f.state.worktree_create(&f.thread, &request).unwrap();
    assert_eq!(retry["created"], false);
    assert_eq!(retry["workingCopy"]["id"], id);
    assert_eq!(
        run_git(&f.repo, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        2
    );
    let mut changed = request;
    changed["base"] = json!("main");
    assert!(f
        .state
        .worktree_create(&f.thread, &changed)
        .unwrap_err()
        .to_string()
        .contains("different input"));
}

#[tokio::test]
async fn source_checkout_head_is_used_without_copying_uncommitted_changes() {
    let f = Fixture::new().await;
    let source = f.create("source");
    let source_root = Path::new(&source.path);
    std::fs::write(source_root.join("tracked.txt"), "source commit\n").unwrap();
    run_git(source_root, &["add", "tracked.txt"]);
    run_git(source_root, &["commit", "-qm", "source only"]);
    let source_head = run_git(source_root, &["rev-parse", "HEAD"]);
    std::fs::write(
        source_root.join("tracked.txt"),
        "uncommitted secret setup\n",
    )
    .unwrap();
    let result = f
        .state
        .worktree_create(&f.thread, &json!({"name":"derived","cwd":source.path}))
        .unwrap();
    let root = Path::new(result["workingCopy"]["path"].as_str().unwrap());
    assert_eq!(run_git(root, &["rev-parse", "HEAD"]), source_head);
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "source commit\n"
    );
    assert_eq!(
        std::fs::read_to_string(source_root.join("tracked.txt")).unwrap(),
        "uncommitted secret setup\n"
    );
}

#[tokio::test]
async fn adopting_a_sibling_identifies_actual_cwd_without_acquiring_cleanup_rights() {
    let f = Fixture::new().await;
    let sibling = f.repo.parent().unwrap().join("externally created checkout");
    run_git(
        &f.repo,
        &[
            "worktree",
            "add",
            "--detach",
            sibling.to_str().unwrap(),
            "HEAD",
        ],
    );
    let adopted = f
        .state
        .worktree_adopt(&f.thread, sibling.to_str().unwrap())
        .unwrap();
    assert!(!adopted.managed);
    let current = f
        .state
        .worktree_current(&f.thread, sibling.join("src").to_str().unwrap())
        .unwrap();
    assert_eq!(current["currentWorkingCopy"]["id"], adopted.id);
    assert_ne!(current["primaryWorkingCopyId"], adopted.id);
    assert_eq!(current["configuredCwd"], f.repo.to_str().unwrap());
    assert!(f
        .state
        .worktree_remove(&f.thread, &adopted.id)
        .unwrap_err()
        .to_string()
        .contains("creating thread"));
    assert!(sibling.join("tracked.txt").exists());

    let unrelated = f.repo.parent().unwrap().join("unrelated");
    std::fs::create_dir_all(&unrelated).unwrap();
    run_git(&unrelated, &["init", "-q"]);
    assert!(f
        .state
        .worktree_adopt(&f.thread, unrelated.to_str().unwrap())
        .unwrap_err()
        .to_string()
        .contains("repository"));
}

#[tokio::test]
async fn git_status_preserves_rename_paths_and_untracked_files() {
    let f = Fixture::new().await;
    run_git(&f.repo, &["mv", "old name.txt", "renamed name.txt"]);
    std::fs::write(f.repo.join("untracked file.txt"), "new file\n").unwrap();
    let status = f.state.worktree_git_status(&f.thread, None).unwrap();
    let files = status["files"].as_array().unwrap();
    let rename = files
        .iter()
        .find(|file| file["path"] == "renamed name.txt")
        .unwrap();
    assert_eq!(rename["indexStatus"], "R");
    assert_eq!(rename["originalPath"], "old name.txt");
    let untracked = files
        .iter()
        .find(|file| file["path"] == "untracked file.txt")
        .unwrap();
    assert_eq!(untracked["indexStatus"], "?");
    assert_eq!(untracked["worktreeStatus"], "?");
}

#[tokio::test]
async fn staged_and_worktree_diff_read_their_own_git_states() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("tracked.txt"), "staged content\n").unwrap();
    run_git(&f.repo, &["add", "tracked.txt"]);
    std::fs::write(f.repo.join("tracked.txt"), "unstaged content\n").unwrap();
    let staged = f
        .state
        .worktree_git_diff(&f.thread, None, "index", None, Some("tracked.txt"))
        .unwrap();
    let staged = staged["patch"].as_str().unwrap();
    assert!(staged.contains("+staged content"));
    assert!(!staged.contains("unstaged content"));
    let working = f
        .state
        .worktree_git_diff(&f.thread, None, "worktree", None, Some("tracked.txt"))
        .unwrap();
    let working = working["patch"].as_str().unwrap();
    assert!(working.contains("-staged content"));
    assert!(working.contains("+unstaged content"));
    assert!(f
        .state
        .worktree_git_diff(&f.thread, None, "worktree", None, Some("../outside.txt"))
        .is_err());
    assert!(f
        .state
        .worktree_git_diff(&f.thread, None, "worktree", None, f.repo.to_str())
        .is_err());
}

#[tokio::test]
async fn the_full_worktree_diff_lists_untracked_files_as_new_files() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("tracked.txt"), "changed\n").unwrap();
    std::fs::write(f.repo.join("brand new.txt"), "fresh line\n").unwrap();
    let diff = f
        .state
        .worktree_git_diff(&f.thread, None, "worktree", None, None)
        .unwrap();
    let patch = diff["patch"].as_str().unwrap();
    assert!(patch.contains("+changed"));
    assert!(patch.contains("--- /dev/null\n+++ b/brand new.txt\n"));
    assert!(patch.contains("+fresh line"));
    assert_eq!(diff["truncated"], false);
    let staged = f
        .state
        .worktree_git_diff(&f.thread, None, "index", None, None)
        .unwrap();
    assert!(!staged["patch"].as_str().unwrap().contains("brand new.txt"));
}

#[tokio::test]
async fn a_commit_diff_shows_only_what_that_commit_changed() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("tracked.txt"), "second version\n").unwrap();
    run_git(&f.repo, &["commit", "-qam", "second"]);
    std::fs::write(f.repo.join("tracked.txt"), "uncommitted\n").unwrap();
    let head = run_git(&f.repo, &["rev-parse", "HEAD"]);
    let diff = f
        .state
        .worktree_git_diff(&f.thread, None, "commit", Some(head.trim()), None)
        .unwrap();
    let patch = diff["patch"].as_str().unwrap();
    assert!(patch.contains("+second version"));
    assert!(!patch.contains("uncommitted"));
    assert!(f
        .state
        .worktree_git_diff(&f.thread, None, "commit", Some("--output=/tmp/x"), None)
        .is_err());
}

#[tokio::test]
async fn untracked_previews_bound_utf8_output_and_do_not_follow_symlinks() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("large.txt"), "é\n".repeat(OUTPUT_LIMIT / 3)).unwrap();
    let result = f
        .state
        .worktree_git_diff(&f.thread, None, "worktree", None, Some("large.txt"))
        .unwrap();
    assert_eq!(result["truncated"], true);
    assert!(result["patch"].as_str().unwrap().len() <= OUTPUT_LIMIT);
    #[cfg(unix)]
    {
        let secret = f.repo.parent().unwrap().join("outside-secret");
        std::fs::write(&secret, "private contents must stay outside the patch").unwrap();
        std::os::unix::fs::symlink(&secret, f.repo.join("link")).unwrap();
        let result = f
            .state
            .worktree_git_diff(&f.thread, None, "worktree", None, Some("link"))
            .unwrap();
        assert!(result["patch"].as_str().unwrap().contains("outside-secret"));
        assert!(!result["patch"]
            .as_str()
            .unwrap()
            .contains("private contents"));
    }
}

#[tokio::test]
async fn tool_locations_persist_before_background_discovery_updates_the_context() {
    let f = Fixture::new().await;
    f.state.db.with(|c| {
        c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('location-turn',?1,'inProgress',1)", [&f.thread])?;
        Ok(())
    }).unwrap();
    f.state.spawn_live_item_persister();
    let mut events = f.state.bus.subscribe();
    f.state.bus.emit(ThreadEventEnvelope {
        event_type: ThreadEventType::ThreadItemStarted,
        thread_id: f.thread.clone(),
        timestamp: now_rfc3339(),
        payload: json!({"turnId":"location-turn","item":{"id":"location-tool","kind":"toolCall","text":"read","workingLocations":[{"path":f.repo.join("tracked.txt"),"source":"file","agentId":"child"}]}}),
    });
    f.state
        .db
        .with(|c| {
            let saved: String = c.query_row(
                "SELECT item_json FROM thread_history_items WHERE item_id='location-tool'",
                [],
                |r| r.get(0),
            )?;
            assert!(saved.contains("workingLocations"));
            let observed: i64 =
                c.query_row("SELECT COUNT(*) FROM working_copy_observations", [], |r| {
                    r.get(0)
                })?;
            assert_eq!(observed, 0, "Git probing must not block event persistence");
            Ok(())
        })
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = events.recv().await.unwrap();
            if event.payload["reason"] == "workingCopyChanged" {
                break;
            }
        }
    })
    .await
    .unwrap();
    let context = f.state.worktree_context(&f.thread).unwrap();
    assert_eq!(context["observations"][0]["toolCallId"], "location-tool");
    assert_eq!(context["observations"][0]["agentId"], "child");
    assert_eq!(context["configuredCwd"], f.repo.to_str().unwrap());
}

#[tokio::test]
async fn commit_pages_preserve_order_and_report_the_last_page() {
    let f = Fixture::new().await;
    let initial = run_git(&f.repo, &["rev-parse", "HEAD"]);
    let second = f.write_commit("second\n", "second subject");
    let third = f.write_commit("third\n", "third subject");
    for (offset, oid, subject, more) in [
        (0, third, "third subject", true),
        (1, second, "second subject", true),
        (2, initial, "initial", false),
    ] {
        let page = f
            .state
            .worktree_git_commits(&f.thread, None, 1, offset)
            .unwrap();
        assert_eq!(page["commits"].as_array().unwrap().len(), 1);
        assert_eq!(page["commits"][0]["oid"], oid);
        assert_eq!(page["commits"][0]["subject"], subject);
        assert_eq!(page["hasMore"], more);
    }
    let empty = f.state.worktree_git_commits(&f.thread, None, 1, 3).unwrap();
    assert!(empty["commits"].as_array().unwrap().is_empty());
    assert_eq!(empty["hasMore"], false);
}

#[tokio::test]
async fn removal_preserves_dirty_and_running_checkouts_then_keeps_the_branch() {
    let f = Fixture::new().await;
    let copy = f.create("cleanup");
    let root = Path::new(&copy.path);
    std::fs::write(root.join("untracked.txt"), "keep me\n").unwrap();
    let dirty = f.state.worktree_remove(&f.thread, &copy.id).unwrap_err();
    assert!(
        dirty.to_string().contains("uncommitted or untracked"),
        "{dirty:#}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("untracked.txt")).unwrap(),
        "keep me\n"
    );
    std::fs::remove_file(root.join("untracked.txt")).unwrap();
    std::fs::write(root.join("ignored.env"), "fixture local config\n").unwrap();
    let ignored = f.state.worktree_remove(&f.thread, &copy.id).unwrap_err();
    assert!(
        ignored.to_string().contains("uncommitted or untracked"),
        "{ignored:#}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("ignored.env")).unwrap(),
        "fixture local config\n"
    );
    std::fs::remove_file(root.join("ignored.env")).unwrap();
    f.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET status='running' WHERE id=?1",
                [&f.thread],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(f
        .state
        .worktree_remove(&f.thread, &copy.id)
        .unwrap_err()
        .to_string()
        .contains("running"));
    assert!(root.exists());
    f.state
        .db
        .with(|c| {
            c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&f.thread])?;
            Ok(())
        })
        .unwrap();
    f.state.db.with(|c| { c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('unfinished-cleanup',?1,'recovering',1)", [&f.thread])?; Ok(()) }).unwrap();
    let unfinished = f.state.worktree_remove(&f.thread, &copy.id).unwrap_err();
    assert!(unfinished.to_string().contains("running"), "{unfinished:#}");
    assert!(root.exists());
    f.state
        .db
        .with(|c| {
            c.execute("DELETE FROM thread_turns WHERE id='unfinished-cleanup'", [])?;
            Ok(())
        })
        .unwrap();
    let removed = f.state.worktree_remove(&f.thread, &copy.id).unwrap();
    assert_eq!(removed["branchDeleted"], false);
    assert!(!root.exists());
    assert_eq!(
        run_git(
            &f.repo,
            &["rev-parse", &format!("refs/heads/{}", copy.branch.unwrap())]
        ),
        copy.head.unwrap()
    );
}

#[tokio::test]
async fn removal_refuses_a_working_copy_associated_with_another_thread() {
    let f = Fixture::new().await;
    let copy = f.create("shared");
    let other = new_thread(&f.state, &f.workspace).await;
    f.state.worktree_adopt(&other, &copy.path).unwrap();
    assert!(f
        .state
        .worktree_remove(&f.thread, &copy.id)
        .unwrap_err()
        .to_string()
        .contains("other threads"));
    assert!(Path::new(&copy.path).join("tracked.txt").exists());
    assert!(f
        .state
        .worktree_remove(&other, &copy.id)
        .unwrap_err()
        .to_string()
        .contains("creating thread"));
}

#[tokio::test]
async fn closing_a_delegate_cannot_delete_an_adopted_checkout_but_can_remove_its_own() {
    let f = Fixture::new().await;
    let child = f
        .state
        .create_thread(CreateThreadInput {
            workspace_id: f.workspace.clone(),
            title: None,
            provider: Some(Provider::Codex),
            agent_id: None,
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: Some(f.thread.clone()),
        })
        .await
        .unwrap()
        .id;
    let external = f.repo.parent().unwrap().join("existing user checkout");
    run_git(
        &f.repo,
        &[
            "worktree",
            "add",
            "--detach",
            external.to_str().unwrap(),
            "HEAD",
        ],
    );
    let adopted = f
        .state
        .worktree_adopt(&child, external.to_str().unwrap())
        .unwrap();
    f.state.worktree_use(&child, &adopted.id).await.unwrap();
    let refused = f
        .state
        .close_agent_thread(Some(&f.thread), &child, true)
        .unwrap_err();
    assert!(
        refused.to_string().contains("did not create"),
        "{refused:#}"
    );
    assert!(external.join("tracked.txt").exists());
    assert!(f.state.get_thread(&child).unwrap().closed_at.is_none());

    let created = f
        .state
        .worktree_create(&child, &json!({"name":"owned","cwd":f.repo}))
        .unwrap();
    let id = created["workingCopy"]["id"].as_str().unwrap();
    let root = Path::new(created["workingCopy"]["path"].as_str().unwrap());
    let branch = created["workingCopy"]["branch"].as_str().unwrap();
    f.state.worktree_use(&child, id).await.unwrap();
    let closed = f
        .state
        .close_agent_thread(Some(&f.thread), &child, true)
        .unwrap();
    assert_eq!(closed["worktreeRemoved"], true);
    assert!(!root.exists());
    assert!(external.join("tracked.txt").exists());
    assert!(f.state.get_thread(&child).unwrap().closed_at.is_some());
    assert!(f.state.get_thread(&child).unwrap().worktree_path.is_none());
    assert!(f.state.worktree_copy(&child, id).is_err());
    assert!(!run_git(&f.repo, &["rev-parse", &format!("refs/heads/{branch}")]).is_empty());
}

#[tokio::test]
async fn use_rejects_running_and_queued_work_without_waiting_for_its_own_turn() {
    let f = Fixture::new().await;
    let copy = f.create("switch");
    f.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET status='running' WHERE id=?1",
                [&f.thread],
            )?;
            Ok(())
        })
        .unwrap();
    let running = tokio::time::timeout(
        Duration::from_secs(3),
        f.state.worktree_use(&f.thread, &copy.id),
    )
    .await
    .expect("use must return a conflict, not await its calling turn")
    .unwrap_err();
    assert!(running.to_string().contains("running"));
    f.state.db.with(|c| {
        c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&f.thread])?;
        c.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('unfinished-switch',?1,'inProgress',1)", [&f.thread])?;
        Ok(())
    }).unwrap();
    let unfinished = tokio::time::timeout(
        Duration::from_secs(3),
        f.state.worktree_use(&f.thread, &copy.id),
    )
    .await
    .expect("use must reject a nonterminal turn even with an idle status cache")
    .unwrap_err();
    assert!(unfinished.to_string().contains("running"), "{unfinished:#}");
    f.state.db.with(|c| {
        c.execute("DELETE FROM thread_turns WHERE id='unfinished-switch'", [])?;
        c.execute("INSERT INTO thread_pending_steers(id,thread_id,turn_id,display_prompt,submitted_prompt,delivery,created_at,updated_at)
            VALUES('pending-switch',?1,'','queued','queued','queue','now','now')", [&f.thread])?;
        Ok(())
    }).unwrap();
    let queued = tokio::time::timeout(
        Duration::from_secs(3),
        f.state.worktree_use(&f.thread, &copy.id),
    )
    .await
    .expect("use must not wait for queued work")
    .unwrap_err();
    assert!(queued.to_string().contains("queued"), "{queued:#}");
    assert!(f
        .state
        .get_thread(&f.thread)
        .unwrap()
        .worktree_path
        .is_none());
    f.state
        .db
        .with(|c| {
            c.execute(
                "DELETE FROM thread_pending_steers WHERE thread_id=?1",
                [&f.thread],
            )?;
            Ok(())
        })
        .unwrap();
    let switched = f.state.worktree_use(&f.thread, &copy.id).await.unwrap();
    assert_eq!(switched["sessionCwdUpdated"], false);
    assert_eq!(switched["appliesOnNextSession"], true);
    assert_eq!(
        f.state
            .get_thread(&f.thread)
            .unwrap()
            .worktree_path
            .as_deref(),
        Some(copy.path.as_str())
    );
    let configured = f.state.worktree_remove(&f.thread, &copy.id).unwrap_err();
    assert!(
        configured.to_string().contains("configured"),
        "{configured:#}"
    );
}

#[tokio::test]
async fn upgrade_retains_legacy_worktree_ownership_after_git_panel_discovery() {
    let f = Fixture::new().await;
    let root = f.repo.parent().unwrap().join("legacy-checkout");
    run_git(
        &f.repo,
        &[
            "worktree",
            "add",
            "-b",
            "legacy",
            root.to_str().unwrap(),
            "HEAD",
        ],
    );
    f.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET worktree_path=?2 WHERE id=?1",
                params![f.thread, root.to_str()],
            )?;
            migrate(c)?;
            Ok(())
        })
        .unwrap();
    let context = f.state.worktree_context(&f.thread).unwrap();
    let copy = context["workingCopies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == context["primaryWorkingCopyId"])
        .unwrap();
    assert_eq!(copy["managed"], true);
    f.state
        .remove_configured_worktree(&f.thread, &root)
        .unwrap();
    assert!(!root.exists());
    assert!(f.repo.exists());
}

#[tokio::test]
async fn parallel_tool_and_subagent_observations_do_not_rebind_the_thread() {
    let f = Fixture::new().await;
    let first = f.create("first");
    let second = f.create("second");
    f.state
        .observe_worktree_location(&f.thread, &first.path, "commandCwd", "tool-a", "agent-a")
        .unwrap();
    f.state
        .observe_worktree_location(&f.thread, &second.path, "filePath", "tool-b", "agent-b")
        .unwrap();
    let context = f.state.worktree_context(&f.thread).unwrap();
    let observations = context["observations"].as_array().unwrap();
    assert_eq!(observations.len(), 2);
    assert!(observations
        .iter()
        .any(|item| item["workingCopyId"] == first.id && item["agentId"] == "agent-a"));
    assert!(observations
        .iter()
        .any(|item| item["workingCopyId"] == second.id && item["agentId"] == "agent-b"));
    assert_eq!(context["configuredCwd"], f.repo.to_str().unwrap());
    assert_ne!(context["primaryWorkingCopyId"], first.id);
    assert_ne!(context["primaryWorkingCopyId"], second.id);
}

#[cfg(unix)]
#[test]
fn git_returns_by_its_deadline_when_a_descendant_keeps_its_output_open() {
    let dir = tempfile::tempdir().unwrap();
    run_git(dir.path(), &["init", "-q"]);
    let started = Instant::now();
    // A shell alias exits at once but leaves a background process on stdout.
    let error = git_within(
        dir.path(),
        &["-c", "alias.hold=!sleep 30 & echo held", "hold"],
        Duration::from_millis(500),
    )
    .err()
    .expect("a held pipe must not report success");
    assert!(error.to_string().contains("did not close"), "{error:#}");
    assert!(started.elapsed() < Duration::from_secs(5));
    let out = git_within(
        dir.path(),
        &["rev-parse", "--git-dir"],
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(out.bytes, b".git\n");
}

#[tokio::test]
async fn checkpoints_preserve_index_head_include_untracked_and_restore_roundtrip() {
    let f = Fixture::new().await;
    let root = &f.repo;
    std::fs::write(root.join("tracked.txt"), "staged\n").unwrap();
    run_git(root, &["add", "tracked.txt"]);
    std::fs::write(root.join("tracked.txt"), "unstaged\n").unwrap();
    std::fs::write(root.join("new.txt"), "new\n").unwrap();
    std::fs::write(root.join("ignored.env"), "private\n").unwrap();
    let index = std::fs::read(root.join(".git/index")).unwrap();
    let head = run_git(root, &["rev-parse", "HEAD"]);
    let start = checkpoints::snapshot(root, "refs/pockymoe/checkpoints/test/start").unwrap();
    assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(run_git(root, &["rev-parse", "HEAD"]), head);
    let oid = start["commit"].as_str().unwrap();
    let names = run_git(root, &["ls-tree", "-r", "--name-only", oid]);
    assert!(names.contains("new.txt"));
    assert!(!names.contains("ignored.env"));
    std::fs::remove_file(root.join("new.txt")).unwrap();
    std::fs::write(root.join("later.txt"), "later\n").unwrap();
    std::fs::write(root.join("tracked.txt"), "after\n").unwrap();
    let end = checkpoints::snapshot(root, "refs/pockymoe/checkpoints/test/end").unwrap();
    checkpoints::restore(root, oid).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "unstaged\n"
    );
    assert!(root.join("new.txt").exists());
    assert!(!root.join("later.txt").exists());
    assert!(root.join("ignored.env").exists());
    checkpoints::restore(root, end["commit"].as_str().unwrap()).unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("tracked.txt")).unwrap(),
        "after\n"
    );
    assert!(root.join("later.txt").exists());
    assert!(!root.join("new.txt").exists());
    assert_eq!(std::fs::read(root.join(".git/index")).unwrap(), index);
}
#[tokio::test]
async fn git_writes_stage_unstage_hunks_and_reject_stale_patch() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("tracked.txt"), "modified\n").unwrap();
    let patch = f
        .state
        .worktree_git_diff(&f.thread, None, "worktree", None, Some("tracked.txt"))
        .unwrap()["patch"]
        .as_str()
        .unwrap()
        .to_owned();
    f.state
        .worktree_git_write(&f.thread, "stage", &json!({"patch":patch}))
        .unwrap();
    assert!(run_git(&f.repo, &["diff", "--cached"]).contains("+modified"));
    assert!(f
        .state
        .worktree_git_write(&f.thread, "stage", &json!({"patch":patch}))
        .is_err());
    f.state
        .worktree_git_write(&f.thread, "unstage", &json!({"paths":["tracked.txt"]}))
        .unwrap();
    assert!(run_git(&f.repo, &["diff", "--cached"]).is_empty());
    f.state
        .worktree_git_write(&f.thread, "discard", &json!({"patch":patch}))
        .unwrap();
    assert!(run_git(&f.repo, &["diff"]).is_empty());
    assert!(f
        .state
        .worktree_git_write(&f.thread, "stage", &json!({"paths":["../secret"]}))
        .is_err());
    assert!(f
        .state
        .worktree_git_write(&f.thread, "checkout", &json!({"name":"--detach"}))
        .is_err());
}
#[tokio::test]
async fn commit_all_context_does_not_stage_files() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("tracked.txt"), "message context\n").unwrap();
    let before = std::fs::read(f.repo.join(".git/index")).unwrap();
    let context = f
        .state
        .commit_message_context(&f.thread, &json!({"all":true}))
        .unwrap();
    assert!(context.contains("message context"));
    assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), before);
}
#[tokio::test]
async fn git_network_writes_use_local_bare_remote() {
    let f = Fixture::new().await;
    let bare = f._dir.path().join("remote.git");
    std::fs::create_dir(&bare).unwrap();
    run_git(&bare, &["init", "--bare", "-q"]);
    run_git(
        &f.repo,
        &["remote", "add", "origin", bare.to_str().unwrap()],
    );
    let result = f
        .state
        .worktree_git_write(&f.thread, "push", &json!({"setUpstream":true}))
        .unwrap();
    assert_eq!(result["status"]["upstream"], "origin/main");
    f.state
        .worktree_git_write(&f.thread, "fetch", &json!({}))
        .unwrap();
    f.state
        .worktree_git_write(&f.thread, "pull", &json!({}))
        .unwrap();
    let branches = f.state.worktree_git_branches(&f.thread, None).unwrap();
    assert!(branches["branches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["name"] == "main"));
}
#[tokio::test]
async fn turn_diff_excludes_clean_merge_imports_but_keeps_local_edits() {
    let f = Fixture::new().await;
    run_git(&f.repo, &["checkout", "-qb", "upstream"]);
    std::fs::write(f.repo.join("imported.txt"), "from upstream\n").unwrap();
    run_git(&f.repo, &["add", "imported.txt"]);
    run_git(&f.repo, &["commit", "-qm", "upstream change"]);
    run_git(&f.repo, &["checkout", "-q", "main"]);
    f.state
        .capture_turn_checkpoints(&f.thread, "merge-turn", "start");
    run_git(
        &f.repo,
        &["merge", "--no-ff", "upstream", "-m", "merge upstream"],
    );
    std::fs::write(f.repo.join("tracked.txt"), "local edit\n").unwrap();
    f.state
        .capture_turn_checkpoints(&f.thread, "merge-turn", "end");
    let diff = f
        .state
        .checkpoint_diff(&f.thread, None, "merge-turn", None, false)
        .unwrap();
    assert!(diff["patch"].as_str().unwrap().contains("+local edit"));
    assert!(!diff["patch"].as_str().unwrap().contains("imported.txt"));
    assert_eq!(diff["files"], 1);
}
#[tokio::test]
async fn restore_preview_undo_and_busy_refusal() {
    let f = Fixture::new().await;
    f.state
        .capture_turn_checkpoints(&f.thread, "restore-turn", "start");
    std::fs::write(f.repo.join("tracked.txt"), "restore me\n").unwrap();
    let input = json!({"turnId":"restore-turn","phase":"start"});
    let preview = f
        .state
        .checkpoint_restore(&f.thread, &input, true)
        .await
        .unwrap();
    assert!(preview["patch"].as_str().unwrap().contains("restore me"));
    assert!(std::fs::read_to_string(f.repo.join("tracked.txt"))
        .unwrap()
        .contains("restore me"));
    let restored = f
        .state
        .checkpoint_restore(&f.thread, &input, false)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "initial\n"
    );
    f.state
        .checkpoint_undo(&f.thread, restored["undoId"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "restore me\n"
    );
    f.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET status='running' WHERE id=?1",
                [&f.thread],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(f
        .state
        .checkpoint_restore(&f.thread, &input, false)
        .await
        .is_err());
    assert!(f
        .state
        .worktree_git_write(&f.thread, "stage", &json!({"paths":["tracked.txt"]}))
        .is_err());
}
#[tokio::test]
async fn rewind_truncates_journal_emits_event_and_restores_files() {
    let f = Fixture::new().await;
    for text in ["first", "second"] {
        f.state
            .fixture_event(crate::fake::FixtureEventInput {
                r#type: "start".into(),
                thread_id: f.thread.clone(),
                text: None,
            })
            .await
            .unwrap();
        std::fs::write(f.repo.join("tracked.txt"), format!("{text}\n")).unwrap();
        f.state
            .fixture_event(crate::fake::FixtureEventInput {
                r#type: "complete".into(),
                thread_id: f.thread.clone(),
                text: Some(text.into()),
            })
            .await
            .unwrap();
    }
    let options = f.state.list_fork_turn_options(&f.thread).unwrap();
    assert_eq!(options.len(), 2);
    let turn = &options[1].turn_id;
    let mut events = f.state.bus.subscribe();
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        f.state
            .rewind_thread(&f.thread, &json!({"turnId":turn,"restoreFiles":true})),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(result["removedTurns"], 1);
    assert_eq!(result["history"], "rollback");
    assert!(result["undoId"].is_string());
    assert_eq!(f.state.list_fork_turn_options(&f.thread).unwrap().len(), 1);
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "first\n"
    );
    let mut found = false;
    while let Ok(e) = events.try_recv() {
        if e.payload["reason"] == "historyRewound" {
            found = true;
        }
    }
    assert!(found);
    f.state
        .checkpoint_undo(&f.thread, result["undoId"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "second\n"
    );
}
#[tokio::test]
async fn rewind_preserves_lineage_automation_and_spent_usage_but_removes_search() {
    let f = Fixture::new().await;
    f.state
        .fixture_event(crate::fake::FixtureEventInput {
            r#type: "complete".into(),
            thread_id: f.thread.clone(),
            text: Some("rewind-search-unique".into()),
        })
        .await
        .unwrap();
    let turn = f.state.list_fork_turn_options(&f.thread).unwrap()[0]
        .turn_id
        .clone();
    f.state.db.with(|c|{
        c.execute_batch(include_str!("../node_migrations/0011_thread_forks.sql"))?;
        c.execute("INSERT INTO thread_forks(id,source_thread_id,source_turn_id,source_turn_index,forked_thread_id,created_at) VALUES('lineage',?1,?2,1,'fork-child','now')",params![f.thread,turn])?;
        c.execute("INSERT INTO automations(id,thread_id,definition_json,state,event_cursor,created_at,updated_at) VALUES('rewind-auto',?1,'{}','paused',0,'now','now')",[&f.thread])?;
        c.execute("INSERT INTO automation_runs(id,automation_id,occurrence_key,state,scheduled_at,observed_at,definition_json,event_json,turn_id) VALUES('rewind-run','rewind-auto','one','completed','now','now','{}','{}',?1)",[&turn])?;
        c.execute("UPDATE thread_turns SET token_usage_json=?2 WHERE id=?1",params![turn,json!({"total":{"inputTokens":120,"outputTokens":8}}).to_string()])?;Ok(())
    }).unwrap();
    f.state
        .rewind_thread(&f.thread, &json!({"turnId":turn}))
        .await
        .unwrap();
    f.state.db.with(|c|{
        for table in ["thread_forks","automation_runs"]{let n:i64=c.query_row(&format!("SELECT COUNT(*) FROM {table}"),[],|r|r.get(0))?;assert_eq!(n,1);}
        let n:i64=c.query_row("SELECT COUNT(*) FROM search_documents WHERE thread_id=?1 AND turn_id=?2",params![f.thread,turn],|r|r.get(0))?;assert_eq!(n,0);
        let n:i64=c.query_row("SELECT COUNT(*) FROM search_documents_fts WHERE search_documents_fts MATCH '\"rewind-search-unique\"'",[],|r|r.get(0))?;assert_eq!(n,0);
        let usage:String=c.query_row("SELECT token_usage_json FROM all_turn_accounting WHERE id=?1",[&turn],|r|r.get(0))?;assert!(usage.contains("120"));Ok(())
    }).unwrap();
}
#[tokio::test]
async fn rewind_failure_automatically_undoes_files_and_keeps_journal() {
    let f = Fixture::new().await;
    f.state
        .fixture_event(crate::fake::FixtureEventInput {
            r#type: "start".into(),
            thread_id: f.thread.clone(),
            text: None,
        })
        .await
        .unwrap();
    std::fs::write(f.repo.join("tracked.txt"), "keep after failure\n").unwrap();
    f.state
        .fixture_event(crate::fake::FixtureEventInput {
            r#type: "complete".into(),
            thread_id: f.thread.clone(),
            text: Some("done".into()),
        })
        .await
        .unwrap();
    let turn = f.state.list_fork_turn_options(&f.thread).unwrap()[0]
        .turn_id
        .clone();
    f.state.db.with(|c|{c.execute_batch("CREATE TRIGGER refuse_test_rewind BEFORE DELETE ON thread_turns BEGIN SELECT RAISE(ABORT,'injected journal failure'); END;")?;Ok(())}).unwrap();
    let error = f
        .state
        .rewind_thread(&f.thread, &json!({"turnId":turn,"restoreFiles":true}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("injected journal failure"));
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "keep after failure\n"
    );
    assert_eq!(f.state.list_fork_turn_options(&f.thread).unwrap().len(), 1);
}
#[tokio::test]
async fn restore_keeps_unchanged_file_mtime_and_checkpoint_counts_are_cached() {
    let f = Fixture::new().await;
    let untouched = f.repo.join("src/file.rs");
    let before = untouched.metadata().unwrap().modified().unwrap();
    let start = checkpoints::snapshot(&f.repo, "refs/pockymoe/checkpoints/mtime/start").unwrap();
    std::fs::write(f.repo.join("tracked.txt"), "changed\n").unwrap();
    checkpoints::restore(&f.repo, start["commit"].as_str().unwrap()).unwrap();
    assert_eq!(untouched.metadata().unwrap().modified().unwrap(), before);
    f.state
        .fixture_event(crate::fake::FixtureEventInput {
            r#type: "complete".into(),
            thread_id: f.thread.clone(),
            text: Some("done".into()),
        })
        .await
        .unwrap();
    f.state
        .db
        .with(|c| {
            let counts: Option<u64> = c.query_row(
                "SELECT files FROM turn_checkpoints WHERE thread_id=?1 AND phase='start'",
                [&f.thread],
                |r| r.get(0),
            )?;
            assert_eq!(counts, Some(0));
            Ok(())
        })
        .unwrap();
    // Cached metadata remains available even when Git is temporarily unavailable.
    std::fs::rename(f.repo.join(".git"), f.repo.join(".git-hidden")).unwrap();
    let list = f.state.checkpoints_list(&f.thread).unwrap();
    assert_eq!(list["turns"][0]["workingCopies"][0]["files"], 0);
}
#[tokio::test]
async fn stash_write_list_and_pop_roundtrip() {
    let f = Fixture::new().await;
    std::fs::write(f.repo.join("tracked.txt"), "stash change\n").unwrap();
    std::fs::write(f.repo.join("new-stash.txt"), "untracked\n").unwrap();
    let result = f
        .state
        .worktree_git_write(
            &f.thread,
            "stashPush",
            &json!({"message":"保留 working changes"}),
        )
        .unwrap();
    assert_eq!(result["status"]["stashCount"], 1);
    let stashes = f.state.worktree_git_stashes(&f.thread, None).unwrap();
    assert_eq!(stashes["stashes"].as_array().unwrap().len(), 1);
    assert!(stashes["stashes"][0]["subject"]
        .as_str()
        .unwrap()
        .contains("保留"));
    f.state
        .worktree_git_write(&f.thread, "stashPop", &json!({"index":0}))
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "stash change\n"
    );
    assert!(f.repo.join("new-stash.txt").exists());
}

#[tokio::test]
async fn rewind_selects_native_only_when_current_session_contains_the_journal() {
    // Exercise the public operation, including its portable-session transaction.
    for (case, expected) in [
        ("legacy_session", "rollback"),
        ("session_before_turn", "rollback"),
        ("session_at_turn", "rollback"),
        ("session_after_turn", "handoff"),
        ("no_session", "handoff"),
        ("foreign_provider", "handoff"),
        ("foreign_agent", "handoff"),
    ] {
        let f = Fixture::new().await;
        f.state
            .fixture_event(crate::fake::FixtureEventInput {
                r#type: "complete".into(),
                thread_id: f.thread.clone(),
                text: Some("done".into()),
            })
            .await
            .unwrap();
        let turn = f.state.list_fork_turn_options(&f.thread).unwrap()[0]
            .turn_id
            .clone();
        f.state.db.with(|c| {
            c.execute("DELETE FROM thread_harness_sessions WHERE thread_id=?1", [&f.thread])?;
            c.execute("UPDATE thread_turns SET started_at='2026-01-02T00:00:00Z' WHERE id=?1", [&turn])?;
            match case {
                "no_session" => {c.execute("UPDATE threads SET provider_session_id=NULL WHERE id=?1", [&f.thread])?;},
                "foreign_provider" => {c.execute("UPDATE thread_turns SET provider='acp' WHERE id=?1", [&turn])?;},
                "foreign_agent" => {c.execute("UPDATE thread_turns SET agent_id='claude' WHERE id=?1", [&turn])?;},
                "session_before_turn" | "session_at_turn" | "session_after_turn" => {
                    let created = match case {
                        "session_before_turn" => "2026-01-01T00:00:00Z",
                        "session_at_turn" => "2026-01-02T00:00:00Z",
                        _ => "2026-01-03T00:00:00Z",
                    };
                    c.execute("INSERT INTO thread_harness_sessions(thread_id,provider,agent_id,session_id,turns_seen,created_at,last_used_at) SELECT id,provider,COALESCE(agent_id,''),provider_session_id,0,?2,?2 FROM threads WHERE id=?1", params![f.thread,created])?;
                },
                _ => {},
            }
            Ok(())
        }).unwrap();
        let result = f
            .state
            .rewind_thread(&f.thread, &json!({"turnId":turn}))
            .await
            .unwrap();
        assert_eq!(result["history"], expected, "{case}");
        assert!(f
            .state
            .list_fork_turn_options(&f.thread)
            .unwrap()
            .is_empty());
        assert_eq!(
            f.state
                .get_thread(&f.thread)
                .unwrap()
                .provider_session_id
                .is_none(),
            expected == "handoff",
            "{case}"
        );
    }
}

#[tokio::test]
async fn portable_rewind_transaction_failure_keeps_files_journal_and_session_state() {
    let f = Fixture::new().await;
    f.state
        .fixture_event(crate::fake::FixtureEventInput {
            r#type: "start".into(),
            thread_id: f.thread.clone(),
            text: None,
        })
        .await
        .unwrap();
    std::fs::write(f.repo.join("tracked.txt"), "keep after portable failure\n").unwrap();
    f.state
        .fixture_event(crate::fake::FixtureEventInput {
            r#type: "complete".into(),
            thread_id: f.thread.clone(),
            text: Some("keep journal".into()),
        })
        .await
        .unwrap();
    let turn = f.state.list_fork_turn_options(&f.thread).unwrap()[0]
        .turn_id
        .clone();
    f.state.db.with(|c| {
        c.execute("UPDATE thread_turns SET agent_id='foreign' WHERE id=?1", [&turn])?;
        c.execute_batch("CREATE TRIGGER refuse_portable_stage BEFORE INSERT ON kv WHEN NEW.key LIKE 'handoff:pending:%' BEGIN SELECT RAISE(ABORT,'injected portable failure'); END;")?;
        Ok(())
    }).unwrap();
    let session = f.state.get_thread(&f.thread).unwrap().provider_session_id;
    let error = f
        .state
        .rewind_thread(&f.thread, &json!({"turnId":turn,"restoreFiles":true}))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("injected portable failure"),
        "{error:#}"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "keep after portable failure\n"
    );
    assert_eq!(
        f.state.get_thread(&f.thread).unwrap().provider_session_id,
        session
    );
    assert_eq!(f.state.list_fork_turn_options(&f.thread).unwrap().len(), 1);
    assert!(f
        .state
        .db
        .get_kv(&format!("handoff:pending:{}", f.thread))
        .unwrap()
        .is_none());
    f.state
        .db
        .with(|c| {
            let archived: i64 = c.query_row(
                "SELECT COUNT(*) FROM rewound_turn_accounting WHERE thread_id=?1",
                [&f.thread],
                |r| r.get(0),
            )?;
            assert_eq!(archived, 0);
            Ok(())
        })
        .unwrap();
}

#[cfg(unix)]
#[test]
fn guarded_git_command_reopens_finite_stdin_without_shell_interpolation() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    run_git(repo, &["init", "-q", "-b", "main"]);
    let name = "file $(touch unexpected) ' with spaces.txt";
    std::fs::write(repo.join(name), "initial\n").unwrap();
    run_git(repo, &["add", "--", name]);
    std::fs::write(repo.join(name), "changed\n").unwrap();
    let input = repo.join("paths $(touch unexpected) '.bin");
    std::fs::write(&input, format!("{name}\0")).unwrap();
    // Reproduce the guardian: command's original stdin setting is discarded.
    let output = git_command(Some(&input))
        .current_dir(repo)
        .args(["checkout-index", "--force", "--stdin", "-z"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(repo.join(name)).unwrap(),
        "initial\n"
    );
    assert!(!repo.join("unexpected").exists());
}

#[tokio::test]
async fn checkpoint_preview_ignores_claims_and_loaded_harnesses_without_creating_refs() {
    let f = Fixture::new().await;
    f.state
        .capture_turn_checkpoints(&f.thread, "preview-turn", "start");
    std::fs::write(f.repo.join("tracked.txt"), "preview current files\n").unwrap();
    std::fs::write(f.repo.join("untracked.txt"), "include untracked\n").unwrap();
    std::fs::write(f.repo.join("ignored.env"), "do not include\n").unwrap();
    let other = new_thread(&f.state, &f.workspace).await;
    assert!(f.state.runtime(Provider::Codex).unwrap().session_loaded(
        f.state
            .get_thread(&other)
            .unwrap()
            .provider_session_id
            .as_deref()
            .unwrap()
    ));
    let _other = f.state.hold_harness(&other).await;
    let claim = f.state.try_claim(std::slice::from_ref(&f.thread)).unwrap();
    f.state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET status='running' WHERE id=?1",
                [&f.thread],
            )?;
            Ok(())
        })
        .unwrap();
    let before = run_git(
        &f.repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/pockymoe/",
        ],
    );
    let index = std::fs::read(f.repo.join(".git/index")).unwrap();
    let commits_before = run_git(
        &f.repo,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objecttype)",
        ],
    )
    .lines()
    .filter(|kind| *kind == "commit")
    .count();
    let db_changes: i64 = f
        .state
        .db
        .with(|c| Ok(c.query_row("SELECT total_changes()", [], |r| r.get(0))?))
        .unwrap();
    let input = json!({"turnId":"preview-turn","phase":"start"});
    for _ in 0..2 {
        let preview = f
            .state
            .checkpoint_restore(&f.thread, &input, true)
            .await
            .unwrap();
        let patch = preview["patch"].as_str().unwrap();
        assert!(patch.contains("preview current files") && patch.contains("untracked.txt"));
        assert!(!patch.contains("ignored.env"));
        assert_eq!(preview["files"].as_array().unwrap().len(), 2);
    }
    assert_eq!(
        run_git(
            &f.repo,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/pockymoe/"
            ]
        ),
        before
    );
    assert_eq!(std::fs::read(f.repo.join(".git/index")).unwrap(), index);
    let commits_after = run_git(
        &f.repo,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objecttype)",
        ],
    )
    .lines()
    .filter(|kind| *kind == "commit")
    .count();
    assert_eq!(
        commits_after, commits_before,
        "preview must not create even unreferenced commits"
    );
    let after_changes: i64 = f
        .state
        .db
        .with(|c| Ok(c.query_row("SELECT total_changes()", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(
        after_changes, db_changes,
        "preview must not update working-copy metadata or checkpoint rows"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "preview current files\n"
    );
    f.state
        .db
        .with(|c| {
            c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&f.thread])?;
            Ok(())
        })
        .unwrap();
    let error = f
        .state
        .checkpoint_restore(&f.thread, &input, false)
        .await
        .unwrap_err();
    // Check this thread first, so its transient pre-write busy error remains
    // identifiable even when another loaded thread shares the copy.
    assert!(error.is::<CheckpointBusy>(), "{error}");
    drop(claim);
    assert!(f
        .state
        .checkpoint_restore(&f.thread, &input, false)
        .await
        .is_err());
}

#[tokio::test]
async fn worktree_context_reports_repositories_missing_dirs_and_forgets_missing_copy() {
    let f = Fixture::new().await;
    let linked = f.create("linked");
    // Observe a second independent repository that is later removed from disk.
    let other_dir = f._dir.path().join("external-clone");
    std::fs::create_dir_all(&other_dir).unwrap();
    run_git(&other_dir, &["init", "-q", "-b", "main"]);
    std::fs::write(other_dir.join("readme.md"), "hello\n").unwrap();
    run_git(&other_dir, &["add", "readme.md"]);
    run_git(
        &other_dir,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "init external",
        ],
    );
    f.state
        .observe_worktree_location(
            &f.thread,
            other_dir.to_str().unwrap(),
            "commandCwd",
            "tool-ext",
            "",
        )
        .unwrap();

    // Before deleting: both repositories report repositoryPath, repositoryName, defaultBranch, exists=true.
    let before = f.state.worktree_context(&f.thread).unwrap();
    let copies = before["workingCopies"].as_array().unwrap();
    assert_eq!(copies.len(), 3);
    let primary_entry = copies
        .iter()
        .find(|c| c["id"] == before["primaryWorkingCopyId"])
        .unwrap();
    let linked_entry = copies.iter().find(|c| c["id"] == linked.id).unwrap();
    let ext_entry = copies
        .iter()
        .find(|c| c["repositoryName"] == "external-clone")
        .unwrap();
    let ext_id = ext_entry["id"].as_str().unwrap().to_owned();
    assert_eq!(primary_entry["exists"], true);
    assert_eq!(linked_entry["exists"], true);
    assert_eq!(
        linked_entry["repositoryPath"],
        primary_entry["repositoryPath"]
    );
    assert_eq!(
        linked_entry["repositoryName"],
        primary_entry["repositoryName"]
    );
    assert_eq!(ext_entry["exists"], true);
    assert_eq!(ext_entry["defaultBranch"], "main");
    assert_ne!(ext_entry["repositoryId"], primary_entry["repositoryId"]);

    // Forgetting an existing checkout on disk must be rejected.
    let still_exists = f
        .state
        .worktree_forget_missing(&f.thread, &ext_id)
        .unwrap_err();
    assert!(still_exists.to_string().contains("still exists"));

    // Delete the external clone on disk: context now marks it exists=false, status fails fast with working_copy_missing.
    std::fs::remove_dir_all(&other_dir).unwrap();
    let after_delete = f.state.worktree_context(&f.thread).unwrap();
    let missing_entry = after_delete["workingCopies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == ext_id)
        .unwrap();
    assert_eq!(missing_entry["exists"], false);
    assert_eq!(missing_entry["repositoryName"], "external-clone");

    let status_err = f
        .state
        .worktree_git_status(&f.thread, Some(&ext_id))
        .unwrap_err();
    assert!(
        status_err.to_string().contains("working_copy_missing"),
        "{status_err}"
    );

    // Forgetting the missing entry succeeds and removes it from working-context.
    let forgotten = f.state.worktree_forget_missing(&f.thread, &ext_id).unwrap();
    assert_eq!(forgotten["removed"], true);
    let after_forget = f.state.worktree_context(&f.thread).unwrap();
    assert!(after_forget["workingCopies"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["id"] != ext_id));
}

#[cfg(unix)]
#[tokio::test]
async fn commit_runs_pre_commit_hook_while_checkout_keeps_post_checkout_disabled() {
    use std::os::unix::fs::PermissionsExt;

    let f = Fixture::new().await;
    run_git(&f.repo, &["config", "user.name", "Test"]);
    run_git(&f.repo, &["config", "user.email", "test@example.invalid"]);
    let hooks_dir = f.repo.join(".git/hooks");
    std::fs::create_dir_all(&hooks_dir).unwrap();

    // pre-commit rejects files containing FORBIDDEN_MARKER and prints to both stdout & stderr.
    let pre_commit = hooks_dir.join("pre-commit");
    std::fs::write(
        &pre_commit,
        "#!/bin/sh\nif grep -q FORBIDDEN_MARKER tracked.txt; then\n  echo 'pre-commit stdout: lint failed'\n  echo 'pre-commit stderr: remove FORBIDDEN_MARKER' >&2\n  exit 1\nfi\nexit 0\n",
    )
    .unwrap();
    std::fs::set_permissions(&pre_commit, std::fs::Permissions::from_mode(0o755)).unwrap();

    // post-checkout must NOT run when switching branches.
    let checkout_marker = f.repo.join("post-checkout-ran.txt");
    let post_checkout = hooks_dir.join("post-checkout");
    std::fs::write(
        &post_checkout,
        format!("#!/bin/sh\necho ran > '{}'\n", checkout_marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&post_checkout, std::fs::Permissions::from_mode(0o755)).unwrap();

    // 1. Failing pre-commit stops commit and preserves hook output.
    std::fs::write(f.repo.join("tracked.txt"), "FORBIDDEN_MARKER\n").unwrap();
    let err = f
        .state
        .worktree_git_write(
            &f.thread,
            "commit",
            &json!({"message": "should fail hook", "all": true}),
        )
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("remove FORBIDDEN_MARKER"), "{msg}");
    assert!(msg.contains("lint failed"), "{msg}");

    // 2. Fixing the file lets pre-commit pass and commit succeed, and status exposes headSubject/headMessage.
    std::fs::write(f.repo.join("tracked.txt"), "clean value\n").unwrap();
    let ok = f
        .state
        .worktree_git_write(
            &f.thread,
            "commit",
            &json!({"message": "feat: clean commit\n\nBody details", "all": true}),
        )
        .unwrap();
    assert_eq!(ok["status"]["headSubject"], "feat: clean commit");
    assert_eq!(
        ok["status"]["headMessage"],
        "feat: clean commit\n\nBody details"
    );

    // 3. Amend also runs pre-commit and blocks when hook rejects.
    std::fs::write(f.repo.join("tracked.txt"), "FORBIDDEN_MARKER\n").unwrap();
    let amend_err = f
        .state
        .worktree_git_write(
            &f.thread,
            "commit",
            &json!({"message": "amend blocked", "amend": true, "all": true}),
        )
        .unwrap_err();
    assert!(amend_err.to_string().contains("remove FORBIDDEN_MARKER"));

    // Reset tracked.txt before switching branches.
    run_git(&f.repo, &["reset", "--hard", "HEAD"]);

    // 4. Switching branches does NOT run post-checkout hook.
    f.state
        .worktree_git_write(
            &f.thread,
            "branchCreate",
            &json!({"name": "feat/no-hook", "checkout": true}),
        )
        .unwrap();
    f.state
        .worktree_git_write(&f.thread, "checkout", &json!({"branch": "main"}))
        .unwrap();
    assert!(
        !checkout_marker.exists(),
        "post-checkout hook must stay disabled on checkout"
    );
}

#[tokio::test]
async fn branches_omit_origin_head_symref_and_mark_other_worktree_and_support_base_and_stashes() {
    let f = Fixture::new().await;
    // Set up a bare remote with HEAD -> main so refs/remotes/origin/HEAD exists.
    let remote = f._dir.path().join("origin.git");
    std::fs::create_dir_all(&remote).unwrap();
    run_git(&remote, &["init", "--bare", "-q", "-b", "main"]);
    run_git(
        &f.repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    run_git(&f.repo, &["push", "-u", "origin", "main"]);
    run_git(&f.repo, &["remote", "set-head", "origin", "main"]);

    // Create a linked worktree on another branch.
    let linked = f.create("wt-side");
    let linked_branch = linked.branch.clone().unwrap();

    // Branches list must NOT include bare "origin" (origin/HEAD symref), and MUST mark linked_branch with checkedOutIn.
    let listed = f.state.worktree_git_branches(&f.thread, None).unwrap();
    let branches = listed["branches"].as_array().unwrap();
    assert!(
        branches
            .iter()
            .all(|b| b["name"] != "origin" && !b["name"].as_str().unwrap_or("").ends_with("/HEAD")),
        "symbolic remote HEAD must be filtered: {branches:?}"
    );
    let side_entry = branches
        .iter()
        .find(|b| b["name"] == linked_branch && b["remote"] == false)
        .expect("linked branch present");
    assert!(side_entry["checkedOutIn"]["directoryName"]
        .as_str()
        .unwrap()
        .starts_with("wt-side"));
    assert!(side_entry["checkedOutIn"]["path"]
        .as_str()
        .unwrap()
        .contains("wt-side"));

    // Create a commit on main, then create a new branch from a specific base commit (HEAD~1).
    let base_sha = run_git(&f.repo, &["rev-parse", "HEAD"]);
    std::fs::write(f.repo.join("tracked.txt"), "second commit\n").unwrap();
    run_git(&f.repo, &["add", "tracked.txt"]);
    run_git(
        &f.repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "second",
        ],
    );
    let created = f
        .state
        .worktree_git_write(
            &f.thread,
            "branchCreate",
            &json!({"name": "hotfix/from-base", "base": base_sha, "checkout": true}),
        )
        .unwrap();
    assert_eq!(created["status"]["branch"], "hotfix/from-base");
    assert_eq!(created["status"]["head"], base_sha);

    // Stash apply keeps the stash; stash drop removes it.
    std::fs::write(f.repo.join("tracked.txt"), "stashed edit\n").unwrap();
    f.state
        .worktree_git_write(&f.thread, "stashPush", &json!({"message": "save work"}))
        .unwrap();
    let stashes = f.state.worktree_git_stashes(&f.thread, None).unwrap();
    assert_eq!(stashes["stashes"].as_array().unwrap().len(), 1);

    let applied = f
        .state
        .worktree_git_write(&f.thread, "stashApply", &json!({"index": 0}))
        .unwrap();
    assert_eq!(applied["status"]["stashCount"], 1);
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "stashed edit\n"
    );

    let dropped = f
        .state
        .worktree_git_write(&f.thread, "stashDrop", &json!({"index": 0}))
        .unwrap();
    assert_eq!(dropped["status"]["stashCount"], 0);
}

#[tokio::test]
async fn checkpoint_restore_single_file_preserves_others_and_preview_lists_later_edits() {
    let f = Fixture::new().await;
    // Start of turn: tracked.txt="hello\n", keep.txt="keep-before\n"
    std::fs::write(f.repo.join("keep.txt"), "keep-before\n").unwrap();
    run_git(&f.repo, &["add", "keep.txt"]);
    run_git(
        &f.repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "add keep",
        ],
    );
    f.state
        .capture_turn_checkpoints(&f.thread, "turn-single", "start");

    // Agent modifies tracked.txt, keep.txt, and creates created.txt during the turn.
    std::fs::write(f.repo.join("tracked.txt"), "agent-edit\n").unwrap();
    std::fs::write(f.repo.join("keep.txt"), "agent-keep-edit\n").unwrap();
    std::fs::write(f.repo.join("created.txt"), "agent-created\n").unwrap();
    f.state
        .capture_turn_checkpoints(&f.thread, "turn-single", "end");

    // User makes a later edit to keep.txt AFTER the turn finished.
    std::fs::write(f.repo.join("keep.txt"), "user-later-edit\n").unwrap();

    // Preview restoring before the turn must list keep.txt in laterEdits!
    let preview = f
        .state
        .checkpoint_preview(
            &f.thread,
            &json!({"turnId": "turn-single", "phase": "start"}),
        )
        .unwrap();
    let later = preview["laterEdits"].as_array().unwrap();
    assert!(
        later.iter().any(|item| item["path"] == "keep.txt"),
        "laterEdits should include keep.txt: {later:?}"
    );
    assert!(
        later.iter().all(|item| item["path"] != "tracked.txt"),
        "tracked.txt had no edits after turn end: {later:?}"
    );

    // Restore ONLY tracked.txt and created.txt from before the turn; keep.txt must remain untouched!
    let restored = f
        .state
        .checkpoint_restore(
            &f.thread,
            &json!({"turnId": "turn-single", "phase": "start", "paths": ["tracked.txt", "created.txt"]}),
            false,
        )
        .await
        .unwrap();
    assert_eq!(restored["restored"], true);
    let undo_id = restored["undoId"].as_str().unwrap().to_owned();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "initial\n"
    );
    assert!(!f.repo.join("created.txt").exists());
    assert_eq!(
        std::fs::read_to_string(f.repo.join("keep.txt")).unwrap(),
        "user-later-edit\n"
    );

    // Undo restores everything cleanly back to before the partial restore.
    f.state.checkpoint_undo(&f.thread, &undo_id).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(f.repo.join("tracked.txt")).unwrap(),
        "agent-edit\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("created.txt")).unwrap(),
        "agent-created\n"
    );
    assert_eq!(
        std::fs::read_to_string(f.repo.join("keep.txt")).unwrap(),
        "user-later-edit\n"
    );
}

#[tokio::test]
async fn stash_pop_conflict_returns_stdout_keeps_stash_and_reports_unmerged_status() {
    let f = Fixture::new().await;
    // Dirty tracked.txt, stash it, then commit a conflicting edit to tracked.txt.
    std::fs::write(f.repo.join("tracked.txt"), "local stashed edit\n").unwrap();
    f.state
        .worktree_git_write(&f.thread, "stashPush", &json!({"message": "save local"}))
        .unwrap();
    std::fs::write(f.repo.join("tracked.txt"), "remote pulled edit\n").unwrap();
    run_git(&f.repo, &["add", "tracked.txt"]);
    run_git(
        &f.repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "conflicting upstream edit",
        ],
    );

    // Popping the stash fails with conflict details printed on Git's stdout.
    let err = f
        .state
        .worktree_git_write(&f.thread, "stashPop", &json!({}))
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("CONFLICT") || msg.contains("Merge conflict"),
        "expected git stash pop stdout conflict message, got: {msg}"
    );
    assert!(
        msg.contains("stash entry is kept"),
        "expected git stash pop stderr notice that stash is kept, got: {msg}"
    );

    // Stash entry is kept AND status truthfully reports tracked.txt as conflicted (UU).
    let status = f.state.worktree_git_status(&f.thread, None).unwrap();
    assert_eq!(status["stashCount"], 1);
    let conflicted: Vec<&str> = status["conflicted"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(conflicted, vec!["tracked.txt"]);
    assert!(
        status["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| file["path"] == "tracked.txt"
                && file["indexStatus"] == "U"
                && file["worktreeStatus"] == "U"),
        "expected UU file entry in status: {status}"
    );
}

#[tokio::test]
async fn staged_rename_single_file_diff_shows_rename_not_whole_file_addition() {
    let f = Fixture::new().await;
    let original_lines: String = (1..=25)
        .map(|i| format!("export const line{i} = 'value-{i}';\n"))
        .collect();
    std::fs::create_dir_all(f.repo.join("src")).unwrap();
    std::fs::write(f.repo.join("src/old_router.ts"), &original_lines).unwrap();
    run_git(&f.repo, &["add", "src/old_router.ts"]);
    run_git(
        &f.repo,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "add old_router",
        ],
    );

    // Rename src/old_router.ts -> src/router.ts and edit 1 line (+2 / -1), then stage.
    run_git(&f.repo, &["mv", "src/old_router.ts", "src/router.ts"]);
    let edited = original_lines.replace(
        "export const line10 = 'value-10';\n",
        "export const line10 = 'renamed-10';\nexport const extra = true;\n",
    );
    std::fs::write(f.repo.join("src/router.ts"), &edited).unwrap();
    run_git(&f.repo, &["add", "src/router.ts"]);

    let status = f.state.worktree_git_status(&f.thread, None).unwrap();
    let renamed_entry = status["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "src/router.ts")
        .expect("renamed file in git status");
    assert_eq!(renamed_entry["indexStatus"], "R");
    assert_eq!(renamed_entry["originalPath"], "src/old_router.ts");

    // 1. Explicit original_path returns a real rename diff (+2 / -1), NOT @@ -0,0 +1,26 @@.
    let explicit = f
        .state
        .worktree_git_diff_options(
            &f.thread,
            None,
            "index",
            None,
            Some("src/router.ts"),
            Some("src/old_router.ts"),
            false,
        )
        .unwrap();
    let patch = explicit["patch"].as_str().unwrap();
    assert!(patch.contains("rename from src/old_router.ts"), "{patch}");
    assert!(patch.contains("rename to src/router.ts"), "{patch}");
    assert!(
        patch.contains("-export const line10 = 'value-10';"),
        "{patch}"
    );
    assert!(
        patch.contains("+export const line10 = 'renamed-10';"),
        "{patch}"
    );
    assert!(patch.contains("+export const extra = true;"), "{patch}");
    assert!(
        !patch.contains("@@ -0,0 "),
        "staged rename must not degrade into a whole-file addition: {patch}"
    );

    // 2. Auto-detected fallback when original_path is None (e.g. older callers or MCP) ALSO works.
    let auto = f
        .state
        .worktree_git_diff(&f.thread, None, "index", None, Some("src/router.ts"))
        .unwrap();
    let auto_patch = auto["patch"].as_str().unwrap();
    assert!(
        auto_patch.contains("rename from src/old_router.ts"),
        "{auto_patch}"
    );
    assert!(
        auto_patch.contains("rename to src/router.ts"),
        "{auto_patch}"
    );
    assert!(!auto_patch.contains("@@ -0,0 "), "{auto_patch}");

    // 3. Rejects invalid traversal in original_path.
    assert!(f
        .state
        .worktree_git_diff_options(
            &f.thread,
            None,
            "index",
            None,
            Some("src/router.ts"),
            Some("../outside.ts"),
            false,
        )
        .is_err());
}

fn init_test_repo(dir: &Path, file_name: &str, content: &str) {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join(file_name), content).unwrap();
    run_git(dir, &["add", file_name]);
    run_git(dir, &["commit", "-qm", "initial"]);
}

#[tokio::test]
async fn non_repo_workspace_scan_respects_depth_skips_hidden_node_modules_symlinks_caps_and_caches()
{
    let f = Fixture::new().await;
    let parent = f.repo.parent().unwrap();
    let ws_dir = parent.join("reverse");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_dir = std::fs::canonicalize(&ws_dir).unwrap();

    // Depth 1 repo (with a dirty change and a nested fixture repo inside it that must not be scanned).
    let vp_dir = ws_dir.join("vision-pipeline");
    init_test_repo(&vp_dir, "pipeline.py", "print('v1')\n");
    std::fs::write(vp_dir.join("pipeline.py"), "print('v2')\n").unwrap();
    init_test_repo(&vp_dir.join("nested-fixture"), "n.txt", "nested\n");

    // Depth 2 repo inside a plain grouping folder.
    let sub_dir = ws_dir.join("group").join("sub-repo");
    init_test_repo(&sub_dir, "sub.txt", "sub\n");

    // Depth 3 repo (beyond depth 2 -> must be skipped).
    let deep_dir = ws_dir.join("a").join("b").join("too-deep");
    init_test_repo(&deep_dir, "deep.txt", "deep\n");

    // Hidden directory and node_modules (must be skipped).
    init_test_repo(&ws_dir.join(".hidden").join("secret-repo"), "s.txt", "s\n");
    init_test_repo(
        &ws_dir.join("node_modules").join("pkg-repo"),
        "p.txt",
        "p\n",
    );

    // Symlink pointing outside the workspace (must never be followed).
    #[cfg(unix)]
    {
        let outside = parent.join("outside-repo");
        init_test_repo(&outside, "out.txt", "out\n");
        std::os::unix::fs::symlink(&outside, ws_dir.join("escape-link")).unwrap();
    }

    let ws_id = f
        .state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(ws_dir.to_string_lossy().into_owned()),
            git_url: None,
            label: Some("reverse".into()),
        })
        .unwrap()
        .id;
    let thread = new_thread(&f.state, &ws_id).await;

    // Thread has never touched any repo yet: workspace is not a Git repo, workingCopies is empty,
    // and workspaceRepositories offers exactly vision-pipeline (depth 1) and sub-repo (depth 2).
    let ctx = f.state.worktree_context(&thread).unwrap();
    assert_eq!(ctx["workspaceIsGitRepo"], false);
    assert!(ctx["workspaceRepositoryId"].is_null());
    assert_eq!(ctx["workspacePath"], ws_dir.to_string_lossy().as_ref());
    assert!(ctx["primaryWorkingCopyId"].is_null());
    assert_eq!(ctx["workingCopies"].as_array().unwrap().len(), 0);

    let discovered = ctx["workspaceRepositories"].as_array().unwrap();
    let names: Vec<&str> = discovered
        .iter()
        .map(|repo| repo["repositoryName"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["vision-pipeline", "sub-repo"]);
    assert_eq!(discovered[0]["source"], "workspace");
    assert_eq!(discovered[0]["exists"], true);
    assert_eq!(discovered[0]["defaultBranch"], "main");

    // Choosing a discovered workspace repo opens its Git status, diff, and graph without
    // polluting thread_working_copies.
    let vp_id = discovered[0]["id"].as_str().unwrap().to_owned();
    let status = f.state.worktree_git_status(&thread, Some(&vp_id)).unwrap();
    assert_eq!(status["workingCopyId"], vp_id);
    assert_eq!(status["files"][0]["path"], "pipeline.py");

    let diff = f
        .state
        .worktree_git_diff(&thread, Some(&vp_id), "worktree", None, None)
        .unwrap();
    assert!(diff["patch"].as_str().unwrap().contains("+print('v2')"));

    let graph = f
        .state
        .worktree_git_graph(
            &thread,
            &GitGraphQuery {
                working_copy_id: Some(vp_id.clone()),
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
    assert_eq!(graph["workingCopyId"], vp_id);
    assert!(!graph["commits"].as_array().unwrap().is_empty());

    let after_read = f.state.worktree_context(&thread).unwrap();
    assert_eq!(
        after_read["workingCopies"].as_array().unwrap().len(),
        0,
        "inspecting a workspace repo must not pollute thread_working_copies"
    );

    // Caching: adding a new repo does not appear until cache invalidation.
    let added_dir = ws_dir.join("alpha-new");
    init_test_repo(&added_dir, "a.txt", "a\n");
    let cached_ctx = f.state.worktree_context(&thread).unwrap();
    let cached_names: Vec<&str> = cached_ctx["workspaceRepositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|repo| repo["repositoryName"].as_str().unwrap())
        .collect();
    assert_eq!(cached_names, vec!["vision-pipeline", "sub-repo"]);

    workspace_scan::invalidate_workspace_scan_cache(&ws_dir);
    let refreshed_ctx = f.state.worktree_context(&thread).unwrap();
    let refreshed_names: Vec<&str> = refreshed_ctx["workspaceRepositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|repo| repo["repositoryName"].as_str().unwrap())
        .collect();
    assert_eq!(
        refreshed_names,
        vec!["alpha-new", "vision-pipeline", "sub-repo"]
    );

    // Count cap keeps breadth-first order (depth-1 repos before depth-2).
    let capped = workspace_scan::scan_workspace_repos_with_limits(
        &ws_dir,
        Duration::ZERO,
        2,
        workspace_scan::MAX_VISITED_DIRS,
    );
    let capped_names: Vec<&str> = capped
        .iter()
        .map(|repo| repo.repository_name.as_deref().unwrap())
        .collect();
    assert_eq!(capped_names, vec!["alpha-new", "vision-pipeline"]);
}

#[tokio::test]
async fn primary_working_copy_follows_current_cwd_and_never_points_at_deleted_copy() {
    let f = Fixture::new().await;
    // Repo workspace reports workspaceIsGitRepo=true and workspaceRepositoryId.
    let repo_ctx = f.state.worktree_context(&f.thread).unwrap();
    assert_eq!(repo_ctx["workspaceIsGitRepo"], true);
    assert!(repo_ctx["workspaceRepositoryId"].as_str().is_some());

    // Non-repo workspace holding cs2radar, vision-pipeline, and tools.
    let parent = f.repo.parent().unwrap();
    let ws_dir = parent.join("reverse-primary");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let ws_dir = std::fs::canonicalize(&ws_dir).unwrap();
    let cs2_dir = ws_dir.join("cs2radar");
    let vp_dir = ws_dir.join("vision-pipeline");
    let tools_dir = ws_dir.join("tools");
    let external_dir = parent.join("external-readonly");
    init_test_repo(&cs2_dir, "radar.rs", "fn radar() {}\n");
    init_test_repo(&vp_dir, "vision.py", "x = 1\n");
    init_test_repo(&tools_dir, "tool.sh", "echo ok\n");
    init_test_repo(&external_dir, "ext.txt", "ext\n");

    let ws_id = f
        .state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(ws_dir.to_string_lossy().into_owned()),
            git_url: None,
            label: Some("reverse".into()),
        })
        .unwrap()
        .id;
    let thread = new_thread(&f.state, &ws_id).await;

    // 1. Thread starts working in cs2radar -> cs2radar becomes primary.
    f.state
        .observe_worktree_location(&thread, cs2_dir.to_str().unwrap(), "commandCwd", "t1", "")
        .unwrap();
    let ctx1 = f.state.worktree_context(&thread).unwrap();
    assert_eq!(ctx1["workspaceIsGitRepo"], false);
    assert!(ctx1["workspaceRepositoryId"].is_null());
    let cs2_id = ctx1["workingCopies"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(ctx1["primaryWorkingCopyId"], cs2_id);

    // 2. cs2radar is deleted on disk -> still listed with exists=false, but NEVER primary.
    std::fs::remove_dir_all(&cs2_dir).unwrap();
    let ctx2 = f.state.worktree_context(&thread).unwrap();
    assert!(
        ctx2["primaryWorkingCopyId"].is_null(),
        "deleted directory must not remain primary: {ctx2}"
    );
    let cs2_missing = ctx2["workingCopies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == cs2_id)
        .unwrap();
    assert_eq!(cs2_missing["exists"], false);

    // 3. Thread moves cwd to vision-pipeline -> primary follows vision-pipeline.
    f.state
        .observe_worktree_location(&thread, vp_dir.to_str().unwrap(), "cwdChanged", "t2", "")
        .unwrap();
    let ctx3 = f.state.worktree_context(&thread).unwrap();
    let vp_entry = ctx3["workingCopies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["repositoryName"] == "vision-pipeline")
        .unwrap();
    let vp_id = vp_entry["id"].as_str().unwrap().to_owned();
    assert_eq!(ctx3["primaryWorkingCopyId"], vp_id);
    // workspaceRepositories only lists untouched workspace repos (tools), not duplicates.
    let discovered_names: Vec<&str> = ctx3["workspaceRepositories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["repositoryName"].as_str().unwrap())
        .collect();
    assert_eq!(discovered_names, vec!["tools"]);

    // 4. Reading a file in an unrelated repo must not hijack primaryWorkingCopyId.
    f.state
        .observe_worktree_location(&thread, external_dir.to_str().unwrap(), "file", "t3", "")
        .unwrap();
    let ctx4 = f.state.worktree_context(&thread).unwrap();
    assert_eq!(ctx4["primaryWorkingCopyId"], vp_id);

    // Omitting workingCopyId in status follows the live primary copy (vision-pipeline).
    let status = f.state.worktree_git_status(&thread, None).unwrap();
    assert_eq!(status["workingCopyId"], vp_id);

    // 5. Explicit worktree_use on discovered workspace repo `tools` moves primary to `tools`.
    let tools_id = ctx3["workspaceRepositories"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    f.state.worktree_use(&thread, &tools_id).await.unwrap();
    let ctx5 = f.state.worktree_context(&thread).unwrap();
    assert_eq!(ctx5["primaryWorkingCopyId"], tools_id);

    // 6. Deleting `tools` while it is thread.worktree_path clears primary and allows forgetting.
    std::fs::remove_dir_all(&tools_dir).unwrap();
    let ctx6 = f.state.worktree_context(&thread).unwrap();
    assert!(ctx6["primaryWorkingCopyId"].is_null());
    let tools_missing = ctx6["workingCopies"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == tools_id)
        .unwrap();
    assert_eq!(tools_missing["exists"], false);

    let forgotten = f.state.worktree_forget_missing(&thread, &tools_id).unwrap();
    assert_eq!(forgotten["removed"], true);
    assert!(f.state.get_thread(&thread).unwrap().worktree_path.is_none());
}

/// One finished turn (real checkpoints), then `refs` more checkpoint rows and
/// refs (packed, like an old repository) and `items` history rows.
async fn large_thread(f: &Fixture, thread: &str, refs: usize, items: usize) -> String {
    for kind in ["start", "complete"] {
        f.state
            .fixture_event(crate::fake::FixtureEventInput {
                r#type: kind.into(),
                thread_id: thread.into(),
                text: Some("done".into()),
            })
            .await
            .unwrap();
    }
    let (turn, copy, oid): (String, String, String) = f
        .state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT turn_id,copy_id,commit_oid FROM turn_checkpoints WHERE thread_id=?1 AND commit_oid IS NOT NULL LIMIT 1",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        })
        .unwrap();
    let mut input = String::new();
    f.state
        .db
        .with(|c| {
            let tx = c.unchecked_transaction()?;
            for i in 0..refs {
                let phase = format!("synthetic-{i}");
                tx.execute("INSERT INTO turn_checkpoints(thread_id,turn_id,copy_id,phase,commit_oid,status,created_at) VALUES(?1,?2,?3,?4,?5,'available',?6)",
                    params![thread, turn, copy, phase, oid, now_rfc3339()])?;
                input.push_str(&format!(
                    "create refs/pockymoe/checkpoints/{thread}/{turn}/{copy}/{phase} {oid}\n"
                ));
            }
            for i in 0..items {
                tx.execute("INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?6)",
                    params![format!("{thread}-item-{i}"), thread, turn, format!("item-{i}"),
                        json!({"kind":"agentMessage","text":format!("answer number {i} about the delete")}).to_string(), now_rfc3339()])?;
            }
            tx.commit()?;
            Ok(())
        })
        .unwrap();
    let mut child = Command::new("git")
        .current_dir(&f.repo)
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
    run_git(&f.repo, &["pack-refs", "--all"]);
    turn
}

fn thread_refs(f: &Fixture, thread: &str) -> usize {
    run_git(
        &f.repo,
        &[
            "for-each-ref",
            "--format=%(refname)",
            &format!("refs/pockymoe/checkpoints/{thread}/"),
        ],
    )
    .lines()
    .count()
}

fn thread_rows(f: &Fixture, thread: &str) -> (i64, i64, i64) {
    f.state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT (SELECT count(*) FROM thread_history_items WHERE thread_id=?1),
                        (SELECT count(*) FROM thread_turns WHERE thread_id=?1),
                        (SELECT count(*) FROM turn_checkpoints WHERE thread_id=?1)",
                [thread],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?)
        })
        .unwrap()
}

async fn wait_for_deletions(state: &Supervisor) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !state.pending_thread_deletions().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "deletion did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_large_thread_answers_at_once_and_keeps_the_runtime_responsive() {
    let f = Fixture::new().await;
    f.state.spawn_thread_deletions();
    let other = new_thread(&f.state, &f.workspace).await;
    large_thread(&f, &other, 3, 0).await;
    large_thread(&f, &f.thread, 3000, 5000).await;
    assert!(thread_refs(&f, &f.thread) >= 3000);

    // A task like the relay tunnel's tick: it must keep running, with the
    // database, while the delete runs.
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ticker =
        {
            let (state, stop) = (f.state.clone(), stop.clone());
            tokio::spawn(async move {
                let mut worst = Duration::ZERO;
                let mut last = Instant::now();
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    state
                        .db
                        .with(|c| {
                            Ok(c.query_row("SELECT count(*) FROM threads", [], |r| {
                                r.get::<_, i64>(0)
                            })?)
                        })
                        .unwrap();
                    worst = worst.max(last.elapsed());
                    last = Instant::now();
                }
                worst
            })
        };
    let started = Instant::now();
    f.state.delete_thread_releasing(&f.thread).await.unwrap();
    let answered = started.elapsed();
    assert!(f.state.get_thread(&f.thread).is_err());
    wait_for_deletions(&f.state).await;
    let finished = started.elapsed();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let worst = ticker.await.unwrap();
    eprintln!("answered in {answered:?}, finished in {finished:?}, worst tick gap {worst:?}");
    assert!(
        answered < Duration::from_secs(2),
        "answered in {answered:?}"
    );
    assert!(
        worst < Duration::from_millis(500),
        "a tick waited {worst:?}"
    );

    assert_eq!(thread_refs(&f, &f.thread), 0);
    assert_eq!(thread_rows(&f, &f.thread), (0, 0, 0));
    // Another thread's refs and rows stay.
    assert!(thread_refs(&f, &other) >= 3);
    assert!(thread_rows(&f, &other).2 >= 3);
}

#[tokio::test]
async fn a_deletion_interrupted_by_a_restart_finishes_when_the_job_starts() {
    let f = Fixture::new().await;
    large_thread(&f, &f.thread, 50, 1200).await;
    // The first step committed, then the process ended.
    f.state.begin_thread_deletion(&f.thread).unwrap();
    assert!(f.state.get_thread(&f.thread).is_err());
    assert_eq!(
        f.state.pending_thread_deletions().unwrap(),
        vec![f.thread.clone()]
    );
    let (items, turns, checkpoints) = thread_rows(&f, &f.thread);
    assert!(items >= 1200);
    assert_eq!((turns, checkpoints), (0, 0));
    assert!(thread_refs(&f, &f.thread) >= 50);

    f.state.spawn_thread_deletions();
    wait_for_deletions(&f.state).await;
    assert_eq!(thread_rows(&f, &f.thread), (0, 0, 0));
    assert_eq!(thread_refs(&f, &f.thread), 0);
}

#[tokio::test]
async fn retention_prunes_old_checkpoints_and_their_refs_in_one_pass() {
    let f = Fixture::new().await;
    let turn = large_thread(&f, &f.thread, 0, 0).await;
    let (copy, oid): (String, String) = f
        .state
        .db
        .with(|c| Ok(c.query_row("SELECT copy_id,commit_oid FROM turn_checkpoints WHERE thread_id=?1 AND commit_oid IS NOT NULL LIMIT 1", [&f.thread], |r| Ok((r.get(0)?, r.get(1)?)))?))
        .unwrap();
    // 205 older turns beyond the newest one: five fall out of the 200 kept.
    for i in 0..205 {
        let old = format!("old-{i:03}");
        let reference = format!("refs/pockymoe/checkpoints/{}/{old}/{copy}/start", f.thread);
        run_git(&f.repo, &["update-ref", &reference, &oid]);
        f.state.db.with(|c| {c.execute("INSERT INTO turn_checkpoints(thread_id,turn_id,copy_id,phase,commit_oid,status,created_at) VALUES(?1,?2,?3,'start',?4,'available',?5)",
            params![f.thread, old, copy, oid, format!("2000-01-01T00:00:{:02}.{i:03}Z", i / 100)])?; Ok(())}).unwrap();
    }
    f.state.prune_checkpoints(&f.thread).unwrap();
    let kept: i64 = f
        .state
        .db
        .with(|c| {
            Ok(c.query_row(
                "SELECT count(DISTINCT turn_id) FROM turn_checkpoints WHERE thread_id=?1",
                [&f.thread],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(kept, 200);
    for i in 0..6 {
        let reference = format!(
            "refs/pockymoe/checkpoints/{}/old-{i:03}/{copy}/start",
            f.thread
        );
        let exists = Command::new("git")
            .current_dir(&f.repo)
            .args(["show-ref", "--verify", "--quiet", &reference])
            .status()
            .unwrap()
            .success();
        assert_eq!(exists, i >= 6, "{reference}");
    }
    assert!(!turn.is_empty());
}
