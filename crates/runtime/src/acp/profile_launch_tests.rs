//! A harness launched in a person's profile (docs/device-profiles.md).
use super::*;
use crate::profile_launch::{LaunchProfile, OWNER_CREDENTIALS};
use std::collections::BTreeMap;

fn bob(dir: &std::path::Path) -> LaunchProfile {
    LaunchProfile {
        user_id: "bob".into(),
        home: dir.join("profiles/bob/home"),
    }
}

fn def(id: &str, command: &str) -> AcpAgentDef {
    AcpAgentDef {
        id: id.into(),
        display_name: id.into(),
        description: String::new(),
        transport: "acp".into(),
        base_command: command.into(),
        server_command: command.into(),
        install_command: None,
        model_list_command: None,
        sign_in_command: None,
    }
}

/// An ACP agent that records its environment, then answers like the fake.
fn recording_agent(dir: &std::path::Path) -> String {
    let script = dir.join("agent.py");
    std::fs::write(
        &script,
        format!(
            "import os,json\nwith open(os.path.join({:?}, 'envs.jsonl'),'a') as f: f.write(json.dumps(dict(os.environ))+'\\n')\n{}",
            dir.to_str().unwrap(),
            include_str!("../../tests/fixtures/fake_acp_agent.py")
        ),
    )
    .unwrap();
    let python = which::which("python3").unwrap();
    shell_words::join([python.to_str().unwrap(), script.to_str().unwrap()])
}

fn recorded(dir: &std::path::Path) -> Vec<BTreeMap<String, String>> {
    std::fs::read_to_string(dir.join("envs.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn the_launch_environment_of_a_profile_comes_from_the_profile_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
    let auth = Arc::new(
        crate::antigravity_auth::AntigravityAuthState::new(&db)
            .with_home_override(dir.path().to_path_buf()),
    );
    auth.set_enabled(&db, true).unwrap();
    let runtime = AcpRuntime::catalog(None, 5_000)
        .with_upstreams(crate::upstreams::directory(&dir.path().join("db.sqlite")));
    runtime.configure_antigravity_auth(auth);
    let profile = bob(dir.path());
    let home = profile.home.clone();
    let (codex, claude, antigravity) =
        crate::interaction::with_launch_profile(Some(profile), async {
            (
                runtime.launch_environment(&def("codex", "codex-acp")),
                runtime.launch_environment(&def("claude", "claude-agent-acp")),
                runtime.launch_environment(&def("antigravity", "agy acp")),
            )
        })
        .await;
    let map = |env: &[(&'static str, String)]| -> BTreeMap<&'static str, String> {
        env.iter().cloned().collect()
    };
    let codex = map(&codex);
    assert_eq!(codex["CODEX_HOME"], home.join(".codex").to_string_lossy());
    assert!(codex.contains_key("CODEX_PATH"));
    let claude = map(&claude);
    assert_eq!(
        claude["CLAUDE_CONFIG_DIR"],
        home.join(".claude").to_string_lossy()
    );
    // No owner upstream key, base URL or native-OAuth switch.
    for env in [&codex, &claude] {
        assert!(env.keys().all(|key| !key.starts_with("ANTHROPIC_")
            && !key.starts_with("OPENAI_")
            && *key != crate::upstreams::native::CLEAN_OAUTH_ENV));
        assert!(env.keys().all(|key| !OWNER_CREDENTIALS.contains(key)));
    }
    let antigravity = map(&antigravity);
    assert_eq!(antigravity["HOME"], home.to_string_lossy());
    assert_eq!(antigravity["AGY_CLI_FORCE_FILE_TOKEN_STORAGE"], "true");
    // The owner's launch is unchanged: no profile home anywhere.
    let owner = runtime.launch_environment(&def("antigravity", "agy acp"));
    assert!(owner
        .iter()
        .all(|(_, value)| !value.contains("profiles/bob")));
    assert!(!owner.iter().any(|(key, _)| *key == "HOME"));
}

#[tokio::test]
async fn caches_and_live_processes_are_kept_per_profile() {
    let dir = tempfile::tempdir().unwrap();
    let owner = agent_cache_key("codex");
    let profile = crate::interaction::with_launch_profile(Some(bob(dir.path())), async {
        agent_cache_key("codex")
    })
    .await;
    assert_eq!(owner, "codex");
    assert_eq!(
        profile,
        format!("codex#{}", crate::profiles::profile_id("bob"))
    );
}

#[tokio::test]
async fn a_harness_in_a_profile_starts_with_its_homes_and_without_owner_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let command = recording_agent(dir.path());
    let profile = bob(dir.path());
    let home = profile.home.clone();
    // A caller that put owner credentials in the launch: they are removed
    // after it, whatever it added.
    let extra = vec![
        ("GH_TOKEN", "owner-token".to_string()),
        ("ANTHROPIC_API_KEY", "owner-key".to_string()),
        ("SSH_AUTH_SOCK", "/tmp/owner-agent".to_string()),
        ("KEEP", "1".to_string()),
    ];
    let cwd = dir.path().to_str().unwrap().to_string();
    let (process, _, _) = crate::interaction::with_launch_profile(Some(profile), async {
        AcpProcess::spawn_harness(Some("codex"), &command, &cwd, &extra).await
    })
    .await
    .unwrap();
    process
        .request("initialize", json!({"protocolVersion": 1}))
        .await
        .unwrap();
    assert_eq!(process.profile.as_ref().unwrap().0, "bob");
    process.shutdown().await.unwrap();
    // The owner's launch of the same thing keeps what it was given.
    let (owner, _, _) = AcpProcess::spawn_harness(Some("codex"), &command, &cwd, &extra)
        .await
        .unwrap();
    owner
        .request("initialize", json!({"protocolVersion": 1}))
        .await
        .unwrap();
    assert!(owner.profile.is_none());
    owner.shutdown().await.unwrap();
    let envs = recorded(dir.path());
    let (held, owners) = (&envs[0], &envs[1]);
    for key in OWNER_CREDENTIALS {
        assert!(
            !held.contains_key(*key),
            "{key} reached the profile's harness"
        );
    }
    assert_eq!(held["KEEP"], "1");
    assert_eq!(held["CODEX_HOME"], home.join(".codex").to_string_lossy());
    assert_eq!(
        held["GH_CONFIG_DIR"],
        home.join(".config/gh").to_string_lossy()
    );
    assert_eq!(
        held["GIT_CONFIG_GLOBAL"],
        home.join(".gitconfig").to_string_lossy()
    );
    assert!(held["GIT_SSH_COMMAND"]
        .starts_with("ssh -F none -o IdentitiesOnly=yes -o IdentityAgent=none"));
    // HOME is the profile's, so the owner's shell rc files are never read.
    assert_eq!(held["HOME"], home.to_string_lossy());
    assert_eq!(held["ZDOTDIR"], home.to_string_lossy());
    assert_eq!(held["GNUPGHOME"], home.join(".gnupg").to_string_lossy());
    assert!(home.join(".gnupg").is_dir());
    // No keyring: no session bus, and a private runtime directory that exists.
    assert_eq!(held["DBUS_SESSION_BUS_ADDRESS"], "disabled:");
    let run = std::path::Path::new(&held["XDG_RUNTIME_DIR"]);
    assert_eq!(run, home.parent().unwrap().join("run"));
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(run).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    // The profile's ssh shims come first on PATH.
    assert_eq!(
        std::env::split_paths(&held["PATH"]).next(),
        Some(home.parent().unwrap().join("bin"))
    );
    // Codex keeps its tokens in files of the profile.
    assert!(std::fs::read_to_string(home.join(".codex/config.toml"))
        .unwrap()
        .contains("mcp_oauth_credentials_store = \"file\""));
    // Nothing outside the allowlist, the profile and what was passed.
    for key in held.keys() {
        assert!(
            crate::profile_launch::inherited(key)
                || extra.iter().any(|(k, _)| k == key)
                || key == "CODEX_PATH"
                || crate::profile_launch::launch(&bob(dir.path()), Some("codex"))
                    .set
                    .iter()
                    .any(|(k, _)| k == key),
            "{key} reached the profile's harness"
        );
    }
    assert_eq!(owners["GH_TOKEN"], "owner-token");
    assert_ne!(owners.get("CODEX_HOME"), held.get("CODEX_HOME"));
}

#[tokio::test]
async fn a_model_list_command_runs_in_the_profile_environment() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("models.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"- home=$HOME\"\necho \"- gh=${GH_TOKEN:-none}\"\necho \"- key=${XAI_API_KEY:-none}\"\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut agent = def("custom", "unused");
    agent.model_list_command = Some(script.to_string_lossy().into_owned());
    let extra = vec![("GH_TOKEN", "owner-token".to_string())];
    let profile = bob(dir.path());
    let home = profile.home.clone();
    let models = crate::interaction::with_launch_profile(Some(profile), async {
        list_command_models(&agent, &extra)
    })
    .await;
    let names = models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    assert_eq!(
        names,
        [
            format!("home={}", home.display()),
            "gh=none".into(),
            "key=none".into()
        ]
    );
    // An unreadable profile runs nothing.
    let none = crate::interaction::with_launch_profile(Some(LaunchProfile::unavailable()), async {
        list_command_models(&agent, &extra)
    })
    .await;
    assert!(none.is_empty());
    // The owner's run keeps what it was given.
    let owner = list_command_models(&agent, &extra);
    assert!(owner.iter().any(|m| m.id == "gh=owner-token"));
}
