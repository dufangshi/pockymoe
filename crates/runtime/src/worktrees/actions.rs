use super::*;

pub(super) fn relative(path: &str) -> Result<()> {
    ensure!(
        !path.is_empty()
            && !Path::new(path).is_absolute()
            && !path.contains('\0')
            && !Path::new(path).components().any(|c| matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::Prefix(_)
            )),
        "path must be relative to the working copy"
    );
    Ok(())
}
impl Supervisor {
    pub(super) fn extend_git_status(&self, copy: &WorkingCopy, status: &mut Value) -> Result<()> {
        let root = Path::new(&copy.path);
        let upstream = git_text(
            root,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .ok();
        let counts = upstream
            .as_ref()
            .and_then(|_| {
                git_text(
                    root,
                    &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
                )
                .ok()
            })
            .unwrap_or_default();
        let mut counts = counts
            .split_whitespace()
            .filter_map(|v| v.parse::<u64>().ok());
        status["upstream"] = json!(upstream);
        status["ahead"] = json!(counts.next().unwrap_or(0));
        status["behind"] = json!(counts.next().unwrap_or(0));
        status["stashCount"] = json!(git_text(root, &["stash", "list", "--format=%gd"])
            .unwrap_or_default()
            .lines()
            .count());
        status["conflicted"] = json!(status["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| {
                let pair = format!(
                    "{}{}",
                    f["indexStatus"].as_str().unwrap_or(""),
                    f["worktreeStatus"].as_str().unwrap_or("")
                );
                pair.contains('U') || matches!(pair.as_str(), "AA" | "DD")
            })
            .map(|f| f["path"].clone())
            .collect::<Vec<_>>());
        // rev-parse works in linked worktrees too.
        status["operation"] = json!(
            if git(root, &["rev-parse", "--verify", "MERGE_HEAD"]).is_ok() {
                Some("merge")
            } else if git(root, &["rev-parse", "--verify", "REBASE_HEAD"]).is_ok() {
                Some("rebase")
            } else if git(root, &["rev-parse", "--verify", "CHERRY_PICK_HEAD"]).is_ok() {
                Some("cherryPick")
            } else {
                None
            }
        );
        let head_subject = git_text(root, &["log", "-1", "--format=%s"])
            .ok()
            .filter(|s| !s.is_empty());
        let head_message = git_text(root, &["log", "-1", "--format=%B"])
            .ok()
            .filter(|s| !s.is_empty());
        status["headSubject"] = json!(head_subject);
        status["headMessage"] = json!(head_message);
        Ok(())
    }
    pub fn worktree_git_stashes(&self, thread: &str, id: Option<&str>) -> Result<Value> {
        let copy = self.selected_copy(thread, id)?;
        let out = git(
            Path::new(&copy.path),
            &["stash", "list", "-z", "--format=%H%x00%gd%x00%gs%x00%cI"],
        )?;
        let fields: Vec<_> = out.bytes.split(|b| *b == 0).collect();
        let stashes:Vec<_>=fields.chunks(4).filter(|r|r.len()==4&&!r[0].is_empty()).map(|r|json!({"oid":String::from_utf8_lossy(r[0]),"name":String::from_utf8_lossy(r[1]),"subject":String::from_utf8_lossy(r[2]),"createdAt":String::from_utf8_lossy(r[3])})).collect();
        Ok(json!({"workingCopyId":copy.id,"stashes":stashes,"truncated":out.truncated}))
    }
    fn other_worktree_branches(
        &self,
        copy: &WorkingCopy,
    ) -> std::collections::HashMap<String, Value> {
        let mut map = std::collections::HashMap::new();
        let Ok(raw) = git_text(Path::new(&copy.path), &["worktree", "list", "--porcelain"]) else {
            return map;
        };
        let current_canon =
            std::fs::canonicalize(&copy.path).unwrap_or_else(|_| PathBuf::from(&copy.path));
        let mut path: Option<String> = None;
        let mut branch: Option<String> = None;
        let mut bare = false;
        let mut prunable = false;
        let mut entries: Vec<(String, String)> = Vec::new();
        let flush = |entries: &mut Vec<(String, String)>,
                     path: &mut Option<String>,
                     branch: &mut Option<String>,
                     bare: &mut bool,
                     prunable: &mut bool| {
            if let (Some(p), Some(b)) = (path.take(), branch.take()) {
                if !*bare && !*prunable {
                    entries.push((b, p));
                }
            } else {
                path.take();
                branch.take();
            }
            *bare = false;
            *prunable = false;
        };
        for line in raw.lines() {
            if line.trim().is_empty() {
                flush(
                    &mut entries,
                    &mut path,
                    &mut branch,
                    &mut bare,
                    &mut prunable,
                );
            } else if let Some(p) = line.strip_prefix("worktree ") {
                flush(
                    &mut entries,
                    &mut path,
                    &mut branch,
                    &mut bare,
                    &mut prunable,
                );
                path = Some(p.to_owned());
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
            } else if line == "detached" {
                branch = None;
            } else if line == "bare" {
                bare = true;
            } else if line.starts_with("prunable") {
                prunable = true;
            }
        }
        flush(
            &mut entries,
            &mut path,
            &mut branch,
            &mut bare,
            &mut prunable,
        );

        for (branch_name, wt_path) in entries {
            let wt_canon =
                std::fs::canonicalize(&wt_path).unwrap_or_else(|_| PathBuf::from(&wt_path));
            if wt_canon == current_canon {
                continue;
            }
            let wt_str = wt_canon.to_string_lossy().into_owned();
            let dir_name = wt_canon
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| wt_str.clone());
            let (wc_id, thread_id, thread_title) = self
                .db
                .with(|c| {
                    let wc: Option<(String, Option<String>)> = c
                        .query_row(
                            "SELECT id, owner_thread_id FROM working_copies WHERE root=?1",
                            [&wt_str],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let primary_thread: Option<(String, String)> = c
                        .query_row(
                            "SELECT id, title FROM threads WHERE worktree_path=?1 ORDER BY updated_at DESC LIMIT 1",
                            [&wt_str],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let fallback_thread = if primary_thread.is_none() {
                        if let Some(owner_id) = wc.as_ref().and_then(|(_, o)| o.as_deref()) {
                            c.query_row(
                                "SELECT id, title FROM threads WHERE id=?1",
                                [owner_id],
                                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                            )
                            .optional()?
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let thread_info = primary_thread.or(fallback_thread);
                    Ok((
                        wc.map(|(id, _)| id),
                        thread_info.as_ref().map(|(id, _)| id.clone()),
                        thread_info.map(|(_, title)| title),
                    ))
                })
                .unwrap_or((None, None, None));
            map.insert(
                branch_name,
                json!({
                    "path": wt_str,
                    "directoryName": dir_name,
                    "workingCopyId": wc_id,
                    "threadId": thread_id,
                    "threadTitle": thread_title,
                }),
            );
        }
        map
    }
    pub fn worktree_git_branches(&self, thread: &str, id: Option<&str>) -> Result<Value> {
        let copy = self.selected_copy(thread, id)?;
        let out = git_text(
            Path::new(&copy.path),
            &[
                "for-each-ref",
                "--format=%(refname:short)%09%(upstream:short)%09%(committerdate:iso-strict)%09%(refname)%09%(symref)",
                "refs/heads",
                "refs/remotes",
            ],
        )?;
        let other_worktrees = self.other_worktree_branches(&copy);
        let mut branches = Vec::new();
        for line in out.lines() {
            let f: Vec<_> = line.split('\t').collect();
            if f.len() != 5 {
                continue;
            }
            // Skip symbolic refs like refs/remotes/origin/HEAD (which shorten to bare "origin").
            if !f[4].is_empty() || f[3].ends_with("/HEAD") {
                continue;
            }
            let is_remote = f[3].starts_with("refs/remotes/");
            let counts = if f[1].is_empty() {
                String::new()
            } else {
                git_text(
                    Path::new(&copy.path),
                    &[
                        "rev-list",
                        "--left-right",
                        "--count",
                        &format!("{}...{}", f[0], f[1]),
                    ],
                )
                .unwrap_or_default()
            };
            let mut counts = counts
                .split_whitespace()
                .filter_map(|s| s.parse::<u64>().ok());
            let checked_out_in = if is_remote {
                None
            } else {
                other_worktrees.get(f[0]).cloned()
            };
            branches.push(json!({
                "name": f[0],
                "upstream": if f[1].is_empty() { None } else { Some(f[1]) },
                "ahead": counts.next().unwrap_or(0),
                "behind": counts.next().unwrap_or(0),
                "lastCommitAt": f[2],
                "remote": is_remote,
                "checkedOutIn": checked_out_in,
            }));
        }
        Ok(json!({"current":copy.branch,"detached":copy.branch.is_none(),"branches":branches}))
    }
    pub fn worktree_git_write(&self, thread: &str, action: &str, input: &Value) -> Result<Value> {
        let t = self.get_thread(thread)?;
        ensure!(
            !matches!(t.status.as_str(), "running" | "recovering")
                || input["confirmRunning"] == true,
            "conflict: thread is running; confirmRunning is required"
        );
        let copy = self.selected_copy(thread, input["workingCopyId"].as_str())?;
        let _guard = MUTATION.lock().unwrap_or_else(|e| e.into_inner());
        let root = Path::new(&copy.path);
        let flag = |key: &str| input[key] == true;
        let text = |key: &str| -> Result<&str> {
            input[key]
                .as_str()
                .filter(|s| !s.is_empty() && !s.contains('\0'))
                .with_context(|| format!("{key} required"))
        };
        let mut args: Vec<String> = Vec::new();
        match action {
            "stage" | "unstage" | "discard" => {
                if let Some(patch) = input["patch"].as_str() {
                    ensure!(patch.len() <= OUTPUT_LIMIT, "patch exceeds limit");
                    apply_hunk(root, action, patch)?;
                    self.git_changed(thread, "gitChanged");
                    return Ok(json!({"status":self.worktree_git_status(thread,Some(&copy.id))?}));
                } else {
                    let paths = input["paths"]
                        .as_array()
                        .context("paths or patch required")?;
                    ensure!(
                        !paths.is_empty() && paths.len() <= 1000,
                        "select 1 to 1000 paths"
                    );
                    if action == "discard" {
                        for path in paths {
                            let path = path.as_str().context("invalid path")?;
                            relative(path)?;
                        }
                        let untracked =
                            git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
                        ensure!(!untracked.truncated, "untracked paths exceed limit");
                        let mut tracked = Vec::new();
                        for path in paths {
                            let path = path.as_str().unwrap();
                            if untracked
                                .bytes
                                .split(|b| *b == 0)
                                .any(|p| p == path.as_bytes())
                            {
                                git(root, &["clean", "-f", "--", path])?;
                            } else {
                                tracked.push(path);
                            }
                        }
                        if !tracked.is_empty() {
                            let mut restore = vec!["restore", "--worktree", "--"];
                            restore.extend(tracked);
                            git(root, &restore)?;
                        }
                        self.git_changed(thread, "gitChanged");
                        return Ok(
                            json!({"status":self.worktree_git_status(thread,Some(&copy.id))?}),
                        );
                    }
                    args.extend(
                        match action {
                            "stage" => vec!["add", "-A"],
                            "unstage" => vec!["restore", "--staged"],
                            _ => vec!["restore", "--worktree"],
                        }
                        .into_iter()
                        .map(str::to_owned),
                    );
                    args.push("--".into());
                    for path in paths {
                        let path = path.as_str().context("invalid path")?;
                        relative(path)?;
                        args.push(path.into());
                    }
                }
            }
            "commit" => {
                args.extend(["-c", "commit.gpgsign=false", "commit", "-m"].map(str::to_owned));
                args.push(text("message")?.into());
                if flag("amend") {
                    args.push("--amend".into());
                }
                if flag("all") {
                    git(root, &["add", "-A", "--", "."])?;
                }
            }
            "branchCreate" | "checkout" => {
                let name = text("name").or_else(|_| text("branch"))?;
                ensure!(!name.starts_with('-'), "invalid branch");
                git(root, &["check-ref-format", "--branch", name])?;
                if action == "branchCreate" {
                    let base = input["base"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(start_point) = base {
                        ensure!(
                            !start_point.starts_with('-') && !start_point.contains('\0'),
                            "invalid base branch"
                        );
                        git(
                            root,
                            &[
                                "rev-parse",
                                "--verify",
                                "--quiet",
                                &format!("{start_point}^{{commit}}"),
                            ],
                        )
                        .with_context(|| format!("base branch not found: {start_point}"))?;
                    }
                    if flag("checkout") {
                        args.push("switch".into());
                        args.push("-c".into());
                        args.push(name.into());
                    } else {
                        args.push("branch".into());
                        args.push(name.into());
                    }
                    if let Some(start_point) = base {
                        args.push(start_point.into());
                    }
                } else {
                    args.push("switch".into());
                    args.push(name.into());
                }
            }
            "fetch" => args.extend(["fetch", "--prune"].map(str::to_owned)),
            "pull" => {
                args.push("pull".into());
                args.push(
                    match input["mode"].as_str().unwrap_or("ffOnly") {
                        "ffOnly" => "--ff-only",
                        "rebase" => "--rebase",
                        "merge" => "--no-rebase",
                        _ => bail!("invalid pull mode"),
                    }
                    .into(),
                );
            }
            "push" => {
                args.push("push".into());
                if flag("forceWithLease") {
                    args.push("--force-with-lease".into());
                }
                if flag("setUpstream") {
                    args.push("--set-upstream".into());
                    args.push("origin".into());
                    args.push(copy.branch.as_deref().context("detached HEAD")?.into());
                }
            }
            "stashPush" => {
                args.extend(["stash", "push", "--include-untracked"].map(str::to_owned));
                if let Some(m) = input["message"].as_str() {
                    args.extend(["-m".into(), m.into()]);
                }
            }
            "stashPop" => {
                args.extend(["stash", "pop"].map(str::to_owned));
                if let Some(n) = input["index"].as_u64() {
                    args.push(format!("stash@{{{n}}}"));
                }
            }
            "stashApply" => {
                args.extend(["stash", "apply"].map(str::to_owned));
                if let Some(n) = input["index"].as_u64() {
                    args.push(format!("stash@{{{n}}}"));
                }
            }
            "stashDrop" => {
                args.extend(["stash", "drop"].map(str::to_owned));
                if let Some(n) = input["index"].as_u64() {
                    args.push(format!("stash@{{{n}}}"));
                }
            }
            "abort" => {
                abort_in_progress_operation(root)?;
                self.git_changed(thread, "gitChanged");
                return Ok(json!({"status":self.worktree_git_status(thread,Some(&copy.id))?}));
            }
            _ => bail!("unknown Git write action"),
        }
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let timeout =
            Duration::from_secs(if matches!(action, "commit" | "fetch" | "pull" | "push") {
                120
            } else {
                15
            });
        // User-initiated commit (including amend) and push run repository hooks;
        // every other Git command keeps hooks disabled.
        if matches!(action, "commit" | "push") {
            git_with_hooks(root, &arg_refs, timeout)?;
        } else {
            git_within(root, &arg_refs, timeout)?;
        }
        self.git_changed(thread, "gitChanged");
        Ok(json!({"status":self.worktree_git_status(thread,Some(&copy.id))?}))
    }
    pub(crate) fn git_changed(&self, thread: &str, reason: &str) {
        self.bus.emit(ThreadEventEnvelope {
            event_type: ThreadEventType::ThreadUpdated,
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":reason}),
        });
    }
}
impl Supervisor {
    pub(crate) fn git_commit_context(&self, thread: &str, input: &Value) -> Result<String> {
        let copy = self.selected_copy(thread, input["workingCopyId"].as_str())?;
        let root = Path::new(&copy.path);
        let staged = git_text(root, &["diff", "--cached", "--name-status"])?;
        let args = [
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
        ];
        let patch = if staged.is_empty() && input["all"] == true {
            all_changes_patch(root)?
        } else {
            ensure!(!staged.is_empty(), "no staged changes");
            git(root, &args)?
        };
        let subjects = git_text(root, &["log", "-10", "--format=%s"]).unwrap_or_default();
        let patch = String::from_utf8_lossy(&patch.bytes);
        let end = patch
            .char_indices()
            .map(|(i, _)| i)
            .take_while(|i| *i <= 64 * 1024)
            .last()
            .unwrap_or(0);
        Ok(format!(
            "Recent subjects:\n{subjects}\n\nStaged paths:\n{staged}\n\nPatch:\n{}",
            &patch[..end]
        ))
    }
}
pub(crate) fn apply_hunk(root: &Path, action: &str, patch: &str) -> Result<()> {
    ensure!(
        matches!(action, "stage" | "unstage" | "discard"),
        "invalid hunk action"
    );
    ensure!(patch.len() <= OUTPUT_LIMIT, "patch exceeds limit");
    let mut source = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
    if action == "unstage" {
        source.push("--cached");
    }
    let diff = git(root, &source)?;
    ensure!(!diff.truncated, "current diff exceeds limit");
    let diff = String::from_utf8(diff.bytes)?;
    // A hunk must be a verbatim selection from the current diff. In particular,
    // a fabricated preimage cannot turn discard into an arbitrary file write.
    let mut saw = false;
    let mut hunk = String::new();
    for line in patch.split_inclusive('\n') {
        if line.starts_with("@@") || line.starts_with("diff --git ") {
            if !hunk.is_empty() {
                ensure!(diff.contains(&hunk), "conflict: stale or invalid hunk");
                hunk.clear();
            }
            if line.starts_with("@@") {
                saw = true;
                hunk.push_str(line);
            }
        } else if !hunk.is_empty() {
            hunk.push_str(line);
        } else if line.starts_with("--- ") || line.starts_with("+++ ") {
            ensure!(
                diff.lines().any(|l| l == line.trim_end_matches('\n')),
                "conflict: invalid hunk path"
            );
        }
    }
    ensure!(
        saw && !hunk.is_empty() && diff.contains(&hunk),
        "conflict: stale or invalid hunk"
    );
    let mut file = tempfile::NamedTempFile::new()?;
    use std::io::Write;
    file.write_all(patch.as_bytes())?;
    let name = file.path().to_str().context("non UTF-8 patch path")?;
    let mut args = vec!["apply"];
    if action != "discard" {
        args.push("--cached");
    }
    if action != "stage" {
        args.push("--reverse");
    }
    args.extend(["--check", name]);
    git(root, &args)?;
    args.retain(|a| *a != "--check");
    git(root, &args)?;
    Ok(())
}

/// Abort an interrupted merge, rebase, cherry-pick, or revert in `root`.
/// Kept in its own helper so callers never synthesize arbitrary abort commands.
fn abort_in_progress_operation(root: &Path) -> Result<()> {
    let has_git_path = |rel: &str| -> bool {
        git_text(root, &["rev-parse", "--git-path", rel])
            .ok()
            .map(|resolved| {
                let candidate = Path::new(&resolved);
                if candidate.is_absolute() {
                    candidate.exists()
                } else {
                    root.join(candidate).exists()
                }
            })
            .unwrap_or(false)
    };
    if git(root, &["rev-parse", "--verify", "MERGE_HEAD"]).is_ok() {
        git(root, &["merge", "--abort"])?;
        return Ok(());
    }
    if git(root, &["rev-parse", "--verify", "REBASE_HEAD"]).is_ok()
        || has_git_path("rebase-merge")
        || has_git_path("rebase-apply")
    {
        git(root, &["rebase", "--abort"])?;
        return Ok(());
    }
    if git(root, &["rev-parse", "--verify", "CHERRY_PICK_HEAD"]).is_ok() {
        git(root, &["cherry-pick", "--abort"])?;
        return Ok(());
    }
    if git(root, &["rev-parse", "--verify", "REVERT_HEAD"]).is_ok() {
        git(root, &["revert", "--abort"])?;
        return Ok(());
    }
    bail!("no merge, rebase, or cherry-pick in progress")
}

#[cfg(test)]
mod abort_tests {
    use super::*;
    use crate::{fake::FakeRuntime, local_sessions::LocalSessionHomes, Database, RuntimeConfig};
    use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Mode, Provider};
    use std::sync::Arc;

    fn run_git_cmd(root: &Path, args: &[&str]) -> std::process::Output {
        Command::new("git")
            .current_dir(root)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_CONFIG_COUNT")
            .args([
                "-c",
                "core.hooksPath=",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "merge.ff=true",
                "-c",
                "user.name=Abort Test",
                "-c",
                "user.email=abort@example.invalid",
            ])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap()
    }

    fn run_git_ok(root: &Path, args: &[&str]) -> String {
        let out = run_git_cmd(root, args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    async fn setup_conflict_repo() -> (tempfile::TempDir, PathBuf, Arc<Supervisor>, String) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("conflict-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let repo = std::fs::canonicalize(repo).unwrap();
        run_git_ok(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("guide.md"), "# Guide\nbase line\n").unwrap();
        run_git_ok(&repo, &["add", "guide.md"]);
        run_git_ok(&repo, &["commit", "-qm", "base"]);

        run_git_ok(&repo, &["checkout", "-qb", "incoming"]);
        std::fs::write(repo.join("guide.md"), "# Guide\nincoming line\n").unwrap();
        run_git_ok(&repo, &["commit", "-am", "incoming change"]);

        run_git_ok(&repo, &["checkout", "-q", "main"]);
        std::fs::write(repo.join("guide.md"), "# Guide\ncurrent line\n").unwrap();
        run_git_ok(&repo, &["commit", "-am", "current change"]);

        let config = RuntimeConfig {
            treer_enabled: false,
            host_mode: Default::default(),
            mode: Mode::Local,
            host: "127.0.0.1".into(),
            port: 0,
            workspace_root: dir.path().into(),
            database_url: dir.path().join("state.sqlite"),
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
        let ws = state
            .create_workspace(CreateWorkspaceInput {
                abs_path: Some(repo.to_string_lossy().into_owned()),
                git_url: None,
                label: Some("Conflict Repo".into()),
            })
            .unwrap();
        let thread = state
            .create_thread(CreateThreadInput {
                workspace_id: ws.id,
                provider: Some(Provider::Codex),
                agent_id: None,
                model: "ios-e2e-stream".into(),
                reasoning_effort: None,
                approval_mode: "yolo".into(),
                title: Some("Conflict Test".into()),
                parent_thread_id: None,
            })
            .await
            .unwrap();
        (dir, repo, state, thread.id)
    }

    #[tokio::test]
    async fn abort_action_cancels_merge_rebase_and_cherry_pick_conflicts() {
        let (_dir, repo, state, thread) = setup_conflict_repo().await;

        // 1. No operation in progress -> returns an error.
        let none_err = state
            .worktree_git_write(&thread, "abort", &json!({}))
            .unwrap_err();
        assert!(
            none_err.to_string().contains("no merge"),
            "unexpected error: {none_err}"
        );

        // 2. Merge conflict -> abort restores clean tree and clears operation + conflicted list.
        let merge = run_git_cmd(&repo, &["merge", "--no-ff", "incoming"]);
        assert!(
            !merge.status.success(),
            "expected merge conflict, stdout={} stderr={}",
            String::from_utf8_lossy(&merge.stdout),
            String::from_utf8_lossy(&merge.stderr)
        );
        let conflicted = state.worktree_git_status(&thread, None).unwrap();
        assert_eq!(
            conflicted["operation"],
            "merge",
            "merge stdout={} stderr={} status={conflicted}",
            String::from_utf8_lossy(&merge.stdout),
            String::from_utf8_lossy(&merge.stderr)
        );
        assert_eq!(conflicted["conflicted"], json!(["guide.md"]));

        let aborted = state
            .worktree_git_write(&thread, "abort", &json!({}))
            .unwrap();
        assert!(aborted["status"]["operation"].is_null());
        assert_eq!(aborted["status"]["conflicted"], json!([]));
        assert_eq!(
            std::fs::read_to_string(repo.join("guide.md")).unwrap(),
            "# Guide\ncurrent line\n"
        );

        // 3. Rebase conflict -> abort restores clean tree.
        let rebase = run_git_cmd(&repo, &["rebase", "incoming"]);
        assert!(
            !rebase.status.success(),
            "expected rebase conflict, stdout={} stderr={}",
            String::from_utf8_lossy(&rebase.stdout),
            String::from_utf8_lossy(&rebase.stderr)
        );
        let rebase_status = state.worktree_git_status(&thread, None).unwrap();
        assert_eq!(
            rebase_status["operation"],
            "rebase",
            "rebase stdout={} stderr={} status={rebase_status}",
            String::from_utf8_lossy(&rebase.stdout),
            String::from_utf8_lossy(&rebase.stderr)
        );
        let aborted_rebase = state
            .worktree_git_write(&thread, "abort", &json!({}))
            .unwrap();
        assert!(aborted_rebase["status"]["operation"].is_null());
        assert_eq!(aborted_rebase["status"]["conflicted"], json!([]));

        // 4. Cherry-pick conflict -> abort restores clean tree.
        let incoming_sha = run_git_ok(&repo, &["rev-parse", "incoming"]);
        let pick = run_git_cmd(&repo, &["cherry-pick", &incoming_sha]);
        assert!(
            !pick.status.success(),
            "expected cherry-pick conflict, stdout={} stderr={}",
            String::from_utf8_lossy(&pick.stdout),
            String::from_utf8_lossy(&pick.stderr)
        );
        let pick_status = state.worktree_git_status(&thread, None).unwrap();
        assert_eq!(
            pick_status["operation"],
            "cherryPick",
            "pick stdout={} stderr={} status={pick_status}",
            String::from_utf8_lossy(&pick.stdout),
            String::from_utf8_lossy(&pick.stderr)
        );
        let aborted_pick = state
            .worktree_git_write(&thread, "abort", &json!({}))
            .unwrap();
        assert!(aborted_pick["status"]["operation"].is_null());
        assert_eq!(aborted_pick["status"]["conflicted"], json!([]));
    }
}

/// The patch `commit --all` would record: every change added to a throwaway
/// copy of the index and diffed against HEAD. The real index, the branch and
/// the refs are never written.
fn all_changes_patch(root: &Path) -> Result<GitOutput> {
    let timeout = Duration::from_secs(5);
    let temp = tempfile::tempdir()?;
    let index = temp.path().join("index");
    let original = root.join(git_text(root, &["rev-parse", "--git-path", "index"])?);
    let env = [(
        "GIT_INDEX_FILE",
        index.to_str().context("non UTF-8 index path")?,
    )];
    if original.exists() {
        // Keep Git's stat cache valid so `add` does not rehash every file.
        let modified = original.metadata()?.modified()?;
        std::fs::copy(&original, &index)?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&index)?
            .set_times(std::fs::FileTimes::new().set_modified(modified))?;
    } else {
        git_options(root, &["read-tree", "--empty"], timeout, &env)?;
    }
    git_options(
        root,
        &["-c", "core.splitIndex=false", "add", "-A", "--", "."],
        timeout,
        &env,
    )?;
    git_options(
        root,
        &[
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
        ],
        timeout,
        &env,
    )
}
