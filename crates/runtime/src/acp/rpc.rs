use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::actor::Unconfirmed;
use anyhow::{anyhow, ensure, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tokio::time::{timeout, timeout_at, Instant};

/// Deadline for one outgoing frame, including the wait for the shared stdin
/// lock. A live adapter that stops reading stdin would otherwise hold that lock
/// forever and stall every session that shares the process.
const ACP_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Pending {
    pub tx: oneshot::Sender<Result<Value>>,
    replay: Option<super::replay::Capture>,
}

#[derive(Default)]
struct RpcState {
    pending: HashMap<i64, Pending>,
    closed_reason: Option<String>,
    /// Requests from the agent whose JSON-RPC id is not a non-negative
    /// integer (JSON-RPC 2.0 allows strings; `agy acp` sends `"id": "1"`).
    /// Callers see a negative handle and `respond` echoes the original id.
    foreign_ids: HashMap<i64, Value>,
    next_foreign_id: i64,
}

impl RpcState {
    /// The id callers use for an incoming request: the agent's own id when it
    /// is a non-negative integer, otherwise a fresh negative handle that maps
    /// back to the id as the agent sent it.
    fn incoming_id(&mut self, id: &Value) -> i64 {
        if let Some(id) = id.as_i64().filter(|id| *id >= 0) {
            return id;
        }
        self.next_foreign_id -= 1;
        let handle = self.next_foreign_id;
        self.foreign_ids.insert(handle, id.clone());
        handle
    }

    /// The id to answer with: the original for a handle, else the number.
    fn outgoing_id(&mut self, id: i64) -> Value {
        self.foreign_ids.remove(&id).unwrap_or_else(|| json!(id))
    }
}

struct PendingGuard {
    id: i64,
    state: Arc<Mutex<RpcState>>,
    armed: bool,
}

impl PendingGuard {
    async fn remove(&mut self) {
        self.state.lock().await.pending.remove(&self.id);
        self.armed = false;
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut state) = self.state.try_lock() {
            state.pending.remove(&self.id);
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let state = self.state.clone();
            let id = self.id;
            handle.spawn(async move {
                state.lock().await.pending.remove(&id);
            });
        }
    }
}

/// One ACP stdio process. stdin is locked only for the write, so multiple
/// sessions on the same process can request/notify concurrently. Each write is
/// bounded by `write_timeout`; a write that misses it may have left half a frame
/// on the pipe, so it closes the connection and stops the process, and the
/// runtime starts a fresh one for the next turn.
pub struct AcpProcess {
    pub(crate) host_guard: Option<crate::execution::host_process::HostProcessContext>,
    pub(crate) context_inspection: bool,
    /// The Codex rollout-trace directory made for this process alone; it is
    /// removed when the process ends (native Codex and ACP Codex alike, whether
    /// or not the adapter was told about inspection).
    pub(crate) context_trace_root: Option<std::path::PathBuf>,
    pub(crate) cli_env: Vec<(String, String)>,
    /// The person's profile it runs in (holder's user ID and environment),
    /// applied again to the ACP terminals it asks for.
    pub(crate) profile: Option<(String, Arc<crate::profile_launch::ProfileEnv>)>,
    pub(crate) id: String,
    pub(crate) started_at: String,
    /// Root of the harness process tree (and, on Unix, its process group).
    pub(crate) pid: Option<u32>,
    stdin: Mutex<ChildStdin>,
    write_timeout: Duration,
    child: ChildControl,
    state: Arc<Mutex<RpcState>>,
    next_id: AtomicI64,
}

pub(crate) struct ParsedCommand {
    pub program: String,
    pub args: Vec<String>,
}

pub(crate) fn parse_spawn_command(command: &str) -> Result<ParsedCommand> {
    let parts =
        shell_words::split(command).with_context(|| format!("parse ACP command `{command}`"))?;
    let mut program = parts
        .first()
        .filter(|program| !program.is_empty())
        .cloned()
        .ok_or_else(|| anyhow!("empty ACP command"))?;

    if let Some(path) = super::catalog::resolve_executable(&shell_words::quote(&program)) {
        program = path.to_string_lossy().into_owned();
    }

    // Keep argv structured, including .cmd/.bat paths. Rust's Windows Command
    // handles batch dispatch and cmd escaping itself. Passing a prequoted /C
    // string through .args instead applies CRT escaping (\") to cmd syntax.
    Ok(ParsedCommand {
        program,
        args: parts.into_iter().skip(1).collect(),
    })
}

impl AcpProcess {
    /// Whether the connection is known to have closed, without waiting for the
    /// state lock: `false` while a request holds it (then it is in use).
    pub fn connection_closed_now(&self) -> bool {
        self.state
            .try_lock()
            .is_ok_and(|state| state.closed_reason.is_some())
    }

    pub async fn connection_open(&self) -> bool {
        let open = self.state.lock().await.closed_reason.is_none();
        open && !self.exited().await.unwrap_or(true)
    }

    #[cfg(test)]
    pub(crate) async fn pending_request_count(&self) -> usize {
        self.state.lock().await.pending.len()
    }

    pub async fn shutdown(&self) -> Result<()> {
        close_rpc_state(&self.state, "Harness restarted".into()).await;
        if let Some(guard) = &self.host_guard {
            guard.quiesce_process(&self.id).await?;
            self.cleanup_context_trace();
            return Ok(());
        }
        if !self.exited().await? {
            self.child.stop(Stop::Tree).await?;
            self.child.stop(Stop::Root).await?;
            self.child.exit().await;
        }
        self.cleanup_context_trace();
        Ok(())
    }

    /// Stop the whole process group: SIGTERM, up to `grace` for the adapter to
    /// exit, then SIGKILL for anything left. Windows ends the tree at once.
    pub async fn terminate(&self, grace: Duration) -> Result<()> {
        close_rpc_state(&self.state, "Harness released".into()).await;
        if let Some(guard) = &self.host_guard {
            guard.quiesce_process(&self.id).await?;
            self.cleanup_context_trace();
            return Ok(());
        }
        // A root reaped earlier may have freed its PID for another process group.
        let running = !self.exited().await?;
        // Tool commands may run in their own session or process group (Claude's
        // Bash commands, codex-code-mode-host). Record the tree while it is
        // intact; once the adapter exits they are reparented and unreachable.
        #[cfg(unix)]
        let tree = match self.pid.filter(|_| running) {
            Some(pid) => tokio::task::spawn_blocking(move || {
                crate::harness_processes::tree_now(&[(pid, None)])
            })
            .await
            .unwrap_or_default(),
            None => Vec::new(),
        };
        if running {
            self.child.stop(Stop::Tree).await?;
            #[cfg(unix)]
            crate::harness_processes::signal(&tree, libc::SIGTERM);
            let _ = timeout(grace, self.child.exit()).await;
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid.filter(|_| running) {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            // Whatever ignored SIGTERM, and what it started meanwhile.
            let late =
                tokio::task::spawn_blocking(move || crate::harness_processes::tree_now(&tree))
                    .await
                    .unwrap_or_default();
            crate::harness_processes::signal(&late, libc::SIGKILL);
        }
        if !self.exited().await? {
            self.child.stop(Stop::Root).await?;
            self.child.exit().await;
        }
        self.cleanup_context_trace();
        Ok(())
    }

    fn cleanup_context_trace(&self) {
        if let Some(root) = &self.context_trace_root {
            remove_context_trace(root);
        }
    }

    pub async fn spawn(
        command: &str,
        cwd: &str,
        extra_env: &[(&str, String)],
    ) -> Result<(
        Self,
        mpsc::Receiver<Value>,
        mpsc::Receiver<(i64, String, Value)>,
    )> {
        Self::spawn_harness(None, command, cwd, extra_env).await
    }

    /// `spawn` for a catalog harness. In a person's profile (the task's
    /// `launch_profile`, on the host), the process starts from the profile's
    /// launch environment for that harness and without the owner's ambient
    /// credentials, whatever `extra_env` its caller built.
    pub async fn spawn_harness(
        harness: Option<&str>,
        command: &str,
        cwd: &str,
        extra_env: &[(&str, String)],
    ) -> Result<(
        Self,
        mpsc::Receiver<Value>,
        mpsc::Receiver<(i64, String, Value)>,
    )> {
        let profile = match crate::interaction::launch_profile() {
            Some(profile) => {
                crate::profile_launch::prepare(&profile, harness)?;
                let env = crate::profile_launch::launch(&profile, harness);
                Some((profile.user_id, Arc::new(env)))
            }
            None => None,
        };
        let parsed = parse_spawn_command(command)?;
        let mut cmd = Command::new(&parsed.program);
        #[cfg(unix)]
        cmd.process_group(0);
        crate::child_process::hide_tokio(&mut cmd);
        // A profile launch starts from the allowlisted environment only.
        if let Some((_, env)) = &profile {
            env.apply(&mut cmd);
        }
        cmd.env("PATH", super::catalog::child_path());
        cmd.args(&parsed.args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some((_, harness)) = extra_env
            .iter()
            .find(|(key, _)| *key == crate::upstreams::native::CLEAN_OAUTH_ENV)
            .filter(|_| profile.is_none())
        {
            clear_native_oauth_environment(&mut cmd, harness);
        }
        for (key, value) in extra_env {
            if *key != crate::upstreams::native::CLEAN_OAUTH_ENV {
                cmd.env(key, value);
            }
        }
        // A hub may itself inherit an App/Agent identity and workload proxy. Never
        // pass them to an unbound thread or a delegate; only bound identity wins.
        for key in crate::child_process::inherited_host_identity() {
            cmd.env_remove(key);
        }
        // The owner's ambient credentials, after anything a caller added.
        if let Some((_, env)) = &profile {
            env.remove_credentials(&mut cmd);
        }
        let cli_env = crate::interaction::launch_env();
        cmd.envs(cli_env.iter().cloned());
        if let Some((_, env)) = &profile {
            let path = cli_env
                .iter()
                .rev()
                .find(|(key, _)| key == "PATH")
                .map(|(_, path)| std::ffi::OsString::from(path))
                .unwrap_or_else(super::catalog::child_path);
            cmd.env("PATH", env.path(&path));
        }
        let process_id = uuid::Uuid::new_v4().to_string();
        let mut child = crate::execution::host_process::spawn(&mut cmd, &process_id, true, false)
            .await
            .with_context(|| format!("spawn ACP `{command}`"))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("missing stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("missing stdout"))?;
        let stderr_tail = Arc::new(std::sync::Mutex::new(StderrTail::default()));
        if let Some(mut stderr) = child.stderr.take() {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            tracing::debug!(target: "acp.stderr", "{}", String::from_utf8_lossy(&buf[..n]));
                            tail.lock().unwrap().push(&buf[..n]);
                        }
                    }
                }
            });
        }
        let state = Arc::new(Mutex::new(RpcState::default()));
        let (updates_tx, updates_rx) = mpsc::channel(16);
        let (req_tx, req_rx) = mpsc::channel(16);
        let reader_state = state.clone();
        let host_guard = crate::execution::host_process::enabled_context();
        let pid = child.id();
        let context_trace_root: Option<std::path::PathBuf> = extra_env
            .iter()
            .find(|(k, _)| *k == "CODEX_ROLLOUT_TRACE_ROOT")
            .map(|(_, v)| v.into());
        let child = spawn_exit_monitor(
            child,
            host_guard.is_none(),
            state.clone(),
            stderr_tail.clone(),
            context_trace_root.clone(),
        );
        let reader_child = child.clone();
        let reader_process_id = process_id.clone();
        let reader_guard = host_guard.clone();
        let reader_tail = stderr_tail.clone();
        let frame_limit = if harness == Some("deepseek") {
            super::deepseek_frame::WIRE_LIMIT
        } else {
            MAX_ACP_FRAME
        };
        tokio::spawn(async move {
            let reason = match read_loop(
                stdout,
                reader_state.clone(),
                updates_tx,
                req_tx,
                frame_limit,
            )
            .await
            {
                Ok(()) => {
                    // An adapter that cannot start (no Node, a crash) closes stdout as
                    // it exits; name the exit and its last stderr instead of only this.
                    let status = settle_exit(&reader_child).await;
                    exit_reason("ACP stdout closed", status, &reader_tail)
                }
                Err(err) => {
                    tracing::warn!(error = %err, "ACP reader exited");
                    format!("ACP reader failed: {err}")
                }
            };
            close_rpc_state(&reader_state, reason).await;
            stop_transport(reader_child, reader_guard, reader_process_id).await;
        });
        Ok((
            Self {
                host_guard,
                context_inspection: extra_env
                    .iter()
                    .any(|(k, v)| *k == "POCKYMOE_CONTEXT_INSPECTION" && v == "1"),
                context_trace_root,
                cli_env,
                profile,
                id: process_id,
                started_at: pockymoe_protocol::now_rfc3339(),
                pid,
                stdin: Mutex::new(stdin),
                write_timeout: ACP_WRITE_TIMEOUT,
                child,
                state,
                next_id: AtomicI64::new(1),
            },
            updates_rx,
            req_rx,
        ))
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        self.request_with_timeout(method, params, timeout_for_method(method))
            .await
    }

    /// Writes the request before returning its owned response future. The active
    /// turn can then own completion without blocking an input-delivery endpoint.
    pub async fn begin_request(
        &self,
        method: &str,
        params: Value,
    ) -> Result<futures_util::future::BoxFuture<'static, Result<Value>>> {
        self.begin_request_with_timeout(method, params, timeout_for_method(method))
            .await
    }

    /// `begin_request` that also returns the request's id, for a method the
    /// harness can cancel by id (Codex `thread/sample/cancel`).
    pub async fn begin_request_with_id(
        &self,
        method: &str,
        params: Value,
    ) -> Result<(i64, futures_util::future::BoxFuture<'static, Result<Value>>)> {
        self.begin_numbered_request(method, params, timeout_for_method(method))
            .await
    }

    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        wait: Option<Duration>,
    ) -> Result<Value> {
        self.begin_request_with_timeout(method, params, wait)
            .await?
            .await
    }

    async fn begin_request_with_timeout(
        &self,
        method: &str,
        params: Value,
        wait: Option<Duration>,
    ) -> Result<futures_util::future::BoxFuture<'static, Result<Value>>> {
        Ok(self.begin_numbered_request(method, params, wait).await?.1)
    }

    async fn begin_numbered_request(
        &self,
        method: &str,
        params: Value,
        wait: Option<Duration>,
    ) -> Result<(i64, futures_util::future::BoxFuture<'static, Result<Value>>)> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.state.lock().await;
            if let Some(reason) = &state.closed_reason {
                return Err(anyhow!(reason.clone()));
            }
            state.pending.insert(
                id,
                Pending {
                    tx,
                    replay: super::replay::pending(method, &params),
                },
            );
        }
        let mut guard = PendingGuard {
            id,
            state: self.state.clone(),
            armed: true,
        };
        if let Err(err) = self
            .send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await
        {
            guard.remove().await;
            return Err(err);
        }
        let method = method.to_owned();
        Ok((
            id,
            Box::pin(async move {
                let result = if let Some(wait) = wait {
                    match timeout(wait, rx).await {
                        Ok(result) => result,
                        Err(_) => {
                            guard.remove().await;
                            return Err(
                                Unconfirmed(format!("ACP request timeout ({method})")).into()
                            );
                        }
                    }
                } else {
                    rx.await
                };
                guard.disarm();
                result.map_err(|_| Unconfirmed("ACP request dropped".into()))?
            }),
        ))
    }

    pub async fn respond(&self, id: i64, result: Value) -> Result<()> {
        let id = self.state.lock().await.outgoing_id(id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            .await
    }

    pub async fn respond_error(&self, id: i64, message: &str) -> Result<()> {
        let id = self.state.lock().await.outgoing_id(id);
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32000, "message": message }
        }))
        .await
    }

    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await
    }

    /// Write one whole frame within `write_timeout`, lock wait included. Waiting
    /// for the lock writes nothing, so missing the deadline there only fails
    /// this call (the writer holding the lock meets its own deadline). Once
    /// bytes may be on the pipe, a timeout or error leaves the stream unframed:
    /// close the connection and stop the process instead of reusing it.
    async fn send(&self, value: &Value) -> Result<()> {
        let mut body = serde_json::to_vec(value)?;
        body.push(b'\n');
        let deadline = Instant::now() + self.write_timeout;
        let Ok(mut stdin) = timeout_at(deadline, self.stdin.lock()).await else {
            return Err(anyhow!("ACP write timeout (stdin busy)"));
        };
        if let Some(reason) = &self.state.lock().await.closed_reason {
            return Err(anyhow!(reason.clone()));
        }
        let reason = match timeout_at(deadline, write_frame(&mut stdin, &body)).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(err)) => format!("ACP write failed: {err}"),
            Err(_) => "ACP write timeout (adapter stopped reading stdin)".to_string(),
        };
        drop(stdin);
        tracing::warn!(process = %self.id, "{reason}; closing the ACP connection");
        close_rpc_state(&self.state, reason.clone()).await;
        tokio::spawn(stop_transport(
            self.child.clone(),
            self.host_guard.clone(),
            self.id.clone(),
        ));
        Err(Unconfirmed(reason).into())
    }

    /// Whether the process has exited. It never waits: the exit is published
    /// by the task that owns the process as soon as it happens.
    pub async fn exited(&self) -> Result<bool> {
        match self.child.exited() {
            None => Ok(false),
            Some(Exit::Status(_)) => Ok(true),
            Some(Exit::Unknown(err)) => Err(anyhow!(err)),
        }
    }

    /// Resolves when the process exits (an error when waiting for it failed).
    pub(crate) async fn wait_exit(&self) -> Result<()> {
        match self.child.exit().await {
            Some(Exit::Status(_)) => Ok(()),
            Some(Exit::Unknown(err)) => Err(anyhow!(err)),
            // The owner stopped without an exit: the runtime is shutting down.
            None => std::future::pending().await,
        }
    }
}

async fn write_frame(stdin: &mut ChildStdin, body: &[u8]) -> std::io::Result<()> {
    stdin.write_all(body).await?;
    stdin.flush().await
}

/// Stop a process whose connection has closed (reader EOF or a failed write).
async fn stop_transport(
    child: ChildControl,
    guard: Option<crate::execution::host_process::HostProcessContext>,
    process_id: String,
) {
    if let Some(guard) = guard {
        let _ = guard.quiesce_process(&process_id).await;
        return;
    }
    drop(child.send(Stop::Tree));
    drop(child.send(Stop::Root));
}

async fn read_loop(
    stdout: tokio::process::ChildStdout,
    state: Arc<Mutex<RpcState>>,
    updates: mpsc::Sender<Value>,
    requests: mpsc::Sender<(i64, String, Value)>,
    frame_limit: usize,
) -> Result<()> {
    let mut reader = BufReader::new(stdout);
    while let Some(frame) = read_frame(&mut reader, frame_limit).await? {
        if frame.len() > MAX_ACP_FRAME {
            let messages =
                tokio::task::spawn_blocking(move || super::deepseek_frame::decode(&frame))
                    .await??;
            for message in messages {
                dispatch(message, &state, &updates, &requests).await?;
            }
        } else {
            let message = super::form_order::parse(&frame)?;
            drop(frame);
            dispatch(message, &state, &updates, &requests).await?;
        }
    }
    Ok(())
}
const MAX_ACP_FRAME: usize = 4 * 1024 * 1024;
async fn read_frame<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut *reader)
            .take((limit + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            return Ok(None);
        }
        ensure!(
            n <= limit,
            "ACP frame exceeds transport limit ({limit} bytes, newline framing)"
        );
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        const CONTENT_LENGTH: &[u8] = b"content-length:";
        if line
            .get(..CONTENT_LENGTH.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(CONTENT_LENGTH))
        {
            ensure!(n <= 16384, "ACP headers exceed transport limit");
            let text = std::str::from_utf8(&line)?;
            let len: usize = text
                .split_once(':')
                .and_then(|(_, v)| v.trim().parse().ok())
                .context("invalid ACP Content-Length")?;
            ensure!(
                len > 0 && len <= limit,
                "ACP frame exceeds transport limit (Content-Length: {len}, limit: {limit} bytes)"
            );
            let mut total = 0;
            loop {
                line.clear();
                let n = (&mut *reader)
                    .take(16385)
                    .read_until(b'\n', &mut line)
                    .await?;
                total += n;
                ensure!(
                    n > 0 && total <= 16384,
                    "ACP headers exceed transport limit"
                );
                if line.iter().all(|b| b.is_ascii_whitespace()) {
                    break;
                }
            }
            line.clear();
            let received = reader.take(len as u64).read_to_end(&mut line).await?;
            ensure!(received == len, "unexpected EOF in ACP frame");
        }
        return Ok(Some(line));
    }
}

async fn dispatch(
    msg: Value,
    state: &Arc<Mutex<RpcState>>,
    updates: &mpsc::Sender<Value>,
    requests: &mpsc::Sender<(i64, String, Value)>,
) -> Result<()> {
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    // A request from the agent: any JSON-RPC id (number or string).
    if let (Some(id), false) = (msg.get("id").filter(|id| !id.is_null()), method.is_empty()) {
        let id = state.lock().await.incoming_id(id);
        requests
            .try_send((
                id,
                method.to_string(),
                msg.get("params").cloned().unwrap_or(json!({})),
            ))
            .map_err(|_| anyhow!("ACP callback queue exceeds transport limit"))?;
        return Ok(());
    }
    // A response to one of our requests: we only ever send integer ids.
    if let Some(id) = msg.get("id").and_then(Value::as_i64) {
        if let Some(pending) = state.lock().await.pending.remove(&id) {
            if let Some(error) = msg.get("error") {
                let _ = pending.tx.send(Err(anyhow!("{error}")));
            } else {
                let _ = pending
                    .tx
                    .send(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
            }
        }
        return Ok(());
    }
    // Direct app-server notifications share this bounded transport: the ones
    // native Codex maps (see native/codex/mapping.rs), not the whole firehose.
    if method == "session/update"
        || method.starts_with('_')
        || method.starts_with("thread/")
        || method.starts_with("turn/")
        || method.starts_with("item/")
        || method.starts_with("account/")
        || method.starts_with("hook/")
        || method.starts_with("serverRequest/")
        || method.starts_with("mcpServer/startupStatus/")
        || matches!(
            method,
            "error" | "warning" | "configWarning" | "deprecationNotice" | "model/rerouted"
        )
    {
        let mut params = msg.get("params").cloned().unwrap_or(json!({}));
        let Some(object) = params.as_object_mut() else {
            return Ok(());
        };
        object.insert("_remoteMethod".into(), json!(method));
        ensure!(
            serde_json::to_vec(&params)?.len() <= MAX_ACP_FRAME,
            "ACP update exceeds transport limit"
        );
        if method == "session/update"
            && matches!(
                params["update"]["sessionUpdate"].as_str(),
                Some("agent_message_chunk" | "user_message_chunk")
            )
        {
            for pending in state.lock().await.pending.values() {
                if let Some(replay) = &pending.replay {
                    replay.record(&params);
                }
            }
        }
        // Normal streaming bursts can fill this bounded queue while the mux
        // handles session state. Apply backpressure without dropping updates or
        // killing a healthy harness. The frame cap and queue capacity still
        // bound memory; callbacks retain their separate concurrency limit.
        updates
            .send(params)
            .await
            .map_err(|_| anyhow!("ACP update receiver closed"))?;
    }
    Ok(())
}

async fn close_rpc_state(state: &Arc<Mutex<RpcState>>, reason: String) {
    let pending = {
        let mut state = state.lock().await;
        if state.closed_reason.is_none() {
            state.closed_reason = Some(reason.clone());
        }
        std::mem::take(&mut state.pending)
    };
    for (_, pending) in pending {
        let _ = pending.tx.send(Err(Unconfirmed(reason.clone()).into()));
    }
}

/// The last few lines an ACP process wrote to stderr, for the error shown when
/// it stops before answering.
#[derive(Default)]
struct StderrTail(Vec<u8>);

impl StderrTail {
    const KEEP: usize = 2048;

    fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
        if self.0.len() > Self::KEEP {
            let cut = self.0.len() - Self::KEEP;
            self.0.drain(..cut);
        }
    }

    fn summary(&self) -> Option<String> {
        let text = String::from_utf8_lossy(&self.0);
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.trim().is_empty())
            .collect();
        let start = lines.len().saturating_sub(5);
        let joined = lines[start..].join(" | ");
        if joined.is_empty() {
            return None;
        }
        let mut chars = joined.chars();
        let short: String = chars.by_ref().take(600).collect();
        Some(if chars.next().is_some() {
            format!("{short}…")
        } else {
            short
        })
    }
}

/// Wait briefly for a process whose stdout closed to report its exit.
async fn settle_exit(child: &ChildControl) -> Option<std::process::ExitStatus> {
    let Ok(Some(Exit::Status(status))) = timeout(Duration::from_secs(1), child.exit()).await else {
        return None;
    };
    // Let the stderr reader take the last bytes the process wrote.
    tokio::time::sleep(Duration::from_millis(50)).await;
    Some(status)
}

fn exit_reason(
    head: &str,
    status: Option<std::process::ExitStatus>,
    tail: &std::sync::Mutex<StderrTail>,
) -> String {
    let mut reason = head.to_string();
    if let Some(status) = status {
        reason.push_str(&format!(" (process exited, {status})"));
    }
    if let Some(stderr) = tail.lock().unwrap().summary() {
        reason.push_str(&format!(": {stderr}"));
    }
    reason
}

/// Removes a per-process trace directory: only `<inspection>/traces/<uuid>`.
/// Nothing reads a trace after its process ends, and a harness that keeps
/// failing to start would otherwise leave one directory per attempt.
fn remove_context_trace(root: &std::path::Path) {
    if root
        .file_name()
        .and_then(|v| v.to_str())
        .is_some_and(|v| uuid::Uuid::parse_str(v).is_ok())
        && root
            .parent()
            .and_then(|p| p.file_name())
            .is_some_and(|v| v == "traces")
    {
        let _ = std::fs::remove_dir_all(root);
    }
}

/// Removes every per-process trace directory under `<inspection>/traces` when
/// the Supervisor starts. A trace outlives its process when the Supervisor is
/// killed or crashes, and earlier versions left many behind (one for every
/// failed harness start and every native Codex process). At this point the
/// Supervisor owns its database, so no other Supervisor reads these traces,
/// and it has started no harness; nothing reads a trace after its process
/// ends. The folder is moved aside in one rename, so a harness started next
/// gets a fresh one, and deleted on a background thread: an old device may
/// hold tens of thousands of them.
pub(crate) fn discard_context_traces(root: &std::path::Path) {
    let traces = root.join("traces");
    let moved = std::fs::symlink_metadata(&traces).is_ok_and(|meta| meta.is_dir())
        && std::fs::rename(
            &traces,
            root.join(format!(".trash-traces-{}", uuid::Uuid::new_v4())),
        )
        .is_ok();
    let leftover = crate::disk_cleanup::child_dirs(root).iter().any(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(".trash-"))
    });
    if !leftover {
        return;
    }
    if moved {
        tracing::info!(path = %traces.display(), "removing context traces of earlier harness processes");
    }
    let root = root.to_path_buf();
    // A failed removal leaves a `.trash-*` folder that the next start retries.
    let _ = std::thread::Builder::new()
        .name("context-trace-cleanup".into())
        .spawn(move || crate::disk_cleanup::sweep_trash(&root));
}

/// How a harness root process ended, as the task that owns it saw it.
#[derive(Clone, Debug)]
enum Exit {
    Status(std::process::ExitStatus),
    /// Waiting for it failed; whether it still runs is unknown.
    Unknown(String),
}

/// A signal for the root process, sent by the task that owns it.
enum Stop {
    /// SIGTERM to its process group (Windows: end the tree at once).
    Tree,
    /// SIGKILL to the root itself.
    Root,
}

type StopRequest = (Stop, oneshot::Sender<std::io::Result<()>>);

/// The harness root process. One task owns the `Child`: it waits for the exit
/// (tokio waits on a pidfd or SIGCHLD, so nothing polls), publishes it here and
/// sends every signal. Only it reaps the process, so no signal can reach
/// another process that inherited a reaped PID.
#[derive(Clone)]
struct ChildControl {
    stops: mpsc::UnboundedSender<StopRequest>,
    exit: watch::Receiver<Option<Exit>>,
}

impl ChildControl {
    /// The exit, when it has happened.
    fn exited(&self) -> Option<Exit> {
        self.exit.borrow().clone()
    }

    /// Waits for the exit. `None` when the owner stopped without one, which
    /// happens only as the runtime shuts down.
    async fn exit(&self) -> Option<Exit> {
        let mut exit = self.exit.clone();
        let exited = exit.wait_for(Option::is_some).await.ok()?;
        exited.clone()
    }

    /// Asks the owner to signal the process, without waiting for it.
    fn send(&self, stop: Stop) -> oneshot::Receiver<std::io::Result<()>> {
        let (tx, rx) = oneshot::channel();
        let _ = self.stops.send((stop, tx));
        rx
    }

    /// Signals the process and returns the signal's result. A process that
    /// has exited is left alone (`Ok`).
    async fn stop(&self, stop: Stop) -> std::io::Result<()> {
        self.send(stop).await.unwrap_or(Ok(()))
    }
}

/// Signals the process tree if the runtime drops the owner before the process
/// ended, as `AcpProcess`'s own drop would have.
struct OwnedChild {
    child: Child,
    stop_tree_on_drop: bool,
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        // `id()` is `None` once the process has been reaped.
        if self.stop_tree_on_drop && self.child.id().is_some() {
            terminate_tree(&self.child);
        }
    }
}

fn spawn_exit_monitor(
    child: Child,
    stop_tree_on_drop: bool,
    state: Arc<Mutex<RpcState>>,
    stderr_tail: Arc<std::sync::Mutex<StderrTail>>,
    context_trace_root: Option<std::path::PathBuf>,
) -> ChildControl {
    let (stops_tx, mut stops) = mpsc::unbounded_channel::<StopRequest>();
    let (exit_tx, exit) = watch::channel(None);
    tokio::spawn(async move {
        let mut owned = OwnedChild {
            child,
            stop_tree_on_drop,
        };
        let mut asking = true;
        let exit = loop {
            tokio::select! {
                status = owned.child.wait() => break match status {
                    Ok(status) => Exit::Status(status),
                    Err(err) => Exit::Unknown(err.to_string()),
                },
                stop = stops.recv(), if asking => match stop {
                    Some((Stop::Tree, reply)) => {
                        terminate_tree(&owned.child);
                        let _ = reply.send(Ok(()));
                    }
                    Some((Stop::Root, reply)) => {
                        let _ = reply.send(owned.child.start_kill());
                    }
                    // Every handle is gone; the process still gets reaped here.
                    None => asking = false,
                },
            }
        };
        // Signals asked for from now on have nothing to reach.
        drop(stops);
        let _ = exit_tx.send(Some(exit.clone()));
        match exit {
            Exit::Status(status) => {
                // Let the reader dispatch any response already buffered before the exit.
                tokio::time::sleep(Duration::from_millis(100)).await;
                let head = format!("ACP process exited ({status})");
                close_rpc_state(&state, exit_reason(&head, None, &stderr_tail)).await;
                // An exit nobody asked for leaves no shutdown to clean up after it.
                if let Some(root) = &context_trace_root {
                    remove_context_trace(root);
                }
            }
            Exit::Unknown(err) => {
                close_rpc_state(&state, format!("failed to inspect ACP process: {err}")).await
            }
        }
    });
    ChildControl {
        stops: stops_tx,
        exit,
    }
}

fn terminate_tree(child: &Child) {
    let Some(pid) = child.id() else { return };
    #[cfg(unix)]
    // Each ACP process is started in its own process group. This also closes
    // an adapter-owned app-server; no other harness or desktop app is targeted.
    unsafe {
        libc::kill(-(pid as i32), libc::SIGTERM);
    }
    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("taskkill.exe");
        crate::child_process::hide_std(&mut cmd);
        let _ = cmd
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        self.cleanup_context_trace();
        // Dropping stdin closes the guardian transport; it must survive long
        // enough to reap descendants and write its receipt, not receive SIGKILL.
        if self.host_guard.is_some() {
            return;
        }
        drop(self.child.send(Stop::Tree));
        drop(self.child.send(Stop::Root));
    }
}

/// Control RPCs (initialize, session/new, set_mode, …) stay bounded.
/// `session/prompt` is the live agent turn and can run for many minutes, matching
/// the TypeScript ACP adapter which does not time out `session/prompt`.
pub(crate) fn timeout_for_method(method: &str) -> Option<Duration> {
    match method {
        "session/prompt" => None,
        _ => Some(Duration::from_secs(180)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_per_process_trace_directory_is_removed() {
        let root = tempfile::tempdir().unwrap();
        let traces = root.path().join("traces");
        let owned = traces.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(owned.join("rollout")).unwrap();
        let other = traces.join("keep");
        std::fs::create_dir_all(&other).unwrap();
        let outside = root.path().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&outside).unwrap();
        for path in [&owned, &other, &outside] {
            remove_context_trace(path);
        }
        assert!(!owned.exists());
        assert!(other.exists() && outside.exists());
    }

    #[test]
    fn traces_left_by_earlier_processes_are_discarded_at_startup() {
        let root = tempfile::tempdir().unwrap();
        let traces = root.path().join("traces");
        for _ in 0..3 {
            std::fs::create_dir_all(
                traces
                    .join(uuid::Uuid::new_v4().to_string())
                    .join("rollout"),
            )
            .unwrap();
        }
        let bridge = root.path().join("bridge");
        std::fs::create_dir_all(&bridge).unwrap();
        // A removal an earlier start did not finish.
        std::fs::create_dir_all(root.path().join(".trash-traces-old/x")).unwrap();
        discard_context_traces(root.path());
        // Moved aside at once: a harness started now gets an empty folder.
        assert!(!traces.exists());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::fs::read_dir(root.path()).unwrap().count() > 1 {
            assert!(std::time::Instant::now() < deadline, "trash not removed");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(bridge.is_dir());
        // Nothing to do on a clean start, and no folder is created.
        discard_context_traces(root.path());
        assert!(!traces.exists() && bridge.is_dir());
    }

    #[tokio::test]
    async fn dsh_length_framing_preserves_the_following_response_and_enforces_its_ceiling() {
        use super::super::deepseek_frame::{decode, WIRE_LIMIT};

        let update = json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":"source", "update":{"sessionUpdate":"tool_call_update",
                "toolCallId":"read", "status":"failed", "content":[
                    {"type":"content","content":{"type":"text","text":"x".repeat(MAX_ACP_FRAME)}},
                    {"type":"content","content":{"type":"text","text":"permission denied"}}
                ]}
        }})
        .to_string();
        let wire = format!(
            "Content-Length: {}\r\n\r\n{update}{{\"id\":42,\"result\":{{}}}}\n",
            update.len()
        );
        let mut reader = BufReader::new(wire.as_bytes());
        let frame = read_frame(&mut reader, WIRE_LIMIT).await.unwrap().unwrap();
        let messages = decode(&frame).unwrap();
        assert_eq!(messages.len(), 1);
        let tool = &messages[0]["params"]["update"];
        assert_eq!(tool["status"], "failed");
        assert_eq!(tool["toolCallId"], "read");
        let preview = tool["content"][0]["content"]["text"].as_str().unwrap();
        assert!(preview.contains("omitted") && preview.contains("permission denied"));
        assert!(preview.len() < 1024);
        let reply = read_frame(&mut reader, WIRE_LIMIT).await.unwrap().unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).unwrap(),
            json!({"id":42,"result":{}})
        );

        let header = format!("Content-Length: {}\r\n\r\n", WIRE_LIMIT + 1);
        let mut reader = BufReader::new(header.as_bytes());
        let error = read_frame(&mut reader, WIRE_LIMIT).await.unwrap_err();
        assert!(error.to_string().contains("transport limit"));
    }

    #[tokio::test]
    async fn transport_rejects_oversized_lengths_and_lines_before_dispatch() {
        for bytes in [
            b"Content-Length: 999999999999999\r\n\r\n".to_vec(),
            vec![b'x'; MAX_ACP_FRAME + 1],
            [b"Content-Length: 2\r\n".as_slice(), &vec![b'x'; 16385]].concat(),
        ] {
            let mut reader = BufReader::new(bytes.as_slice());
            let error = read_frame(&mut reader, MAX_ACP_FRAME).await.unwrap_err();
            assert!(error.to_string().contains("transport limit"));
        }
        for bytes in [
            b"{\"result\":42}\n".to_vec(),
            b"Content-Length: 13\r\nContent-Type: application/json\r\n\r\n{\"result\":42}".to_vec(),
        ] {
            let mut reader = BufReader::new(bytes.as_slice());
            let frame = read_frame(&mut reader, MAX_ACP_FRAME)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&frame).unwrap(),
                json!({"result":42})
            );
            assert_eq!(read_frame(&mut reader, MAX_ACP_FRAME).await.unwrap(), None);
        }
    }

    #[tokio::test]
    async fn app_server_notifications_native_codex_maps_reach_it_and_others_do_not() {
        let state = Arc::new(Mutex::new(RpcState::default()));
        let (updates, mut received) = mpsc::channel(32);
        let (requests, _) = mpsc::channel(4);
        let methods = [
            "warning",
            "configWarning",
            "deprecationNotice",
            "model/rerouted",
            "hook/completed",
            "serverRequest/resolved",
            "mcpServer/startupStatus/updated",
            "remoteControl/status/changed",
            "fs/changed",
        ];
        for method in methods {
            dispatch(
                json!({"method":method,"params":{"threadId":"t"}}),
                &state,
                &updates,
                &requests,
            )
            .await
            .unwrap();
        }
        let mut forwarded = vec![];
        while let Ok(update) = received.try_recv() {
            forwarded.push(update["_remoteMethod"].as_str().unwrap().to_owned());
        }
        assert_eq!(forwarded, methods[..7]);
    }

    #[tokio::test]
    async fn an_agent_request_with_a_string_id_is_delivered_and_answered_with_that_id() {
        // `agy acp` (Antigravity) sends `"id": "1"`; JSON-RPC 2.0 allows it.
        // Dropping it left the agent waiting for its permission answer forever.
        let state = Arc::new(Mutex::new(RpcState::default()));
        let (updates, _updates_rx) = mpsc::channel(4);
        let (requests, mut received) = mpsc::channel(4);
        for id in [json!("1"), json!(7), json!("abc"), json!(-3)] {
            dispatch(
                json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{"x":1}}),
                &state,
                &updates,
                &requests,
            )
            .await
            .unwrap();
        }
        let mut handles = vec![];
        while let Ok((id, method, params)) = received.try_recv() {
            assert_eq!(method, "session/request_permission");
            assert_eq!(params["x"], 1);
            handles.push(id);
        }
        assert_eq!(handles.len(), 4, "every request reaches the runtime");
        assert_eq!(handles[1], 7, "a plain integer id is passed through");
        let mut state = state.lock().await;
        assert_eq!(state.outgoing_id(handles[0]), json!("1"));
        assert_eq!(state.outgoing_id(handles[1]), json!(7));
        assert_eq!(state.outgoing_id(handles[2]), json!("abc"));
        assert_eq!(state.outgoing_id(handles[3]), json!(-3));
        assert_ne!(handles[0], handles[2], "each string id gets its own handle");
        // A handle is answered once and then forgotten.
        assert!(state.foreign_ids.is_empty());
    }

    #[tokio::test]
    async fn callback_flood_closes_transport_instead_of_allocating_without_bound() {
        let state = Arc::new(Mutex::new(RpcState::default()));
        let (updates, _updates_rx) = mpsc::channel(1);
        let (requests, _requests_rx) = mpsc::channel(1);
        dispatch(
            json!({"id":1,"method":"fs/read_text_file"}),
            &state,
            &updates,
            &requests,
        )
        .await
        .unwrap();
        let error = dispatch(
            json!({"id":2,"method":"fs/read_text_file"}),
            &state,
            &updates,
            &requests,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("callback queue"));
        let error = dispatch(
            json!({"method":"session/update","params":{"text":"x".repeat(MAX_ACP_FRAME)}}),
            &state,
            &updates,
            &requests,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("update exceeds"));
    }
    #[tokio::test]
    async fn streaming_burst_waits_for_capacity_and_preserves_order() {
        let state = Arc::new(Mutex::new(RpcState::default()));
        let (updates, mut updates_rx) = mpsc::channel(16);
        let (requests, _requests_rx) = mpsc::channel(16);
        let producer = tokio::spawn(async move {
            for index in 0..128 {
                dispatch(
                    json!({"method":"session/update","params":{"index":index}}),
                    &state,
                    &updates,
                    &requests,
                )
                .await
                .unwrap();
            }
            // A large legitimate tool result must use the same frame budget.
            dispatch(
                json!({"method":"_claude/sdkMessage","params":{"text":"x".repeat(300*1024)}}),
                &state,
                &updates,
                &requests,
            )
            .await
            .unwrap();
        });
        while updates_rx.len() < 16 {
            tokio::task::yield_now().await;
        }
        assert!(!producer.is_finished());
        for index in 0..128 {
            let update = tokio::time::timeout(Duration::from_secs(5), updates_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(update["index"], index);
        }
        let update = updates_rx.recv().await.unwrap();
        assert_eq!(update["text"].as_str().unwrap().len(), 300 * 1024);
        producer.await.unwrap();
    }

    #[tokio::test]
    async fn update_receiver_closure_unblocks_reader() {
        let state = Arc::new(Mutex::new(RpcState::default()));
        let (updates, updates_rx) = mpsc::channel(1);
        let (requests, _requests_rx) = mpsc::channel(1);
        drop(updates_rx);
        let error = dispatch(
            json!({"method":"session/update","params":{}}),
            &state,
            &updates,
            &requests,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("receiver closed"));
    }

    #[test]
    fn spawn_command_preserves_structured_windows_arguments() {
        let args = [
            r"C:\User Name\node\npm.cmd",
            "install",
            "--prefix",
            r"C:\User Name\O'Brien & tools\",
            "@agentclientprotocol/codex-acp@latest",
        ];
        let parsed = parse_spawn_command(&shell_words::join(args)).unwrap();
        assert_eq!(parsed.program, args[0]);
        assert_eq!(parsed.args, args[1..]);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_batch_harness_preserves_paths_and_reports_update_errors() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Node Tools & adapter's");
        std::fs::create_dir_all(&folder).unwrap();
        let script = folder.join("npm.cmd");
        std::fs::write(&script, "@echo off\r\necho [%~1]\r\necho \"%~2\"\r\n").unwrap();
        let prefix = folder.join("private prefix").to_string_lossy().into_owned();
        let parsed = parse_spawn_command(&shell_words::join([
            script.to_str().unwrap(),
            "--prefix",
            &prefix,
        ]))
        .unwrap();
        assert_eq!(
            std::path::Path::new(&parsed.program).extension().unwrap(),
            "cmd"
        );
        let output =
            crate::management::output(std::path::Path::new(&parsed.program), &parsed.args, 10)
                .await
                .unwrap();
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            ["[--prefix]", &format!("\"{prefix}\"")]
        );
        std::fs::write(
            &script,
            "@echo off\r\necho fixture-update-failure 1>&2\r\nexit /b 7\r\n",
        )
        .unwrap();
        let error = crate::management::output(&script, &[], 10)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("fixture-update-failure"));
        // The same path launches ACP/adapter processes, not just update commands.
        std::fs::write(&script, "@echo off\r\nset /p request=\r\necho {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocolVersion\":1}}\r\nset /p request=\r\n").unwrap();
        let (process, _, _) = AcpProcess::spawn(
            &shell_words::quote(script.to_str().unwrap()),
            root.path().to_str().unwrap(),
            &[],
        )
        .await
        .unwrap();
        let result = process
            .request_with_timeout("initialize", json!({}), Some(Duration::from_secs(5)))
            .await
            .unwrap();
        assert_eq!(result["protocolVersion"], 1);
        process.shutdown().await.unwrap();
    }

    fn python_command(script: &std::path::Path) -> String {
        static PYTHON: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        let python = PYTHON.get_or_init(|| {
            ["python3", "python"]
                .into_iter()
                .filter_map(|candidate| which::which(candidate).ok())
                .find(|candidate| {
                    std::process::Command::new(candidate)
                        .args(["-c", "import sys; sys.exit(0)"])
                        .status()
                        .is_ok_and(|status| status.success())
                })
                .expect("Python is required for ACP RPC tests")
        });
        format!(r#""{}" "{}""#, python.display(), script.display())
    }

    #[tokio::test]
    async fn bounded_request_times_out_and_clears_pending() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = dir.join("hang.py");
        std::fs::write(&script, "import time\ntime.sleep(30)\n").unwrap();
        let (process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.to_str().unwrap(), &[])
                .await
                .expect("spawn hanging process");
        let started = std::time::Instant::now();
        let err = process
            .request_with_timeout("initialize", json!({}), Some(Duration::from_millis(80)))
            .await
            .expect_err("initialize should time out");
        assert!(err.to_string().contains("timeout"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(process.state.lock().await.pending.is_empty());
    }

    #[tokio::test]
    async fn reader_eof_fails_all_pending_requests_and_closes_the_connection() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = dir.join("exit_after_request.py");
        std::fs::write(
            &script,
            "import sys\nsys.stdin.readline()\nsys.stdin.readline()\n",
        )
        .unwrap();
        let (process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.to_str().unwrap(), &[])
                .await
                .expect("spawn exiting process");

        let (first, second) = timeout(Duration::from_secs(2), async {
            tokio::join!(
                process.request("session/prompt", json!({ "sequence": 1 })),
                process.request("session/prompt", json!({ "sequence": 2 })),
            )
        })
        .await
        .expect("reader EOF should settle every unbounded prompt request");
        for result in [first, second] {
            let error = result.expect_err("reader EOF must fail pending requests");
            assert!(error.to_string().contains("stdout closed"), "{error:#}");
        }
        let state = process.state.lock().await;
        assert!(state.pending.is_empty());
        assert!(
            state
                .closed_reason
                .as_deref()
                .is_some_and(|reason| reason.starts_with("ACP stdout closed")),
            "{:?}",
            state.closed_reason
        );
        drop(state);

        let next_error = process
            .request("initialize", json!({}))
            .await
            .expect_err("requests after EOF must fail immediately");
        assert!(next_error.to_string().contains("stdout closed"));
    }

    #[tokio::test]
    async fn an_adapter_that_cannot_start_reports_its_exit_and_stderr() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = dir.join("no_node.py");
        std::fs::write(
            &script,
            "import sys\nsys.stderr.write('starting\\nenv: node: No such file or directory\\n')\nsys.stderr.flush()\nsys.exit(127)\n",
        )
        .unwrap();
        let (process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.to_str().unwrap(), &[])
                .await
                .expect("spawn exiting process");
        let error = timeout(
            Duration::from_secs(5),
            process.request("initialize", json!({})),
        )
        .await
        .expect("an exited adapter must fail the request")
        .expect_err("initialize must fail");
        let text = format!("{error:#}");
        assert!(text.contains("127"), "{text}");
        assert!(
            text.contains("env: node: No such file or directory"),
            "{text}"
        );
        // The runtime's "is this session loaded" check reads this without waiting.
        assert!(process.connection_closed_now());
        assert!(!process.connection_open().await);
    }

    #[tokio::test]
    async fn an_exit_is_reported_when_it_happens_and_needs_no_stopping() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("exit_on_input.py");
        std::fs::write(&script, "import sys\nsys.stdin.readline()\nsys.exit(3)\n").unwrap();
        let (process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.path().to_str().unwrap(), &[])
                .await
                .expect("spawn process");
        assert!(!process.exited().await.unwrap());
        assert!(process.connection_open().await);
        let started = std::time::Instant::now();
        process.notify("exit", json!({})).await.unwrap();
        timeout(Duration::from_secs(5), process.wait_exit())
            .await
            .expect("the exit is reported without anyone asking")
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(process.exited().await.unwrap());
        assert!(!process.connection_open().await);
        // Nothing is left to signal: stopping an exited process just succeeds.
        timeout(Duration::from_secs(2), process.shutdown())
            .await
            .unwrap()
            .unwrap();
        timeout(
            Duration::from_secs(2),
            process.terminate(Duration::from_secs(1)),
        )
        .await
        .unwrap()
        .unwrap();
    }

    /// Whether `pid` has ended (gone, or a zombie no one has reaped yet).
    #[cfg(target_os = "linux")]
    fn ended(pid: u32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
        })
    }

    #[cfg(target_os = "linux")]
    async fn until_ended(pid: u32) -> bool {
        timeout(Duration::from_secs(5), async {
            while !ended(pid) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .is_ok()
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminate_kills_a_tree_that_ignores_sigterm_after_the_grace() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("stubborn.py");
        // The tool inherits the ignored SIGTERM, as a stubborn tool would.
        std::fs::write(
            &script,
            "import json, signal, subprocess, sys, time\n\
             signal.signal(signal.SIGTERM, signal.SIG_IGN)\n\
             tool = subprocess.Popen(['sleep', '30'])\n\
             print(json.dumps({'method': '_tool', 'params': {'pid': tool.pid}}), flush=True)\n\
             time.sleep(30)\n",
        )
        .unwrap();
        let (process, mut updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.path().to_str().unwrap(), &[])
                .await
                .expect("spawn process");
        let root = process.pid.unwrap();
        let tool = timeout(Duration::from_secs(5), updates.recv())
            .await
            .unwrap()
            .unwrap()["pid"]
            .as_u64()
            .unwrap() as u32;
        let started = std::time::Instant::now();
        timeout(
            Duration::from_secs(5),
            process.terminate(Duration::from_millis(200)),
        )
        .await
        .expect("terminate ends after its grace")
        .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert!(process.exited().await.unwrap());
        assert!(until_ended(root).await, "the adapter was killed and reaped");
        assert!(until_ended(tool).await, "its tool was killed with it");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dropping_a_process_stops_and_reaps_it() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("hang.py");
        std::fs::write(&script, "import time\ntime.sleep(30)\n").unwrap();
        let (process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.path().to_str().unwrap(), &[])
                .await
                .expect("spawn process");
        let pid = process.pid.unwrap();
        assert!(!ended(pid));
        drop(process);
        // The owner reaps it, so not even a zombie remains.
        timeout(Duration::from_secs(5), async {
            while std::path::Path::new(&format!("/proc/{pid}")).exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("a dropped process is stopped and reaped");
    }

    #[tokio::test]
    async fn a_stalled_stdin_write_times_out_and_closes_the_connection() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = dir.join("never_reads.py");
        std::fs::write(&script, "import time\ntime.sleep(30)\n").unwrap();
        let (mut process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.to_str().unwrap(), &[])
                .await
                .expect("spawn process that never reads stdin");
        process.write_timeout = Duration::from_millis(300);
        let process = Arc::new(process);
        // Far larger than a pipe buffer, so the write blocks while holding stdin.
        let big = json!({ "text": "x".repeat(2 * 1024 * 1024) });
        let started = std::time::Instant::now();
        let (prompt, notice) = timeout(Duration::from_secs(5), async {
            tokio::join!(process.request("session/prompt", big), async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                process.notify("session/cancel", json!({})).await
            },)
        })
        .await
        .expect("a stalled write must not hang the prompt or the next writer");
        let error = prompt.expect_err("stalled prompt write must fail");
        assert!(error.to_string().contains("write timeout"), "{error:#}");
        notice.expect_err("a writer queued behind the stall must fail too");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(process.state.lock().await.pending.is_empty());
        assert!(!process.connection_open().await);
        // The half-written process is stopped so the runtime starts a new one.
        timeout(Duration::from_secs(5), async {
            while !process.exited().await.unwrap() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the stalled adapter should be stopped");
        let next = process
            .request("initialize", json!({}))
            .await
            .expect_err("a closed connection must not accept more frames");
        assert!(next.to_string().contains("write timeout"), "{next:#}");
    }

    #[tokio::test]
    async fn dropping_a_request_future_removes_its_pending_entry() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let script = dir.join("hang.py");
        std::fs::write(&script, "import time\ntime.sleep(30)\n").unwrap();
        let (process, _updates, _requests) =
            AcpProcess::spawn(&python_command(&script), dir.to_str().unwrap(), &[])
                .await
                .expect("spawn hanging process");
        let process = Arc::new(process);
        let request_process = process.clone();
        let request =
            tokio::spawn(async move { request_process.request("session/prompt", json!({})).await });

        timeout(Duration::from_secs(2), async {
            loop {
                if process.state.lock().await.pending.len() == 1 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("request should become pending");
        request.abort();
        let _ = request.await;
        timeout(Duration::from_secs(2), async {
            loop {
                if process.state.lock().await.pending.is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("dropping request future should clean its pending entry");
    }
}

// Include explicit command overrides as well as inherited variable names. This
// also makes tests deterministic without mutating the process environment.
pub(crate) fn clear_native_oauth_environment(cmd: &mut tokio::process::Command, harness: &str) {
    let names = std::env::vars_os()
        .map(|(key, _)| key)
        .chain(cmd.as_std().get_envs().map(|(key, _)| key.to_owned()))
        .collect::<Vec<_>>();
    for name in names {
        if name
            .to_str()
            .is_some_and(|key| crate::upstreams::native::provider_env(harness, key))
        {
            cmd.env_remove(name);
        }
    }
}
#[cfg(test)]
mod native_oauth_environment_tests {
    use super::*;
    #[test]
    fn native_oauth_clears_inherited_api_selectors_and_preserves_unrelated_flags() {
        let mut cmd = tokio::process::Command::new("unused");
        for key in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
            "ANTHROPIC_CUSTOM_HEADERS",
            "UNRELATED_FLAG",
            "CLAUDE_CODE_USE_COMMIT_ATTRIBUTION",
        ] {
            cmd.env(key, "fixture");
        }
        clear_native_oauth_environment(&mut cmd, "claude");
        let env: std::collections::BTreeMap<_, _> = cmd.as_std().get_envs().collect();
        for key in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_USE_BEDROCK",
            "ANTHROPIC_CUSTOM_HEADERS",
        ] {
            assert_eq!(env[std::ffi::OsStr::new(key)], None);
        }
        assert!(env[std::ffi::OsStr::new("UNRELATED_FLAG")].is_some());
        assert!(env[std::ffi::OsStr::new("CLAUDE_CODE_USE_COMMIT_ATTRIBUTION")].is_some());
    }
}
