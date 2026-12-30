//! A Host process guardian is not an isolation environment. It is a Linux
//! subreaper with a durable, metadata-only exit receipt, so stopping a host
//! process (an automation command, a terminal) can prove that it and every
//! descendant ended, even after a Supervisor crash. A receipt lives only until
//! that proof is used: it is deleted once a stop is observed, and the
//! interaction worker sweeps stopped and never-registered ones every 10 min.
use super::RunRequest;
#[cfg(target_os = "linux")]
pub mod memory;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    fs::File,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
};

#[derive(Clone)]
pub struct HostProcessContext {
    pub directory: PathBuf,
    pub thread_id: String,
}
tokio::task_local! {static HOST:Option<HostProcessContext>;}
thread_local! {static BLOCKING:RefCell<Option<HostProcessContext>>=const{RefCell::new(None)};}
pub fn current() -> Option<HostProcessContext> {
    HOST.try_with(Clone::clone)
        .ok()
        .flatten()
        .or_else(|| BLOCKING.with(|c| c.borrow().clone()))
}
pub fn enabled_context() -> Option<HostProcessContext> {
    executable()?;
    current()
}
pub async fn scope<T>(
    context: Option<HostProcessContext>,
    future: impl std::future::Future<Output = T>,
) -> T {
    HOST.scope(context, future).await
}
pub fn blocking_scope<T>(context: Option<HostProcessContext>, action: impl FnOnce() -> T) -> T {
    struct Restore(Option<HostProcessContext>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BLOCKING.with(|c| {
                c.replace(self.0.take());
            });
        }
    }
    let _restore = Restore(BLOCKING.with(|c| c.replace(context)));
    action()
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    #[serde(alias = "thread_id")]
    thread_id: String,
    id: String,
    pid: Option<u32>,
    start: Option<String>,
    stopped: bool,
}

fn executable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    (cfg!(target_os = "linux") && ENABLED.load(std::sync::atomic::Ordering::Relaxed)).then_some(exe)
}
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The CLI binary implements the internal guardian subcommand. Library hosts
/// must opt in only when their own executable supports that entry point.
pub fn enable() {
    ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
}
pub(crate) fn is_enabled() -> bool {
    executable().is_some()
}

#[cfg(unix)]
fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink() && meta.uid() == unsafe { libc::geteuid() },
        "Host guardian storage is not private owned storage"
    );
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    ensure!(
        path.canonicalize()? == path,
        "Host guardian storage cannot traverse symlinks"
    );
    Ok(())
}
#[cfg(not(unix))]
fn private_directory(_path: &Path) -> Result<()> {
    anyhow::bail!("Host process guardians require Linux");
}
fn persist(path: &Path, receipt: &Receipt) -> Result<()> {
    use std::io::Write;
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().context("Host receipt parent missing")?)?;
    file.write_all(&serde_json::to_vec(receipt)?)?;
    file.as_file_mut().sync_all()?;
    file.persist(path)
        .map_err(|_| anyhow::anyhow!("Host guardian receipt could not be persisted"))?;
    File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}
pub(super) fn process_start(pid: u32) -> Result<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    Ok(stat
        .rsplit_once(") ")
        .context("invalid process stat")?
        .1
        .split_whitespace()
        .nth(19)
        .context("process start time missing")?
        .into())
}

/// A receipt is named by its process ID, so one process is found without
/// reading the others (the directory holds every thread's receipts).
fn receipt_file(directory: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "invalid Host process identity"
    );
    Ok(directory.join(format!("{id}.json")))
}

/// `None` when the receipt is gone: a stopped receipt is deleted once its stop
/// has been observed, so absence after a stop means stopped.
fn read_receipt(path: &Path) -> Result<Option<Receipt>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(bytes.len() < 16384, "invalid Host guardian receipt");
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| anyhow::anyhow!("invalid Host guardian receipt"))
}

fn discard(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(%error, path=%path.display(), "Host guardian receipt could not be removed");
        }
    }
}

/// Removes a prepared receipt whose guardian was never registered, unless
/// disarmed once registration succeeded. A failed launch leaves nothing behind.
struct Unregistered(Option<PathBuf>);
impl Unregistered {
    fn registered(mut self) {
        self.0 = None;
    }
}
impl Drop for Unregistered {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            discard(&path);
        }
    }
}

/// An unregistered receipt older than this cannot belong to a launch still in
/// progress: a guardian waits at most 3 s for its registration.
const UNREGISTERED_GRACE: std::time::Duration = std::time::Duration::from_secs(600);

/// Deletes receipts that prove nothing any more: stopped ones, and old ones whose
/// guardian was never registered. A registered, unstopped receipt is kept even
/// when its guardian died, because nothing proved its descendants stopped.
pub fn prune_receipts(directory: &Path) -> Result<usize> {
    if !directory.exists() {
        return Ok(0);
    }
    private_directory(directory)?;
    let mut removed = 0;
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|s| s != "json") {
            continue;
        }
        let Ok(Some(receipt)) = read_receipt(&path) else {
            continue;
        };
        let stale = receipt.pid.is_none()
            && entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age >= UNREGISTERED_GRACE);
        if receipt.stopped || stale {
            discard(&path);
            removed += 1;
        }
    }
    Ok(removed)
}

impl HostProcessContext {
    pub(crate) fn confirmed_exit(&self, id: &str) -> Result<bool> {
        if !self.directory.exists() {
            return Ok(false);
        }
        private_directory(&self.directory)?;
        let path = receipt_file(&self.directory, id)?;
        Ok(read_receipt(&path)?.is_some_and(|receipt| {
            receipt.id == id
                && receipt.thread_id == self.thread_id
                && receipt.pid.is_some()
                && receipt.start.is_some()
                && receipt.stopped
        }))
    }

    fn prepare(&self, id: &str) -> Result<PathBuf> {
        private_directory(&self.directory)?;
        let path = receipt_file(&self.directory, id)?;
        persist(
            &path,
            &Receipt {
                thread_id: self.thread_id.clone(),
                id: id.into(),
                pid: None,
                start: None,
                stopped: false,
            },
        )?;
        Ok(path)
    }

    /// No metadata receipt is inferred from a missing PID. Only the guardian's
    /// receipt after it has reaped every descendant proves quiescence.
    pub async fn quiesce(&self) -> Result<usize> {
        self.quiesce_filter(None).await
    }
    pub async fn quiesce_process(&self, id: &str) -> Result<usize> {
        self.quiesce_filter(Some(id)).await
    }
    async fn quiesce_filter(&self, id: Option<&str>) -> Result<usize> {
        if !self.directory.exists() {
            return Ok(0);
        }
        private_directory(&self.directory)?;
        // One process is looked up by name: scanning would make every harness
        // stop cost as much as all receipts on the device.
        let paths = match id {
            Some(id) => vec![receipt_file(&self.directory, id)?],
            None => std::fs::read_dir(&self.directory)?
                .map(|entry| Ok(entry?.path()))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .filter(|path| path.extension().is_some_and(|s| s == "json"))
                .collect(),
        };
        let mut count = 0;
        for path in paths {
            let Some(receipt) = read_receipt(&path)? else {
                continue;
            };
            if receipt.thread_id != self.thread_id || id.is_some_and(|id| receipt.id != id) {
                continue;
            }
            count += 1;
            self.quiesce_receipt(&path, receipt).await?;
            // Stopped is proven; the receipt has nothing left to prove.
            discard(&path);
        }
        Ok(count)
    }

    /// Signals a registered guardian and waits for its stopped receipt. An
    /// unregistered receipt has no process to stop.
    async fn quiesce_receipt(&self, path: &Path, receipt: Receipt) -> Result<()> {
        {
            if receipt.stopped {
                return Ok(());
            }
            let Some(pid) = receipt.pid else {
                return Ok(());
            };
            if process_start(pid).ok() == receipt.start {
                let command = std::fs::read(format!("/proc/{pid}/cmdline"))?;
                let fields = command.split(|b| *b == 0).collect::<Vec<_>>();
                // Guardians started before the rename (0.14.23 and earlier) keep
                // their `environment-worker host-run|host-shell` command line
                // until they exit, and an updated Supervisor still stops them.
                ensure!(
                    fields.len() >= 4
                        && matches!(
                            (fields[1], fields[2]),
                            (b"host-guardian", b"run" | b"shell")
                                | (b"environment-worker", b"host-run" | b"host-shell")
                        )
                        && fields[3] == receipt.id.as_bytes(),
                    "Host guardian identity is uncertain"
                );
                signal(
                    pid,
                    receipt
                        .start
                        .as_deref()
                        .context("Host guardian start time missing")?,
                    15,
                )?;
            }
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                // Gone means another stopper already observed the stop.
                if read_receipt(path)?.is_none_or(|current| current.stopped) {
                    break;
                }
                ensure!(tokio::time::Instant::now()<deadline,"Host guardian did not prove all writers stopped; owner process recovery is required");
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn signal(pid: u32, start: &str, signal: i32) -> Result<()> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) as i32 };
    if fd < 0 {
        ensure!(
            process_start(pid).is_err(),
            "Linux pidfd is required to safely signal a Host guardian"
        );
        return Ok(());
    }
    let fd = unsafe { File::from_raw_fd(fd) };
    if process_start(pid).ok().as_deref() != Some(start) {
        return Ok(());
    }
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    };
    ensure!(
        result == 0 || process_start(pid).is_err(),
        "could not stop the owned Host guardian"
    );
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn signal(_pid: u32, _start: &str, _signal: i32) -> Result<()> {
    anyhow::bail!("Host process guardians require Linux");
}

/// Spawn an ACP/finite Host command without putting its environment or secrets
/// into argv, a receipt, or a file. The original environment stays on the pipe's
/// parent/guardian/child; the guardian strips its own metadata from the harness.
pub async fn spawn(
    command: &mut Command,
    id: &str,
    inherit: bool,
    stdin_closed: bool,
) -> Result<Child> {
    let (Some(context), Some(exe)) = (current(), executable()) else {
        return Ok(command.spawn()?);
    };
    let path = context.prepare(id)?;
    let unregistered = Unregistered(Some(path.clone()));
    let original = command.as_std();
    let argv = std::iter::once(original.get_program())
        .chain(original.get_args())
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let cwd = original
        .get_current_dir()
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let mut guardian = Command::new(exe);
    guardian
        .args(["host-guardian", "run", id])
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    #[cfg(unix)]
    guardian.process_group(0);
    if !inherit {
        guardian.env_clear();
    }
    for (key, value) in original.get_envs() {
        match value {
            Some(value) => {
                guardian.env(key, value);
            }
            None => {
                guardian.env_remove(key);
            }
        }
    }
    guardian.env("POCKYMOE_HOST_PROCESS_RECEIPT", &path);
    let mut child = guardian
        .spawn()
        .context("Host process guardian could not start")?;
    let pid = child.id().context("Host guardian PID missing")?;
    persist(
        &path,
        &Receipt {
            thread_id: context.thread_id,
            id: id.into(),
            pid: Some(pid),
            start: Some(process_start(pid)?),
            stopped: false,
        },
    )?;
    unregistered.registered();
    let request = RunRequest {
        id: id.into(),
        argv,
        cwd: cwd.to_string_lossy().into_owned(),
        env: Vec::new(),
        stdin_closed,
    };
    let stdin = child
        .stdin
        .as_mut()
        .context("Host guardian stdin missing")?;
    stdin.write_all(&serde_json::to_vec(&request)?).await?;
    stdin.write_all(b"\n").await?;
    Ok(child)
}

/// The PTY guardian gets a metadata receipt, never a credential or command file.
pub fn terminal(id: &str) -> Result<Option<(PathBuf, PathBuf)>> {
    let (Some(context), Some(exe)) = (current(), executable()) else {
        return Ok(None);
    };
    Ok(Some((exe, context.prepare(id)?)))
}
pub fn register_terminal(path: &Path, pid: u32) -> Result<()> {
    let mut receipt: Receipt = serde_json::from_slice(&std::fs::read(path)?)?;
    ensure!(
        receipt.pid.is_none() && !receipt.stopped,
        "Host PTY receipt already used"
    );
    receipt.pid = Some(pid);
    receipt.start = Some(process_start(pid)?);
    persist(path, &receipt)
}
/// `Command` cannot expose its env_clear/stdin settings. The caller declares
/// environment inheritance explicitly; this finite-command path closes stdin.
pub fn spawn_sync(
    command: &mut std::process::Command,
    id: &str,
    inherit: bool,
) -> Result<std::process::Child> {
    use std::io::Write;
    let (Some(context), Some(exe)) = (current(), executable()) else {
        return Ok(command.spawn()?);
    };
    let path = context.prepare(id)?;
    let unregistered = Unregistered(Some(path.clone()));
    let argv = std::iter::once(command.get_program())
        .chain(command.get_args())
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let cwd = command
        .get_current_dir()
        .map(Path::to_path_buf)
        .unwrap_or(std::env::current_dir()?);
    let mut guardian = std::process::Command::new(exe);
    guardian
        .args(["host-guardian", "run", id])
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !inherit {
        guardian.env_clear();
    }
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => {
                guardian.env(key, value);
            }
            None => {
                guardian.env_remove(key);
            }
        }
    }
    guardian.env("POCKYMOE_HOST_PROCESS_RECEIPT", &path);
    let mut child = guardian.spawn()?;
    register_terminal(&path, child.id())?;
    unregistered.registered();
    let request = RunRequest {
        id: id.into(),
        argv,
        cwd: cwd.to_string_lossy().into_owned(),
        env: Vec::new(),
        stdin_closed: true,
    };
    let stdin = child
        .stdin
        .as_mut()
        .context("Host guardian stdin missing")?;
    stdin.write_all(&serde_json::to_vec(&request)?)?;
    stdin.write_all(b"\n")?;
    Ok(child)
}
impl HostProcessContext {
    pub fn stop_process_sync(&self, id: &str) -> Result<()> {
        stop_terminal(&receipt_file(&self.directory, id)?)
    }
}
pub fn stop_terminal(path: &Path) -> Result<()> {
    stop_terminal_receipt(path)?;
    discard(path);
    Ok(())
}
fn stop_terminal_receipt(path: &Path) -> Result<()> {
    let Some(receipt) = read_receipt(path)? else {
        return Ok(());
    };
    if receipt.stopped {
        return Ok(());
    }
    let pid = receipt
        .pid
        .context("Host terminal has no registered process")?;
    signal(
        pid,
        receipt
            .start
            .as_deref()
            .context("Host terminal start time missing")?,
        15,
    )?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if read_receipt(path)?.is_none_or(|receipt| receipt.stopped) {
            return Ok(());
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "Host terminal cleanup is not confirmed"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

pub(super) async fn await_registered(path: &Path, id: &str) -> Result<()> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        let receipt: Receipt = serde_json::from_slice(&std::fs::read(path)?)?;
        ensure!(
            receipt.id == id && !receipt.stopped,
            "Host process launch is no longer authorized"
        );
        if receipt.pid == Some(std::process::id())
            && receipt.start.as_deref() == Some(process_start(std::process::id())?.as_str())
        {
            return Ok(());
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            "Host process receipt was not registered"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

pub(super) fn receipt_path() -> Result<PathBuf> {
    let path = std::env::var_os("POCKYMOE_HOST_PROCESS_RECEIPT")
        .map(PathBuf::from)
        .context("Host guardian receipt required")?;
    private_directory(path.parent().context("Host receipt parent missing")?)?;
    Ok(path)
}
pub(super) fn stopped(path: &Path) -> Result<()> {
    let mut receipt: Receipt = serde_json::from_slice(&std::fs::read(path)?)
        .map_err(|_| anyhow::anyhow!("invalid Host guardian receipt"))?;
    ensure!(
        receipt.pid == Some(std::process::id())
            && receipt.start.as_deref() == Some(process_start(std::process::id())?.as_str()),
        "Host guardian receipt identity changed"
    );
    receipt.stopped = true;
    persist(path, &receipt)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn directory() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().canonicalize().unwrap().join("host-processes");
        private_directory(&directory).unwrap();
        (root, directory)
    }

    fn write(directory: &Path, id: &str, thread: &str, pid: Option<u32>, stopped: bool) -> PathBuf {
        let path = receipt_file(directory, id).unwrap();
        persist(
            &path,
            &Receipt {
                thread_id: thread.into(),
                id: id.into(),
                pid,
                start: pid.map(|_| "1".into()),
                stopped,
            },
        )
        .unwrap();
        path
    }

    #[tokio::test]
    async fn quiescing_one_process_reads_only_its_receipt_and_removes_it_once_stopped() {
        let (_root, directory) = directory();
        let context = HostProcessContext {
            directory: directory.clone(),
            thread_id: "thread".into(),
        };
        let done = write(&directory, "done", "thread", Some(1), true);
        let unregistered = write(&directory, "unregistered", "thread", None, false);
        let other = write(&directory, "other", "elsewhere", Some(1), true);
        // Another process's unreadable receipt no longer blocks this one.
        std::fs::write(directory.join("broken.json"), b"not a receipt").unwrap();

        assert_eq!(context.quiesce_process("done").await.unwrap(), 1);
        assert!(!done.exists(), "a proven stop leaves no receipt");
        assert_eq!(
            context.quiesce_process("done").await.unwrap(),
            0,
            "an absent receipt means it already stopped"
        );
        assert_eq!(context.quiesce_process("unregistered").await.unwrap(), 1);
        assert!(!unregistered.exists());
        assert_eq!(context.quiesce_process("other").await.unwrap(), 0);
        assert!(other.exists(), "another thread's receipt is left alone");
        assert!(context.quiesce_process("../escape").await.is_err());
        assert!(context.quiesce_process("broken").await.is_err());
    }

    #[test]
    fn pruning_keeps_only_receipts_that_may_still_prove_something() {
        let (_root, directory) = directory();
        let stopped = write(&directory, "stopped", "thread", Some(1), true);
        let fresh = write(&directory, "fresh", "thread", None, false);
        let stale = write(&directory, "stale", "thread", None, false);
        File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - UNREGISTERED_GRACE * 2)
            .unwrap();
        // A registered guardian that never recorded its stop proves nothing yet.
        let registered = write(&directory, "registered", "thread", Some(1), false);
        let broken = directory.join("broken.json");
        std::fs::write(&broken, b"not a receipt").unwrap();

        assert_eq!(prune_receipts(&directory).unwrap(), 2);
        assert!(!stopped.exists() && !stale.exists());
        assert!(fresh.exists() && registered.exists() && broken.exists());
        assert_eq!(prune_receipts(&directory.join("missing")).unwrap(), 0);
    }

    #[test]
    fn a_failed_launch_removes_its_unregistered_receipt() {
        let (_root, directory) = directory();
        let path = write(&directory, "launch", "thread", None, false);
        drop(Unregistered(Some(path.clone())));
        assert!(!path.exists());
        let kept = write(&directory, "kept", "thread", Some(1), false);
        Unregistered(Some(kept.clone())).registered();
        assert!(kept.exists());
    }
}
