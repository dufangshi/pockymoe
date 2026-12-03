use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, ensure, Context, Result};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::time::{timeout, timeout_at, Instant};

/// Deadline for one outgoing frame, including the wait for the shared stdin
/// lock. A live adapter that stops reading stdin would otherwise hold that lock
/// forever and stall every session that shares the process.
const ACP_WRITE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Pending {
    pub tx: oneshot::Sender<Result<Value>>,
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
    pub(crate) execution: Option<crate::execution::ExecutionContext>,
    pub(crate) context_inspection: bool,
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
    child: Arc<Mutex<Child>>,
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
        if self
            .execution
            .as_ref()
            .is_some_and(|c| c.checked().is_err())
        {
            return false;
        }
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
        if let Some(context) = &self.execution {
            let _ = context.kill(&self.id).await;
        }
        let mut child = self.child.lock().await;
        if child.try_wait()?.is_none() {
            terminate_tree(&child);
            if child.try_wait()?.is_none() {
                child.kill().await?;
            }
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
        if let Some(context) = &self.execution {
            let _ = context.kill(&self.id).await;
        }
        let mut child = self.child.lock().await;
        // A root reaped earlier may have freed its PID for another process group.
        let running = child.try_wait()?.is_none();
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
            terminate_tree(&child);
            #[cfg(unix)]
            crate::harness_processes::signal(&tree, libc::SIGTERM);
            let deadline = tokio::time::Instant::now() + grace;
            while child.try_wait()?.is_none() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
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
        if child.try_wait()?.is_none() {
            child.kill().await?;
        }
        self.cleanup_context_trace();
        Ok(())
    }

    fn cleanup_context_trace(&self) {
        if !self.context_inspection {
            return;
        }
        if let Some(root) = &self.context_trace_root {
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
        let execution = crate::execution::current();
        let profile = super::runtime::host_profile().map(|profile| {
            let env = crate::profile_launch::launch(&profile, harness);
            (profile.user_id, Arc::new(env))
        });
        let parsed = if execution.is_some() {
            let mut parts = shell_words::split(command)?;
            anyhow::ensure!(!parts.is_empty(), "empty command");
            ParsedCommand {
                program: parts.remove(0),
                args: parts,
            }
        } else {
            parse_spawn_command(command)?
        };
        let mut cmd = Command::new(&parsed.program);
        #[cfg(unix)]
        cmd.process_group(0);
        crate::child_process::hide_tokio(&mut cmd);
        cmd.env("PATH", super::catalog::child_path());
        cmd.args(&parsed.args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some((_, env)) = &profile {
            for (key, value) in &env.set {
                cmd.env(key, value);
            }
        }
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
            for key in &env.remove {
                cmd.env_remove(key);
            }
        }
        let cli_env = crate::interaction::launch_env();
        cmd.envs(cli_env.iter().cloned());
        let process_id = uuid::Uuid::new_v4().to_string();
        let mut child = if let Some(context) = &execution {
            let mut argv = vec![parsed.program.clone()];
            argv.extend(parsed.args.clone());
            let mut env = context.launch_env();
            // These are projected nonsecret settings and short-lived gateway capabilities.
            env.extend(extra_env.iter().map(|(k, v)| (k.to_string(), v.clone())));
            context
                .spawn(&crate::execution::RunRequest {
                    id: process_id.clone(),
                    argv,
                    cwd: cwd.into(),
                    env,
                    stdin_closed: false,
                })
                .await?
        } else {
            crate::execution::host_process::spawn(&mut cmd, &process_id, true, false)
                .await
                .with_context(|| format!("spawn ACP `{command}`"))?
        };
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
        let host_guard = execution
            .is_none()
            .then(crate::execution::host_process::enabled_context)
            .flatten();
        let pid = if execution.is_some() {
            None
        } else {
            child.id()
        };
        let child = Arc::new(Mutex::new(child));
        let reader_child = child.clone();
        let reader_execution = execution.clone();
        let reader_process_id = process_id.clone();
        let reader_guard = host_guard.clone();
        let reader_tail = stderr_tail.clone();
        tokio::spawn(async move {
            let reason = match read_loop(stdout, reader_state.clone(), updates_tx, req_tx).await {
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
            stop_transport(
                reader_child,
                reader_execution,
                reader_guard,
                reader_process_id,
            )
            .await;
        });
        spawn_exit_monitor(child.clone(), state.clone(), stderr_tail);
        Ok((
            Self {
                host_guard,
                context_inspection: extra_env
                    .iter()
                    .any(|(k, v)| *k == "POCKYMOE_CONTEXT_INSPECTION" && v == "1"),
                context_trace_root: extra_env
                    .iter()
                    .find(|(k, _)| *k == "CODEX_ROLLOUT_TRACE_ROOT")
                    .map(|(_, v)| v.into()),
                cli_env,
                profile,
                id: process_id,
                execution,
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
        if let Some(context) = &self.execution {
            context.checked()?;
        }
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
        if let Some(context) = &self.execution {
            context.checked()?;
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.state.lock().await;
            if let Some(reason) = &state.closed_reason {
                return Err(anyhow!(reason.clone()));
            }
            state.pending.insert(id, Pending { tx });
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
        Ok(Box::pin(async move {
            let result = if let Some(wait) = wait {
                match timeout(wait, rx).await {
                    Ok(result) => result,
                    Err(_) => {
                        guard.remove().await;
                        return Err(anyhow!("ACP request timeout ({method})"));
                    }
                }
            } else {
                rx.await
            };
            guard.disarm();
            result.map_err(|_| anyhow!("ACP request dropped"))?
        }))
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
        if let Some(context) = &self.execution {
            context.checked()?;
        }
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
            self.execution.clone(),
            self.host_guard.clone(),
            self.id.clone(),
        ));
        Err(anyhow!(reason))
    }

    pub async fn exited(&self) -> Result<bool> {
        Ok(self.child.lock().await.try_wait()?.is_some())
    }
}

async fn write_frame(stdin: &mut ChildStdin, body: &[u8]) -> std::io::Result<()> {
    stdin.write_all(body).await?;
    stdin.flush().await
}

/// Stop a process whose connection has closed (reader EOF or a failed write).
async fn stop_transport(
    child: Arc<Mutex<Child>>,
    execution: Option<crate::execution::ExecutionContext>,
    guard: Option<crate::execution::host_process::HostProcessContext>,
    process_id: String,
) {
    if let Some(context) = execution {
        let _ = context.kill(&process_id).await;
    }
    if let Some(guard) = guard {
        let _ = guard.quiesce_process(&process_id).await;
        return;
    }
    let mut child = child.lock().await;
    if child.try_wait().ok().flatten().is_none() {
        terminate_tree(&child);
        let _ = child.start_kill();
    }
}

async fn read_loop(
    stdout: tokio::process::ChildStdout,
    state: Arc<Mutex<RpcState>>,
    updates: mpsc::Sender<Value>,
    requests: mpsc::Sender<(i64, String, Value)>,
) -> Result<()> {
    let mut reader = BufReader::new(stdout);
    while let Some(message) = read_message(&mut reader).await? {
        dispatch(message, &state, &updates, &requests).await?;
    }
    Ok(())
}
const MAX_ACP_FRAME: usize = 4 * 1024 * 1024;
async fn read_message<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> Result<Option<Value>> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut *reader)
            .take((MAX_ACP_FRAME + 1) as u64)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            return Ok(None);
        }
        ensure!(n <= MAX_ACP_FRAME, "ACP frame exceeds transport limit");
        let text = std::str::from_utf8(&line)?;
        if text.trim().is_empty() {
            continue;
        }
        if text.to_ascii_lowercase().starts_with("content-length:") {
            let len: usize = text
                .split_once(':')
                .and_then(|(_, v)| v.trim().parse().ok())
                .context("invalid ACP Content-Length")?;
            ensure!(
                len > 0 && len <= MAX_ACP_FRAME,
                "ACP frame exceeds transport limit"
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
            let mut body = vec![0; len];
            reader.read_exact(&mut body).await?;
            return Ok(Some(serde_json::from_slice(&body)?));
        }
        return Ok(Some(serde_json::from_str(text.trim())?));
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
        let _ = pending.tx.send(Err(anyhow!(reason.clone())));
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
async fn settle_exit(child: &Arc<Mutex<Child>>) -> Option<std::process::ExitStatus> {
    for _ in 0..20 {
        if let Ok(Some(status)) = child.lock().await.try_wait() {
            // Let the stderr reader take the last bytes the process wrote.
            tokio::time::sleep(Duration::from_millis(50)).await;
            return Some(status);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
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

fn spawn_exit_monitor(
    child: Arc<Mutex<Child>>,
    state: Arc<Mutex<RpcState>>,
    stderr_tail: Arc<std::sync::Mutex<StderrTail>>,
) {
    tokio::spawn(async move {
        loop {
            let status = {
                let mut child = child.lock().await;
                child.try_wait()
            };
            match status {
                Ok(Some(status)) => {
                    // Let the reader dispatch any response already buffered before the exit.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let head = format!("ACP process exited ({status})");
                    close_rpc_state(&state, exit_reason(&head, None, &stderr_tail)).await;
                    break;
                }
                Ok(None) => tokio::time::sleep(Duration::from_millis(100)).await,
                Err(err) => {
                    close_rpc_state(&state, format!("failed to inspect ACP process: {err}")).await;
                    break;
                }
            }
        }
    });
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
        if let Ok(mut child) = self.child.try_lock() {
            terminate_tree(&child);
            let _ = child.start_kill();
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let child = self.child.clone();
            handle.spawn(async move {
                let mut child = child.lock().await;
                terminate_tree(&child);
                let _ = child.start_kill();
            });
        }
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

    #[tokio::test]
    async fn transport_rejects_oversized_lengths_and_lines_before_dispatch() {
        for bytes in [
            b"Content-Length: 999999999999999\r\n\r\n".to_vec(),
            vec![b'x'; MAX_ACP_FRAME + 1],
            [b"Content-Length: 2\r\n".as_slice(), &vec![b'x'; 16385]].concat(),
        ] {
            let mut reader = BufReader::new(bytes.as_slice());
            let error = read_message(&mut reader).await.unwrap_err();
            assert!(error.to_string().contains("transport limit"));
        }
        for bytes in [
            b"{\"result\":42}\n".to_vec(),
            b"Content-Length: 13\r\nContent-Type: application/json\r\n\r\n{\"result\":42}".to_vec(),
        ] {
            let mut reader = BufReader::new(bytes.as_slice());
            assert_eq!(
                read_message(&mut reader).await.unwrap(),
                Some(json!({"result":42}))
            );
            assert_eq!(read_message(&mut reader).await.unwrap(), None);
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
        let dir = std::env::temp_dir().join(format!("acp-rpc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let dir = std::env::temp_dir().join(format!("acp-rpc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let dir = std::env::temp_dir().join(format!("acp-rpc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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
    async fn a_stalled_stdin_write_times_out_and_closes_the_connection() {
        let dir = std::env::temp_dir().join(format!("acp-rpc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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
        let dir = std::env::temp_dir().join(format!("acp-rpc-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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
