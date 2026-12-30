//! Internal Linux host subreaper guardian (`pockymoe host-guardian run|shell`).
//! Reaps adopted orphan processes and records a durable metadata-only exit
//! receipt once the child and all descendants have terminated.
use super::RunRequest;
use anyhow::{ensure, Context, Result};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};

pub async fn run(mode: &str, args: &[String]) -> Result<()> {
    ensure!(cfg!(target_os = "linux"), "host guardian requires Linux");
    ensure!(
        matches!(mode, "run" | "shell"),
        "unsupported host guardian mode"
    );
    let path = super::host_process::receipt_path()?;
    let id = args.first().context("Host process identity required")?;
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    #[cfg(unix)]
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    super::host_process::await_registered(&path, id).await?;
    #[cfg(target_os = "linux")]
    super::host_process::memory::enter_workloads();
    let action = async {
        if mode == "run" {
            process(id, path.clone()).await
        } else {
            let program = args.get(1).context("Host shell required")?;
            execute(
                RunRequest {
                    id: id.clone(),
                    argv: vec![program.clone()],
                    cwd: std::env::current_dir()?.to_string_lossy().into(),
                    env: Vec::new(),
                    stdin_closed: false,
                },
                None,
                path.clone(),
            )
            .await
        }
    };
    #[cfg(unix)]
    let result = tokio::select! {
        result = action => result,
        _ = terminate.recv() => Err(anyhow::anyhow!("Host process launch cancelled")),
        _ = hangup.recv() => Err(anyhow::anyhow!("Host process transport closed")),
    };
    #[cfg(not(unix))]
    let result = action.await;
    terminate_descendants(std::process::id()).await?;
    super::host_process::stopped(&path)?;
    result
}

async fn process(expected: &str, host: std::path::PathBuf) -> Result<()> {
    let mut input = BufReader::new(tokio::io::stdin());
    let mut line = String::new();
    input.read_line(&mut line).await?;
    ensure!(line.len() < 1024 * 1024, "guardian launch frame too large");
    let request: RunRequest = serde_json::from_str(&line)?;
    ensure!(request.id == expected, "guardian process identity differs");
    ensure!(
        uuid::Uuid::parse_str(&request.id).is_ok(),
        "invalid process identity"
    );
    ensure!(!request.argv.is_empty(), "empty command");
    execute(request, Some(input), host).await
}

async fn execute(
    request: RunRequest,
    input: Option<BufReader<tokio::io::Stdin>>,
    host: std::path::PathBuf,
) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(&request.id).is_ok() && !request.argv.is_empty(),
        "invalid process request"
    );
    #[cfg(target_os = "linux")]
    unsafe {
        ensure!(
            libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0,
            "subreaper unavailable"
        );
        ensure!(
            libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0,
            "guardian trace protection unavailable"
        );
    }
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    #[cfg(unix)]
    let mut hangup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    let is_terminal = input.is_none();
    let mut command = tokio::process::Command::new(&request.argv[0]);
    command
        .args(&request.argv[1..])
        .current_dir(&request.cwd)
        .env_remove("POCKYMOE_HOST_PROCESS_RECEIPT")
        .envs(request.env)
        .stdin(if request.stdin_closed {
            Stdio::null()
        } else if is_terminal {
            Stdio::inherit()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().context("host command unavailable")?;
    let pid = child.id().context("missing child pid")?;
    #[cfg(target_os = "linux")]
    super::host_process::memory::prefer_workload_for_oom(pid);
    #[cfg(unix)]
    if is_terminal {
        unsafe {
            libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::tcsetpgrp(0, pid as i32);
        }
    }
    let self_pid = std::process::id();
    let mut stdin = child.stdin.take();
    let transport = async move {
        if let Some(mut input) = input {
            if let Some(mut stdin) = stdin.take() {
                let _ = tokio::io::copy(&mut input, &mut stdin).await;
            } else {
                let _ = tokio::io::copy(&mut input, &mut tokio::io::sink()).await;
            }
        } else {
            std::future::pending::<()>().await
        }
    };
    let stopped = async move {
        #[cfg(unix)]
        {
            tokio::select! {
                _ = terminate.recv() => {},
                _ = hangup.recv() => {},
                _ = tokio::signal::ctrl_c() => {},
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    };
    let code = tokio::select! {
        result = child.wait() => result?.code().unwrap_or(128),
        _ = transport => 130,
        _ = stopped => 130,
        never = reap_adopted(pid) => match never {},
    };
    let cleanup = terminate_descendants(self_pid).await;
    if cleanup.is_ok() {
        super::host_process::stopped(&host)?;
    } else {
        eprintln!("Host process cleanup could not prove quiescence");
        std::process::exit(1);
    }
    std::process::exit(code)
}

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> Result<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    Ok(stat
        .rsplit_once(") ")
        .context("invalid process stat")?
        .1
        .split_whitespace()
        .nth(19)
        .context("missing process start time")?
        .into())
}

#[cfg(target_os = "linux")]
fn parent_and_state(pid: u32) -> Option<(u32, char)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(") ")?.1.split_whitespace();
    let state = fields.next()?.chars().next()?;
    Some((fields.next()?.parse().ok()?, state))
}

#[cfg(target_os = "linux")]
fn reap_adopted_zombies(direct: u32) -> usize {
    let self_pid = std::process::id();
    let mut candidates = Vec::new();
    let mut listed = false;
    if let Ok(tasks) = std::fs::read_dir("/proc/self/task") {
        for task in tasks.flatten() {
            if let Ok(children) = std::fs::read_to_string(task.path().join("children")) {
                listed = true;
                candidates.extend(
                    children
                        .split_whitespace()
                        .filter_map(|p| p.parse::<u32>().ok()),
                );
            }
        }
    }
    if !listed {
        if let Ok(entries) = std::fs::read_dir("/proc") {
            candidates.extend(
                entries
                    .flatten()
                    .filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<u32>().ok())),
            );
        }
    }
    let mut reaped = 0;
    for pid in candidates {
        if pid == direct || parent_and_state(pid) != Some((self_pid, 'Z')) {
            continue;
        }
        if unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) } == pid as i32 {
            reaped += 1;
        }
    }
    reaped
}

async fn reap_adopted(direct: u32) -> std::convert::Infallible {
    #[cfg(target_os = "linux")]
    {
        let mut exited = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child()).ok();
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            match exited.as_mut() {
                Some(signal) => tokio::select! {
                    received = signal.recv() => if received.is_none() { exited = None },
                    _ = interval.tick() => {},
                },
                None => {
                    interval.tick().await;
                }
            }
            reap_adopted_zombies(direct);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = direct;
        std::future::pending().await
    }
}

async fn terminate_descendants(parent: u32) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::{AsRawFd, FromRawFd};
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let mut all = Vec::<(u32, u32, String)>::new();
            if let Ok(entries) = std::fs::read_dir("/proc") {
                for entry in entries.flatten() {
                    let Some(pid) = entry
                        .file_name()
                        .to_str()
                        .and_then(|n| n.parse::<u32>().ok())
                    else {
                        continue;
                    };
                    if let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) {
                        if let Some(ppid) = stat
                            .rsplit_once(") ")
                            .and_then(|(_, v)| v.split_whitespace().nth(1))
                            .and_then(|v| v.parse().ok())
                        {
                            if let Ok(start) = process_start(pid) {
                                all.push((pid, ppid, start));
                            }
                        }
                    }
                }
            }
            let mut descendants = std::collections::HashSet::from([parent]);
            loop {
                let before = descendants.len();
                for (pid, ppid, _) in &all {
                    if descendants.contains(ppid) {
                        descendants.insert(*pid);
                    }
                }
                if before == descendants.len() {
                    break;
                }
            }
            for (pid, _, start) in all
                .iter()
                .filter(|(pid, _, _)| *pid != parent && descendants.contains(pid))
            {
                let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, *pid, 0) as i32 };
                if fd < 0 {
                    continue;
                }
                let fd = unsafe { std::fs::File::from_raw_fd(fd) };
                if process_start(*pid).ok().as_ref() == Some(start) {
                    unsafe {
                        libc::syscall(
                            libc::SYS_pidfd_send_signal,
                            fd.as_raw_fd(),
                            libc::SIGKILL,
                            std::ptr::null::<libc::siginfo_t>(),
                            0,
                        );
                    }
                }
            }
            loop {
                let result = unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) };
                if result > 0 {
                    continue;
                }
                if result < 0
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD)
                {
                    return Ok(());
                }
                break;
            }
            ensure!(
                tokio::time::Instant::now() < deadline,
                "process descendants did not quiesce"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    #[cfg(not(target_os = "linux"))]
    anyhow::bail!("process cleanup requires Linux");
}
