use crate::harness_processes::ProcessSample;
use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) fn reset_threshold(total: u64) -> u64 {
    total * 45 / 100
}

pub(crate) fn sample(directory: &Path) -> Option<(u64, HashMap<String, u64>)> {
    let info = fs::read_to_string("/proc/meminfo").ok()?;
    let bytes = |name: &str| {
        info.lines()
            .find_map(|line| line.strip_prefix(name))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    };
    let total = bytes("MemTotal:").filter(|size| *size > 0)?;
    let lower = reset_threshold(total);
    if bytes("AnonPages:")? + bytes("Mapped:")? + bytes("Shmem:")? <= lower {
        return Some((total, HashMap::new()));
    }
    Some((total, thread_usage(directory, lower)))
}

fn thread_usage(directory: &Path, lower: u64) -> HashMap<String, u64> {
    ProcessSample::thread_memory(lower, |id, pid, start| {
        let path = super::receipt_file(directory, id).ok()?;
        let receipt = super::read_receipt(&path).ok()??;
        (!receipt.stopped
            && receipt.id == id
            && receipt.pid == Some(pid)
            && receipt.start?.parse::<u64>().ok()? == start)
            .then_some(receipt.thread_id)
    })
}

fn current_group() -> Option<PathBuf> {
    let membership = fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = membership
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))?;
    if path.split('/').any(|part| part == "..") {
        return None;
    }
    Some(Path::new("/sys/fs/cgroup").join(path))
}

fn managed(group: &Path) -> bool {
    matches!(
        group.file_name().and_then(|name| name.to_str()),
        Some("remote-codex-supervisor.service" | "pockymoe-local.service")
    )
}

pub fn separate_supervisor() {
    let Some(unit) = current_group().filter(|path| managed(path)) else {
        return;
    };
    if let Err(error) = prepare_groups(&unit) {
        tracing::warn!(%error, "systemd memory delegation unavailable; continuing with thread monitoring");
    }
}

fn prepare_groups(unit: &Path) -> io::Result<()> {
    let supervisor = unit.join("supervisor");
    fs::create_dir_all(&supervisor)?;
    fs::create_dir_all(unit.join("workloads"))?;
    fs::write(supervisor.join("cgroup.procs"), "0")?;
    fs::write(unit.join("cgroup.subtree_control"), "+memory")
}

pub(crate) fn enter_workloads() {
    let Some(group) = current_group() else { return };
    if group.ends_with("supervisor") {
        if let Some(unit) = group.parent().filter(|unit| managed(unit)) {
            if let Err(error) = fs::write(unit.join("workloads/cgroup.procs"), "0") {
                tracing::warn!(%error, "could not move guardian to workloads");
            }
        }
    }
}

pub(crate) fn prefer_workload_for_oom(pid: u32) {
    let adjustment = format!("/proc/{pid}/oom_score_adj");
    if let Some(score) = fs::read_to_string(&adjustment)
        .ok()
        .and_then(|raw| raw.trim().parse::<i32>().ok())
    {
        let _ = fs::write(adjustment, (score + 100).min(1000).to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution::host_process::{persist, process_start, Receipt};
    use std::{
        io::Read,
        process::{Command, Stdio},
    };

    #[test]
    fn thread_usage_groups_guardians_and_rejects_stale_receipts() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("host-guardian"), "printf x; read line\n").unwrap();
        let mut children = Vec::new();
        for (id, thread) in [
            ("first", "owner"),
            ("second", "owner"),
            ("stale", "other"),
            ("done", "other"),
        ] {
            let mut child = Command::new("/bin/sh")
                .args(["host-guardian", "run", id])
                .current_dir(root.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdout.take().unwrap().read_exact(&mut [0]).unwrap();
            let pid = child.id();
            let receipt = Receipt {
                id: id.into(),
                thread_id: thread.into(),
                pid: Some(pid),
                start: Some(if id == "stale" {
                    "0".into()
                } else {
                    process_start(pid).unwrap()
                }),
                stopped: id == "done",
            };
            persist(&root.path().join(format!("{id}.json")), &receipt).unwrap();
            children.push(child);
        }
        let usage = thread_usage(root.path(), u64::MAX);
        let expected: u64 = children[..2]
            .iter()
            .map(|child| {
                let statm = fs::read_to_string(format!("/proc/{}/statm", child.id())).unwrap();
                statm
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64
            })
            .sum();
        let proportional = thread_usage(root.path(), 0);
        for mut child in children {
            child.wait().unwrap();
        }
        assert_eq!(usage, HashMap::from([("owner".into(), expected)]));
        assert!(proportional["owner"] > 0);
        assert!(!proportional.contains_key("other"));
    }
}
