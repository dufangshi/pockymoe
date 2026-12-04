//! Which Codex trace roots a reader in this Supervisor reads, and removal of
//! trace folders whose process is gone (docs/context-inspection.md).
//!
//! A trace folder is `<database>.context-inspection/traces/<uuid>`, passed to
//! one Codex process as `CODEX_ROLLOUT_TRACE_ROOT` and removed when that
//! process ends. The sweep only catches a folder whose removal was missed
//! while the Supervisor runs.
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime},
};

/// Idle time after which a folder no process names is removed, where every
/// process's environment can be read (Linux). It covers the moment between
/// creating a folder and starting its process.
const OWNERLESS_IDLE: Duration = Duration::from_secs(10 * 60);
/// Idle time after which a folder no reader of this Supervisor reads is
/// removed where process environments cannot all be read.
const UNTRACKED_IDLE: Duration = Duration::from_secs(24 * 60 * 60);
const ROOT_VARIABLE: &str = "CODEX_ROLLOUT_TRACE_ROOT=";

fn readers_map() -> &'static Mutex<HashMap<PathBuf, usize>> {
    static READERS: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    READERS.get_or_init(Default::default)
}

pub(super) fn register(root: &Path) {
    *readers_map()
        .lock()
        .unwrap()
        .entry(root.to_path_buf())
        .or_default() += 1;
}

pub(super) fn unregister(root: &Path) {
    let mut readers = readers_map().lock().unwrap();
    if let Some(count) = readers.get_mut(root) {
        *count -= 1;
        if *count == 0 {
            readers.remove(root);
        }
    }
}

/// Readers of this trace root alive in this Supervisor.
pub(super) fn readers(root: &Path) -> usize {
    readers_map()
        .lock()
        .unwrap()
        .get(root)
        .copied()
        .unwrap_or(0)
}

/// The trace folders running processes were started with, by folder name.
struct Owners {
    names: HashSet<OsString>,
    /// Every process's environment was readable, so a folder missing here
    /// has no process.
    complete: bool,
}

fn owners() -> Owners {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_environ(UpdateKind::Always),
    );
    let mut names = HashSet::new();
    for process in system.processes().values() {
        for variable in process.environ() {
            let variable = variable.to_string_lossy();
            if let Some(name) = variable
                .strip_prefix(ROOT_VARIABLE)
                .and_then(|root| Path::new(root).file_name())
            {
                names.insert(name.to_owned());
            }
        }
    }
    // Linux shows every own process's environment; elsewhere a process can
    // hide it, so a folder is only removed after a long idle time.
    let own = sysinfo::get_current_pid()
        .ok()
        .and_then(|pid| system.process(pid))
        .is_some_and(|process| !process.environ().is_empty());
    Owners {
        names,
        complete: cfg!(target_os = "linux") && own,
    }
}

/// How long nothing in a trace folder changed. Unknown counts as now.
fn idle(dir: &Path, now: SystemTime) -> Duration {
    let newest = walkdir::WalkDir::new(dir)
        .max_depth(3)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max();
    newest
        .and_then(|newest| now.duration_since(newest).ok())
        .unwrap_or_default()
}

/// Removes trace folders no running process was started with and no reader
/// of this Supervisor reads, once they have been idle long enough. Blocking.
pub fn sweep_traces(inspection_root: &Path) -> usize {
    sweep_at(inspection_root, SystemTime::now(), owners)
}

fn sweep_at(inspection_root: &Path, now: SystemTime, owners: impl FnOnce() -> Owners) -> usize {
    let traces = inspection_root.join("traces");
    if !traces.is_dir() {
        return 0;
    }
    crate::disk_cleanup::sweep_trash(&traces);
    let read: HashSet<OsString> = readers_map()
        .lock()
        .unwrap()
        .keys()
        .filter_map(|root| root.file_name().map(ToOwned::to_owned))
        .collect();
    // Only folders this Supervisor names, that no reader reads and that have
    // been idle a while are candidates; usually there are none.
    let candidates: Vec<(PathBuf, Duration)> = crate::disk_cleanup::child_dirs(&traces)
        .into_iter()
        .filter(|dir| {
            dir.file_name().is_some_and(|name| {
                name.to_str()
                    .is_some_and(|name| uuid::Uuid::parse_str(name).is_ok())
                    && !read.contains(name)
            })
        })
        .map(|dir| {
            let idle = idle(&dir, now);
            (dir, idle)
        })
        .filter(|(_, idle)| *idle >= OWNERLESS_IDLE)
        .collect();
    if candidates.is_empty() {
        return 0;
    }
    let owners = owners();
    let limit = if owners.complete {
        OWNERLESS_IDLE
    } else {
        UNTRACKED_IDLE
    };
    let remove: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|(dir, idle)| {
            *idle >= limit
                && dir
                    .file_name()
                    .is_some_and(|name| !owners.names.contains(name))
        })
        .map(|(dir, _)| dir)
        .collect();
    crate::disk_cleanup::remove_all(&traces, &remove, "Codex context trace")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sweep_keeps_read_and_owned_trace_folders() {
        let dir = tempfile::tempdir().unwrap();
        let traces = dir.path().join("traces");
        let folder = |name: &str| {
            let path = traces.join(name);
            std::fs::create_dir_all(path.join("trace-x/payloads")).unwrap();
            std::fs::write(path.join("trace-x/trace.jsonl"), "{}\n").unwrap();
            path
        };
        let read = folder(&uuid::Uuid::new_v4().to_string());
        let owned = folder(&uuid::Uuid::new_v4().to_string());
        let dead = folder(&uuid::Uuid::new_v4().to_string());
        let empty = traces.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&empty).unwrap();
        let foreign = folder("keep");
        register(&read);
        let later = SystemTime::now() + Duration::from_secs(48 * 3600);
        let with = |complete: bool| {
            let owned = owned.file_name().unwrap().to_owned();
            move || Owners {
                names: HashSet::from([owned]),
                complete,
            }
        };
        // Nothing has been idle long enough: no process is even looked at.
        assert_eq!(
            sweep_at(dir.path(), SystemTime::now(), || panic!("not needed")),
            0
        );
        // Where environments cannot all be read, only a day of idleness counts.
        let soon = SystemTime::now() + Duration::from_secs(3600);
        assert_eq!(sweep_at(dir.path(), soon, with(false)), 0);
        assert_eq!(sweep_at(dir.path(), later, with(true)), 2);
        assert!(read.exists() && owned.exists() && foreign.exists());
        assert!(!dead.exists() && !empty.exists());
        unregister(&read);
        assert_eq!(readers(&read), 0);
    }

    /// A real process started with a folder keeps it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_running_process_owns_its_trace_folder() {
        let dir = tempfile::tempdir().unwrap();
        let traces = dir.path().join("traces");
        let owned = traces.join(uuid::Uuid::new_v4().to_string());
        let dead = traces.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&owned).unwrap();
        std::fs::create_dir_all(&dead).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .env("CODEX_ROLLOUT_TRACE_ROOT", &owned)
            .spawn()
            .unwrap();
        let later = SystemTime::now() + Duration::from_secs(3600);
        let removed = sweep_at(dir.path(), later, owners);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(removed, 1);
        assert!(owned.exists() && !dead.exists());
    }
}
