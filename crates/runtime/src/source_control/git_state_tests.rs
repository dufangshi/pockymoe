use super::*;
use std::process::Command;

/// A temp HOME and workspace root, a Supervisor pointed at them, and a fake
/// `gh` that keeps its sign-in in `$HOME/.config/gh/hosts.json`.
fn fixture() -> (tempfile::TempDir, std::sync::Arc<Supervisor>, GitTools) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    let gh = dir.path().join("gh");
    // `auth login --with-token` reads the token from stdin and fails for "bad";
    // the arguments are recorded so a test can check the token is not among them.
    std::fs::write(
        &gh,
        r#"#!/bin/sh
state="$XDG_CONFIG_HOME/gh/hosts.json"
echo "$*" >> "$HOME/gh-args"
case "$1 $2" in
  "auth status")
    if [ -f "$state" ]; then cat "$state"; else echo '{"hosts":{}}'; fi ;;
  "auth login")
    read token
    if [ "$token" = "bad" ]; then echo "error validating token: HTTP 401: Bad credentials (bad)" >&2; exit 1; fi
    mkdir -p "$XDG_CONFIG_HOME/gh"
    printf '{"hosts":{"%s":[{"state":"success","active":true,"host":"%s","login":"octo","tokenSource":"%s","scopes":"repo","gitProtocol":"https"}]}}' "$4" "$4" "$state" > "$state"
    printf '%s:\n    user: octo\n' "$4" > "$XDG_CONFIG_HOME/gh/hosts.yml"
    printf '%s' "$token" > "$HOME/stored-token" ;;
  "auth setup-git")
    git config --global "credential.https://$4.helper" '!/usr/bin/gh auth git-credential' ;;
  *) exit 2 ;;
esac
"#,
    )
    .unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let state = crate::service::automation::tests::supervisor(&root);
    let tools = GitTools::new(home, gh.to_string_lossy());
    state.set_git_tools(tools.clone());
    (dir, state, tools)
}

fn sh(cwd: &Path, home: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

#[tokio::test]
async fn identity_is_read_set_and_unset_in_the_given_home_only() {
    let (_dir, state, tools) = fixture();
    let before = state.git_state().await.unwrap();
    assert_eq!(before["identity"], json!({"name": null, "email": null}));

    let set = state
        .set_git_identity(Some(" Ada Lovelace "), Some("ada@example.com"))
        .await
        .unwrap();
    assert_eq!(
        set,
        json!({"name": "Ada Lovelace", "email": "ada@example.com"})
    );
    let config = std::fs::read_to_string(tools.home.join(".gitconfig")).unwrap();
    assert!(config.contains("Ada Lovelace") && config.contains("ada@example.com"));

    // Absent leaves a value; empty unsets it.
    let set = state.set_git_identity(None, Some("")).await.unwrap();
    assert_eq!(set, json!({"name": "Ada Lovelace", "email": null}));
    // Unsetting what is not set is not an error.
    state.set_git_identity(None, Some("")).await.unwrap();

    for (name, email) in [
        (Some("two\nlines"), None),
        (Some("Ada <ada@x>"), None),
        (None, Some(&*"x".repeat(300))),
    ] {
        let error = state.set_git_identity(name, email).await.unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<GitStateError>(),
                Some(GitStateError::Invalid(_))
            ),
            "{error:#}"
        );
    }
}

#[tokio::test]
async fn an_ssh_key_is_generated_once_shows_only_its_public_half_and_is_replaced_on_request() {
    if crate::acp::resolve_executable("ssh-keygen").is_none() {
        eprintln!("ssh-keygen is not installed; skipped");
        return;
    }
    let (_dir, state, tools) = fixture();
    let key = state
        .generate_ssh_key(Some("sandbox key"), false)
        .await
        .unwrap();
    let private = tools.home.join(".ssh/id_ed25519");
    let private_text = std::fs::read_to_string(&private).unwrap();
    assert!(private_text.contains("PRIVATE KEY"));
    let answer = key.to_string();
    assert!(!answer.contains("PRIVATE"), "{answer}");
    assert!(!answer.contains(private_text.lines().nth(1).unwrap()));
    assert_eq!(key["path"], "~/.ssh/id_ed25519.pub");
    assert_eq!(key["type"], "ssh-ed25519");
    assert_eq!(key["comment"], "sandbox key");
    assert_eq!(key["hasPrivateKey"], true);
    assert!(key["fingerprint"].as_str().unwrap().starts_with("SHA256:"));
    assert!(key["publicKey"]
        .as_str()
        .unwrap()
        .starts_with("ssh-ed25519 "));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&private), 0o600);
        assert_eq!(mode(&tools.home.join(".ssh")), 0o700);
    }

    // No overwrite without `replace`, and the key is untouched.
    let error = state.generate_ssh_key(None, false).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<GitStateError>(),
        Some(GitStateError::KeyExists(_))
    ));
    assert_eq!(std::fs::read_to_string(&private).unwrap(), private_text);

    let replaced = state.generate_ssh_key(None, true).await.unwrap();
    assert_ne!(replaced["fingerprint"], key["fingerprint"]);
    assert_ne!(std::fs::read_to_string(&private).unwrap(), private_text);
    // No staging directory is left behind.
    let names = std::fs::read_dir(tools.home.join(".ssh"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        names,
        [
            "id_ed25519",
            "id_ed25519.pub",
            "id_ed25519.pockymoe-old",
            "id_ed25519.pub.pockymoe-old"
        ]
        .map(String::from)
        .into_iter()
        .collect()
    );
    // The replaced pair is kept beside it, private.
    assert_eq!(
        std::fs::read_to_string(tools.home.join(".ssh/id_ed25519.pockymoe-old")).unwrap(),
        private_text
    );

    let listed = state.git_state().await.unwrap();
    assert_eq!(listed["sshKeys"].as_array().unwrap().len(), 1);
    assert_eq!(listed["sshKeys"][0]["fingerprint"], replaced["fingerprint"]);
    assert!(!listed.to_string().contains("PRIVATE"));
}

#[tokio::test]
async fn a_pasted_github_token_goes_to_gh_on_stdin_and_is_never_returned() {
    let (_dir, state, tools) = fixture();
    let before = state.git_state().await.unwrap();
    assert_eq!(before["githubCli"]["installed"], true);
    assert_eq!(before["githubCli"]["signInAgentId"], "github-cli");
    assert_eq!(before["githubCli"]["accounts"], json!([]));
    assert!(working_accounts(&tools).await.is_empty());

    let token = "ghp_secretsecretsecret";
    let answer = state.save_github_token(token, None).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(tools.home.join("stored-token")).unwrap(),
        token
    );
    let args = std::fs::read_to_string(tools.home.join("gh-args")).unwrap();
    assert!(
        args.contains("auth login --with-token --hostname github.com --git-protocol https"),
        "{args}"
    );
    assert!(args.contains("auth setup-git --hostname github.com"));
    assert!(!args.contains(token), "{args}");
    assert!(!answer.to_string().contains(token));
    assert_eq!(answer["accounts"][0]["login"], "octo");
    assert_eq!(answer["accounts"][0]["tokenSource"], "file");
    assert!(!working_accounts(&tools).await.is_empty());

    let full = state.git_state().await.unwrap();
    assert!(!full.to_string().contains(token));
    // The helper shows as a kind, never as its command line.
    assert_eq!(
        full["credentialHelpers"],
        json!([{"url": "https://github.com", "kind": "githubCli"}])
    );

    // A refusal says why, scrubbed of the token.
    let error = state.save_github_token("bad", None).await.unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("Bad credentials"), "{message}");
    assert!(!message.contains("(bad)"), "{message}");
    for (token, host) in [("", None), ("two words", None), ("ok", Some("bad host"))] {
        let error = state.save_github_token(token, host).await.unwrap_err();
        assert!(matches!(
            error.downcast_ref::<GitStateError>(),
            Some(GitStateError::Invalid(_))
        ));
    }
}

#[tokio::test]
async fn without_gh_the_state_says_so_and_a_token_is_refused() {
    let (_dir, state, tools) = fixture();
    state.set_git_tools(GitTools::new(tools.home.clone(), "/nonexistent/gh"));
    let answer = state.git_state().await.unwrap();
    assert_eq!(answer["githubCli"]["installed"], false);
    let error = state.save_github_token("ghp_x", None).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<GitStateError>(),
        Some(GitStateError::NotInstalled(_))
    ));
}

#[tokio::test]
async fn repositories_come_from_workspaces_and_the_workspace_root_once_each() {
    let (dir, state, tools) = fixture();
    let home = tools.home.clone();
    let root = dir.path().join("root");
    // A remote with one commit, cloned under the workspace root.
    let remote = dir.path().join("remote.git");
    sh(
        dir.path(),
        &home,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    let seed = dir.path().join("seed");
    sh(
        dir.path(),
        &home,
        &["init", "-q", "-b", "main", seed.to_str().unwrap()],
    );
    std::fs::write(seed.join("a"), "a").unwrap();
    sh(&seed, &home, &["add", "a"]);
    sh(&seed, &home, &["commit", "-qm", "one"]);
    sh(
        &seed,
        &home,
        &["push", "-q", remote.to_str().unwrap(), "main"],
    );
    let clone = root.join("app");
    sh(
        dir.path(),
        &home,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    // One commit ahead, one changed tracked file and an untracked one, which
    // the status does not count.
    std::fs::write(clone.join("b"), "b").unwrap();
    sh(&clone, &home, &["add", "b"]);
    sh(&clone, &home, &["commit", "-qm", "two"]);
    std::fs::write(clone.join("a"), "changed").unwrap();
    std::fs::write(clone.join("new"), "x").unwrap();
    // Not a repository, and a registered workspace that is a subdirectory.
    std::fs::create_dir_all(root.join("notes")).unwrap();
    std::fs::create_dir_all(clone.join("sub")).unwrap();
    let workspace = state
        .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
            abs_path: Some(clone.join("sub").to_string_lossy().into()),
            git_url: None,
            label: Some("App".into()),
        })
        .unwrap();

    let answer = state.git_state().await.unwrap();
    let repositories = answer["repositories"].as_array().unwrap();
    assert_eq!(repositories.len(), 1, "{answer:#}");
    let repo = &repositories[0];
    assert_eq!(repo["workspaceId"], workspace.id, "a workspace comes first");
    assert_eq!(repo["label"], "App");
    assert_eq!(
        Path::new(repo["path"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        clone.canonicalize().unwrap()
    );
    assert_eq!(repo["branch"], "main");
    assert_eq!(repo["upstream"], "origin/main");
    assert_eq!(
        (repo["ahead"].as_u64(), repo["behind"].as_u64()),
        (Some(1), Some(0))
    );
    assert_eq!(repo["dirty"], 1);
    assert!(repo["lastCommitAt"].is_string());
    assert_eq!(answer["repositoriesTruncated"], false);

    let summary = summarize(&answer);
    assert_eq!(summary.repositories, 1);
    assert!(!summary.identity);
}

#[tokio::test]
async fn the_admin_summary_holds_kinds_and_counts_only() {
    let (_dir, state, _tools) = fixture();
    state
        .set_git_identity(Some("Ada"), Some("ada@example.com"))
        .await
        .unwrap();
    state.save_github_token("ghp_x", None).await.unwrap();
    let summary = state.git_state_summary().await.unwrap();
    assert_eq!(
        summary,
        GitStateSummary {
            identity: true,
            credentials: vec!["githubCli", "credentialHelper"],
            repositories: 0,
        }
    );
    // After a full scan the summary comes from it, the same.
    state.git_state().await.unwrap();
    assert_eq!(state.git_state_summary().await.unwrap(), summary);
    let wire = serde_json::to_value(&summary).unwrap();
    assert_eq!(
        wire,
        json!({"identity": true, "credentials": ["githubCli", "credentialHelper"], "repositories": 0})
    );
}

#[test]
fn helper_kinds_never_carry_the_helper_text() {
    assert_eq!(helper_kind("!/usr/bin/gh auth git-credential"), "githubCli");
    assert_eq!(helper_kind("store --file ~/.git-credentials"), "store");
    assert_eq!(helper_kind("cache --timeout 3600"), "cache");
    assert_eq!(helper_kind("!f() { echo password=hunter2; }; f"), "other");
    assert_eq!(helper_kind(""), "reset");
}

#[test]
fn helper_scopes_lose_their_user_information() {
    assert_eq!(
        scope_without_userinfo("https://octo:ghp_secret@github.com/org/repo"),
        "https://github.com/org/repo"
    );
    assert_eq!(
        scope_without_userinfo("https://github.com"),
        "https://github.com"
    );
    assert_eq!(
        scope_without_userinfo("user@example.com/x"),
        "example.com/x"
    );
    // An `@` in the path is not user information.
    assert_eq!(
        scope_without_userinfo("https://host/a@b"),
        "https://host/a@b"
    );
}

#[tokio::test]
async fn helper_scopes_in_the_state_carry_no_user_information() {
    let (_dir, state, tools) = fixture();
    sh(
        &tools.home,
        &tools.home,
        &[
            "config",
            "--global",
            "credential.https://octo:ghp_secret@example.com.helper",
            "store",
        ],
    );
    let answer = state.git_state().await.unwrap();
    assert_eq!(
        answer["credentialHelpers"],
        json!([{"url": "https://example.com", "kind": "store"}])
    );
    assert!(!answer.to_string().contains("ghp_secret"));
}

#[tokio::test]
async fn the_aggregate_is_cached_briefly_and_a_change_clears_it() {
    let (_dir, state, tools) = fixture();
    let first = state.git_state().await.unwrap();
    assert!(first["identity"]["name"].is_null());
    // A change outside Pockymoe shows after the cache expires, not at once.
    sh(
        &tools.home,
        &tools.home,
        &["config", "--global", "user.name", "Outside"],
    );
    assert!(state.git_state().await.unwrap()["identity"]["name"].is_null());
    // A change through Pockymoe clears it.
    state
        .set_git_identity(None, Some("ada@example.com"))
        .await
        .unwrap();
    let after = state.git_state().await.unwrap();
    assert_eq!(after["identity"]["name"], "Outside");
}

#[tokio::test]
async fn the_summary_without_a_recent_scan_reads_only_local_state() {
    let (_dir, state, tools) = fixture();
    state
        .set_git_identity(Some("Ada"), Some("ada@example.com"))
        .await
        .unwrap();
    // gh is not asked (its status would fail): only its hosts file counts.
    state.set_git_tools(GitTools::new(tools.home.clone(), "/nonexistent/gh"));
    assert_eq!(
        state.git_state_summary().await.unwrap(),
        GitStateSummary {
            identity: true,
            credentials: vec![],
            repositories: 0
        }
    );
    std::fs::create_dir_all(tools.home.join(".config/gh")).unwrap();
    std::fs::write(
        tools.home.join(".config/gh/hosts.yml"),
        "github.com:\n    user: octo\n    git_protocol: https\n",
    )
    .unwrap();
    assert_eq!(
        state.git_state_summary().await.unwrap().credentials,
        vec!["githubCli"]
    );
}

#[tokio::test]
async fn concurrent_key_requests_make_one_key() {
    if crate::acp::resolve_executable("ssh-keygen").is_none() {
        return;
    }
    let (_dir, state, tools) = fixture();
    let (a, b) = tokio::join!(
        state.generate_ssh_key(Some("a"), false),
        state.generate_ssh_key(Some("b"), false)
    );
    assert_eq!(a.is_ok() as u8 + b.is_ok() as u8, 1, "{a:?} {b:?}");
    let kept = if a.is_ok() { a } else { b }.unwrap();
    let public = std::fs::read_to_string(tools.home.join(".ssh/id_ed25519.pub")).unwrap();
    assert_eq!(public.trim(), kept["publicKey"].as_str().unwrap());
}

#[test]
fn installing_never_clobbers_and_a_failed_replace_restores_the_old_pair() {
    let dir = tempfile::tempdir().unwrap();
    let (staged, staged_public) = (dir.path().join("new"), dir.path().join("new.pub"));
    let (private, public) = (dir.path().join("key"), dir.path().join("key.pub"));
    std::fs::write(&staged, "new").unwrap();
    std::fs::write(&staged_public, "new pub").unwrap();
    // A public key that appeared meanwhile wins; the private half is undone.
    std::fs::write(&public, "other pub").unwrap();
    let error = install_new(&staged, &private, &staged_public, &public).unwrap_err();
    assert!(matches!(
        error.downcast_ref::<GitStateError>(),
        Some(GitStateError::KeyExists(_))
    ));
    assert!(!private.exists());
    assert_eq!(std::fs::read_to_string(&public).unwrap(), "other pub");

    // Replace with a staged private key missing: the move fails, the old pair
    // is back.
    std::fs::write(&private, "old").unwrap();
    std::fs::write(&public, "old pub").unwrap();
    let backup = dir.path().join("backup");
    std::fs::create_dir(&backup).unwrap();
    let missing = dir.path().join("missing");
    assert!(install_replacing(&backup, &missing, &private, &staged_public, &public).is_err());
    assert_eq!(std::fs::read_to_string(&private).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(&public).unwrap(), "old pub");
    // And a good replace swaps both (the failed one used the staged .pub).
    std::fs::write(&staged_public, "new pub").unwrap();
    install_replacing(&backup, &staged, &private, &staged_public, &public).unwrap();
    assert_eq!(std::fs::read_to_string(&private).unwrap(), "new");
    assert_eq!(std::fs::read_to_string(&public).unwrap(), "new pub");
    // The old pair is kept as `<name>.pockymoe-old`, 0600.
    let kept = dir.path().join("key.pockymoe-old");
    let kept_public = dir.path().join("key.pub.pockymoe-old");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "old");
    assert_eq!(std::fs::read_to_string(&kept_public).unwrap(), "old pub");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&kept), mode(&kept_public)), (0o600, 0o600));
    }
    // A later replace overwrites that backup with the pair it replaces.
    std::fs::write(&staged, "newer").unwrap();
    std::fs::write(&staged_public, "newer pub").unwrap();
    install_replacing(&backup, &staged, &private, &staged_public, &public).unwrap();
    assert_eq!(std::fs::read_to_string(&private).unwrap(), "newer");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "new");
    assert_eq!(std::fs::read_to_string(&kept_public).unwrap(), "new pub");
}

#[cfg(unix)]
#[test]
fn stale_staging_directories_are_swept_but_not_links_files_or_others() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = dir.path().join(".ssh");
    std::fs::create_dir_all(ssh.join(".pockymoe-import-abc")).unwrap();
    std::fs::write(ssh.join(".pockymoe-import-abc/key"), "secret").unwrap();
    std::fs::create_dir_all(ssh.join(".pockymoe-keygen-xyz")).unwrap();
    // A link with the prefix to a directory elsewhere: neither it nor its target goes.
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep"), "keep").unwrap();
    std::os::unix::fs::symlink(&outside, ssh.join(".pockymoe-import-link")).unwrap();
    std::fs::write(ssh.join(".pockymoe-import-file"), "file").unwrap();
    std::fs::create_dir_all(ssh.join("other")).unwrap();
    sweep_staging(&ssh);
    let left = std::fs::read_dir(&ssh)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        left,
        [".pockymoe-import-file", ".pockymoe-import-link", "other"]
            .map(String::from)
            .into_iter()
            .collect()
    );
    assert_eq!(
        std::fs::read_to_string(outside.join("keep")).unwrap(),
        "keep"
    );
    // A missing directory is not an error.
    sweep_staging(&dir.path().join("missing"));
}

#[tokio::test]
async fn generating_or_starting_up_sweeps_a_crashed_staging_directory() {
    let (_dir, state, tools) = fixture();
    let stale = tools.home.join(".ssh/.pockymoe-import-crashed");
    std::fs::create_dir_all(&stale).unwrap();
    state.sweep_ssh_staging().await;
    assert!(!stale.exists());
    if crate::acp::resolve_executable("ssh-keygen").is_none() {
        return;
    }
    std::fs::create_dir_all(&stale).unwrap();
    state.generate_ssh_key(None, false).await.unwrap();
    assert!(!stale.exists());
}

/// A fresh key made by ssh-keygen in `dir`: its private text. `extra` adds
/// arguments (`-m PEM`, `-b 1024`); `passphrase` encrypts it.
fn made_key(dir: &Path, name: &str, kind: &str, extra: &[&str], passphrase: &str) -> String {
    let path = dir.join(name);
    let out = Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            kind,
            "-N",
            passphrase,
            "-C",
            "imported key",
            "-f",
        ])
        .arg(&path)
        .args(extra)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    std::fs::read_to_string(path).unwrap()
}

/// The key's base64 lines (what must never appear in an answer or error),
/// without the armour, PEM headers and blank lines.
fn body_lines(key: &str) -> Vec<&str> {
    key.lines()
        .filter(|l| !l.starts_with("-----") && !l.contains(':') && l.len() > 16)
        .collect()
}

fn ssh_entries(tools: &GitTools) -> std::collections::BTreeSet<String> {
    std::fs::read_dir(tools.home.join(".ssh"))
        .map(|entries| {
            entries
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn an_imported_ed25519_key_is_installed_once_and_replaced_only_on_request() {
    if crate::acp::resolve_executable("ssh-keygen").is_none() {
        eprintln!("ssh-keygen is not installed; skipped");
        return;
    }
    let (dir, state, tools) = fixture();
    let first = made_key(dir.path(), "a", "ed25519", &[], "");
    // Pasted with Windows line ends and surrounding blank lines.
    let pasted = format!("\n{}\n\n", first.replace('\n', "\r\n"));
    let key = state.import_ssh_key(&pasted, false).await.unwrap();
    let private = tools.home.join(".ssh/id_ed25519");
    assert_eq!(std::fs::read_to_string(&private).unwrap(), first);
    assert_eq!(key["path"], "~/.ssh/id_ed25519.pub");
    assert_eq!(key["type"], "ssh-ed25519");
    assert_eq!(key["comment"], "imported key");
    assert_eq!(key["hasPrivateKey"], true);
    assert!(key["fingerprint"].as_str().unwrap().starts_with("SHA256:"));
    let derived = std::fs::read_to_string(dir.path().join("a.pub")).unwrap();
    assert_eq!(key["publicKey"], derived.trim());
    let answer = key.to_string();
    assert!(!answer.contains("PRIVATE"), "{answer}");
    for line in body_lines(&first) {
        assert!(!answer.contains(line));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&private), 0o600);
        assert_eq!(mode(&tools.home.join(".ssh")), 0o700);
    }

    // A second key of the same type: refused without `replace`, nothing changes.
    let second = made_key(dir.path(), "b", "ed25519", &[], "");
    let error = state.import_ssh_key(&second, false).await.unwrap_err();
    assert!(
        matches!(error.downcast_ref::<GitStateError>(), Some(GitStateError::KeyExists(n)) if n == "id_ed25519"),
        "{error:#}"
    );
    assert!(!format!("{error:#}").contains(body_lines(&second)[0]));
    assert_eq!(std::fs::read_to_string(&private).unwrap(), first);
    // A generated key does not overwrite an imported one either.
    assert!(state.generate_ssh_key(None, false).await.is_err());

    let replaced = state.import_ssh_key(&second, true).await.unwrap();
    assert_ne!(replaced["fingerprint"], key["fingerprint"]);
    assert_eq!(std::fs::read_to_string(&private).unwrap(), second);
    assert_eq!(
        ssh_entries(&tools),
        [
            "id_ed25519",
            "id_ed25519.pub",
            "id_ed25519.pockymoe-old",
            "id_ed25519.pub.pockymoe-old"
        ]
        .map(String::from)
        .into_iter()
        .collect()
    );
    assert_eq!(
        std::fs::read_to_string(tools.home.join(".ssh/id_ed25519.pockymoe-old")).unwrap(),
        first
    );
    // The backup is not offered as a key.
    let listed = state.git_state().await.unwrap();
    assert_eq!(listed["sshKeys"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_imported_rsa_key_goes_to_id_rsa_and_a_short_one_is_refused() {
    if crate::acp::resolve_executable("ssh-keygen").is_none() {
        return;
    }
    let (dir, state, tools) = fixture();
    let short = made_key(dir.path(), "short", "rsa", &["-b", "1024"], "");
    let error = state.import_ssh_key(&short, false).await.unwrap_err();
    assert!(
        matches!(error.downcast_ref::<GitStateError>(), Some(GitStateError::Invalid(m)) if m.contains("2048")),
        "{error:#}"
    );
    assert!(ssh_entries(&tools).is_empty());

    // A PEM ("BEGIN RSA PRIVATE KEY") key, beside an existing ed25519 key.
    state.generate_ssh_key(None, false).await.unwrap();
    let pem = made_key(dir.path(), "pem", "rsa", &["-b", "2048", "-m", "PEM"], "");
    assert!(pem.starts_with("-----BEGIN RSA PRIVATE KEY-----"));
    let key = state.import_ssh_key(&pem, false).await.unwrap();
    assert_eq!(key["path"], "~/.ssh/id_rsa.pub");
    assert_eq!(key["type"], "ssh-rsa");
    assert_eq!(
        std::fs::read_to_string(tools.home.join(".ssh/id_rsa")).unwrap(),
        pem
    );
    let listed = state.git_state().await.unwrap();
    assert_eq!(listed["sshKeys"].as_array().unwrap().len(), 2);
    assert!(!listed.to_string().contains("PRIVATE"));
}

#[tokio::test]
async fn passphrase_keys_and_garbage_are_refused_without_quoting_them() {
    if crate::acp::resolve_executable("ssh-keygen").is_none() {
        return;
    }
    let (dir, state, tools) = fixture();
    let openssh = made_key(dir.path(), "enc", "ed25519", &[], "secret-pass");
    let pem = made_key(
        dir.path(),
        "encpem",
        "rsa",
        &["-b", "2048", "-m", "PEM"],
        "secret-pass",
    );
    for key in [&openssh, &pem] {
        let error = state.import_ssh_key(key, false).await.unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<GitStateError>(),
                Some(GitStateError::KeyPassphrase)
            ),
            "{error:#}"
        );
        let text = format!("{error:#} {error:?}");
        assert!(text.contains("ssh-keygen -p"), "{text}");
        for line in body_lines(key) {
            assert!(!text.contains(line), "{text}");
        }
    }
    let valid = made_key(dir.path(), "ok", "ed25519", &[], "");
    let mut lines = valid.lines().collect::<Vec<_>>();
    let tampered_line = "AAAAthisisnotakeybutlookslikebase64AAAAAAAAAAAAAAAAAAAAAAAAAA";
    lines[1] = tampered_line;
    let tampered = lines.join("\n");
    for garbage in [
        "not a key".to_string(),
        String::new(),
        "-----BEGIN OPENSSH PRIVATE KEY-----\n-----END OPENSSH PRIVATE KEY-----".into(),
        format!("{valid}{valid}"),
        valid.replace("-----END OPENSSH PRIVATE KEY-----", ""),
        tampered,
        format!("ssh-ed25519 {tampered_line}"),
        "x".repeat(MAX_IMPORTED_KEY_BYTES + 1),
    ] {
        let error = state.import_ssh_key(&garbage, false).await.unwrap_err();
        assert!(
            matches!(
                error.downcast_ref::<GitStateError>(),
                Some(GitStateError::Invalid(_))
            ),
            "{error:#}"
        );
        let text = format!("{error:#} {error:?}");
        assert!(
            !text.contains(tampered_line) && !text.contains("xxxx"),
            "{text}"
        );
    }
    // Nothing was installed, and no staging directory is left behind.
    assert!(ssh_entries(&tools).is_empty(), "{:?}", ssh_entries(&tools));
}

#[test]
fn wiping_a_secret_leaves_it_empty() {
    let mut secret = String::from("-----BEGIN OPENSSH PRIVATE KEY-----");
    wipe(&mut secret);
    assert!(secret.is_empty());
}

fn person(state: &Supervisor, user: &str) -> crate::profile_launch::LaunchProfile {
    let home = state.profile_dir(user).join("home");
    std::fs::create_dir_all(&home).unwrap();
    crate::profile_launch::LaunchProfile {
        user_id: user.into(),
        home,
    }
}

#[tokio::test]
async fn each_home_has_its_own_locks_so_a_person_never_waits_on_the_owner() {
    let (_dir, state, _tools) = fixture();
    let bob = person(&state, "bob");
    // The owner's home is busy (a change in progress, a scan running).
    let owner = state.git_state.home(&GitHome::Owner.key());
    let _write = owner.writes.lock().await;
    let _scan = owner.last.lock().await;
    let answer = tokio::time::timeout(
        Duration::from_secs(10),
        state.set_git_identity_of(GitHome::Profile(&bob), Some("Bob"), Some("bob@example.com")),
    )
    .await
    .expect("a person's change does not wait on the owner's lock")
    .unwrap();
    assert_eq!(answer["name"], "Bob");
    let scanned = tokio::time::timeout(
        Duration::from_secs(10),
        state.git_state_of(GitHome::Profile(&bob)),
    )
    .await
    .expect("a person's scan does not wait on the owner's scan")
    .unwrap();
    assert_eq!(scanned["identity"]["name"], "Bob");
    // The owner's identity stays unset.
    drop((_write, _scan));
    assert_eq!(
        state.git_state().await.unwrap()["identity"]["name"],
        Value::Null
    );
}

#[tokio::test]
async fn a_limited_reach_probes_only_its_workspaces_and_profile_scans_ignore_attribute_files() {
    let (dir, state, tools) = fixture();
    let root = dir.path().join("root");
    let mut ids = Vec::new();
    for name in ["mine", "theirs"] {
        let repo = root.join(name);
        sh(
            dir.path(),
            &tools.home,
            &["init", "-q", repo.to_str().unwrap()],
        );
        ids.push(
            state
                .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                    abs_path: Some(repo.to_string_lossy().into()),
                    git_url: None,
                    label: Some(name.into()),
                })
                .unwrap()
                .id,
        );
    }
    // A checkout directly under the root, in no workspace.
    sh(
        dir.path(),
        &tools.home,
        &["init", "-q", root.join("loose").to_str().unwrap()],
    );
    let bob = person(&state, "bob");
    let all = state.git_state_of(GitHome::Profile(&bob)).await.unwrap();
    assert_eq!(all["repositories"].as_array().unwrap().len(), 3, "{all:#}");
    let reach = vec![ids[0].clone()];
    let mine = state
        .git_state_within(GitHome::Profile(&bob), Some(&reach))
        .await
        .unwrap();
    let repositories = mine["repositories"].as_array().unwrap();
    assert_eq!(repositories.len(), 1, "{mine:#}");
    assert_eq!(repositories[0]["workspaceId"], json!(ids[0]));
    assert_eq!(mine["repositoriesTruncated"], false);

    let profile_tools = GitTools::for_profile(&bob);
    // The fake git is a shell script, so this part runs only on Unix.
    #[cfg(unix)]
    {
        // A profile's tools run git without an attributes file of its own.
        let fake = dir.path().join("fake-git");
        std::fs::create_dir_all(&fake).unwrap();
        let log = dir.path().join("git-runs");
        std::fs::write(
            fake.join("git"),
            format!(
                "#!/bin/sh\nprintf '%s|%s\\n' \"$*\" \"$GIT_ATTR_NOSYSTEM\" >> {}\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(
            fake.join("git"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        for tools in [&profile_tools, &tools] {
            let _ = run(tools, &fake.join("git"), &["status"], &bob.home, None).await;
        }
        let runs = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<_> = runs.lines().collect();
        assert_eq!(lines, ["status|1", "status|"], "{runs}");
    }
    let attributes = "core.attributesFile=";
    assert!(git_config_args(&profile_tools).contains(&attributes));
    assert!(!git_config_args(&tools).contains(&attributes));
}
