//! Whether the service manager vouches for the process listening on a port.
//!
//! A port preview must not follow a port to another application. After a
//! restart or a reboot the listening socket is new, so the socket alone cannot
//! tell a restarted service from a stranger. systemd can: it says which unit
//! the listener is the main process of, and how that unit is defined.
//! Only Linux with systemd is read; elsewhere nothing vouches and a person
//! confirms the service.

/// A systemd unit whose main process holds every listening socket of a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedService {
    /// For people, for example `dashboard.service`.
    pub unit: String,
    /// Changes when the unit's definition does: its files, command, user or
    /// directory. Equal means the same service, possibly restarted.
    pub fingerprint: String,
}

/// Blocking: reads the process table and asks systemd. `None` when the listener
/// is not the main process of a service unit, or anything about it is unclear.
pub fn managed_service(port: u16) -> Option<ManagedService> {
    #[cfg(target_os = "linux")]
    return linux::managed(port);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = port;
        None
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::ManagedService;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;

    /// Where a process runs: the system manager's or this user's, and the unit.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(super) struct Unit {
        pub(super) user: bool,
        pub(super) name: String,
    }

    /// The innermost service of a `/proc/PID/cgroup` listing. A scope (a login
    /// session, a container, a tmux server) has no definition to compare.
    pub(super) fn unit_of(cgroup: &str, uid: u32) -> Option<Unit> {
        let path = cgroup.lines().find_map(|line| {
            line.strip_prefix("0::")
                .or_else(|| line.split_once(":name=systemd:").map(|(_, path)| path))
        })?;
        let manager = format!("user@{uid}.service");
        let mut user = false;
        let mut unit = None;
        for part in path.split('/') {
            if part == manager {
                user = true;
                unit = None;
            } else if part.starts_with("user@") && part.ends_with(".service") {
                // Another user's manager cannot be asked.
                return None;
            } else if part.ends_with(".service") {
                unit = Some(part);
            } else if part.ends_with(".scope") {
                unit = None;
            }
        }
        unit.map(|name| Unit {
            user,
            name: name.to_owned(),
        })
    }

    /// `ExecStart` without the run's own times, process ID and status.
    pub(super) fn command_only(value: &str) -> String {
        value
            .split(" ; ignore_errors=")
            .next()
            .unwrap_or(value)
            .to_owned()
    }

    const PROPERTIES: &str =
        "Id,MainPID,FragmentPath,DropInPaths,ExecStart,User,Group,WorkingDirectory,RootDirectory,RootImage";

    fn show(unit: &Unit) -> Option<HashMap<String, String>> {
        let mut command = std::process::Command::new("systemctl");
        if unit.user {
            command.arg("--user");
        }
        command.args(["show", "--property", PROPERTIES, "--", &unit.name]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let (status, bytes, truncated) =
            crate::child_process::run_bounded(&mut command, 256 * 1024, deadline).ok()?;
        if !status.success() || truncated {
            return None;
        }
        Some(
            String::from_utf8(bytes)
                .ok()?
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect(),
        )
    }

    /// The definition, or `None` when a file of it cannot be read.
    pub(super) fn fingerprint(
        unit: &Unit,
        properties: &HashMap<String, String>,
        read: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Option<String> {
        let mut hash = Sha256::new();
        let mut part = |bytes: &[u8]| {
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(if unit.user { b"user" } else { b"system" });
        for key in [
            "Id",
            "User",
            "Group",
            "WorkingDirectory",
            "RootDirectory",
            "RootImage",
        ] {
            part(properties.get(key).map_or("", String::as_str).as_bytes());
        }
        part(command_only(properties.get("ExecStart").filter(|v| !v.is_empty())?).as_bytes());
        let fragment = properties.get("FragmentPath").filter(|v| !v.is_empty())?;
        let drop_ins = properties.get("DropInPaths").map_or("", String::as_str);
        for path in std::iter::once(fragment.as_str()).chain(drop_ins.split_whitespace()) {
            part(path.as_bytes());
            part(&read(path)?);
        }
        Some(hex::encode(hash.finalize()))
    }

    pub(super) fn managed(port: u16) -> Option<ManagedService> {
        // SAFETY: getuid has no preconditions and cannot fail.
        let uid = unsafe { libc::getuid() };
        let unit = |pid: &str| {
            let text = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
            unit_of(&text, uid)
        };
        let owners = crate::port_listeners::socket_owners(port)?;
        let first = *owners.first()?.iter().next()?;
        let service = unit(&first.to_string())?;
        // Programs an agent starts run inside the Supervisor's own service:
        // that it is the same unit says nothing about which program it is.
        if unit("self").as_ref() == Some(&service) {
            return None;
        }
        let properties = show(&service)?;
        // Aliases and templates: the name asked for must be the unit itself.
        if properties.get("Id") != Some(&service.name) {
            return None;
        }
        let main: u32 = properties.get("MainPID")?.parse().ok()?;
        // A service can run many programs (containers behind docker.service).
        // Only its main process, holding every socket of the port, is "it".
        if main == 0 || !owners.iter().all(|pids| pids.contains(&main)) {
            return None;
        }
        let fingerprint = fingerprint(&service, &properties, |path| std::fs::read(path).ok())?;
        Some(ManagedService {
            unit: service.name,
            fingerprint,
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux::*;
    use std::collections::HashMap;

    #[test]
    fn only_a_service_unit_is_a_manageable_identity() {
        let unit = |path: &str| unit_of(&format!("0::{path}\n"), 1000);
        assert_eq!(
            unit("/system.slice/web.service"),
            Some(Unit {
                user: false,
                name: "web.service".into()
            })
        );
        assert_eq!(
            unit("/user.slice/user-1000.slice/user@1000.service/app.slice/web.service"),
            Some(Unit {
                user: true,
                name: "web.service".into()
            })
        );
        for path in [
            "/user.slice/user-1000.slice/session-4.scope",
            "/user.slice/user-1000.slice/user@1000.service/tmux-spawn-1.scope",
            "/user.slice/user-1000.slice/user@1000.service/init.scope",
            "/user.slice/user-1001.slice/user@1001.service/app.slice/web.service",
            "/system.slice/docker-0123.scope",
            "/",
        ] {
            assert_eq!(unit(path), None, "{path}");
        }
    }

    #[test]
    fn a_restart_keeps_the_fingerprint_and_a_new_definition_changes_it() {
        let unit = Unit {
            user: true,
            name: "web.service".into(),
        };
        let properties = |exec: &str| {
            HashMap::from([
                ("Id".to_owned(), "web.service".to_owned()),
                ("FragmentPath".to_owned(), "/etc/web.service".to_owned()),
                ("ExecStart".to_owned(), exec.to_owned()),
            ])
        };
        let first =
            "{ path=/bin/web ; argv[]=/bin/web --a ; ignore_errors=no ; start_time=[Mon] ; pid=7 }";
        let again =
            "{ path=/bin/web ; argv[]=/bin/web --a ; ignore_errors=no ; start_time=[Tue] ; pid=9 }";
        let other =
            "{ path=/bin/web ; argv[]=/bin/web --b ; ignore_errors=no ; start_time=[Tue] ; pid=9 }";
        let of = |exec: &str, file: &'static [u8]| {
            fingerprint(&unit, &properties(exec), |_| Some(file.to_vec()))
        };
        assert!(of(first, b"unit").is_some());
        assert_eq!(of(first, b"unit"), of(again, b"unit"));
        assert_ne!(of(first, b"unit"), of(other, b"unit"));
        assert_ne!(of(first, b"unit"), of(first, b"edited"));
        assert_eq!(
            fingerprint(&unit, &properties(first), |_| None),
            None,
            "an unreadable definition proves nothing"
        );
    }
}
