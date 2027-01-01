//! Which processes accept TCP connections on which ports. Used to tell a
//! caller that ending a thread's process tree would stop a web service a
//! preview address points at, and to detect replacement listeners.
#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::collections::HashSet;

/// The listening sockets of one port. `ids` are socket inodes on Linux and
/// process IDs elsewhere. Both are reused, so `epoch` binds them to what makes
/// them unique: this boot of the kernel, or each process's start time. `None`
/// when the system does not tell: such an identity proves nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListenerIdentity {
    pub ids: Vec<u64>,
    pub epoch: Option<String>,
}

pub fn listener_identity(port: u16) -> ListenerIdentity {
    let wanted = HashSet::from([port]);
    let (mut ids, epoch) = platform::identity(&wanted);
    ids.retain(|id| *id != 0);
    ids.sort_unstable();
    ids.dedup();
    ListenerIdentity { ids, epoch }
}

/// Who listens on a port, for a person deciding whether to trust it.
#[derive(Clone, Debug)]
pub struct ListenerProcess {
    pub pid: u32,
    pub name: String,
}

/// The processes holding the port's listening sockets. Those of other users may
/// be unreadable and are then missing.
pub fn listener_processes(port: u16) -> Vec<ListenerProcess> {
    let wanted = HashSet::from([port]);
    let mut pids: Vec<u32> = platform::owners(&wanted)
        .into_iter()
        .map(|(_, pid)| pid)
        .collect();
    pids.sort_unstable();
    pids.dedup();
    pids.into_iter()
        .map(|pid| ListenerProcess {
            pid,
            name: crate::harness_processes::name_of_pid(pid).unwrap_or_default(),
        })
        .collect()
}

/// For each listening socket of `port`, the processes holding it. `None` when
/// a socket's owner cannot be read.
#[cfg(target_os = "linux")]
pub(crate) fn socket_owners(port: u16) -> Option<Vec<HashSet<u32>>> {
    let ids = listener_identity(port).ids;
    let holders = platform::holders(&ids.iter().copied().collect());
    let owners: Vec<HashSet<u32>> = ids
        .iter()
        .map(|id| {
            holders
                .iter()
                .filter(|(inode, _)| inode == id)
                .map(|(_, pid)| *pid)
                .collect()
        })
        .collect();
    (!owners.is_empty() && owners.iter().all(|pids| !pids.is_empty())).then_some(owners)
}

/// `(port, pid)` for each of `ports` that one of `pids` listens on. A port that
/// several of them hold (forked workers inherit the socket) is reported once,
/// for the first of `pids` holding it. Empty when the platform's source is
/// unreadable: the callers only warn, so not knowing must not block them.
pub(crate) fn among(pids: &[u32], ports: &[u16]) -> Vec<(u16, u32)> {
    if pids.is_empty() || ports.is_empty() {
        return Vec::new();
    }
    let wanted: HashSet<u16> = ports.iter().copied().collect();
    let found = platform::listeners(pids, &wanted);
    let mut seen = HashSet::new();
    let mut out: Vec<(u16, u32)> = pids
        .iter()
        .flat_map(|pid| found.iter().filter(move |(_, owner)| owner == pid).copied())
        .filter(|(port, _)| seen.insert(*port))
        .collect();
    out.sort_unstable();
    out
}

/// Listening sockets from `/proc/net/tcp{,6}` lines: `(port, inode)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn proc_net_listeners(table: &str, wanted: &HashSet<u16>) -> Vec<(u16, u64)> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // sl local remote st tx:rx tr:when retrnsmt uid timeout inode ...
            if fields.len() < 10 || fields[3] != "0A" {
                return None;
            }
            let port = u16::from_str_radix(fields[1].rsplit_once(':')?.1, 16).ok()?;
            let inode = fields[9].parse().ok()?;
            wanted.contains(&port).then_some((port, inode))
        })
        .collect()
}

/// `lsof -nP -iTCP -sTCP:LISTEN -Fpn`: a `p<pid>` line, then one `n<addr>:<port>`
/// line per listening socket of that process.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn lsof_listeners(output: &str, wanted: &HashSet<u16>) -> Vec<(u16, u32)> {
    let mut pid = None;
    let mut out = Vec::new();
    for line in output.lines() {
        if let Some(value) = line.strip_prefix('p') {
            pid = value.parse::<u32>().ok();
        } else if let (Some(name), Some(pid)) = (line.strip_prefix('n'), pid) {
            let port = name
                .rsplit_once(':')
                .and_then(|(_, port)| port.parse().ok());
            if let Some(port) = port.filter(|port| wanted.contains(port)) {
                out.push((port, pid));
            }
        }
    }
    out
}

/// `netstat -ano -p TCP`: `TCP  <local>:<port>  <remote>  LISTENING  <pid>`.
#[cfg_attr(not(windows), allow(dead_code))]
fn netstat_listeners(output: &str, wanted: &HashSet<u16>) -> Vec<(u16, u32)> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 5 || fields[0] != "TCP" || fields[3] != "LISTENING" {
                return None;
            }
            let port = fields[1].rsplit_once(':')?.1.parse().ok()?;
            let pid = fields[4].parse().ok()?;
            wanted.contains(&port).then_some((port, pid))
        })
        .collect()
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    const TABLES: [&str; 2] = ["/proc/net/tcp", "/proc/net/tcp6"];

    /// Socket inodes are not reused within a boot in practice, but start over
    /// with the next one.
    pub(super) fn identity(wanted: &HashSet<u16>) -> (Vec<u64>, Option<String>) {
        let tables: Vec<String> = TABLES
            .into_iter()
            .filter_map(|table| std::fs::read_to_string(table).ok())
            .collect();
        let epoch = (!tables.is_empty())
            .then(|| std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok())
            .flatten()
            .map(|boot| boot.trim().to_owned())
            .filter(|boot| !boot.is_empty());
        let ids = tables
            .iter()
            .flat_map(|table| proc_net_listeners(table, wanted))
            .map(|(_, inode)| inode)
            .collect();
        (ids, epoch)
    }

    fn all_pids() -> Vec<u32> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect()
    }

    pub(super) fn owners(wanted: &HashSet<u16>) -> Vec<(u16, u32)> {
        listeners(&all_pids(), wanted)
    }

    /// `(inode, pid)` for every process that holds one of these sockets.
    pub(super) fn holders(inodes: &HashSet<u64>) -> Vec<(u64, u32)> {
        sockets(&all_pids(), |inode| inodes.contains(&inode))
    }

    fn sockets(pids: &[u32], wanted: impl Fn(u64) -> bool) -> Vec<(u64, u32)> {
        let mut out = Vec::new();
        for pid in pids {
            let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(target) = std::fs::read_link(entry.path()) else {
                    continue;
                };
                let inode = target
                    .to_str()
                    .and_then(|name| name.strip_prefix("socket:["))
                    .and_then(|name| name.strip_suffix(']'))
                    .and_then(|inode| inode.parse::<u64>().ok());
                if let Some(inode) = inode.filter(|inode| wanted(*inode)) {
                    out.push((inode, *pid));
                }
            }
        }
        out
    }

    pub(super) fn listeners(pids: &[u32], wanted: &HashSet<u16>) -> Vec<(u16, u32)> {
        let mut inodes: HashMap<u64, u16> = HashMap::new();
        for table in TABLES {
            if let Ok(text) = std::fs::read_to_string(table) {
                for (port, inode) in proc_net_listeners(&text, wanted) {
                    inodes.insert(inode, port);
                }
            }
        }
        if inodes.is_empty() {
            return Vec::new();
        }
        sockets(pids, |inode| inodes.contains_key(&inode))
            .into_iter()
            .map(|(inode, pid)| (inodes[&inode], pid))
            .collect()
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;

    fn run(program: &str, args: &[&str]) -> Option<String> {
        let mut command = std::process::Command::new(program);
        command.args(args);
        crate::child_process::hide_std(&mut command);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let (_, bytes, _) =
            crate::child_process::run_bounded(&mut command, 4 << 20, deadline).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `None` when the system's tool could not be run.
    fn all(wanted: &HashSet<u16>) -> Option<Vec<(u16, u32)>> {
        if cfg!(windows) {
            run("netstat", &["-ano"]).map(|text| netstat_listeners(&text, wanted))
        } else {
            run("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"])
                .map(|text| lsof_listeners(&text, wanted))
        }
    }

    /// A process ID is reused; with its start time it names one process.
    pub(super) fn identity(wanted: &HashSet<u16>) -> (Vec<u64>, Option<String>) {
        let Some(found) = all(wanted) else {
            return (Vec::new(), None);
        };
        let mut pids: Vec<u32> = found.into_iter().map(|(_, pid)| pid).collect();
        pids.sort_unstable();
        pids.dedup();
        let epoch = pids
            .iter()
            .map(|pid| {
                crate::harness_processes::started_at(*pid).map(|start| format!("{pid}:{start}"))
            })
            .collect::<Option<Vec<_>>>()
            .map(|starts| starts.join(","));
        (pids.into_iter().map(u64::from).collect(), epoch)
    }

    pub(super) fn owners(wanted: &HashSet<u16>) -> Vec<(u16, u32)> {
        all(wanted).unwrap_or_default()
    }

    pub(super) fn listeners(pids: &[u32], wanted: &HashSet<u16>) -> Vec<(u16, u32)> {
        let pids: HashSet<u32> = pids.iter().copied().collect();
        owners(wanted)
            .into_iter()
            .filter(|(_, pid)| pids.contains(pid))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted(ports: &[u16]) -> HashSet<u16> {
        ports.iter().copied().collect()
    }

    #[test]
    fn proc_net_keeps_only_listening_sockets_on_wanted_ports() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:10D6 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4711 1 0000000000000000 100 0 0 10 0\n\
   1: 0100007F:10D6 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 4712 1 0000000000000000 20 4 30 10 -1\n\
   2: 00000000:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 99 1 0000000000000000 100 0 0 10 0\n";
        assert_eq!(
            proc_net_listeners(table, &wanted(&[4310])),
            vec![(4310, 4711)]
        );
        assert!(proc_net_listeners(table, &wanted(&[5000])).is_empty());
        // The IPv6 table has the same columns with a longer address.
        let v6 = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 00000000000000000000000001000000:10D6 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4800 1 0000000000000000 100 0 0 10 0\n";
        assert_eq!(proc_net_listeners(v6, &wanted(&[4310])), vec![(4310, 4800)]);
    }

    #[test]
    fn lsof_and_netstat_output_name_the_listening_process() {
        let lsof = "p812\nn127.0.0.1:4310\nn[::1]:4310\np900\nn*:8080\n";
        assert_eq!(
            lsof_listeners(lsof, &wanted(&[4310, 8080])),
            vec![(4310, 812), (4310, 812), (8080, 900)]
        );
        let netstat = "\r\nActive Connections\r\n\r\n  Proto  Local Address          Foreign Address        State           PID\r\n  TCP    127.0.0.1:4310         0.0.0.0:0              LISTENING       5120\r\n  TCP    127.0.0.1:4310         127.0.0.1:51000        ESTABLISHED     5120\r\n  TCP    [::]:8080              [::]:0                 LISTENING       640\r\n";
        assert_eq!(
            netstat_listeners(netstat, &wanted(&[4310, 8080])),
            vec![(4310, 5120), (8080, 640)]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_listener_of_this_process_is_found_by_its_port_and_no_other() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let me = std::process::id();
        assert_eq!(among(&[me], &[port]), vec![(port, me)]);
        let identity = listener_identity(port);
        assert_eq!(identity.ids.len(), 1);
        assert!(identity.epoch.is_some());
        assert_eq!(identity, listener_identity(port), "stable while it runs");
        assert!(listener_processes(port)
            .iter()
            .any(|process| process.pid == me));
        // Reported once even when the same process is listed twice.
        assert_eq!(among(&[me, me], &[port]), vec![(port, me)]);
        assert!(
            among(&[1], &[port]).is_empty(),
            "another process does not hold it"
        );
        drop(listener);
        assert!(
            among(&[me], &[port]).is_empty(),
            "a closed listener is gone"
        );
        let gone = listener_identity(port);
        assert!(
            gone.ids.is_empty() && gone.epoch.is_some(),
            "gone, not unknown"
        );
        let _next = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
        assert_ne!(
            identity,
            listener_identity(port),
            "another socket on the port"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_outside_the_supervisors_tree_has_a_name() {
        let parent = std::os::unix::process::parent_id();
        let name = crate::harness_processes::name_of_pid(parent);
        assert!(name.is_some_and(|name| !name.is_empty() && name != "?"));
    }
}
