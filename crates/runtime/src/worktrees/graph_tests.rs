use super::*;
use crate::{fake::FakeRuntime, local_sessions::LocalSessionHomes, Database, RuntimeConfig};
use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Mode, Provider};
use std::collections::HashMap;
use std::sync::Arc;

fn run_git_env(root: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> String {
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .args([
            "-c",
            "core.hooksPath=",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "user.name=Graph Test",
            "-c",
            "user.email=graph@example.invalid",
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
    for (k, v) in extra_env {
        command.env(k, v);
    }
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn run_git(root: &Path, args: &[&str]) -> String {
    run_git_env(root, args, &[])
}

fn commit_file(root: &Path, file: &str, content: &str, message: &str, ts: u64) -> String {
    let target = root.join(file);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&target, content).unwrap();
    run_git(root, &["add", "--", file]);
    let stamp = format!("{ts} +0000");
    run_git_env(
        root,
        &["commit", "-qm", message],
        &[("GIT_AUTHOR_DATE", &stamp), ("GIT_COMMITTER_DATE", &stamp)],
    );
    run_git(root, &["rev-parse", "HEAD"])
}

async fn make_state(dir: &Path, repo: &Path) -> (Arc<Supervisor>, String, String) {
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: Mode::Local,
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
            codex_home: dir.join("codex"),
            grok_home: dir.join("grok"),
            claude_home: dir.join("claude"),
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
    let thread = state
        .create_thread(CreateThreadInput {
            workspace_id: workspace.clone(),
            provider: Some(Provider::Codex),
            agent_id: Some("codex".into()),
            title: Some("Primary Thread".into()),
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap()
        .id;
    (state, workspace, thread)
}

fn assert_parents_after_children(commits: &[Value]) {
    let positions: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| (c["oid"].as_str().unwrap(), i))
        .collect();
    for (idx, commit) in commits.iter().enumerate() {
        for parent in commit["parents"].as_array().unwrap() {
            let p_oid = parent.as_str().unwrap();
            if let Some(&parent_idx) = positions.get(p_oid) {
                assert!(
                    parent_idx > idx,
                    "parent {p_oid} at {parent_idx} appeared before child at {idx}"
                );
            }
        }
    }
}

#[test]
fn parses_git_upstream_track_formats() {
    assert_eq!(graph::parse_upstream_track(""), (0, 0));
    assert_eq!(graph::parse_upstream_track("[ahead 3]"), (3, 0));
    assert_eq!(graph::parse_upstream_track("[behind 5]"), (0, 5));
    assert_eq!(graph::parse_upstream_track("[ahead 4, behind 2]"), (4, 2));
    assert_eq!(graph::parse_upstream_track("[gone]"), (0, 0));
}

#[tokio::test]
async fn nested_git_repo_thread_is_not_attributed_to_outer_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let outer = dir.path().join("outer");
    let nested = outer.join("scratch").join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    let outer = std::fs::canonicalize(&outer).unwrap();
    let nested = std::fs::canonicalize(&nested).unwrap();
    run_git(&outer, &["init", "-q", "-b", "main"]);
    commit_file(&outer, "outer.txt", "1\n", "outer init", 1_700_006_000);
    run_git(&nested, &["init", "-q", "-b", "main"]);
    commit_file(&nested, "nested.txt", "1\n", "nested init", 1_700_006_100);

    let (state, _, outer_thread) = make_state(dir.path(), &outer).await;
    let nested_ws = state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(nested.to_string_lossy().into_owned()),
            git_url: None,
            label: None,
        })
        .unwrap()
        .id;
    let _nested_thread = state
        .create_thread(CreateThreadInput {
            workspace_id: nested_ws,
            provider: Some(Provider::Codex),
            agent_id: Some("codex".into()),
            title: Some("Nested Repo Thread".into()),
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap();

    let data = state
        .worktree_git_graph(&outer_thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let ids: Vec<&str> = data["workingCopies"][0]["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![outer_thread.as_str()]);
}

#[tokio::test]
async fn graph_linear_history_and_refs() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let c1 = commit_file(&repo, "a.txt", "1\n", "first commit", 1_700_000_100);
    let c2 = commit_file(&repo, "a.txt", "2\n", "second commit", 1_700_000_200);
    let c3 = commit_file(&repo, "a.txt", "3\n", "third commit", 1_700_000_300);

    let (state, _, thread) = make_state(dir.path(), &repo).await;
    let data = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();

    let commits = data["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 3);
    assert_eq!(commits[0]["oid"], c3);
    assert_eq!(commits[0]["parents"], json!([c2]));
    assert_eq!(commits[1]["oid"], c2);
    assert_eq!(commits[1]["parents"], json!([c1]));
    assert_eq!(commits[2]["oid"], c1);
    assert_eq!(commits[2]["parents"], json!([]));
    assert_eq!(data["defaultBranch"], "main");
    assert_eq!(data["hasMore"], false);
    assert!(data["nextCursor"].is_null());

    let refs = data["refs"].as_array().unwrap();
    assert!(refs
        .iter()
        .any(|r| r["kind"] == "head" && r["oid"] == c3 && r["current"] == true));
    assert!(refs.iter().any(|r| r["kind"] == "local"
        && r["name"] == "main"
        && r["oid"] == c3
        && r["current"] == true
        && r["isDefault"] == true));
}

#[tokio::test]
async fn graph_fork_merge_remotes_and_tags() {
    let dir = tempfile::tempdir().unwrap();
    let remote = dir.path().join("remote.git");
    std::fs::create_dir_all(&remote).unwrap();
    run_git(&remote, &["init", "--bare", "-q", "-b", "main"]);

    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    run_git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );

    let base = commit_file(&repo, "base.txt", "0\n", "base", 1_700_001_000);
    run_git(&repo, &["tag", "-a", "v1.0", "-m", "release v1.0"]);
    run_git(&repo, &["push", "-q", "-u", "origin", "main"]);

    // Remote-only branch that is not local.
    run_git(&repo, &["checkout", "-qb", "remote-only", &base]);
    let rem_c = commit_file(&repo, "rem.txt", "r\n", "remote only work", 1_700_001_100);
    run_git(&repo, &["push", "-q", "origin", "remote-only"]);
    run_git(&repo, &["checkout", "-q", "main"]);
    run_git(&repo, &["branch", "-D", "remote-only"]);

    // Fork feature branch, advance main, then merge feature into main.
    run_git(&repo, &["checkout", "-qb", "feat/ui", &base]);
    let f1 = commit_file(&repo, "ui.txt", "u1\n", "ui step 1", 1_700_001_200);
    let f2 = commit_file(&repo, "ui.txt", "u2\n", "ui step 2", 1_700_001_300);

    run_git(&repo, &["checkout", "-q", "main"]);
    let m1 = commit_file(&repo, "main.txt", "m1\n", "main step", 1_700_001_250);
    let stamp = "1700001400 +0000";
    run_git_env(
        &repo,
        &["merge", "--no-ff", "-m", "merge feat/ui", "feat/ui"],
        &[("GIT_AUTHOR_DATE", stamp), ("GIT_COMMITTER_DATE", stamp)],
    );
    let merge_oid = run_git(&repo, &["rev-parse", "HEAD"]);

    // Add one unmerged commit on another branch to test refs=all vs refs=current.
    run_git(&repo, &["checkout", "-qb", "feat/side", &base]);
    let side = commit_file(&repo, "side.txt", "s\n", "side branch work", 1_700_001_500);
    run_git(&repo, &["checkout", "-q", "main"]);

    let (state, _, thread) = make_state(dir.path(), &repo).await;

    // 1. refs=all, remotes=false
    let all = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let commits = all["commits"].as_array().unwrap();
    assert_parents_after_children(commits);
    let oids: Vec<&str> = commits.iter().map(|c| c["oid"].as_str().unwrap()).collect();
    assert!(oids.contains(&side.as_str()));
    assert!(oids.contains(&merge_oid.as_str()));
    assert!(!oids.contains(&rem_c.as_str()));
    let merge = commits.iter().find(|c| c["oid"] == merge_oid).unwrap();
    assert_eq!(merge["parents"], json!([m1, f2]));
    assert!(oids.contains(&f1.as_str()));
    // Annotated tag v1.0 must peel to `base`.
    assert!(all["refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["kind"] == "tag" && r["name"] == "v1.0" && r["oid"] == base));
    // main is 2 commits ahead of origin/main (m1 + merge).
    let main_ref = all["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "local" && r["name"] == "main")
        .unwrap();
    assert_eq!(main_ref["upstream"], "origin/main");
    assert_eq!(main_ref["ahead"], 4); // m1, f1, f2, merge
                                      // feat/side has no upstream, so aheadOfDefault is computed.
    let side_ref = all["refs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "local" && r["name"] == "feat/side")
        .unwrap();
    assert_eq!(side_ref["aheadOfDefault"], 1);

    // 2. refs=current excludes feat/side
    let current = state
        .worktree_git_graph(
            &thread,
            &GitGraphQuery {
                refs: Some("current".into()),
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
    let cur_oids: Vec<&str> = current["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["oid"].as_str().unwrap())
        .collect();
    assert!(cur_oids.contains(&merge_oid.as_str()));
    assert!(!cur_oids.contains(&side.as_str()));

    // 3. refs=all, remotes=true includes remote-only commit
    let with_rem = state
        .worktree_git_graph(
            &thread,
            &GitGraphQuery {
                remotes: true,
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
    let rem_oids: Vec<&str> = with_rem["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["oid"].as_str().unwrap())
        .collect();
    assert!(rem_oids.contains(&rem_c.as_str()));
}

#[tokio::test]
async fn graph_octopus_merge() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let base = commit_file(&repo, "base.txt", "0\n", "base", 1_700_002_000);

    run_git(&repo, &["checkout", "-qb", "b1", &base]);
    let p2 = commit_file(&repo, "b1.txt", "1\n", "branch 1", 1_700_002_100);

    run_git(&repo, &["checkout", "-qb", "b2", &base]);
    let p3 = commit_file(&repo, "b2.txt", "2\n", "branch 2", 1_700_002_200);

    run_git(&repo, &["checkout", "-q", "main"]);
    let p1 = commit_file(&repo, "m.txt", "m\n", "main advance", 1_700_002_300);

    let stamp = "1700002400 +0000";
    run_git_env(
        &repo,
        &["merge", "-m", "octopus merge", "b1", "b2"],
        &[("GIT_AUTHOR_DATE", stamp), ("GIT_COMMITTER_DATE", stamp)],
    );
    let octo = run_git(&repo, &["rev-parse", "HEAD"]);

    let (state, _, thread) = make_state(dir.path(), &repo).await;
    let data = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let commits = data["commits"].as_array().unwrap();
    assert_parents_after_children(commits);
    let top = commits.iter().find(|c| c["oid"] == octo).unwrap();
    assert_eq!(top["parents"], json!([p1, p2, p3]));
}

#[tokio::test]
async fn graph_detached_head() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let c1 = commit_file(&repo, "a.txt", "1\n", "base", 1_700_003_000);
    run_git(&repo, &["checkout", "--detach", "-q", &c1]);
    let detached = commit_file(&repo, "d.txt", "det\n", "detached commit", 1_700_003_100);

    let (state, _, thread) = make_state(dir.path(), &repo).await;
    let data = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let commits = data["commits"].as_array().unwrap();
    assert_eq!(commits[0]["oid"], detached);
    assert_eq!(commits[1]["oid"], c1);

    let refs = data["refs"].as_array().unwrap();
    assert!(refs
        .iter()
        .any(|r| r["kind"] == "head" && r["oid"] == detached && r["current"] == true));
    let main_ref = refs
        .iter()
        .find(|r| r["kind"] == "local" && r["name"] == "main")
        .unwrap();
    assert_eq!(main_ref["current"], false);
    assert!(data["workingCopies"][0]["branch"].is_null());
    assert_eq!(data["workingCopies"][0]["head"], detached);
}

#[tokio::test]
async fn graph_second_worktree_dirty_and_visibility_filter() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let _c1 = commit_file(&repo, "a.txt", "line1\nline2\n", "base", 1_700_004_000);

    let wt2_dir = dir.path().join("wt2");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "agent/second",
            wt2_dir.to_str().unwrap(),
        ],
    );
    let wt2 = std::fs::canonicalize(&wt2_dir).unwrap();
    let c2 = commit_file(&wt2, "b.txt", "hello\n", "worktree 2 commit", 1_700_004_100);
    // Make worktree 2 dirty: modify tracked file (+2 -1) and add untracked file (+3 lines).
    std::fs::write(wt2.join("a.txt"), "line1\nchanged\nextra\n").unwrap();
    std::fs::write(wt2.join("new.txt"), "u1\nu2\nu3\n").unwrap();

    let (state, workspace, thread1) = make_state(dir.path(), &repo).await;
    // Create a second thread configured directly on wt2.
    let thread2 = state
        .create_thread(CreateThreadInput {
            workspace_id: workspace,
            provider: Some(Provider::Codex),
            agent_id: Some("claude".into()),
            title: Some("Secret Delegate".into()),
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: None,
        })
        .await
        .unwrap()
        .id;
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET worktree_path=?2 WHERE id=?1",
                params![thread2, wt2.to_string_lossy().as_ref()],
            )?;
            Ok(())
        })
        .unwrap();

    // Owner sees both working copies, both threads, and wt2's dirty diff stats.
    let owner_view = state
        .worktree_git_graph(&thread1, &GitGraphQuery::default(), None, false)
        .unwrap();
    let wcs = owner_view["workingCopies"].as_array().unwrap();
    assert_eq!(wcs.len(), 2);
    assert_eq!(wcs[0]["branch"], "main");
    assert_eq!(wcs[0]["threads"][0]["id"], thread1);
    assert!(wcs[0]["dirty"].is_null());

    assert_eq!(wcs[1]["branch"], "agent/second");
    assert_eq!(wcs[1]["head"], c2);
    assert_eq!(wcs[1]["dirty"]["files"], 2);
    assert_eq!(wcs[1]["dirty"]["additions"], 5); // 2 modified + 3 untracked
    assert_eq!(wcs[1]["dirty"]["deletions"], 1);
    assert_eq!(wcs[1]["threads"][0]["id"], thread2);
    assert_eq!(wcs[1]["threads"][0]["title"], "Secret Delegate");
    assert_eq!(wcs[1]["threads"][0]["agentId"], "claude");

    // A share recipient who may only see thread1 must NOT learn of thread2 or wt2.
    let only_thread1 = |tid: &str| tid == thread1;
    let shared_view = state
        .worktree_git_graph(
            &thread1,
            &GitGraphQuery::default(),
            Some(&only_thread1),
            true,
        )
        .unwrap();
    let shared_wcs = shared_view["workingCopies"].as_array().unwrap();
    assert_eq!(shared_wcs.len(), 1);
    assert_eq!(shared_wcs[0]["branch"], "main");
    let leaked_threads: Vec<&str> = shared_wcs
        .iter()
        .flat_map(|w| w["threads"].as_array().unwrap())
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(leaked_threads, vec![thread1.as_str()]);
}

#[tokio::test]
async fn graph_paging_across_a_merge() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let c0 = commit_file(&repo, "f.txt", "0\n", "c0", 1_700_005_000);
    run_git(&repo, &["checkout", "-qb", "feat", &c0]);
    let _f1 = commit_file(&repo, "feat.txt", "1\n", "f1", 1_700_005_100);
    let _f2 = commit_file(&repo, "feat.txt", "2\n", "f2", 1_700_005_200);
    run_git(&repo, &["checkout", "-q", "main"]);
    let _m1 = commit_file(&repo, "m.txt", "1\n", "m1", 1_700_005_150);
    let stamp = "1700005300 +0000";
    run_git_env(
        &repo,
        &["merge", "--no-ff", "-m", "merge feat", "feat"],
        &[("GIT_AUTHOR_DATE", stamp), ("GIT_COMMITTER_DATE", stamp)],
    );
    let _m2 = commit_file(&repo, "m.txt", "2\n", "m2", 1_700_005_400);

    let (state, _, thread) = make_state(dir.path(), &repo).await;
    let full = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let full_oids: Vec<String> = full["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["oid"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(full_oids.len(), 6);

    // Page 2 commits at a time right across the merge boundary.
    let mut paged_commits = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let page = state
            .worktree_git_graph(
                &thread,
                &GitGraphQuery {
                    limit: Some(2),
                    cursor: cursor.clone(),
                    ..Default::default()
                },
                None,
                false,
            )
            .unwrap();
        pages += 1;
        paged_commits.extend(page["commits"].as_array().unwrap().iter().cloned());
        if !page["hasMore"].as_bool().unwrap() {
            assert!(page["nextCursor"].is_null());
            break;
        }
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        assert!(cursor.is_some());
    }
    assert_eq!(pages, 3);
    assert_parents_after_children(&paged_commits);
    let paged_oids: Vec<String> = paged_commits
        .iter()
        .map(|c| c["oid"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(paged_oids, full_oids);

    // Tampered or filter-mismatched cursor is rejected cleanly.
    assert!(state
        .worktree_git_graph(
            &thread,
            &GitGraphQuery {
                cursor: Some("not-a-valid-cursor!!!".into()),
                ..Default::default()
            },
            None,
            false,
        )
        .is_err());
    let first_page = state
        .worktree_git_graph(
            &thread,
            &GitGraphQuery {
                limit: Some(2),
                ..Default::default()
            },
            None,
            false,
        )
        .unwrap();
    let page1_cursor = first_page["nextCursor"].as_str().unwrap().to_owned();
    assert!(state
        .worktree_git_graph(
            &thread,
            &GitGraphQuery {
                refs: Some("current".into()),
                cursor: Some(page1_cursor),
                ..Default::default()
            },
            None,
            false,
        )
        .is_err());
}

#[tokio::test]
async fn graph_empty_repository_with_no_commits() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("empty-repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);

    let (state, _, thread) = make_state(dir.path(), &repo).await;
    let clean = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    assert_eq!(clean["commits"].as_array().unwrap().len(), 0);
    assert_eq!(clean["refs"].as_array().unwrap().len(), 0);
    assert_eq!(clean["hasMore"], false);
    assert!(clean["nextCursor"].is_null());
    assert_eq!(clean["workingCopies"].as_array().unwrap().len(), 1);
    assert!(clean["workingCopies"][0]["head"].is_null());
    assert!(clean["workingCopies"][0]["dirty"].is_null());

    // Add an untracked file on the unborn repo and check dirty summary still works.
    std::fs::write(repo.join("draft.txt"), "hello\nworld\n").unwrap();
    let dirty = state
        .worktree_git_graph(&thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    assert_eq!(dirty["commits"].as_array().unwrap().len(), 0);
    assert_eq!(dirty["workingCopies"][0]["dirty"]["files"], 1);
    assert_eq!(dirty["workingCopies"][0]["dirty"]["additions"], 2);
    assert_eq!(dirty["workingCopies"][0]["dirty"]["deletions"], 0);
}

#[tokio::test]
async fn graph_thread_attribution_isolates_worktrees_empty_and_viewer() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let base = commit_file(&repo, "a.txt", "1\n", "base", 1_700_007_000);
    // Move main repo onto a feature branch so `main` has no worktree (real scenario).
    run_git(&repo, &["checkout", "-qb", "feat/root", &base]);
    commit_file(&repo, "root.txt", "r\n", "root commit", 1_700_007_100);

    // Worktree 2: dedicated delegate with explicit worktree_path.
    let wt2_dir = dir.path().join("wt-explicit");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "agent/explicit",
            wt2_dir.to_str().unwrap(),
            &base,
        ],
    );
    let wt2 = std::fs::canonicalize(&wt2_dir).unwrap();
    commit_file(&wt2, "w2.txt", "2\n", "explicit commit", 1_700_007_200);

    // Worktree 3: orphan / hand-created worktree with NO active thread (plus a closed delegate).
    let wt3_dir = dir.path().join("wt-empty");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/manual",
            wt3_dir.to_str().unwrap(),
            &base,
        ],
    );
    let wt3 = std::fs::canonicalize(&wt3_dir).unwrap();
    commit_file(&wt3, "w3.txt", "3\n", "manual commit", 1_700_007_300);

    // Worktree 4: delegate without worktree_path whose observations live in wt4.
    let wt4_dir = dir.path().join("wt-observed");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "agent/observed",
            wt4_dir.to_str().unwrap(),
            &base,
        ],
    );
    let wt4 = std::fs::canonicalize(&wt4_dir).unwrap();
    commit_file(&wt4, "w4.txt", "4\n", "observed commit", 1_700_007_400);

    let (state, workspace, viewer_thread) = make_state(dir.path(), &repo).await;

    // Thread 2 explicitly configured on wt2.
    let thread_explicit = state
        .create_thread(CreateThreadInput {
            workspace_id: workspace.clone(),
            provider: Some(Provider::Codex),
            agent_id: Some("claude".into()),
            title: Some("Explicit Delegate".into()),
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: Some(viewer_thread.clone()),
        })
        .await
        .unwrap()
        .id;
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET worktree_path=?2 WHERE id=?1",
                params![thread_explicit, wt2.to_string_lossy().as_ref()],
            )?;
            Ok(())
        })
        .unwrap();

    // Closed delegate previously on wt3 must NOT appear.
    let closed_delegate = state
        .create_thread(CreateThreadInput {
            workspace_id: workspace.clone(),
            provider: Some(Provider::Codex),
            agent_id: Some("codex".into()),
            title: Some("Closed Delegate".into()),
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: Some(viewer_thread.clone()),
        })
        .await
        .unwrap()
        .id;
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET worktree_path=?2, closed_at='2026-11-29T00:00:00Z' WHERE id=?1",
                params![closed_delegate, wt3.to_string_lossy().as_ref()],
            )?;
            Ok(())
        })
        .unwrap();

    // Thread 4: delegate with worktree_path=None working primarily in wt4 (with 1 incidental read in repo).
    let thread_observed = state
        .create_thread(CreateThreadInput {
            workspace_id: workspace,
            provider: Some(Provider::Codex),
            agent_id: Some("antigravity".into()),
            title: Some("Observed Delegate".into()),
            model: "ios-e2e-stream".into(),
            reasoning_effort: None,
            approval_mode: "yolo".into(),
            parent_thread_id: Some(viewer_thread.clone()),
        })
        .await
        .unwrap()
        .id;
    state
        .observe_worktree_location(
            &thread_observed,
            &wt4.join("w4.txt").to_string_lossy(),
            "file",
            "t1",
            "",
        )
        .unwrap();
    state
        .observe_worktree_location(
            &thread_observed,
            &wt4.join("a.txt").to_string_lossy(),
            "file",
            "t2",
            "",
        )
        .unwrap();
    state
        .observe_worktree_location(
            &thread_observed,
            &wt4.to_string_lossy(),
            "commandCwd",
            "t3",
            "",
        )
        .unwrap();
    state
        .observe_worktree_location(
            &thread_observed,
            &repo.join("a.txt").to_string_lossy(),
            "file",
            "t4",
            "",
        )
        .unwrap();

    // Simulate the exact production bug: viewer_thread reviewed files across wt2, wt3, wt4
    // AND legacy checkpoint runs promoted those observed rows to source='configured'.
    for (idx, p) in [
        repo.join("root.txt"),
        repo.join("a.txt"),
        repo.clone(),
        wt2.join("w2.txt"),
        wt3.join("w3.txt"),
        wt4.join("w4.txt"),
    ]
    .iter()
    .enumerate()
    {
        state
            .observe_worktree_location(
                &viewer_thread,
                &p.to_string_lossy(),
                "file",
                &format!("review-{idx}"),
                "",
            )
            .unwrap();
    }
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE thread_working_copies SET source='configured' WHERE thread_id=?1",
                [&viewer_thread],
            )?;
            Ok(())
        })
        .unwrap();

    // 1. View from viewer_thread (working in repo).
    let data = state
        .worktree_git_graph(&viewer_thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    assert_eq!(data["repositoryRoot"], repo.to_string_lossy().as_ref());
    assert_eq!(data["defaultBranch"], "main");

    let wcs = data["workingCopies"].as_array().unwrap();
    assert_eq!(wcs.len(), 4);
    let by_branch = |branch: &str| -> &Value {
        wcs.iter()
            .find(|w| w["branch"].as_str() == Some(branch))
            .unwrap_or_else(|| panic!("missing worktree for branch {branch}"))
    };
    fn thread_ids(wc: &Value) -> Vec<&str> {
        wc["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect()
    }

    let wc_root = by_branch("feat/root");
    let wc_explicit = by_branch("agent/explicit");
    let wc_manual = by_branch("feat/manual");
    let wc_observed = by_branch("agent/observed");

    // Viewer's own working copy matches workingCopyId and has ONLY viewer_thread.
    assert_eq!(data["workingCopyId"], wc_root["id"]);
    assert_eq!(thread_ids(wc_root), vec![viewer_thread.as_str()]);
    // Explicit delegate worktree has ONLY thread_explicit (never viewer_thread).
    assert_eq!(thread_ids(wc_explicit), vec![thread_explicit.as_str()]);
    // Orphan / closed-delegate worktree has NO threads (never viewer_thread by default).
    assert!(thread_ids(wc_manual).is_empty());
    // Observed delegate worktree has ONLY thread_observed.
    assert_eq!(thread_ids(wc_observed), vec![thread_observed.as_str()]);

    // 2. View from thread_explicit: workingCopyId is wt2, repositoryRoot is still repo,
    // and attributions remain accurate without leaking thread_explicit elsewhere.
    let del_view = state
        .worktree_git_graph(&thread_explicit, &GitGraphQuery::default(), None, false)
        .unwrap();
    assert_eq!(del_view["workingCopyId"], wc_explicit["id"]);
    assert_eq!(del_view["repositoryRoot"], repo.to_string_lossy().as_ref());
    let del_wcs = del_view["workingCopies"].as_array().unwrap();
    assert_eq!(del_wcs[0]["id"], wc_explicit["id"]);
    assert_eq!(thread_ids(&del_wcs[0]), vec![thread_explicit.as_str()]);
    let del_manual = del_wcs
        .iter()
        .find(|w| w["branch"].as_str() == Some("feat/manual"))
        .unwrap();
    assert!(thread_ids(del_manual).is_empty());
}

#[tokio::test]
async fn graph_real_delegate_attribution_alpha_beta_gamma_delta() {
    // Auditor's four delegate cases (G2-02) plus coordinator and orphan worktree:
    // - Lead coordinator: main checkout
    // - Alpha: started with its own workspace cwd = wt-del-alpha, works only there
    // - Beta:  started with its own workspace cwd = wt-del-beta, reads 3 briefs in main repo, then edits wt-del-beta
    // - Gamma: inherits main checkout workspace, reads main repo, then works in wt-del-gamma (1 read + 1 worktree obs, or later switches to wt-del-gamma)
    // - Delta: explicit worktree_path registered via `pockymoe worktree use` on wt-del-delta
    // - Orphan: hand-created worktree with no thread
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("acme-delegates");
    std::fs::create_dir_all(&repo).unwrap();
    let repo = std::fs::canonicalize(&repo).unwrap();
    run_git(&repo, &["init", "-q", "-b", "main"]);
    let base = commit_file(&repo, "AGENTS.md", "rules\n", "base", 1_700_008_000);
    run_git(&repo, &["checkout", "-q", "-b", "feat/lead-coord"]);
    commit_file(&repo, "COMMON.md", "common\n", "lead brief", 1_700_008_100);
    commit_file(&repo, "BRIEF.md", "brief\n", "brief file", 1_700_008_120);

    let add_wt = |name: &str, branch: &str| {
        let wt_dir = dir.path().join(name);
        run_git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                branch,
                wt_dir.to_str().unwrap(),
                &base,
            ],
        );
        let wt = std::fs::canonicalize(&wt_dir).unwrap();
        commit_file(&wt, &format!("{name}.txt"), "work\n", name, 1_700_008_200);
        wt
    };

    let wt_alpha = add_wt("wt-del-alpha", "agent/alpha");
    let wt_beta = add_wt("wt-del-beta", "agent/beta");
    let wt_gamma = add_wt("wt-del-gamma", "agent/gamma");
    let wt_delta = add_wt("wt-del-delta", "agent/delta");
    let _wt_orphan = add_wt("wt-del-orphan", "feat/orphan-manual");

    let (state, main_ws, lead_thread) = make_state(dir.path(), &repo).await;

    let ws_alpha = state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(wt_alpha.to_string_lossy().into_owned()),
            git_url: None,
            label: Some("wt-del-alpha".into()),
        })
        .unwrap()
        .id;
    let ws_beta = state
        .create_workspace(CreateWorkspaceInput {
            abs_path: Some(wt_beta.to_string_lossy().into_owned()),
            git_url: None,
            label: Some("wt-del-beta".into()),
        })
        .unwrap()
        .id;

    let mk_delegate = |ws_id: String, title: &str| {
        let state = state.clone();
        let parent = lead_thread.clone();
        let title = title.to_owned();
        async move {
            state
                .create_thread(CreateThreadInput {
                    workspace_id: ws_id,
                    provider: Some(Provider::Codex),
                    agent_id: Some("codex".into()),
                    title: Some(title),
                    model: "ios-e2e-stream".into(),
                    reasoning_effort: None,
                    approval_mode: "yolo".into(),
                    parent_thread_id: Some(parent),
                })
                .await
                .unwrap()
                .id
        }
    };

    // Alpha: own cwd = wt-del-alpha, only operates there.
    let alpha = mk_delegate(ws_alpha, "Delegate Alpha").await;
    state
        .observe_worktree_location(
            &alpha,
            &wt_alpha.join("wt-del-alpha.txt").to_string_lossy(),
            "file",
            "alpha-1",
            "",
        )
        .unwrap();

    // Beta: own cwd = wt-del-beta, reads 3 briefs in main repo BEFORE editing wt-del-beta.
    let beta = mk_delegate(ws_beta, "Delegate Beta").await;
    for (i, f) in ["AGENTS.md", "COMMON.md", "BRIEF.md"].iter().enumerate() {
        state
            .observe_worktree_location(
                &beta,
                &repo.join(f).to_string_lossy(),
                "file",
                &format!("beta-read-{i}"),
                "",
            )
            .unwrap();
    }
    state
        .observe_worktree_location(
            &beta,
            &wt_beta.join("wt-del-beta.txt").to_string_lossy(),
            "file",
            "beta-edit-1",
            "",
        )
        .unwrap();

    // Gamma: inherits main_ws, reads 1 brief in main repo, then touches wt-del-gamma once.
    let gamma = mk_delegate(main_ws.clone(), "Delegate Gamma").await;
    state
        .observe_worktree_location(
            &gamma,
            &repo.join("COMMON.md").to_string_lossy(),
            "file",
            "gamma-read-main",
            "",
        )
        .unwrap();
    state
        .observe_worktree_location(
            &gamma,
            &wt_gamma.join("wt-del-gamma.txt").to_string_lossy(),
            "file",
            "gamma-work-1",
            "",
        )
        .unwrap();

    // Delta: inherits main_ws, explicitly sets worktree_path via worktree use.
    let delta = mk_delegate(main_ws, "Delegate Delta").await;
    state
        .db
        .with(|c| {
            c.execute(
                "UPDATE threads SET worktree_path=?2 WHERE id=?1",
                params![delta, wt_delta.to_string_lossy().as_ref()],
            )?;
            Ok(())
        })
        .unwrap();

    let data = state
        .worktree_git_graph(&lead_thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let wcs = data["workingCopies"].as_array().unwrap();
    let threads_for = |branch: &str| -> Vec<&str> {
        wcs.iter()
            .find(|w| w["branch"].as_str() == Some(branch))
            .unwrap_or_else(|| panic!("missing worktree for {branch}"))["threads"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect()
    };

    // Main repo holds ONLY the lead coordinator (never polluted by Beta or Gamma).
    assert_eq!(threads_for("feat/lead-coord"), vec![lead_thread.as_str()]);
    assert_eq!(threads_for("agent/alpha"), vec![alpha.as_str()]);
    assert_eq!(threads_for("agent/beta"), vec![beta.as_str()]);
    assert_eq!(threads_for("agent/gamma"), vec![gamma.as_str()]);
    assert_eq!(threads_for("agent/delta"), vec![delta.as_str()]);
    assert!(threads_for("feat/orphan-manual").is_empty());

    // Even if Gamma later reads main repo twice more and writes/runs a command in wt-del-gamma,
    // Gamma stays attributed to wt-del-gamma.
    state
        .observe_worktree_location(
            &gamma,
            &repo.join("AGENTS.md").to_string_lossy(),
            "file",
            "gamma-read-2",
            "",
        )
        .unwrap();
    state
        .observe_worktree_location(
            &gamma,
            &wt_gamma.to_string_lossy(),
            "command",
            "gamma-cmd-1",
            "",
        )
        .unwrap();
    let data2 = state
        .worktree_git_graph(&lead_thread, &GitGraphQuery::default(), None, false)
        .unwrap();
    let wcs2 = data2["workingCopies"].as_array().unwrap();
    let gamma_threads: Vec<&str> = wcs2
        .iter()
        .find(|w| w["branch"].as_str() == Some("agent/gamma"))
        .unwrap()["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(gamma_threads, vec![gamma.as_str()]);
}
