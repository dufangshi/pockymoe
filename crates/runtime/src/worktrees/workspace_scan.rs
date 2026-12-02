//! Bounded, cached discovery of Git repositories directly inside a workspace folder.
//!
//! Used by `worktree_context` and `worktree_copy` so threads opened in a plain
//! folder containing several repositories (or a repo with nested sub-repos) can
//! inspect any repository inside the workspace without polluting
//! `thread_working_copies` or turn checkpoints.

use super::{detect_repo_default_branch, probe, WorkingCopy};
use anyhow::{bail, ensure, Result};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_SCAN_DEPTH: usize = 2;
pub(crate) const MAX_WORKSPACE_REPOS: usize = 32;
pub(crate) const MAX_VISITED_DIRS: usize = 2000;
const WORKSPACE_SCAN_TTL: Duration = Duration::from_secs(15);
const MAX_CACHE_ENTRIES: usize = 64;

struct CachedWorkspaceScan {
    scanned_at: Instant,
    repos: Vec<WorkingCopy>,
}

static SCAN_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedWorkspaceScan>>> = OnceLock::new();

fn cache() -> &'static Mutex<HashMap<PathBuf, CachedWorkspaceScan>> {
    SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn should_skip_dir(name: &OsStr) -> bool {
    let text = name.to_string_lossy();
    text.starts_with('.') || text == "node_modules"
}

fn has_safe_dot_git(dir: &Path, canonical_workspace: &Path) -> bool {
    let dot_git = dir.join(".git");
    let Ok(meta) = std::fs::symlink_metadata(&dot_git) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return std::fs::canonicalize(&dot_git)
            .is_ok_and(|target| target.starts_with(canonical_workspace));
    }
    meta.is_dir() || meta.is_file()
}

pub(crate) fn scan_workspace_repos_uncached(
    canonical_workspace: &Path,
    max_repos: usize,
    max_dirs: usize,
) -> Vec<WorkingCopy> {
    if !canonical_workspace.is_dir() || max_repos == 0 || max_dirs == 0 {
        return Vec::new();
    }

    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((canonical_workspace.to_path_buf(), 0));

    let mut visited_dirs = 0usize;
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut repos: Vec<WorkingCopy> = Vec::new();

    while let Some((dir, depth)) = queue.pop_front() {
        if depth >= MAX_SCAN_DEPTH || repos.len() >= max_repos || visited_dirs >= max_dirs {
            break;
        }
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<std::fs::DirEntry> = read_dir.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            if repos.len() >= max_repos || visited_dirs >= max_dirs {
                break;
            }
            if should_skip_dir(&entry.file_name()) {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            // Never traverse symlinked directories: prevents escaping the
            // workspace and eliminates directory cycles.
            if ft.is_symlink() || !ft.is_dir() {
                continue;
            }
            visited_dirs += 1;
            let path = entry.path();

            if has_safe_dot_git(&path, canonical_workspace) {
                if let Ok(mut copy) = probe(&path) {
                    let copy_root = Path::new(&copy.path);
                    if copy_root.starts_with(canonical_workspace)
                        && copy_root != canonical_workspace
                        && seen_ids.insert(copy.id.clone())
                    {
                        copy.source = "workspace".into();
                        copy.managed = false;
                        copy.last_observed_at = None;
                        copy.exists = true;
                        copy.default_branch = detect_repo_default_branch(copy_root);
                        repos.push(copy);
                    }
                }
                // Stop descending at repository boundaries.
                continue;
            }

            if depth + 1 < MAX_SCAN_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }

    repos
}

pub(crate) fn scan_workspace_repos_with_limits(
    workspace_root: &Path,
    ttl: Duration,
    max_repos: usize,
    max_dirs: usize,
) -> Vec<WorkingCopy> {
    let Ok(canonical) = std::fs::canonicalize(workspace_root) else {
        return Vec::new();
    };
    if !canonical.is_dir() {
        return Vec::new();
    }

    if !ttl.is_zero() {
        let guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get(&canonical) {
            if entry.scanned_at.elapsed() < ttl {
                let repos = entry.repos.clone();
                drop(guard);
                return repos
                    .into_iter()
                    .filter(|repo| Path::new(&repo.path).exists())
                    .collect();
            }
        }
    }

    let repos = scan_workspace_repos_uncached(&canonical, max_repos, max_dirs);

    if !ttl.is_zero() {
        let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, entry| entry.scanned_at.elapsed() < WORKSPACE_SCAN_TTL);
        if guard.len() >= MAX_CACHE_ENTRIES && !guard.contains_key(&canonical) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, entry)| entry.scanned_at)
                .map(|(key, _)| key.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(
            canonical,
            CachedWorkspaceScan {
                scanned_at: Instant::now(),
                repos: repos.clone(),
            },
        );
    }

    repos
}

pub(crate) fn scan_workspace_repos(workspace_root: &Path) -> Vec<WorkingCopy> {
    scan_workspace_repos_with_limits(
        workspace_root,
        WORKSPACE_SCAN_TTL,
        MAX_WORKSPACE_REPOS,
        MAX_VISITED_DIRS,
    )
}

pub(crate) fn invalidate_workspace_scan_cache(workspace_root: &Path) {
    let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.remove(workspace_root);
    if let Ok(canonical) = std::fs::canonicalize(workspace_root) {
        guard.remove(&canonical);
    }
}

/// Resolves a repository discovered inside `workspace_root` by its working-copy ID,
/// re-probing it live and enforcing canonical containment inside the workspace.
pub(crate) fn find_workspace_repo(workspace_root: &Path, id: &str) -> Result<Option<WorkingCopy>> {
    let Ok(canonical) = std::fs::canonicalize(workspace_root) else {
        return Ok(None);
    };
    let Some(found) = scan_workspace_repos(&canonical)
        .into_iter()
        .find(|repo| repo.id == id)
    else {
        return Ok(None);
    };
    let repo_path = Path::new(&found.path);
    if !repo_path.exists() {
        invalidate_workspace_scan_cache(&canonical);
        bail!(
            "working_copy_missing: directory no longer exists: {}",
            found.path
        );
    }
    let mut live = probe(repo_path)?;
    ensure!(
        live.id == id,
        "conflict: working copy was replaced; register it again"
    );
    ensure!(
        Path::new(&live.path).starts_with(&canonical),
        "working copy resolves outside the workspace"
    );
    live.source = "workspace".into();
    live.managed = false;
    live.last_observed_at = None;
    live.exists = true;
    live.default_branch = detect_repo_default_branch(Path::new(&live.path));
    Ok(Some(live))
}
