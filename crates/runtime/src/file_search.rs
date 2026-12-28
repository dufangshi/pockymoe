//! File names for the composer's `@` list: a fuzzy search over one working
//! directory. The walk follows the directory's own ignore rules, never leaves
//! it through a symbolic link, and is bounded in entries and time, so a large
//! tree gives a partial answer instead of a slow one. The names are kept for a
//! few seconds, because a reader types several letters in a row.
use anyhow::Result;
use ignore::{WalkBuilder, WalkState};
use serde::Serialize;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

/// Files read from one directory at most; a tree with more is `truncated`.
const MAX_FILES: usize = 100_000;
/// Directory entries visited at most, so a tree of empty directories ends too.
const MAX_ENTRIES: usize = 300_000;
const MAX_WALK: Duration = Duration::from_millis(1_500);
const MAX_PATH_BYTES: usize = 1_024;
const MAX_QUERY_CHARS: usize = 200;
pub const DEFAULT_RESULTS: usize = 20;
pub const MAX_RESULTS: usize = 50;
/// How long a listing is reused: longer when it was expensive to make.
const MIN_FRESH: Duration = Duration::from_secs(3);
const MAX_FRESH: Duration = Duration::from_secs(30);
/// Directories whose listing is kept at the same time.
const MAX_ROOTS: usize = 4;
/// Never useful to mention, also where no ignore file names them.
const SKIPPED: &[&str] = &[".git", ".hg", ".svn", ".jj", "node_modules"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FoundFile {
    /// Relative to the searched directory, with `/` on every platform.
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileSearch {
    pub files: Vec<FoundFile>,
    /// The directory holds more than the search looked at.
    pub truncated: bool,
}

struct Entry {
    path: String,
    /// Lower case, for matching; empty when it equals `path`.
    folded: String,
    /// Byte offset of the file name in the folded path.
    name: usize,
}

impl Entry {
    fn new(path: String) -> Self {
        let lower = path.to_lowercase();
        let name = lower.rfind('/').map_or(0, |slash| slash + 1);
        let folded = if lower == path { String::new() } else { lower };
        Self { path, folded, name }
    }
    fn folded(&self) -> &str {
        if self.folded.is_empty() {
            &self.path
        } else {
            &self.folded
        }
    }
}

struct Listing {
    entries: Vec<Entry>,
    truncated: bool,
    made: Instant,
    fresh: Duration,
}

type Slot = Arc<Mutex<Option<Arc<Listing>>>>;

/// One slot for each directory. Its lock is held while the directory is read,
/// so requests that arrive together share one walk.
fn slot(root: &Path) -> Slot {
    static SLOTS: OnceLock<Mutex<HashMap<PathBuf, (Instant, Slot)>>> = OnceLock::new();
    let mut slots = SLOTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !slots.contains_key(root) && slots.len() >= MAX_ROOTS {
        let oldest = slots
            .iter()
            .min_by_key(|(_, (used, _))| *used)
            .map(|(path, _)| path.clone());
        if let Some(path) = oldest {
            slots.remove(&path);
        }
    }
    let kept = slots
        .entry(root.to_path_buf())
        .or_insert_with(|| (Instant::now(), Slot::default()));
    kept.0 = Instant::now();
    kept.1.clone()
}

fn listing(root: &Path) -> Arc<Listing> {
    let slot = slot(root);
    let mut kept = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(listing) = kept.as_ref().filter(|l| l.made.elapsed() < l.fresh) {
        return listing.clone();
    }
    let started = Instant::now();
    let (entries, truncated) = walk(root, MAX_FILES, MAX_ENTRIES, MAX_WALK);
    let listing = Arc::new(Listing {
        entries,
        truncated,
        made: Instant::now(),
        fresh: (started.elapsed() * 10).clamp(MIN_FRESH, MAX_FRESH),
    });
    *kept = Some(listing.clone());
    listing
}

fn walk(
    root: &Path,
    max_files: usize,
    max_entries: usize,
    max_time: Duration,
) -> (Vec<Entry>, bool) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));
    let deadline = Instant::now() + max_time;
    let visited = AtomicUsize::new(0);
    let truncated = AtomicBool::new(false);
    let found = Mutex::new(Vec::new());
    WalkBuilder::new(root)
        // Dot files such as `.github/workflows` are part of a project; the
        // ignore rules and `SKIPPED` leave out the rest.
        .hidden(false)
        .ignore(false)
        // Also outside a repository, and in a linked worktree.
        .require_git(false)
        .follow_links(false)
        .threads(threads)
        .filter_entry(|entry| {
            !entry
                .file_name()
                .to_str()
                .is_some_and(|name| SKIPPED.contains(&name))
        })
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                if visited.fetch_add(1, Ordering::Relaxed) >= max_entries
                    || Instant::now() >= deadline
                {
                    truncated.store(true, Ordering::Relaxed);
                    return WalkState::Quit;
                }
                // An unreadable directory is left out; the others still answer.
                let Ok(entry) = entry else {
                    return WalkState::Continue;
                };
                if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                    return WalkState::Continue;
                }
                let Some(path) = relative(root, entry.path()) else {
                    return WalkState::Continue;
                };
                let mut found = found
                    .lock()
                    .unwrap_or_else(|poisoned: std::sync::PoisonError<_>| poisoned.into_inner());
                if found.len() >= max_files {
                    truncated.store(true, Ordering::Relaxed);
                    return WalkState::Quit;
                }
                found.push(Entry::new(path));
                WalkState::Continue
            })
        });
    let entries = found
        .into_inner()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (entries, truncated.into_inner())
}

/// A name the prompt can carry: valid text without control characters.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let text = path.strip_prefix(root).ok()?.to_str()?;
    if text.is_empty() || text.len() > MAX_PATH_BYTES || text.chars().any(char::is_control) {
        return None;
    }
    Some(if std::path::MAIN_SEPARATOR == '/' {
        text.to_owned()
    } else {
        text.replace(std::path::MAIN_SEPARATOR, "/")
    })
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut rest = haystack.chars();
    needle.chars().all(|wanted| rest.any(|c| c == wanted))
}

/// How well a path answers the query, best first; `None` when it does not.
fn rank(entry: &Entry, query: &str) -> Option<u8> {
    let path = entry.folded();
    let name = &path[entry.name..];
    // A query with a directory in it is about the path.
    if query.contains('/') {
        return if path == query || path.starts_with(query) {
            Some(0)
        } else if path.contains(&format!("/{query}")) {
            Some(1)
        } else if path.contains(query) {
            Some(3)
        } else {
            is_subsequence(query, path).then_some(6)
        };
    }
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if let Some(at) = name.find(query) {
        let after_break = name[..at]
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_alphanumeric());
        return Some(if after_break { 2 } else { 3 });
    }
    if path.contains(query) {
        return Some(4);
    }
    if is_subsequence(query, name) {
        return Some(5);
    }
    is_subsequence(query, path).then_some(6)
}

fn search_entries(entries: &[Entry], query: &str, limit: usize) -> Vec<FoundFile> {
    let query = query.trim().trim_start_matches("./").replace('\\', "/");
    let query = query.to_lowercase();
    let mut matches: Vec<(u8, usize, usize, &str)> = entries
        .iter()
        .filter_map(|entry| {
            let depth = entry.path.matches('/').count();
            if query.is_empty() {
                // Nothing typed yet: the files at the top, visible ones first.
                let hidden = entry.path.split('/').any(|part| part.starts_with('.'));
                return Some((u8::from(hidden), depth, 0, entry.path.as_str()));
            }
            rank(entry, &query).map(|rank| (rank, entry.path.len(), depth, entry.path.as_str()))
        })
        .collect();
    let limit = limit.clamp(1, MAX_RESULTS);
    if matches.len() > limit {
        matches.select_nth_unstable(limit - 1);
        matches.truncate(limit);
    }
    matches.sort_unstable();
    matches
        .into_iter()
        .map(|(_, _, _, path)| FoundFile {
            path: path.to_owned(),
        })
        .collect()
}

/// Search the files below `root`. Blocking: call it from a blocking task.
pub fn search(root: &Path, query: &str, limit: usize) -> Result<FileSearch> {
    let root = root.canonicalize()?;
    anyhow::ensure!(root.is_dir(), "thread has no working directory");
    anyhow::ensure!(
        query.chars().count() <= MAX_QUERY_CHARS && !query.chars().any(char::is_control),
        "invalid search text"
    );
    let listing = listing(&root);
    Ok(FileSearch {
        files: search_entries(&listing.entries, query, limit),
        truncated: listing.truncated,
    })
}

impl crate::service::Supervisor {
    /// The directory a thread's harness works in, for a file search. With
    /// `within_workspace` it must lie inside the thread's workspace: a caller
    /// who was given that workspace may not learn names from a worktree that
    /// is somewhere else.
    pub fn thread_file_search(
        &self,
        thread: &str,
        query: &str,
        limit: usize,
        within_workspace: bool,
    ) -> Result<Option<FileSearch>> {
        let thread = self.get_thread(thread)?;
        let Some(cwd) = self.session_cwd(&thread) else {
            return Ok(None);
        };
        let cwd = Path::new(&cwd).canonicalize()?;
        if within_workspace {
            let workspace = self.get_workspace(&thread.workspace_id)?;
            if !cwd.starts_with(Path::new(&workspace.abs_path).canonicalize()?) {
                return Ok(None);
            }
        }
        search(&cwd, query, limit).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        dir
    }
    fn paths(found: &FileSearch) -> Vec<&str> {
        found.files.iter().map(|f| f.path.as_str()).collect()
    }
    fn entries(files: &[&str]) -> Vec<Entry> {
        files.iter().map(|f| Entry::new((*f).to_owned())).collect()
    }
    fn ranked(files: &[&str], query: &str) -> Vec<String> {
        search_entries(&entries(files), query, 50)
            .into_iter()
            .map(|f| f.path)
            .collect()
    }

    #[test]
    fn follows_ignore_rules_and_never_lists_repository_or_dependency_folders() {
        let dir = tree(&[
            "src/cart.js",
            "src/cart.log",
            "dist/cart.js",
            "keep/dist/cart.js",
            "node_modules/cart/cart.js",
            "sub/node_modules/cart.js",
            ".git/cart.js",
            ".github/cart.yml",
        ]);
        std::fs::write(dir.path().join(".gitignore"), "/dist\n*.log\n").unwrap();
        let found = search(dir.path(), "cart", 50).unwrap();
        assert_eq!(
            paths(&found),
            ["src/cart.js", ".github/cart.yml", "keep/dist/cart.js"]
        );
        assert!(!found.truncated);
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_give_no_names_from_outside() {
        let outside = tree(&["secret-plan.txt"]);
        let dir = tree(&["notes.txt"]);
        std::os::unix::fs::symlink(outside.path(), dir.path().join("linked")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("secret-plan.txt"),
            dir.path().join("secret-link.txt"),
        )
        .unwrap();
        assert!(paths(&search(dir.path(), "secret", 50).unwrap()).is_empty());
    }

    #[test]
    fn the_name_counts_more_than_the_directory_and_shorter_paths_come_first() {
        assert_eq!(
            ranked(
                &[
                    "cart/readme.md",
                    "src/shopping-cart.js",
                    "src/oldcart.js",
                    "test/cart.test.js",
                    "src/cart.js",
                    "src/cat/art.js",
                ],
                "cart"
            ),
            [
                "src/cart.js",
                "test/cart.test.js",
                "src/shopping-cart.js",
                "src/oldcart.js",
                "cart/readme.md",
                "src/cat/art.js",
            ]
        );
        assert_eq!(ranked(&["src/Cart.JS"], "cart.js"), ["src/Cart.JS"]);
        assert!(ranked(&["src/cart.js"], "zebra").is_empty());
    }

    #[test]
    fn letters_in_order_and_directories_match() {
        assert_eq!(
            ranked(&["src/ThreadComposer.tsx", "src/tree.ts"], "tcomp"),
            ["src/ThreadComposer.tsx"]
        );
        assert_eq!(
            ranked(&["lib/src/a.js", "src/a.js", "docs/a.js"], "src/a"),
            ["src/a.js", "lib/src/a.js"]
        );
        assert_eq!(
            ranked(&["文档/说明.md", "README.md"], "说明"),
            ["文档/说明.md"]
        );
    }

    #[test]
    fn an_empty_query_lists_the_top_of_the_directory() {
        assert_eq!(
            ranked(
                &["src/deep/b.js", ".env.example", "src/a.js", "README.md"],
                ""
            ),
            ["README.md", "src/a.js", "src/deep/b.js", ".env.example"]
        );
    }

    #[test]
    fn a_large_tree_is_cut_off_and_says_so() {
        let dir = tree(&["a.txt", "b.txt", "c.txt", "d.txt", "e.txt"]);
        let (files, truncated) = walk(dir.path(), 3, 1_000, Duration::from_secs(5));
        assert_eq!((files.len(), truncated), (3, true));
        let (_, truncated) = walk(dir.path(), 100, 2, Duration::from_secs(5));
        assert!(truncated);
        let (_, truncated) = walk(dir.path(), 100, 1_000, Duration::ZERO);
        assert!(truncated);
        let (files, truncated) = walk(dir.path(), 5, 1_000, Duration::from_secs(5));
        assert_eq!((files.len(), truncated), (5, false));
    }

    #[test]
    fn results_and_search_text_are_bounded() {
        let names: Vec<String> = (0..200).map(|n| format!("file-{n}.txt")).collect();
        let dir = tree(&names.iter().map(String::as_str).collect::<Vec<_>>());
        assert_eq!(search(dir.path(), "file", 7).unwrap().files.len(), 7);
        assert_eq!(
            search(dir.path(), "file", 10_000).unwrap().files.len(),
            MAX_RESULTS
        );
        assert!(search(dir.path(), &"x".repeat(201), 7).is_err());
        assert!(search(dir.path(), "a\nb", 7).is_err());
        assert!(search(&dir.path().join("missing"), "", 7).is_err());
    }
}
