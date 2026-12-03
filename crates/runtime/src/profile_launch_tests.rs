use super::*;
use rand::{seq::SliceRandom, Rng, SeedableRng};

fn env_of(env: &ProfileEnv) -> BTreeMap<&'static str, String> {
    env.set.iter().cloned().collect()
}

const PROFILE_HOMES: &[&str] = &[
    "HOME",
    "ZDOTDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "GNUPGHOME",
    "CODEX_HOME",
    "CLAUDE_CONFIG_DIR",
    "GEMINI_CLI_HOME",
    "GROK_HOME",
    "DSH_HOME",
    "OPENCODE_HOME",
    "GH_CONFIG_DIR",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_SSH_COMMAND",
    "GIT_TERMINAL_PROMPT",
    "GH_PROMPT_DISABLED",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "BROWSER",
    "GH_BROWSER",
];

#[test]
fn every_harness_gets_the_profile_homes_and_loses_the_owner_credentials() {
    let home = Path::new("/db.profiles/pid/home");
    let owner = Path::new("/home/owner");
    for harness in [
        None,
        Some("codex"),
        Some("claude"),
        Some("gemini"),
        Some("grok"),
        Some("deepseek"),
        Some("custom"),
    ] {
        let env = launch_with(home, owner, harness, |_| None);
        let set = env_of(&env);
        assert_eq!(
            set.keys().copied().collect::<Vec<_>>(),
            {
                let mut keys = PROFILE_HOMES.to_vec();
                keys.sort();
                keys
            },
            "{harness:?}"
        );
        assert_eq!(set["CODEX_HOME"], "/db.profiles/pid/home/.codex");
        assert_eq!(set["CLAUDE_CONFIG_DIR"], "/db.profiles/pid/home/.claude");
        assert_eq!(set["GEMINI_CLI_HOME"], "/db.profiles/pid/home");
        assert_eq!(set["GROK_HOME"], "/db.profiles/pid/home/.grok");
        assert_eq!(set["DSH_HOME"], "/db.profiles/pid/home/.dsh");
        assert_eq!(
            set["OPENCODE_HOME"],
            "/db.profiles/pid/home/.local/share/opencode"
        );
        assert_eq!(set["GH_CONFIG_DIR"], "/db.profiles/pid/home/.config/gh");
        assert_eq!(set["GIT_CONFIG_GLOBAL"], "/db.profiles/pid/home/.gitconfig");
        assert_eq!(set["GIT_CONFIG_NOSYSTEM"], "1");
        assert_eq!(set["GIT_TERMINAL_PROMPT"], "0");
        assert_eq!(set["GH_PROMPT_DISABLED"], "1");
        // The keyring is unreachable: no session bus, a private runtime dir.
        assert_eq!(set["DBUS_SESSION_BUS_ADDRESS"], "disabled:");
        assert_eq!(set["XDG_RUNTIME_DIR"], "/db.profiles/pid/run");
        // No browser opens on the device: logins print their address.
        assert_eq!(set["BROWSER"], "/db.profiles/pid/bin/pm-print-url");
        assert_eq!(set["GH_BROWSER"], "/db.profiles/pid/bin/pm-print-url");
        assert_eq!(env.path_prefix, Some(PathBuf::from("/db.profiles/pid/bin")));
        // HOME, the shell's rc files and the XDG directories are the
        // profile's, so the owner's shell startup files are never read.
        assert_eq!(set["HOME"], "/db.profiles/pid/home");
        assert_eq!(set["ZDOTDIR"], "/db.profiles/pid/home");
        assert_eq!(set["XDG_CONFIG_HOME"], "/db.profiles/pid/home/.config");
        assert_eq!(set["XDG_CACHE_HOME"], "/db.profiles/pid/home/.cache");
        assert_eq!(set["GNUPGHOME"], "/db.profiles/pid/home/.gnupg");
        assert_eq!(env.remove, OWNER_CREDENTIALS);
    }
}

#[test]
fn the_removed_credentials_cover_the_owner_billing_and_identity() {
    for key in [
        "SSH_AUTH_SOCK",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GH_HOST",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "XAI_API_KEY",
        "DEEPSEEK_API_KEY",
        "GIT_ASKPASS",
        "SSH_ASKPASS",
    ] {
        assert!(OWNER_CREDENTIALS.contains(&key), "{key}");
        assert!(!inherited(key), "{key}");
    }
    // The gh variables the git tools strip, except the configuration
    // directory a profile points at its own.
    for key in crate::source_control::git_state::GH_ENVIRONMENT {
        assert_eq!(
            OWNER_CREDENTIALS.contains(&key),
            key != "GH_CONFIG_DIR",
            "{key}"
        );
        assert!(!inherited(key), "{key}");
    }
    // The allowlist holds no credential and no session bus.
    for key in OWNER_CREDENTIALS {
        assert!(!inherited(key), "{key}");
    }
    for key in [
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
        "XDG_CONFIG_HOME",
        "AWS_SECRET_ACCESS_KEY",
        "NPM_TOKEN",
    ] {
        assert!(!inherited(key), "{key}");
    }
}

#[test]
fn toolchains_stay_at_the_owner_locations() {
    let dir = tempfile::tempdir().unwrap();
    let owner = dir.path().join("owner");
    for existing in [".nvm", ".rustup", ".local/share/pnpm"] {
        std::fs::create_dir_all(owner.join(existing)).unwrap();
    }
    let owner_env = |key: &str| match key {
        "CARGO_HOME" => Some("/opt/cargo".to_string()),
        "NPM_CONFIG_PREFIX" => Some("/opt/npm".to_string()),
        _ => None,
    };
    let home = dir.path().join("p/home");
    let env = launch_with(&home, &owner, Some("antigravity"), owner_env);
    let set = env_of(&env);
    // An owner value wins; otherwise the owner's default when it exists.
    assert_eq!(set["CARGO_HOME"], "/opt/cargo");
    assert_eq!(set["NPM_CONFIG_PREFIX"], "/opt/npm");
    assert_eq!(set["NVM_DIR"], owner.join(".nvm").to_string_lossy());
    assert_eq!(set["RUSTUP_HOME"], owner.join(".rustup").to_string_lossy());
    assert_eq!(
        set["PNPM_HOME"],
        owner.join(".local/share/pnpm").to_string_lossy()
    );
    for absent in [
        "GOPATH",
        "PYENV_ROOT",
        "RBENV_ROOT",
        "BUN_INSTALL",
        "VOLTA_HOME",
        "npm_config_prefix",
    ] {
        assert!(!set.contains_key(absent), "{absent}");
    }
    // Configuration and credentials are never pinned to the owner's.
    for key in set.keys() {
        if set[key].starts_with(owner.to_str().unwrap()) {
            assert!(TOOLCHAIN.iter().any(|(t, _)| t == key), "{key}");
        }
    }
    for (key, _) in TOOLCHAIN {
        assert!(inherited(key), "{key}");
    }
    assert_eq!(set["HOME"], home.to_string_lossy());
    assert_eq!(set["AGY_CLI_FORCE_FILE_TOKEN_STORAGE"], "true");
    // Antigravity's token lands in the profile.
    assert!(
        crate::antigravity_auth::token_file_path_for_home(Path::new(&set["HOME"]))
            .starts_with(&home)
    );
    assert!(set.keys().all(|key| !key.starts_with("ANTIGRAVITY")));
    // Only Antigravity gets the file token switch.
    let codex = launch_with(&home, &owner, Some("codex"), owner_env);
    assert!(!env_of(&codex).contains_key("AGY_CLI_FORCE_FILE_TOKEN_STORAGE"));
}

#[test]
fn the_hub_identity_and_its_proxy_never_reach_a_profile_launch() {
    let env = launch_with(Path::new("/p/home"), Path::new("/o"), None, |_| None);
    let vars = [
        ("https_proxy", "http://hub-proxy"),
        ("HTTP_PROXY", "http://other-proxy"),
        ("TREER_HTTP_PROXY", "http://hub-proxy"),
        ("LANG", "C.UTF-8"),
    ]
    .map(|(k, v)| (k.to_string(), std::ffi::OsString::from(v)));
    let hub = ["https_proxy".to_string(), "TREER_HTTP_PROXY".to_string()];
    let base: BTreeMap<_, _> = env.base_from(vars.into_iter(), &hub).into_iter().collect();
    assert!(!base.contains_key(std::ffi::OsStr::new("https_proxy")));
    assert!(!base.contains_key(std::ffi::OsStr::new("TREER_HTTP_PROXY")));
    assert_eq!(
        base[std::ffi::OsStr::new("HTTP_PROXY")],
        "http://other-proxy"
    );
    assert_eq!(base[std::ffi::OsStr::new("LANG")], "C.UTF-8");
}

#[test]
fn a_profile_launch_sees_only_the_allowlist_its_profile_and_pockymoe() {
    // Property: whatever the owner's environment holds, the launched process
    // sees only allowlisted variables unchanged, the profile's own, and what
    // Pockymoe passes on purpose; never a listed credential.
    let mut rng = rand::rngs::StdRng::seed_from_u64(0x5eed_9f11e);
    let harnesses = [
        None,
        Some("codex"),
        Some("claude"),
        Some("gemini"),
        Some("opencode"),
        Some("antigravity"),
        Some("grok"),
        Some("deepseek"),
    ];
    let others = [
        "PATH",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TERM",
        "HOME",
        "HTTPS_PROXY",
        "no_proxy",
        "SSL_CERT_FILE",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "GH_CONFIG_DIR",
        "GIT_SSH_COMMAND",
        "CARGO_HOME",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "AWS_SECRET_ACCESS_KEY",
        "NPM_TOKEN",
        "EDITOR",
        "POCKYMOE_RELAY_SECRET",
        "TREER_AGENT_ID",
    ];
    let home = Path::new("/srv/db.sqlite.profiles/abc/home");
    for _ in 0..1000 {
        let mut supervisor = Vec::new();
        for key in OWNER_CREDENTIALS.iter().chain(others.iter()) {
            if rng.gen_bool(0.6) {
                supervisor.push((key.to_string(), format!("owner-{}", rng.gen::<u32>())));
            }
        }
        for _ in 0..rng.gen_range(0..8) {
            let name: String = (0..rng.gen_range(1..12))
                .map(|_| {
                    *b"ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz0123456789"
                        .choose(&mut rng)
                        .unwrap() as char
                })
                .collect();
            supervisor.push((name, "x".into()));
        }
        supervisor.shuffle(&mut rng);
        let harness = *harnesses.choose(&mut rng).unwrap();
        let env = launch_with(home, Path::new("/home/owner"), harness, |_| None);
        // What Pockymoe passes on purpose: its thread variables and PATH.
        let added = vec![
            ("POCKYMOE_THREAD_ID".to_string(), "thread".to_string()),
            ("PATH".to_string(), "/pockymoe/bin:/usr/bin".to_string()),
        ];
        let seen = env.applied_to(supervisor.clone(), added.clone());
        for key in OWNER_CREDENTIALS {
            assert!(!seen.contains_key(*key), "{key} leaked for {harness:?}");
        }
        for (key, value) in &seen {
            let from_profile = env.set.iter().find(|(set, _)| set == key);
            let from_pockymoe = added.iter().find(|(added, _)| added == key);
            match (from_profile, from_pockymoe) {
                (_, Some(_)) if key == "PATH" => {
                    assert_eq!(
                        value,
                        "/srv/db.sqlite.profiles/abc/bin:/pockymoe/bin:/usr/bin"
                    )
                }
                (_, Some((_, added))) => assert_eq!(value, added),
                (Some((_, set)), None) => assert_eq!(value, set),
                (None, None) => {
                    assert!(
                        inherited(key),
                        "{key} is not allowlisted but reached the launch"
                    );
                    let original = supervisor.iter().rev().find(|(k, _)| k == key).unwrap();
                    assert_eq!(value, &original.1, "{key} must be inherited unchanged");
                }
            }
        }
        for (key, value) in &supervisor {
            let overridden = env.set.iter().any(|(set, _)| set == key)
                || added.iter().any(|(added, _)| added == key);
            if inherited(key) && !overridden {
                // The last one wins, as in an environment block.
                let last = supervisor.iter().rev().find(|(k, _)| k == key).unwrap();
                assert_eq!(seen.get(key), Some(&last.1), "{key} must be inherited");
                let _ = value;
            }
        }
        for key in [
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "GH_CONFIG_DIR",
            "GIT_CONFIG_GLOBAL",
        ] {
            assert!(Path::new(&seen[key]).starts_with(home), "{key}");
        }
        assert_eq!(seen["DBUS_SESSION_BUS_ADDRESS"], "disabled:");
        assert!(env.set.iter().all(|(key, _)| !env.remove.contains(key)));
    }
}

#[tokio::test]
async fn a_real_child_sees_the_profile_and_not_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let env = launch_with(&home, dir.path(), Some("codex"), |_| None);
    let mut command = tokio::process::Command::new("env");
    // Set before the profile applies, as an inherited variable would be.
    command
        .env("GH_TOKEN", "owner-token")
        .env("SSH_AUTH_SOCK", "/tmp/owner-agent")
        .env("ANTHROPIC_API_KEY", "owner-key")
        .env("CODEX_HOME", "/home/owner/.codex")
        .env("UNLISTED", "1");
    env.apply(&mut command);
    command.env("POCKYMOE_THREAD_ID", "t");
    let output = String::from_utf8(command.output().await.unwrap().stdout).unwrap();
    let seen: BTreeMap<&str, &str> = output.lines().filter_map(|l| l.split_once('=')).collect();
    for key in seen.keys() {
        assert!(
            inherited(key)
                || env.set.iter().any(|(set, _)| set == key)
                || *key == "POCKYMOE_THREAD_ID",
            "{key} reached the child"
        );
    }
    assert!(!seen.contains_key("GH_TOKEN"));
    assert!(!seen.contains_key("SSH_AUTH_SOCK"));
    assert!(!seen.contains_key("UNLISTED"));
    assert_eq!(seen["CODEX_HOME"], home.join(".codex").to_str().unwrap());
    assert_eq!(seen["DBUS_SESSION_BUS_ADDRESS"], "disabled:");
    assert_eq!(seen["HOME"], home.to_str().unwrap());
}

#[test]
fn an_unreadable_profile_launches_nothing() {
    let profile = LaunchProfile::unavailable();
    assert!(profile
        .check()
        .unwrap_err()
        .to_string()
        .starts_with("profile_unavailable"));
    assert!(prepare(&profile, Some("codex")).is_err());
}

#[test]
fn codex_keeps_its_tokens_in_files_of_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let codex = dir.path().join(".codex");
    std::fs::create_dir_all(&codex).unwrap();
    std::fs::write(
        codex.join("config.toml"),
        "model = \"gpt-5\"\ncli_auth_credentials_store = \"keyring\"\n\n[mcp_servers.x]\ncommand = \"x\"\n",
    )
    .unwrap();
    seed_codex_config(&codex).unwrap();
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(codex.join("config.toml"))
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(doc["cli_auth_credentials_store"].as_str(), Some("file"));
    assert_eq!(doc["mcp_oauth_credentials_store"].as_str(), Some("file"));
    assert_eq!(doc["model"].as_str(), Some("gpt-5"));
    assert_eq!(doc["mcp_servers"]["x"]["command"].as_str(), Some("x"));
    // A fresh profile gets the file too.
    let fresh = dir.path().join("fresh/.codex");
    seed_codex_config(&fresh).unwrap();
    assert!(std::fs::read_to_string(fresh.join("config.toml"))
        .unwrap()
        .contains("mcp_oauth_credentials_store = \"file\""));
    // A broken file refuses the launch instead of being replaced.
    std::fs::write(codex.join("config.toml"), "not = [toml").unwrap();
    assert!(seed_codex_config(&codex).is_err());
}

#[cfg(unix)]
#[test]
fn a_linked_codex_config_refuses_the_launch() {
    let dir = tempfile::tempdir().unwrap();
    let owner = dir.path().join("owner/.codex");
    std::fs::create_dir_all(&owner).unwrap();
    std::fs::write(owner.join("config.toml"), "model = \"owner\"\n").unwrap();
    // The whole directory linked to the owner's.
    let linked = dir.path().join("a/.codex");
    std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&owner, &linked).unwrap();
    let error = seed_codex_config(&linked).unwrap_err().to_string();
    assert!(error.starts_with("profile_codex_config_link"), "{error}");
    // Only the file linked.
    let file = dir.path().join("b/.codex");
    std::fs::create_dir_all(&file).unwrap();
    std::os::unix::fs::symlink(owner.join("config.toml"), file.join("config.toml")).unwrap();
    assert!(seed_codex_config(&file)
        .unwrap_err()
        .to_string()
        .starts_with("profile_codex_config_link"));
    // The owner's file is untouched.
    assert_eq!(
        std::fs::read_to_string(owner.join("config.toml")).unwrap(),
        "model = \"owner\"\n"
    );
    // And the launch through `prepare` is refused too.
    let profile = LaunchProfile {
        user_id: "bob".into(),
        home: dir.path().join("a"),
    };
    assert!(prepare(&profile, Some("codex")).is_err());
}

#[cfg(unix)]
#[test]
fn plain_ssh_scp_and_sftp_use_only_the_profile_keys() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    // Programs that print their arguments stand in for the real ones.
    let real = dir.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    for name in ["ssh", "scp", "sftp"] {
        let path = real.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho {name} \"$@\"\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let owner = dir.path().join("owner");
    let profile = LaunchProfile {
        user_id: "bob".into(),
        home: dir.path().join("pid/home"),
    };
    std::fs::create_dir_all(profile.home.join(".ssh")).unwrap();
    std::fs::write(profile.home.join(".ssh/id_ecdsa"), "key").unwrap();
    let bin = dir.path().join("pid/bin");
    // The shims' own directory on the search path is skipped.
    let search = std::env::join_paths([bin.clone(), real.clone()]).unwrap();
    write_shims_from(&profile, &owner, &search).unwrap();
    let run = |name: &str, args: &[&str]| {
        let output = std::process::Command::new(bin.join(name))
            .args(args)
            .output()
            .unwrap();
        String::from_utf8(output.stdout).unwrap()
    };
    let ssh = shell_words::split(&run("ssh", &["git@example.com", "true"])).unwrap();
    assert_eq!(ssh[0], "ssh");
    let pairs = ssh
        .windows(2)
        .map(|w| (w[0].as_str(), w[1].as_str()))
        .collect::<Vec<_>>();
    assert!(pairs.contains(&("-F", "none")));
    assert!(pairs.contains(&("-o", "IdentitiesOnly=yes")));
    assert!(pairs.contains(&("-o", "IdentityAgent=none")));
    let keys = pairs
        .iter()
        .filter(|(f, _)| *f == "-i")
        .map(|(_, k)| k.to_string())
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        [".ssh/id_ed25519", ".ssh/id_ecdsa"].map(|k| profile
            .home
            .join(k)
            .to_string_lossy()
            .into_owned())
    );
    assert_eq!(&ssh[ssh.len() - 2..], ["git@example.com", "true"]);
    // Never an ssh config file, not even the profile's own.
    std::fs::write(profile.home.join(".ssh/config"), "Host *\n").unwrap();
    write_shims_from(&profile, &owner, &search).unwrap();
    let ssh = shell_words::split(&run("ssh", &["h"])).unwrap();
    assert!(ssh.windows(2).any(|w| w[0] == "-F" && w[1] == "none"));
    assert_eq!(ssh.iter().filter(|a| *a == "-F").count(), 1);
    for name in ["scp", "sftp"] {
        let out = shell_words::split(&run(name, &["a", "b"])).unwrap();
        assert_eq!(
            out[..3],
            [
                name.to_string(),
                "-S".into(),
                bin.join("ssh").to_string_lossy().into_owned()
            ]
        );
    }
    #[cfg(unix)]
    assert_eq!(
        std::fs::metadata(bin.join("ssh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
}

fn ssh_args(command: &str) -> Vec<String> {
    shell_words::split(command).unwrap()
}

#[test]
fn git_uses_only_the_profile_key_and_no_owner_ssh_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let owner = dir.path().join("owner");
    let home = dir.path().join("profile home");
    std::fs::create_dir_all(owner.join(".ssh")).unwrap();
    std::fs::write(owner.join(".ssh/id_ed25519"), "owner").unwrap();
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::write(home.join(".ssh/id_rsa"), "profile").unwrap();
    let args = ssh_args(&git_ssh_command(&home, &owner));
    assert_eq!(args[0], "ssh");
    let pairs = args
        .windows(2)
        .map(|w| (w[0].as_str(), w[1].as_str()))
        .collect::<Vec<_>>();
    assert!(pairs.contains(&("-F", "none")));
    for option in [
        "IdentitiesOnly=yes",
        "IdentityAgent=none",
        "BatchMode=yes",
        "StrictHostKeyChecking=accept-new",
    ] {
        assert!(pairs.contains(&("-o", option)), "{option}");
    }
    let keys = pairs
        .iter()
        .filter(|(flag, _)| *flag == "-i")
        .map(|(_, key)| PathBuf::from(key))
        .collect::<Vec<_>>();
    // ed25519 is always named; others only when present; none of the owner's.
    assert_eq!(
        keys,
        vec![home.join(".ssh/id_ed25519"), home.join(".ssh/id_rsa")]
    );
    let known = pairs
        .iter()
        .find_map(|(flag, value)| {
            (*flag == "-o")
                .then_some(*value)?
                .strip_prefix("UserKnownHostsFile=")
        })
        .unwrap();
    // The profile's path has a space, so it is quoted for ssh's own parser.
    assert_eq!(
        known,
        format!(
            "\"{}\" {}",
            home.join(".ssh/known_hosts").display(),
            owner.join(".ssh/known_hosts").display()
        )
    );
}

#[cfg(unix)]
#[test]
fn a_profile_key_linked_into_the_owner_ssh_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let owner = dir.path().join("owner");
    std::fs::create_dir_all(owner.join(".ssh")).unwrap();
    std::fs::write(owner.join(".ssh/id_ed25519"), "owner").unwrap();
    std::fs::write(owner.join(".ssh/id_ecdsa"), "owner").unwrap();
    // A whole `.ssh` linked to the owner's.
    let linked = dir.path().join("linked");
    std::fs::create_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(owner.join(".ssh"), linked.join(".ssh")).unwrap();
    let args = ssh_args(&git_ssh_command(&linked, &owner));
    assert!(!args.iter().any(|arg| arg == "-i"), "{args:?}");
    // One key linked to the owner's, beside a key of its own.
    let mixed = dir.path().join("mixed");
    std::fs::create_dir_all(mixed.join(".ssh")).unwrap();
    std::os::unix::fs::symlink(owner.join(".ssh/id_ed25519"), mixed.join(".ssh/id_ed25519"))
        .unwrap();
    std::fs::write(mixed.join(".ssh/id_ecdsa"), "profile").unwrap();
    let args = ssh_args(&git_ssh_command(&mixed, &owner));
    let keys = args
        .windows(2)
        .filter(|w| w[0] == "-i")
        .map(|w| w[1].clone())
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        vec![mixed.join(".ssh/id_ecdsa").to_string_lossy().into_owned()]
    );
}

#[test]
fn keyring_harnesses_cannot_run_in_a_profile() {
    assert!(!harness_supported("cursor"));
    assert!(!harness_supported("copilot"));
    for agent in [
        "codex",
        "acp:codex",
        "claude",
        "gemini",
        "antigravity",
        "grok",
        "deepseek",
        "opencode",
        "custom",
    ] {
        assert!(harness_supported(agent), "{agent}");
    }
}

#[test]
fn the_browser_shim_prints_the_address_and_exits() {
    let dir = tempfile::tempdir().unwrap();
    let profile = LaunchProfile {
        user_id: "bob".into(),
        home: dir.path().join("pid/home"),
    };
    std::fs::create_dir_all(&profile.home).unwrap();
    write_shims_from(&profile, dir.path(), std::ffi::OsStr::new("")).unwrap();
    let shim = dir.path().join("pid/bin").join(BROWSER_SHIM);
    let out = std::process::Command::new(&shim)
        .arg("https://github.com/login/device")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "Open this address in your browser: https://github.com/login/device\n"
    );
}

#[test]
fn the_env_map_drops_the_hubs_identity_and_the_owners_credentials() {
    let env = launch_with(
        Path::new("/db.profiles/pid/home"),
        Path::new("/home/owner"),
        Some("codex"),
        |_| None,
    );
    let map = env.env_map([
        ("PATH".to_string(), "/usr/bin".to_string()),
        ("GH_TOKEN".to_string(), "owner".to_string()),
        ("NO_BROWSER".to_string(), "true".to_string()),
    ]);
    assert_eq!(map["PATH"], "/db.profiles/pid/bin:/usr/bin");
    assert_eq!(map["NO_BROWSER"], "true");
    assert!(!map.contains_key("GH_TOKEN"));
    assert_eq!(map["CODEX_HOME"], "/db.profiles/pid/home/.codex");
    for key in crate::child_process::inherited_host_identity() {
        assert!(!map.contains_key(&key), "{key}");
    }
}
