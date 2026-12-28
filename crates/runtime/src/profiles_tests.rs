//! Pinning, launch and disable rules of personal profiles, on the fake harness.
use super::*;
use crate::config::RuntimeConfig;
use crate::db::Database;
use crate::fake::FakeRuntime;
use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, SendThreadPromptInput};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

struct Grants(Arc<AtomicBool>);
impl ProfileAuthority for Grants {
    fn live(&self, _: &Connection, user_id: &str, account_key_id: &str) -> Result<bool> {
        Ok(user_id == "bob" && account_key_id == "bob-key" && self.0.load(Ordering::SeqCst))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    s: Arc<Supervisor>,
    fake: Arc<FakeRuntime>,
    live: Arc<AtomicBool>,
    input: CreateThreadInput,
}

fn bob() -> ProfileHolder {
    ProfileHolder {
        user_id: "bob".into(),
        account_key_id: "bob-key".into(),
        label: "Bob".into(),
    }
}

fn fixture(authority: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut config = RuntimeConfig::from_env().unwrap();
    config.database_url = dir.path().join("db.sqlite");
    config.workspace_root = dir.path().into();
    config.treer_enabled = false;
    config.fake_runtime = true;
    config.relay_server_url = None;
    // Claude's fake harness forks sessions.
    let fake = Arc::new(FakeRuntime::new(Provider::Claude));
    let s = Arc::new(Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![fake.clone()],
    ));
    s.spawn_live_item_persister();
    let live = Arc::new(AtomicBool::new(true));
    if authority {
        s.set_profile_authority(Arc::new(Grants(live.clone())));
    }
    let ws = s
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(dir.path().to_string_lossy().into()),
            label: None,
            git_url: None,
        })
        .unwrap();
    let input = CreateThreadInput {
        workspace_id: ws.id,
        title: Some("Lead".into()),
        provider: Some(Provider::Claude),
        agent_id: None,
        model: "ios-e2e-stream".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: None,
    };
    Fixture {
        _dir: dir,
        s,
        fake,
        live,
        input,
    }
}

fn refusal(error: anyhow::Error) -> &'static str {
    error
        .downcast_ref::<ProfileRefusal>()
        .unwrap_or_else(|| panic!("not a profile refusal: {error:#}"))
        .code
}

fn prompt(text: &str) -> SendThreadPromptInput {
    serde_json::from_value(json!({ "prompt": text })).unwrap()
}

fn thread_count(s: &Supervisor) -> i64 {
    s.db.with(|c| Ok(c.query_row("SELECT count(*) FROM threads", [], |r| r.get(0))?))
        .unwrap()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn the_first_use_creates_a_private_profile_directory() {
    let f = fixture(true);
    let saved = f.s.ensure_profile(&bob()).unwrap();
    assert_eq!(saved.dir, profile_id("bob"));
    let dir = f.s.profile_dir("bob");
    assert!(dir.starts_with(f.s.profiles_root()));
    assert!(dir.join("home").is_dir());
    #[cfg(unix)]
    for path in [f.s.profiles_root(), dir.clone(), dir.join("home")] {
        assert_eq!(mode(&path), 0o700, "{}", path.display());
    }
    let written: Value =
        serde_json::from_slice(&std::fs::read(dir.join("profile.json")).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({"version":1,"userId":"bob","label":"Bob","createdAt":saved.created_at})
    );
    // A second use keeps the record and takes the newest label.
    let renamed =
        f.s.ensure_profile(&ProfileHolder {
            label: "Robert".into(),
            ..bob()
        })
        .unwrap();
    assert_eq!(renamed.created_at, saved.created_at);
    assert_eq!(renamed.label, "Robert");
    assert_eq!(f.s.profile_records().unwrap().len(), 1);
    assert!(f.s.profile_live("bob").unwrap());
    assert!(f.s.profile_homes("bob").is_empty());
    std::fs::create_dir_all(dir.join("home/.codex")).unwrap();
    std::fs::create_dir_all(dir.join("home/.config/gh")).unwrap();
    assert_eq!(f.s.profile_homes("bob"), vec!["codex", "github-cli"]);
}

#[tokio::test]
async fn threads_take_their_creators_profile() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    assert_eq!(owner.profile_user_id, None);
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    assert_eq!(held.profile_user_id.as_deref(), Some("bob"));
    assert_eq!(serde_json::to_value(&held).unwrap()["profileUserId"], "bob");
    assert!(serde_json::to_value(&owner)
        .unwrap()
        .get("profileUserId")
        .is_none());
    // Subthreads and delegates inherit their parent's, whatever is asked.
    for (parent, expected) in [(&owner, None), (&held, Some("bob"))] {
        let mut child = f.input.clone();
        child.parent_thread_id = Some(parent.id.clone());
        let child =
            f.s.create_thread_for_profile(child, Some("someone-else".into()))
                .await
                .unwrap();
        assert_eq!(child.profile_user_id.as_deref(), expected);
        // A detached thread an agent creates keeps its creator's too.
        let detached =
            f.s.create_thread_with(
                f.input.clone(),
                crate::interaction::AgentOptions {
                    detached_from: Some(parent.id.clone()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(detached.profile_user_id.as_deref(), expected);
        // A fork reloads a session in the source's profile.
        let fork = f.s.fork_thread(&parent.id).await.unwrap();
        assert_eq!(fork.profile_user_id.as_deref(), expected);
    }
}

#[tokio::test]
async fn turns_record_the_profile_they_ran_with() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    f.s.prompt(&held.id, prompt("hello")).await.unwrap();
    let recorded = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let row: Option<(Option<String>, String)> =
                f.s.db
                    .with(|c| {
                        Ok(c.query_row(
                            "SELECT t.profile_user_id, h.item_json FROM thread_turns t
                         JOIN thread_history_items h ON h.turn_id=t.id AND h.item_id=t.id||':user'
                         WHERE t.thread_id=?1",
                            [&held.id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?)
                    })
                    .unwrap();
            if let Some(row) = row {
                return row;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(recorded.0.as_deref(), Some("bob"));
    let item: Value = serde_json::from_str(&recorded.1).unwrap();
    assert_eq!(item["profileUserId"], "bob");
}

#[tokio::test]
async fn a_disabled_profile_refuses_prompts_children_and_automations() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    let definition: pockymoe_protocol::AutomationDefinition = serde_json::from_value(json!({
        "name": "hourly",
        "trigger": {"kind":"interval","everySeconds":3600,"anchorAt":"2030-01-01T01:00:00Z"},
        "action": {"kind":"prompt","text":"hello automation"},
    }))
    .unwrap();
    f.s.automation_create(&held.id, definition, None).unwrap();
    // The grant ends: the thread is read-only for everyone, the owner included.
    f.live.store(false, Ordering::SeqCst);
    assert!(!f.s.profile_live("bob").unwrap());
    assert_eq!(
        refusal(
            f.s.accept_prompt(&held.id, &prompt("hi"))
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    let mut child = f.input.clone();
    child.parent_thread_id = Some(held.id.clone());
    let before = thread_count(&f.s);
    assert_eq!(
        refusal(f.s.create_thread(child).await.unwrap_err()),
        "profile_disabled"
    );
    assert_eq!(
        refusal(
            f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    assert_eq!(thread_count(&f.s), before);
    assert_eq!(
        refusal(f.s.fork_thread(&held.id).await.unwrap_err()),
        "profile_disabled"
    );
    // A scheduled run queues its prompt but no turn starts.
    f.s.automation_tick("2030-01-01T01:00:00Z").await.unwrap();
    assert!(f.s.drain_steers(&held.id).await.is_err());
    let turns: i64 =
        f.s.db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM thread_turns WHERE thread_id=?1",
                    [&held.id],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
    assert_eq!(turns, 0);
    // Nor do settings, compaction, goals, harness switches or forks to
    // another harness touch it.
    assert_eq!(
        refusal(
            f.s.update_settings(&held.id, None, Some("high".into()), None, None, None, None)
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    assert_eq!(
        refusal(f.s.compact_thread(&held.id).await.unwrap_err()),
        "profile_disabled"
    );
    assert_eq!(
        refusal(
            f.s.thread_goal(&held.id, Some("goal".into()), None, None, false)
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    let target: crate::service::HarnessSwitchInput =
        serde_json::from_value(json!({"provider":"claude","agentId":"claude"})).unwrap();
    assert_eq!(
        refusal(
            f.s.switch_thread_harness(&held.id, target.clone())
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    assert_eq!(
        refusal(
            f.s.fork_thread_to_harness(&held.id, None, target)
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    // The owner's own threads are untouched.
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    f.s.accept_prompt(&owner.id, &prompt("hi")).await.unwrap();
    // A later live grant re-enables the same profile.
    f.live.store(true, Ordering::SeqCst);
    f.s.accept_prompt(&held.id, &prompt("again")).await.unwrap();
}

#[tokio::test]
async fn without_a_grant_check_every_person_profile_is_disabled() {
    let f = fixture(false);
    f.s.ensure_profile(&bob()).unwrap();
    assert!(!f.s.profile_live("bob").unwrap());
    assert_eq!(
        refusal(
            f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    // A profile that was never created is not live either.
    let g = fixture(true);
    assert!(!g.s.profile_live("bob").unwrap());
}

#[tokio::test]
async fn a_runtime_that_cannot_launch_in_a_profile_never_starts_one() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    f.fake.set_profile_launch(false);
    let before = thread_count(&f.s);
    let starts = f.fake.started_sessions().len();
    assert_eq!(
        refusal(
            f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
                .await
                .unwrap_err()
        ),
        "profile_launch_unavailable"
    );
    assert_eq!(thread_count(&f.s), before);
    assert_eq!(f.fake.started_sessions().len(), starts);
    assert_eq!(
        refusal(
            f.s.accept_prompt(&held.id, &prompt("hi"))
                .await
                .unwrap_err()
        ),
        "profile_launch_unavailable"
    );
    // The owner's profile runs as before.
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    f.s.accept_prompt(&owner.id, &prompt("hi")).await.unwrap();
}

#[tokio::test]
async fn deleting_a_profile_keeps_its_threads_as_read_only_history() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    let dir = f.s.profile_dir("bob");
    std::fs::create_dir_all(dir.join("home/.codex")).unwrap();
    std::fs::write(dir.join("home/.codex/auth.json"), "{}").unwrap();
    assert!(f.s.profile_size("bob") >= 2);
    f.s.db
        .with(|c| {
            c.execute(
                "UPDATE threads SET status='running' WHERE id=?1",
                [&held.id],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        refusal(f.s.delete_profile("bob").await.unwrap_err()),
        "profile_busy"
    );
    assert!(dir.exists());
    f.s.db
        .with(|c| {
            c.execute("UPDATE threads SET status='idle' WHERE id=?1", [&held.id])?;
            Ok(())
        })
        .unwrap();
    f.s.delete_profile("bob").await.unwrap();
    assert!(!dir.exists());
    assert!(f.s.profile_records().unwrap().is_empty());
    assert!(f
        .s
        .profile_record("bob")
        .unwrap()
        .unwrap()
        .deleted_at
        .is_some());
    assert!(f.s.delete_profile("bob").await.is_err());
    let kept = f.s.get_thread(&held.id).unwrap();
    assert_eq!(kept.profile_user_id.as_deref(), Some("bob"));
    assert_eq!(f.s.profile_label("bob"), "Bob");
    assert_eq!(
        refusal(
            f.s.accept_prompt(&held.id, &prompt("hi"))
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    // The next use starts an empty setup under the same name, as a new
    // generation: the old thread stays read-only, a new one runs.
    let again = f.s.ensure_profile(&bob()).unwrap();
    assert_eq!(again.generation, 2);
    assert!(dir.join("home").is_dir());
    assert!(!dir.join("home/.codex").exists());
    assert_eq!(
        refusal(
            f.s.accept_prompt(&held.id, &prompt("hi"))
                .await
                .unwrap_err()
        ),
        "profile_disabled"
    );
    let mut child = f.input.clone();
    child.parent_thread_id = Some(held.id.clone());
    assert_eq!(
        refusal(f.s.create_thread(child).await.unwrap_err()),
        "profile_disabled"
    );
    let fresh =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    f.s.accept_prompt(&fresh.id, &prompt("hi")).await.unwrap();
}

#[tokio::test]
async fn a_profile_belongs_to_the_account_key_it_was_created_for() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let rotated = ProfileHolder {
        account_key_id: "bob-new-key".into(),
        ..bob()
    };
    assert_eq!(
        refusal(f.s.ensure_profile(&rotated).unwrap_err()),
        "profile_key_mismatch"
    );
    assert_eq!(
        f.s.profile_record("bob").unwrap().unwrap().account_key_id,
        "bob-key"
    );
    // Deleted by the owner, it starts again for the new key.
    f.s.delete_profile("bob").await.unwrap();
    assert_eq!(
        f.s.ensure_profile(&rotated).unwrap().account_key_id,
        "bob-new-key"
    );
    // The grant check sees the recorded key: here, only "bob-key" is live.
    assert!(!f.s.profile_live("bob").unwrap());
}

#[cfg(unix)]
#[tokio::test]
async fn harness_homes_are_reported_only_as_real_directories() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let home = f.s.profile_dir("bob").join("home");
    let elsewhere = f._dir.path().join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("gh")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.join(".codex")).unwrap();
    std::fs::create_dir_all(home.join(".config")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("gh"), home.join(".config/gh")).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    assert_eq!(f.s.profile_homes("bob"), vec!["claude"]);
}

#[tokio::test]
async fn agents_drive_a_profile_thread_only_from_the_same_profile() {
    use crate::interaction::AgentRequester;
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    let mut child = f.input.clone();
    child.parent_thread_id = Some(held.id.clone());
    let delegate = f.s.create_thread(child).await.unwrap();
    // Owner-profile targets are unchanged.
    for requester in [
        AgentRequester::Owner,
        AgentRequester::Thread(&held.id),
        AgentRequester::Peer,
    ] {
        f.s.ensure_agent_drives(requester, &owner.id).unwrap();
    }
    f.s.ensure_agent_drives(AgentRequester::Owner, &held.id)
        .unwrap();
    f.s.ensure_agent_drives(AgentRequester::Thread(&delegate.id), &held.id)
        .unwrap();
    for requester in [
        AgentRequester::Thread(&owner.id),
        AgentRequester::Peer,
        AgentRequester::Outsider,
    ] {
        assert_eq!(
            refusal(f.s.ensure_agent_drives(requester, &held.id).unwrap_err()),
            "profile_mismatch"
        );
    }
}

#[tokio::test]
async fn profile_threads_run_through_the_acp_adapter() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    // Claude with no agent runs natively for the owner, through its ACP
    // adapter in a person's profile.
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    assert_eq!(owner.harness_protocol.as_deref(), Some("native"));
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    assert_eq!(held.agent_id.as_deref(), Some("claude"));
    assert_eq!(held.harness_protocol.as_deref(), Some("acp"));
    assert_eq!(held.agent_key().as_deref(), Some("acp:claude"));
}

#[tokio::test]
async fn keyring_harnesses_are_refused_for_profiles() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    for agent in ["cursor", "copilot"] {
        let mut input = f.input.clone();
        input.agent_id = Some(agent.into());
        let before = thread_count(&f.s);
        assert_eq!(
            refusal(
                f.s.create_thread_for_profile(input.clone(), Some("bob".into()))
                    .await
                    .unwrap_err()
            ),
            "profile_harness_unsupported"
        );
        assert_eq!(thread_count(&f.s), before);
        // The owner may still use them.
        f.s.create_thread(input).await.unwrap();
    }
}

#[tokio::test]
async fn profile_threads_cannot_use_the_owner_host_or_connections() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    for action in ["create", "publish", "merge", "watch", "generate", "scan"] {
        assert_eq!(
            refusal(
                f.s.source_control_action(&held.id, action, json!({"number": 1}))
                    .await
                    .unwrap_err()
            ),
            "profile_host_unsupported",
            "{action}"
        );
    }
    assert_eq!(
        refusal(
            f.s.source_review_action(&held.id, &json!({"number": 1}))
                .await
                .unwrap_err()
        ),
        "profile_host_unsupported"
    );
    // Local bookkeeping stays available.
    f.s.source_control_action(&held.id, "links", json!({}))
        .await
        .unwrap();
    assert_eq!(
        refusal(f.s.ensure_owner_connections_allowed(&held.id).unwrap_err()),
        "profile_connection_refused"
    );
    f.s.ensure_owner_host_allowed(&owner.id).unwrap();
    f.s.ensure_owner_connections_allowed(&owner.id).unwrap();
    // A child of the person's thread is theirs too.
    let mut child = f.input.clone();
    child.parent_thread_id = Some(held.id.clone());
    let child = f.s.create_thread(child).await.unwrap();
    assert_eq!(
        refusal(f.s.ensure_owner_host_allowed(&child.id).unwrap_err()),
        "profile_host_unsupported"
    );
}

/// A real ACP harness started for a pinned thread records its environment.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_pinned_thread_launches_its_harness_in_the_profile_homes() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("agent.py");
    std::fs::write(
        &script,
        format!(
            "import os,json\nwith open(os.path.join({:?}, 'envs.jsonl'),'a') as f: f.write(json.dumps(dict(os.environ))+'\\n')\n{}",
            dir.path().to_str().unwrap(),
            include_str!("../tests/fixtures/fake_acp_agent.py")
        ),
    )
    .unwrap();
    let python = which::which("python3").unwrap();
    let mut config = RuntimeConfig::from_env().unwrap();
    config.database_url = dir.path().join("db.sqlite");
    config.workspace_root = dir.path().into();
    config.treer_enabled = false;
    config.relay_server_url = None;
    let runtime = Arc::new(crate::acp::AcpRuntime::catalog(
        Some(shell_words::join([
            python.to_str().unwrap(),
            script.to_str().unwrap(),
        ])),
        5_000,
    ));
    let s = Arc::new(Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![runtime],
    ));
    s.set_profile_authority(Arc::new(Grants(Arc::new(AtomicBool::new(true)))));
    s.configure_cli("http://127.0.0.1:1".into());
    s.ensure_profile(&bob()).unwrap();
    // An owner credential the Supervisor inherited. Only these tests read it.
    std::env::set_var("XAI_API_KEY", "owner-xai-key");
    let ws = s
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(dir.path().to_string_lossy().into()),
            label: None,
            git_url: None,
        })
        .unwrap();
    let input = CreateThreadInput {
        workspace_id: ws.id,
        title: None,
        provider: Some(Provider::Acp),
        agent_id: Some("custom".into()),
        model: "default".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: None,
    };
    let owner = s.create_thread(input.clone()).await.unwrap();
    let held = s
        .create_thread_for_profile(input, Some("bob".into()))
        .await
        .unwrap();
    std::env::remove_var("XAI_API_KEY");
    let envs: Vec<std::collections::BTreeMap<String, String>> =
        std::fs::read_to_string(dir.path().join("envs.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let of = |thread: &str| {
        envs.iter()
            .find(|env| env.get("POCKYMOE_THREAD_ID").map(String::as_str) == Some(thread))
            .unwrap_or_else(|| panic!("no launch recorded for {thread}"))
    };
    let home = s.profile_dir("bob").join("home");
    let path = |relative: &str| home.join(relative).to_string_lossy().into_owned();
    let bob_env = of(&held.id);
    assert_eq!(bob_env["CODEX_HOME"], path(".codex"));
    assert_eq!(bob_env["CLAUDE_CONFIG_DIR"], path(".claude"));
    assert_eq!(bob_env["GEMINI_CLI_HOME"], home.to_string_lossy());
    assert_eq!(bob_env["GH_CONFIG_DIR"], path(".config/gh"));
    assert_eq!(bob_env["GIT_CONFIG_GLOBAL"], path(".gitconfig"));
    assert!(bob_env["GIT_SSH_COMMAND"].contains(&path(".ssh/id_ed25519")));
    assert!(!bob_env.contains_key("XAI_API_KEY"));
    assert!(!bob_env.contains_key("SSH_AUTH_SOCK"));
    let owner_env = of(&owner.id);
    assert_eq!(owner_env["XAI_API_KEY"], "owner-xai-key");
    assert!(owner_env
        .values()
        .all(|value| !value.contains(home.to_str().unwrap())));
}

#[tokio::test]
async fn starts_and_forks_run_in_the_thread_profile() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let held =
        f.s.create_thread_for_profile(f.input.clone(), Some("bob".into()))
            .await
            .unwrap();
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    let seen = |op: &str| {
        f.fake
            .launch_profiles()
            .into_iter()
            .filter(|(o, _)| *o == op)
            .map(|(_, p)| p)
            .collect::<Vec<_>>()
    };
    assert_eq!(seen("start"), [Some("bob".to_string()), None]);
    f.s.fork_thread(&held.id).await.unwrap();
    f.s.fork_thread(&owner.id).await.unwrap();
    assert_eq!(seen("fork"), [Some("bob".to_string()), None]);
}

#[tokio::test]
async fn a_spawned_task_keeps_the_profile_it_was_started_in() {
    let profile = crate::profile_launch::LaunchProfile {
        user_id: "bob".into(),
        home: "/p/home".into(),
    };
    let seen = crate::interaction::with_launch_profile(Some(profile), async {
        tokio::spawn(crate::interaction::in_current_profile(async {
            crate::interaction::launch_profile().map(|p| p.user_id)
        }))
        .await
        .unwrap()
    })
    .await;
    assert_eq!(seen.as_deref(), Some("bob"));
}

#[tokio::test]
async fn an_unreadable_profile_fails_closed() {
    let f = fixture(true);
    f.s.ensure_profile(&bob()).unwrap();
    let owner = f.s.create_thread(f.input.clone()).await.unwrap();
    // The pin cannot be read.
    f.s.db
        .with(|c| {
            c.execute_batch("ALTER TABLE threads RENAME COLUMN profile_user_id TO lost")?;
            Ok(())
        })
        .unwrap();
    assert!(f.s.ensure_owner_host_allowed(&owner.id).is_err());
    assert!(f.s.ensure_owner_connections_allowed(&owner.id).is_err());
    assert!(f
        .s
        .with_thread_profile(Some(&owner.id), async { Ok(()) })
        .await
        .is_err());
    let profile =
        f.s.with_cli_context(&owner.id, async { crate::interaction::launch_profile() })
            .await
            .unwrap();
    assert_eq!(profile, crate::profile_launch::LaunchProfile::unavailable());
    assert!(profile.check().is_err());
    f.s.db
        .with(|c| {
            c.execute_batch("ALTER TABLE threads RENAME COLUMN lost TO profile_user_id")?;
            Ok(())
        })
        .unwrap();
}
