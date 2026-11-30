use super::*;
use base64::Engine;
use std::collections::{HashMap, HashSet};

const DEFAULT_LIMIT: usize = 200;
const MAX_LIMIT: usize = 500;
const MAX_SKIP: usize = 100_000;
const MAX_DEFAULT_DISTANCE_BRANCHES: usize = 40;
const MAX_DIRTY_WORKTREES: usize = 32;
const MAX_OBSERVATIONS_PER_THREAD: usize = 64;
const MAX_UNTRACKED_COUNT_FILES: usize = 100;
const MAX_UNTRACKED_FILE_BYTES: u64 = 256 * 1024;
const MAX_REMOTE_REFS: usize = 500;
const MAX_TAG_REFS: usize = 100;

#[derive(Clone, Debug, Default)]
pub struct GitGraphQuery {
    pub working_copy_id: Option<String>,
    pub refs: Option<String>,
    pub remotes: bool,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct GraphCursor {
    v: u8,
    skip: usize,
    refs: String,
    remotes: bool,
}

fn encode_cursor(skip: usize, refs: &str, remotes: bool) -> String {
    let payload = serde_json::to_vec(&GraphCursor {
        v: 1,
        skip,
        refs: refs.to_owned(),
        remotes,
    })
    .unwrap_or_default();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload)
}

fn decode_cursor(raw: &str, expected_refs: &str, expected_remotes: bool) -> Result<usize> {
    ensure!(!raw.is_empty() && raw.len() <= 512, "invalid graph cursor");
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw)
        .context("invalid graph cursor")?;
    let cursor: GraphCursor = serde_json::from_slice(&bytes).context("invalid graph cursor")?;
    ensure!(
        cursor.v == 1
            && cursor.skip <= MAX_SKIP
            && cursor.refs == expected_refs
            && cursor.remotes == expected_remotes,
        "invalid graph cursor"
    );
    Ok(cursor.skip)
}

pub(crate) fn parse_upstream_track(track: &str) -> (u64, u64) {
    let inner = track
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or("");
    let mut ahead = 0;
    let mut behind = 0;
    for part in inner.split(',') {
        let part = part.trim();
        if let Some(n) = part.strip_prefix("ahead ") {
            if let Ok(v) = n.trim().parse::<u64>() {
                ahead = v;
            }
        } else if let Some(n) = part.strip_prefix("behind ") {
            if let Ok(v) = n.trim().parse::<u64>() {
                behind = v;
            }
        }
    }
    (ahead, behind)
}

#[derive(Clone, Debug)]
struct RawRef {
    full_name: String,
    name: String,
    kind: &'static str,
    oid: String,
    current: bool,
    upstream: Option<String>,
    ahead: u64,
    behind: u64,
    ahead_of_default: Option<u64>,
    behind_default: Option<u64>,
    is_default: bool,
    committer_date: Option<String>,
}

#[derive(Clone, Debug)]
struct PorcelainWorktree {
    path: String,
    head: Option<String>,
    branch: Option<String>,
}

fn parse_worktree_porcelain(raw: &str) -> Vec<PorcelainWorktree> {
    let mut result = Vec::new();
    let mut path: Option<String> = None;
    let mut head: Option<String> = None;
    let mut branch: Option<String> = None;
    let mut bare = false;
    let mut prunable = false;

    let flush = |result: &mut Vec<PorcelainWorktree>,
                 path: &mut Option<String>,
                 head: &mut Option<String>,
                 branch: &mut Option<String>,
                 bare: &mut bool,
                 prunable: &mut bool| {
        if let Some(p) = path.take() {
            if !*bare && !*prunable {
                result.push(PorcelainWorktree {
                    path: p,
                    head: head.take(),
                    branch: branch.take(),
                });
            }
        }
        *head = None;
        *branch = None;
        *bare = false;
        *prunable = false;
    };

    for line in raw.lines() {
        if line.is_empty() {
            flush(
                &mut result,
                &mut path,
                &mut head,
                &mut branch,
                &mut bare,
                &mut prunable,
            );
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            path = Some(p.to_owned());
        } else if let Some(h) = line.strip_prefix("HEAD ") {
            if h.chars().any(|c| c != '0') {
                head = Some(h.to_owned());
            }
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
        &mut result,
        &mut path,
        &mut head,
        &mut branch,
        &mut bare,
        &mut prunable,
    );
    result
}

fn parse_numstat_totals(raw: &str) -> (u64, u64) {
    let mut additions = 0u64;
    let mut deletions = 0u64;
    for line in raw.lines() {
        let mut parts = line.splitn(3, '\t');
        let Some(add) = parts.next() else { continue };
        let Some(del) = parts.next() else { continue };
        if let Ok(v) = add.parse::<u64>() {
            additions = additions.saturating_add(v);
        }
        if let Ok(v) = del.parse::<u64>() {
            deletions = deletions.saturating_add(v);
        }
    }
    (additions, deletions)
}

fn count_untracked_lines(root: &Path, paths: &[String]) -> u64 {
    // Avoid direct host filesystem reads inside sandboxed execution workers.
    if crate::execution::current().is_some() {
        return 0;
    }
    let mut lines = 0u64;
    for rel in paths.iter().take(MAX_UNTRACKED_COUNT_FILES) {
        let target = root.join(rel);
        let Ok(meta) = target.symlink_metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_UNTRACKED_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&target) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let count = bytes.iter().filter(|&&b| b == b'\n').count() as u64
            + u64::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
        lines = lines.saturating_add(count);
    }
    lines
}

fn dirty_summary(root: &Path, has_head: bool) -> Option<Value> {
    let out = git(
        root,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .ok()?;
    let mut records = out.bytes.split(|b| *b == 0);
    let mut files = 0usize;
    let mut untracked = Vec::new();
    while let Some(record) = records.next() {
        if record.len() < 4 {
            continue;
        }
        let x = record[0] as char;
        let y = record[1] as char;
        let path = String::from_utf8_lossy(&record[3..]).into_owned();
        if x == 'R' || x == 'C' || y == 'R' || y == 'C' {
            let _ = records.next();
        }
        files += 1;
        if x == '?' && y == '?' {
            untracked.push(path);
        }
    }
    if files == 0 {
        return None;
    }
    let numstat = if has_head {
        git(
            root,
            &[
                "diff",
                "--numstat",
                "--no-ext-diff",
                "--no-textconv",
                "HEAD",
            ],
        )
        .ok()
    } else {
        git(
            root,
            &[
                "diff",
                "--cached",
                "--numstat",
                "--no-ext-diff",
                "--no-textconv",
            ],
        )
        .ok()
    };
    let (mut additions, deletions) = numstat
        .map(|o| parse_numstat_totals(&String::from_utf8_lossy(&o.bytes)))
        .unwrap_or((0, 0));
    if !untracked.is_empty() {
        additions = additions.saturating_add(count_untracked_lines(root, &untracked));
    }
    Some(json!({
        "files": files,
        "additions": additions,
        "deletions": deletions,
    }))
}

/// True when `dir` is `wc_root` or inside it with no nested `.git` repository boundary in between.
fn within_same_checkout(dir: &Path, wc_root: &Path) -> bool {
    if dir == wc_root {
        return true;
    }
    if !dir.starts_with(wc_root) {
        return false;
    }
    let mut cursor = Some(dir);
    while let Some(current) = cursor {
        if current == wc_root {
            return true;
        }
        if current.join(".git").exists() {
            return false;
        }
        cursor = current.parent();
    }
    false
}

fn detect_default_branch(root: &Path, local_names: &HashSet<String>) -> Option<String> {
    if let Ok(sym) = git_text(
        root,
        &["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"],
    ) {
        if let Some(name) = sym.strip_prefix("refs/remotes/origin/") {
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        }
    }
    if local_names.contains("main") {
        return Some("main".to_owned());
    }
    if local_names.contains("master") {
        return Some("master".to_owned());
    }
    None
}

impl Supervisor {
    fn select_graph_copy(&self, thread: &str, id: Option<&str>) -> Result<WorkingCopy> {
        if let Some(id) = id {
            return self.worktree_copy(thread, id);
        }
        let target = self.get_thread(thread)?;
        let cwd = self
            .session_cwd(&target)
            .context("thread has no working directory")?;
        let probed =
            probe(Path::new(&cwd)).context("thread directory is not a Git working copy")?;
        self.remember_copy(thread, probed, "configured", false)
    }

    pub fn worktree_git_graph(
        &self,
        thread: &str,
        query: &GitGraphQuery,
        may_view_thread: Option<&(dyn Fn(&str) -> bool + Send + Sync)>,
        restrict_to_visible_worktrees: bool,
    ) -> Result<Value> {
        let copy = self.select_graph_copy(thread, query.working_copy_id.as_deref())?;
        let refs_mode = match query.refs.as_deref().unwrap_or("all") {
            "all" => "all",
            "current" => "current",
            _ => bail!("invalid refs filter: expected all or current"),
        };
        let include_remotes = query.remotes;
        let limit = query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
        let skip = match query.cursor.as_deref() {
            Some(raw) if !raw.is_empty() => decode_cursor(raw, refs_mode, include_remotes)?,
            _ => 0,
        };
        let is_first_page = skip == 0;
        let root = Path::new(&copy.path);

        // Cursor pages only need the next slice of commits; avoid re-scanning
        // refs, worktrees, and dirty trees on every scroll page.
        if !is_first_page {
            let max_count_arg = format!("--max-count={}", limit + 1);
            let skip_arg = format!("--skip={skip}");
            let mut log_args: Vec<&str> = vec![
                "log",
                "-z",
                "--date-order",
                "--format=%H%x00%P%x00%s%x00%an%x00%aI",
                &max_count_arg,
                &skip_arg,
            ];
            let has_head = copy.head.is_some();
            match refs_mode {
                "current" => {
                    if !has_head {
                        return Ok(json!({
                            "workingCopyId": copy.id,
                            "repositoryId": copy.repository_id,
                            "repositoryRoot": Value::Null,
                            "defaultBranch": Value::Null,
                            "refsFilter": refs_mode,
                            "includeRemotes": include_remotes,
                            "commits": [],
                            "refs": [],
                            "workingCopies": [],
                            "nextCursor": Value::Null,
                            "hasMore": false,
                            "truncated": false,
                        }));
                    }
                    log_args.push("HEAD");
                }
                "all" => {
                    log_args.push("--branches");
                    if include_remotes {
                        log_args.push("--remotes");
                    }
                    if has_head {
                        log_args.push("HEAD");
                    }
                }
                _ => {}
            }
            let out = git(root, &log_args)?;
            let log_truncated = out.truncated;
            let mut commits = parse_log_commits(&out.bytes, log_truncated);
            let has_more = commits.len() > limit || log_truncated;
            commits.truncate(limit);
            let next_cursor = if has_more && !commits.is_empty() {
                Some(encode_cursor(
                    skip + commits.len(),
                    refs_mode,
                    include_remotes,
                ))
            } else {
                None
            };
            return Ok(json!({
                "workingCopyId": copy.id,
                "repositoryId": copy.repository_id,
                "repositoryRoot": Value::Null,
                "defaultBranch": Value::Null,
                "refsFilter": refs_mode,
                "includeRemotes": include_remotes,
                "commits": commits,
                "refs": [],
                "workingCopies": [],
                "nextCursor": next_cursor,
                "hasMore": has_more,
                "truncated": log_truncated,
            }));
        }

        // 1. Enumerate refs in one bounded git call. Never include hidden Pockymoe refs.
        let refs_out = git(
            root,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--format=%(refname)%09%(refname:short)%09%(objectname)%09%(*objectname)%09%(HEAD)%09%(upstream:short)%09%(upstream:track)%09%(committerdate:iso-strict)",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ],
        )?;
        let refs_raw = String::from_utf8_lossy(&refs_out.bytes);
        let mut local_refs = Vec::new();
        let mut remote_refs = Vec::new();
        let mut tag_refs = Vec::new();
        let mut local_names = HashSet::new();
        let mut upstreams = HashSet::new();

        for line in refs_raw.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            if fields.len() != 8 {
                continue;
            }
            let full_name = fields[0];
            let short_name = fields[1];
            let object_oid = fields[2];
            let peeled_oid = fields[3];
            let head_mark = fields[4];
            let upstream = (!fields[5].is_empty()).then(|| fields[5].to_owned());
            let (ahead, behind) = parse_upstream_track(fields[6]);
            let committer_date = (!fields[7].is_empty()).then(|| fields[7].to_owned());
            let oid = if !peeled_oid.is_empty() {
                peeled_oid
            } else {
                object_oid
            };
            if oid.is_empty() {
                continue;
            }

            if full_name.starts_with("refs/heads/") {
                local_names.insert(short_name.to_owned());
                if let Some(up) = &upstream {
                    upstreams.insert(up.clone());
                }
                let is_current = copy.branch.as_deref() == Some(short_name) || head_mark == "*";
                local_refs.push(RawRef {
                    full_name: full_name.to_owned(),
                    name: short_name.to_owned(),
                    kind: "local",
                    oid: oid.to_owned(),
                    current: is_current,
                    upstream,
                    ahead,
                    behind,
                    ahead_of_default: None,
                    behind_default: None,
                    is_default: false,
                    committer_date,
                });
            } else if full_name.starts_with("refs/remotes/") {
                // Skip symbolic remote HEAD pointers (e.g. refs/remotes/origin/HEAD).
                if full_name.ends_with("/HEAD") {
                    continue;
                }
                remote_refs.push(RawRef {
                    full_name: full_name.to_owned(),
                    name: short_name.to_owned(),
                    kind: "remote",
                    oid: oid.to_owned(),
                    current: false,
                    upstream: None,
                    ahead: 0,
                    behind: 0,
                    ahead_of_default: None,
                    behind_default: None,
                    is_default: false,
                    committer_date,
                });
            } else if full_name.starts_with("refs/tags/") {
                tag_refs.push(RawRef {
                    full_name: full_name.to_owned(),
                    name: short_name.to_owned(),
                    kind: "tag",
                    oid: oid.to_owned(),
                    current: false,
                    upstream: None,
                    ahead: 0,
                    behind: 0,
                    ahead_of_default: None,
                    behind_default: None,
                    is_default: false,
                    committer_date,
                });
            }
        }

        let default_branch = detect_default_branch(root, &local_names);
        let default_remote_name = default_branch
            .as_deref()
            .map(|name| format!("origin/{name}"));
        for r in &mut local_refs {
            if default_branch.as_deref() == Some(r.name.as_str()) {
                r.is_default = true;
            }
        }
        for r in &mut remote_refs {
            if default_remote_name.as_deref() == Some(r.name.as_str()) {
                r.is_default = true;
            }
        }

        // 2. Read commits in --date-order (guarantees parents after children, newest first).
        let has_local_branches = !local_refs.is_empty();
        let has_remote_branches = !remote_refs.is_empty();
        let has_head = copy.head.is_some();

        let mut commits = Vec::new();
        let mut commit_oids = HashSet::new();
        let mut log_truncated = false;
        let mut has_more = false;

        let should_log = match refs_mode {
            "current" => has_head,
            "all" => has_head || has_local_branches || (include_remotes && has_remote_branches),
            _ => false,
        };

        if should_log {
            let max_count_arg = format!("--max-count={}", limit + 1);
            let skip_arg = format!("--skip={skip}");
            let mut log_args: Vec<&str> = vec![
                "log",
                "-z",
                "--date-order",
                "--format=%H%x00%P%x00%s%x00%an%x00%aI",
                &max_count_arg,
                &skip_arg,
            ];
            match refs_mode {
                "current" => {
                    log_args.push("HEAD");
                }
                "all" => {
                    if has_local_branches {
                        log_args.push("--branches");
                    }
                    if include_remotes && has_remote_branches {
                        log_args.push("--remotes");
                    }
                    if has_head {
                        log_args.push("HEAD");
                    }
                }
                _ => {}
            }
            let out = git(root, &log_args)?;
            log_truncated = out.truncated;
            commits = parse_log_commits(&out.bytes, log_truncated);
            has_more = commits.len() > limit || log_truncated;
            commits.truncate(limit);
            for item in &commits {
                if let Some(oid) = item["oid"].as_str() {
                    commit_oids.insert(oid.to_owned());
                }
            }
        }

        let next_cursor = if has_more && !commits.is_empty() {
            Some(encode_cursor(
                skip + commits.len(),
                refs_mode,
                include_remotes,
            ))
        } else {
            None
        };

        // 3. Enumerate working copies for this repository on this device + visible threads.
        let (working_copies, repository_root) = self.graph_working_copies(
            thread,
            &copy,
            may_view_thread,
            restrict_to_visible_worktrees,
            is_first_page,
        )?;

        // 4. Compute ahead/behind default branch in parallel for active local branches on page 1.
        if is_first_page {
            if let Some(def_branch) = default_branch.as_deref() {
                let def_ref = if local_names.contains(def_branch) {
                    Some(format!("refs/heads/{def_branch}"))
                } else {
                    let remote_candidate = format!("origin/{def_branch}");
                    remote_refs
                        .iter()
                        .find(|r| r.name == remote_candidate)
                        .map(|r| r.full_name.clone())
                };
                if let Some(def_ref) = def_ref {
                    let wc_branches: HashSet<&str> = working_copies
                        .iter()
                        .filter_map(|wc| wc["branch"].as_str())
                        .collect();
                    let mut priority_indices: Vec<usize> = Vec::new();
                    let mut rest_indices: Vec<usize> = Vec::new();
                    for (idx, r) in local_refs.iter().enumerate() {
                        if r.name == def_branch {
                            continue;
                        }
                        if r.current || wc_branches.contains(r.name.as_str()) {
                            priority_indices.push(idx);
                        } else {
                            rest_indices.push(idx);
                        }
                    }
                    let targets: Vec<(usize, String)> = priority_indices
                        .into_iter()
                        .chain(rest_indices)
                        .take(MAX_DEFAULT_DISTANCE_BRANCHES)
                        .map(|idx| (idx, format!("{}...{def_ref}", local_refs[idx].full_name)))
                        .collect();
                    let results: Vec<(usize, Option<(u64, u64)>)> = std::thread::scope(|s| {
                        let handles: Vec<_> = targets
                            .iter()
                            .map(|(idx, range)| {
                                let idx = *idx;
                                let range = range.as_str();
                                s.spawn(move || {
                                    let counts = git_text(
                                        root,
                                        &[
                                            "rev-list",
                                            "--left-right",
                                            "--count",
                                            "--end-of-options",
                                            range,
                                        ],
                                    )
                                    .ok()
                                    .map(|text| {
                                        let mut parts = text
                                            .split_whitespace()
                                            .filter_map(|v| v.parse::<u64>().ok());
                                        (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
                                    });
                                    (idx, counts)
                                })
                            })
                            .collect();
                        handles.into_iter().filter_map(|h| h.join().ok()).collect()
                    });
                    for (idx, counts) in results {
                        if let Some((ahead, behind)) = counts {
                            local_refs[idx].ahead_of_default = Some(ahead);
                            local_refs[idx].behind_default = Some(behind);
                        }
                    }
                }
            }
        }

        // 5. Assemble refs[] payload (HEAD + local + selected remotes + relevant tags).
        let mut refs_payload = Vec::new();
        if let Some(head_oid) = &copy.head {
            refs_payload.push(json!({
                "name": "HEAD",
                "kind": "head",
                "oid": head_oid,
                "current": true,
                "upstream": Value::Null,
                "ahead": 0,
                "behind": 0,
                "isDefault": false,
            }));
        }
        for r in &local_refs {
            refs_payload.push(ref_to_json(r));
        }
        let mut added_remotes = 0usize;
        for r in &remote_refs {
            let keep = include_remotes
                || r.is_default
                || upstreams.contains(&r.name)
                || commit_oids.contains(&r.oid);
            if keep && added_remotes < MAX_REMOTE_REFS {
                refs_payload.push(ref_to_json(r));
                added_remotes += 1;
            }
        }
        let mut added_tags = 0usize;
        for r in &tag_refs {
            if commit_oids.contains(&r.oid) || added_tags < MAX_TAG_REFS {
                refs_payload.push(ref_to_json(r));
                added_tags += 1;
                if added_tags >= MAX_TAG_REFS && !commit_oids.contains(&r.oid) {
                    break;
                }
            }
        }

        Ok(json!({
            "workingCopyId": copy.id,
            "repositoryId": copy.repository_id,
            "repositoryRoot": repository_root,
            "defaultBranch": default_branch,
            "refsFilter": refs_mode,
            "includeRemotes": include_remotes,
            "commits": commits,
            "refs": refs_payload,
            "workingCopies": working_copies,
            "nextCursor": next_cursor,
            "hasMore": has_more,
            "truncated": log_truncated || refs_out.truncated,
        }))
    }

    fn graph_working_copies(
        &self,
        requested_thread: &str,
        selected: &WorkingCopy,
        may_view_thread: Option<&(dyn Fn(&str) -> bool + Send + Sync)>,
        restrict_to_visible_worktrees: bool,
        compute_dirty: bool,
    ) -> Result<(Vec<Value>, String)> {
        let root = Path::new(&selected.path);
        let listed = git_text(root, &["worktree", "list", "--porcelain"])
            .map(|raw| parse_worktree_porcelain(&raw))
            .unwrap_or_default();

        #[derive(Clone)]
        struct WcEntry {
            id: String,
            path: String,
            branch: Option<String>,
            head: Option<String>,
        }

        let mut primary_repo_root: Option<(String, String)> = None;
        let mut entries_by_id: HashMap<String, WcEntry> = HashMap::new();
        for item in listed {
            let canon = std::fs::canonicalize(&item.path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(item.path);
            let id = hash(&format!("{}\0{canon}", selected.common_dir));
            if primary_repo_root.is_none() {
                primary_repo_root = Some((id.clone(), canon.clone()));
            }
            entries_by_id.insert(
                id.clone(),
                WcEntry {
                    id,
                    path: canon,
                    branch: item.branch,
                    head: item.head,
                },
            );
        }
        entries_by_id
            .entry(selected.id.clone())
            .or_insert_with(|| WcEntry {
                id: selected.id.clone(),
                path: selected.path.clone(),
                branch: selected.branch.clone(),
                head: selected.head.clone(),
            });

        // For non-owner callers, know which working copies the requested thread itself owns/uses.
        let own_copy_ids: HashSet<String> = if restrict_to_visible_worktrees {
            self.db.with(|c| {
                let mut q =
                    c.prepare("SELECT copy_id FROM thread_working_copies WHERE thread_id=?1")?;
                let rows = q
                    .query_map([requested_thread], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<HashSet<_>>>()?;
                Ok(rows)
            })?
        } else {
            HashSet::new()
        };

        // Gather visible threads, workspace roots, managed worktree owners,
        // explicit create/adopt bindings, and recent tool observations.
        let all_threads = self.list_threads(None, true)?;
        let (workspace_paths, managed_owners, explicit_links, recent_observations) =
            self.db.with(|c| {
                let mut wq = c.prepare("SELECT id, abs_path FROM workspaces")?;
                let workspace_paths: HashMap<String, String> = wq
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<HashMap<_, _>>>()?;

                let mut oq = c.prepare(
                    "SELECT id, owner_thread_id FROM working_copies WHERE owner_thread_id IS NOT NULL",
                )?;
                let managed_owners: Vec<(String, String)> = oq
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;

                // Only 'created' and 'adopted' are explicit worktree bindings.
                // Do not trust 'configured' or 'observed' rows from thread_working_copies:
                // older checkpoint runs promoted incidental 'observed' rows to 'configured'.
                let mut lq = c.prepare(
                    "SELECT thread_id, copy_id FROM thread_working_copies WHERE source IN ('created', 'adopted')",
                )?;
                let explicit_links: Vec<(String, String)> = lq
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;

                let mut obs_q = c.prepare(
                    "SELECT thread_id, copy_id, agent_id, source FROM working_copy_observations ORDER BY observed_at DESC, rowid DESC",
                )?;
                let recent_observations: Vec<(String, String, String, String)> = obs_q
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;

                Ok((
                    workspace_paths,
                    managed_owners,
                    explicit_links,
                    recent_observations,
                ))
            })?;

        let mut visible_threads = HashMap::new();
        for t in all_threads {
            if t.closed_at.is_some() && t.id != requested_thread {
                continue;
            }
            if let Some(check) = may_view_thread {
                if !check(&t.id) {
                    continue;
                }
            }
            visible_threads.insert(t.id.clone(), t);
        }

        // Map canonical worktree paths (longest first) for matching configured thread directories.
        let mut path_list: Vec<(String, String)> = entries_by_id
            .values()
            .map(|e| (e.path.clone(), e.id.clone()))
            .collect();
        path_list.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

        let resolve_checkout = |dir: &str| -> Option<String> {
            let canon = std::fs::canonicalize(dir)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| dir.to_owned());
            let canon_path = Path::new(&canon);
            for (wc_path, wc_id) in &path_list {
                if within_same_checkout(canon_path, Path::new(wc_path)) {
                    return Some(wc_id.clone());
                }
            }
            None
        };

        // Group each visible thread's newest observations inside this repository.
        // Prefer main-thread observations (agent_id empty) over subagent observations.
        let mut own_obs_by_thread: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let mut any_obs_by_thread: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (tid, cid, agent_id, source) in recent_observations {
            if !entries_by_id.contains_key(&cid) || !visible_threads.contains_key(&tid) {
                continue;
            }
            let any_list = any_obs_by_thread.entry(tid.clone()).or_default();
            if any_list.len() < MAX_OBSERVATIONS_PER_THREAD {
                any_list.push((cid.clone(), source.clone()));
            }
            if agent_id.is_empty() {
                let own_list = own_obs_by_thread.entry(tid).or_default();
                if own_list.len() < MAX_OBSERVATIONS_PER_THREAD {
                    own_list.push((cid, source));
                }
            }
        }

        let is_work_source = |source: &str| {
            matches!(
                source,
                "terminal"
                    | "command"
                    | "cwdChanged"
                    | "commandCwd"
                    | "controlledCommand"
                    | "write"
                    | "edit"
            )
        };
        let primary_repo_id = primary_repo_root.as_ref().map(|(id, _)| id.as_str());

        // Per-worktree thread attribution with match tier:
        //   0 = the thread's real active checkout:
        //       - explicit worktree_path (e.g. `pockymoe worktree use`)
        //       - dedicated linked-worktree workspace cwd (never hijacked back to main repo by reads)
        //       - for threads inheriting the main checkout: most recent work/delegate worktree
        //   1 = explicit managed owner or adopted worktree when no tier-0 thread is there
        let mut wc_threads: HashMap<String, HashMap<String, u8>> = HashMap::new();
        for (tid, t) in &visible_threads {
            if let Some(wt) = t.worktree_path.as_deref().filter(|s| !s.is_empty()) {
                if let Some(wc_id) = resolve_checkout(wt) {
                    wc_threads.entry(wc_id).or_default().insert(tid.clone(), 0);
                }
                continue;
            }

            let ws_wc = workspace_paths
                .get(&t.workspace_id)
                .and_then(|p| resolve_checkout(p));

            // A thread started with its own cwd in a dedicated linked worktree keeps that
            // worktree even when it reads briefs/docs in the main checkout (G2-02 Beta).
            if let Some(ref dedicated_wc) = ws_wc {
                if primary_repo_id != Some(dedicated_wc.as_str()) {
                    wc_threads
                        .entry(dedicated_wc.clone())
                        .or_default()
                        .insert(tid.clone(), 0);
                    continue;
                }
            }

            let obs = own_obs_by_thread
                .get(tid)
                .filter(|list| !list.is_empty())
                .or_else(|| any_obs_by_thread.get(tid));

            let mut attributed_wc = ws_wc.clone();
            if let Some(obs_list) = obs {
                // 1) Strong execution/write observations (terminal, command, cwdChanged, write/edit):
                // attribute to where the thread most recently ran commands or edited files.
                let newest_work = obs_list
                    .iter()
                    .find(|(_, src)| is_work_source(src.as_str()));
                let newest_linked_work = obs_list.iter().find(|(cid, src)| {
                    ws_wc.as_deref() != Some(cid.as_str()) && is_work_source(src.as_str())
                });

                if let Some((cid, _)) =
                    newest_work.filter(|(cid, _)| ws_wc.as_deref() != Some(cid.as_str()))
                {
                    attributed_wc = Some(cid.clone());
                } else if t.parent_thread_id.is_some() && newest_linked_work.is_some() {
                    attributed_wc = newest_linked_work.map(|(cid, _)| cid.clone());
                } else {
                    let mut linked_counts: HashMap<&str, (usize, usize)> = HashMap::new();
                    let mut ws_count = 0usize;
                    for (recency_idx, (cid, _)) in obs_list.iter().enumerate() {
                        if ws_wc.as_deref() == Some(cid.as_str()) {
                            ws_count += 1;
                        } else {
                            linked_counts
                                .entry(cid.as_str())
                                .and_modify(|(count, _)| *count += 1)
                                .or_insert((1, recency_idx));
                        }
                    }

                    if t.parent_thread_id.is_some() && !linked_counts.is_empty() {
                        // A delegate that inherited the main checkout and works in a linked
                        // worktree (G2-02 Gamma) stays attributed to that worktree instead of
                        // being diluted by reads of briefs/specs in the main repo.
                        if linked_counts.len() == 1 {
                            attributed_wc =
                                linked_counts.keys().next().map(|cid| (*cid).to_owned());
                        } else if let Some((newest_cid, _)) = obs_list
                            .first()
                            .filter(|(cid, _)| ws_wc.as_deref() != Some(cid.as_str()))
                        {
                            attributed_wc = Some(newest_cid.clone());
                        } else if let Some((&best_cid, _)) =
                            linked_counts.iter().max_by(|(_, (ca, ra)), (_, (cb, rb))| {
                                ca.cmp(cb).then_with(|| rb.cmp(ra))
                            })
                        {
                            attributed_wc = Some(best_cid.to_owned());
                        }
                    } else if let Some((&best_cid, &(best_count, _))) = linked_counts
                        .iter()
                        .max_by(|(_, (ca, ra)), (_, (cb, rb))| ca.cmp(cb).then_with(|| rb.cmp(ra)))
                    {
                        let total = obs_list.len();
                        if best_count * 2 > total && best_count > ws_count * 2 && best_count >= 2 {
                            attributed_wc = Some(best_cid.to_owned());
                        }
                    }
                }
            }

            if let Some(wc_id) = attributed_wc {
                wc_threads.entry(wc_id).or_default().insert(tid.clone(), 0);
            }
        }

        for (cid, owner_tid) in managed_owners {
            if !entries_by_id.contains_key(&cid) || !visible_threads.contains_key(&owner_tid) {
                continue;
            }
            wc_threads
                .entry(cid)
                .or_default()
                .entry(owner_tid)
                .or_insert(1);
        }
        for (tid, cid) in explicit_links {
            if !entries_by_id.contains_key(&cid) || !visible_threads.contains_key(&tid) {
                continue;
            }
            wc_threads.entry(cid).or_default().entry(tid).or_insert(1);
        }

        // Assemble ordered working copy items.
        struct OrderedWc {
            entry: WcEntry,
            threads: Vec<pockymoe_protocol::ThreadDto>,
            is_selected: bool,
            has_running: bool,
            latest_updated: String,
        }

        let mut ordered = Vec::new();
        for entry in entries_by_id.into_values() {
            let is_selected = entry.id == selected.id;
            let raw_map = wc_threads.remove(&entry.id).unwrap_or_default();
            let has_primary = raw_map.values().any(|&tier| tier == 0);
            let mut matched: Vec<(u8, pockymoe_protocol::ThreadDto)> = raw_map
                .into_iter()
                .filter(|&(_, tier)| !has_primary || tier == 0)
                .filter_map(|(tid, tier)| visible_threads.get(&tid).cloned().map(|t| (tier, t)))
                .collect();

            if restrict_to_visible_worktrees
                && !is_selected
                && !own_copy_ids.contains(&entry.id)
                && matched.is_empty()
            {
                continue;
            }

            matched.sort_by(|(tier_a, a), (tier_b, b)| {
                tier_a
                    .cmp(tier_b)
                    .then_with(|| {
                        (b.status == "running" || b.status == "recovering")
                            .cmp(&(a.status == "running" || a.status == "recovering"))
                    })
                    .then_with(|| (b.id == requested_thread).cmp(&(a.id == requested_thread)))
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
                    .then_with(|| a.id.cmp(&b.id))
            });

            let threads: Vec<_> = matched.into_iter().map(|(_, t)| t).collect();
            let has_running = threads
                .iter()
                .any(|t| t.status == "running" || t.status == "recovering");
            let latest_updated = threads
                .iter()
                .map(|t| t.updated_at.clone())
                .max()
                .unwrap_or_default();

            ordered.push(OrderedWc {
                entry,
                threads,
                is_selected,
                has_running,
                latest_updated,
            });
        }

        let repository_root = match &primary_repo_root {
            Some((root_id, root_path))
                if !restrict_to_visible_worktrees
                    || ordered.iter().any(|item| &item.entry.id == root_id) =>
            {
                root_path.clone()
            }
            _ => selected.path.clone(),
        };

        ordered.sort_by(|a, b| {
            b.is_selected
                .cmp(&a.is_selected)
                .then_with(|| b.has_running.cmp(&a.has_running))
                .then_with(|| (!b.threads.is_empty()).cmp(&(!a.threads.is_empty())))
                .then_with(|| b.latest_updated.cmp(&a.latest_updated))
                .then_with(|| a.entry.branch.cmp(&b.entry.branch))
                .then_with(|| a.entry.path.cmp(&b.entry.path))
        });

        let dirty_results: Vec<Option<Value>> = if compute_dirty {
            std::thread::scope(|s| {
                let handles: Vec<_> = ordered
                    .iter()
                    .enumerate()
                    .map(|(idx, item)| {
                        let path = item.entry.path.as_str();
                        let has_head = item.entry.head.is_some();
                        s.spawn(move || {
                            if idx < MAX_DIRTY_WORKTREES {
                                dirty_summary(Path::new(path), has_head)
                            } else {
                                None
                            }
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().ok().flatten())
                    .collect()
            })
        } else {
            vec![None; ordered.len()]
        };

        let mut out = Vec::with_capacity(ordered.len());
        for (item, dirty) in ordered.into_iter().zip(dirty_results) {
            let threads_json: Vec<Value> = item
                .threads
                .into_iter()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "title": t.title,
                        "agentId": t.agent_id,
                        "provider": t.provider,
                        "status": t.status,
                    })
                })
                .collect();
            out.push(json!({
                "id": item.entry.id,
                "path": item.entry.path,
                "branch": item.entry.branch,
                "head": item.entry.head,
                "dirty": dirty,
                "threads": threads_json,
            }));
        }
        Ok((out, repository_root))
    }
}

fn parse_log_commits(bytes: &[u8], truncated: bool) -> Vec<Value> {
    let fields: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
    let full_chunks = if truncated {
        // Drop any trailing partial chunk when output hit OUTPUT_LIMIT.
        (fields.len() / 5).saturating_sub(1)
    } else {
        fields.len() / 5
    };
    let mut commits = Vec::with_capacity(full_chunks);
    for idx in 0..full_chunks {
        let row = &fields[idx * 5..idx * 5 + 5];
        if row[0].is_empty() {
            continue;
        }
        let oid = String::from_utf8_lossy(row[0]).into_owned();
        let parents: Vec<String> = String::from_utf8_lossy(row[1])
            .split_ascii_whitespace()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let subject = String::from_utf8_lossy(row[2]).into_owned();
        let author = String::from_utf8_lossy(row[3]).into_owned();
        let authored_at = String::from_utf8_lossy(row[4]).into_owned();
        commits.push(json!({
            "oid": oid,
            "parents": parents,
            "subject": subject,
            "author": author,
            "authoredAt": authored_at,
        }));
    }
    commits
}

fn ref_to_json(r: &RawRef) -> Value {
    let mut obj = json!({
        "name": r.name,
        "kind": r.kind,
        "oid": r.oid,
        "current": r.current,
        "upstream": r.upstream,
        "ahead": r.ahead,
        "behind": r.behind,
        "isDefault": r.is_default,
    });
    if let Some(ahead_default) = r.ahead_of_default {
        obj["aheadOfDefault"] = json!(ahead_default);
    }
    if let Some(behind_default) = r.behind_default {
        obj["behindDefault"] = json!(behind_default);
    }
    if let Some(date) = &r.committer_date {
        obj["committerDate"] = json!(date);
    }
    obj
}
