//! The SSH key sign-in of a persistent sandbox, seen from inside the container.
//!
//! The host mounts one private key read-only at [`KEY_TARGET`] (and its
//! `known_hosts` at [`KNOWN_HOSTS_TARGET`]) and renders `GIT_SSH_COMMAND` into
//! the container environment. Agents, terminals and the sandbox's own
//! Supervisor inherit it. Before the Supervisor starts, `container-run` calls
//! [`prepare`]: a key with a passphrase, a non-key or a missing OpenSSH client
//! replaces the command with one that fails and says why, and the writable
//! `known_hosts` directory is created in the sandbox state.
use std::path::{Path, PathBuf};

/// Container directory of the mount; reserved for it.
pub const MOUNT_DIR: &str = "/credentials/ssh";
pub const KEY_TARGET: &str = "/credentials/ssh/id";
pub const KNOWN_HOSTS_TARGET: &str = "/credentials/ssh/known_hosts";
/// Writable `known_hosts` in the sandbox's state volume.
pub const STATE_DIR: &str = "/pockymoe/state/ssh";
const SSH: &str = "/usr/bin/ssh";
const KEYGEN: &str = "/usr/bin/ssh-keygen";
const DEFAULT_COMMAND: &str = "ssh -o BatchMode=yes";

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn command(ssh: &Path, key: &Path, state: &Path, mounted_known_hosts: Option<&Path>) -> String {
    let mut known_hosts = state.join("known_hosts").to_string_lossy().into_owned();
    if let Some(mounted) = mounted_known_hosts {
        known_hosts.push(' ');
        known_hosts.push_str(&mounted.to_string_lossy());
    }
    format!(
        "{} -F none -i {} -o IdentitiesOnly=yes -o IdentityAgent=none -o BatchMode=yes -o {} -o StrictHostKeyChecking=accept-new",
        quote(&ssh.to_string_lossy()),
        quote(&key.to_string_lossy()),
        quote(&format!("UserKnownHostsFile={known_hosts}")),
    )
}

/// The `GIT_SSH_COMMAND` rendered into the sandbox: only the mounted key,
/// never an agent or a config file, new hosts accepted once into state.
pub fn git_ssh_command(known_hosts_mounted: bool) -> String {
    command(
        Path::new(SSH),
        Path::new(KEY_TARGET),
        Path::new(STATE_DIR),
        known_hosts_mounted.then_some(Path::new(KNOWN_HOSTS_TARGET)),
    )
}

/// A `GIT_SSH_COMMAND` that fails every connection with `message`, so the
/// reason reaches whoever runs Git instead of a generic SSH error.
fn failing_command(message: &str) -> String {
    let message = message.replace('\'', "");
    format!("sh -c 'echo \"pockymoe: {message}\" >&2; exit 255' pockymoe-ssh")
}

/// Paths `prepare` checks; tests point them at temporary files.
pub struct Layout {
    pub mount: PathBuf,
    pub state: PathBuf,
    pub ssh: PathBuf,
    pub keygen: PathBuf,
}

impl Layout {
    pub fn container() -> Self {
        Self {
            mount: MOUNT_DIR.into(),
            state: STATE_DIR.into(),
            ssh: SSH.into(),
            keygen: KEYGEN.into(),
        }
    }
}

/// The checked key's `GIT_SSH_COMMAND`, or `None` without the mount. An
/// unusable key yields a command that fails with the reason. The key is
/// read only to recognise it and to try it without a passphrase; it is
/// never logged or returned.
pub fn prepare(layout: &Layout) -> Option<String> {
    let key = layout.mount.join("id");
    key.symlink_metadata().ok()?;
    let mounted_hosts = layout.mount.join("known_hosts");
    let mounted_hosts = mounted_hosts
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
        .then_some(mounted_hosts);
    Some(match check(layout, &key) {
        Ok(()) => command(&layout.ssh, &key, &layout.state, mounted_hosts.as_deref()),
        Err(message) => failing_command(message),
    })
}

fn check(layout: &Layout, key: &Path) -> Result<(), &'static str> {
    if !layout.ssh.is_file() || !layout.keygen.is_file() {
        return Err("ssh_client_missing: this sandbox image has no OpenSSH client; rebuild the sandbox with a current image");
    }
    let mut head = [0u8; 64];
    let read = {
        use std::io::Read;
        std::fs::File::open(key)
            .map_err(|_| "unsupported_ssh_key: the mounted SSH key is unreadable inside the sandbox (it runs as UID 1000)")?
            .read(&mut head)
            .unwrap_or(0)
    };
    let first = String::from_utf8_lossy(&head[..read]);
    if !(first.starts_with("-----BEGIN ") && first.contains("PRIVATE KEY-----")) {
        return Err("unsupported_ssh_key: the mounted file is not an SSH private key");
    }
    let unlocked = std::process::Command::new(&layout.keygen)
        .args(["-y", "-P", "", "-f"])
        .arg(key)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !unlocked {
        return Err("unsupported_ssh_key_passphrase: keys with a passphrase cannot be used by agents; mount a key without one");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&layout.state)
            .and_then(|()| {
                std::fs::set_permissions(&layout.state, std::fs::Permissions::from_mode(0o700))
            })
            .map_err(|_| "cannot prepare the sandbox's SSH known_hosts directory")?;
    }
    Ok(())
}

/// The SSH command for Git the Supervisor itself runs (Git panel, worktrees,
/// review): inside a sandbox with the key mounted, the checked command
/// `container-run` passed down; elsewhere plain non-interactive SSH.
pub fn supervisor_git_ssh_command() -> String {
    if Path::new(KEY_TARGET).symlink_metadata().is_ok() {
        if let Some(command) = std::env::var("GIT_SSH_COMMAND")
            .ok()
            .filter(|c| !c.trim().is_empty())
        {
            return command;
        }
    }
    DEFAULT_COMMAND.into()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn layout(root: &Path) -> Layout {
        Layout {
            mount: root.join("credentials-ssh"),
            state: root.join("state/ssh"),
            ssh: SSH.into(),
            keygen: KEYGEN.into(),
        }
    }

    /// A real key from the test host's ssh-keygen; `None` where it is missing.
    fn keygen(dir: &Path, passphrase: &str) -> Option<PathBuf> {
        if !Path::new(KEYGEN).is_file() {
            eprintln!("skipped: {KEYGEN} is not installed");
            return None;
        }
        std::fs::create_dir_all(dir).unwrap();
        let key = dir.join("id");
        let status = std::process::Command::new(KEYGEN)
            .args(["-q", "-t", "ed25519", "-N", passphrase, "-C", "", "-f"])
            .arg(&key)
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::remove_file(dir.join("id.pub")).unwrap();
        Some(key)
    }

    fn words(command: &str) -> Vec<String> {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", &format!("set -- {command}; printf '%s\\n' \"$@\"")])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn rendered_command_uses_only_the_mounted_key_and_parses_in_a_shell() {
        let words = words(&git_ssh_command(true));
        assert_eq!(
            words,
            [
                SSH,
                "-F",
                "none",
                "-i",
                KEY_TARGET,
                "-o",
                "IdentitiesOnly=yes",
                "-o",
                "IdentityAgent=none",
                "-o",
                "BatchMode=yes",
                "-o",
                "UserKnownHostsFile=/pockymoe/state/ssh/known_hosts /credentials/ssh/known_hosts",
                "-o",
                "StrictHostKeyChecking=accept-new",
            ]
        );
        assert!(!git_ssh_command(false).contains(KNOWN_HOSTS_TARGET));
    }

    #[test]
    fn prepare_accepts_a_plain_key_and_creates_private_known_hosts_state() {
        let root = tempfile::tempdir().unwrap();
        let layout = layout(root.path());
        assert_eq!(prepare(&layout), None);
        let Some(key) = keygen(&layout.mount, "") else {
            return;
        };
        std::fs::write(
            layout.mount.join("known_hosts"),
            "github.com ssh-ed25519 AAAA\n",
        )
        .unwrap();
        let command = prepare(&layout).unwrap();
        assert!(command.contains(&format!("-i '{}'", key.display())));
        assert!(command.contains(&format!(
            "UserKnownHostsFile={} {}'",
            layout.state.join("known_hosts").display(),
            layout.mount.join("known_hosts").display()
        )));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&layout.state)
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn unusable_keys_get_a_command_that_fails_with_the_reason() {
        let root = tempfile::tempdir().unwrap();
        let layout = layout(root.path());
        let passphrase = uuid::Uuid::new_v4().to_string();
        let Some(key) = keygen(&layout.mount, &passphrase) else {
            return;
        };
        let run = |command: &str| {
            let out = std::process::Command::new("/bin/sh")
                .args([
                    "-c",
                    &format!("{command} git@example.invalid git-upload-pack x"),
                ])
                .output()
                .unwrap();
            (
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).into_owned(),
            )
        };
        let command = prepare(&layout).unwrap();
        let (code, stderr) = run(&command);
        assert_eq!(code, Some(255));
        assert!(
            stderr.contains("unsupported_ssh_key_passphrase"),
            "{stderr}"
        );
        let body = std::fs::read_to_string(&key).unwrap();
        assert!(!command.contains(&passphrase) && !command.contains(body.lines().nth(1).unwrap()));
        assert!(!layout.state.exists());

        std::fs::write(&key, "ssh-ed25519 AAAA a public key\n").unwrap();
        assert!(run(&prepare(&layout).unwrap())
            .1
            .contains("not an SSH private key"));

        let no_client = Layout {
            ssh: root.path().join("missing-ssh"),
            ..layout
        };
        assert!(run(&prepare(&no_client).unwrap())
            .1
            .contains("ssh_client_missing"));
    }
}
