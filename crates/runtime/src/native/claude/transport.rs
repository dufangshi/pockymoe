//! The Agent SDK's stream-json protocol, without an SDK or Node intermediary.
use crate::actor::Unconfirmed;
use crate::upstreams::thread_sources;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::{mpsc, oneshot, Mutex},
};

/// What the Agent SDK and claude-agent-acp set for every query: SDK entry
/// point identity, and session-state bookends (`session_state_changed`), which
/// own turn completion while background tasks run.
pub(super) const SDK_ENV: [(&str, &str); 2] = [
    ("CLAUDE_CODE_ENTRYPOINT", "sdk-ts"),
    ("CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS", "1"),
];

type Waiters = Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>;
pub(super) struct Process {
    _source: Option<(thread_sources::Launch, tempfile::NamedTempFile)>,
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    waiters: Waiters,
    pub events: Mutex<mpsc::Receiver<Value>>,
    pub alive: Arc<AtomicBool>,
    pub id: String,
    pub pid: Option<u32>,
    host_guard: Option<crate::execution::host_process::HostProcessContext>,
}
impl Process {
    pub async fn spawn(
        command: &str,
        cwd: &str,
        args: &[String],
        clean_oauth: bool,
        directory: Option<&std::path::Path>,
        model: Option<&str>,
    ) -> Result<Arc<Self>> {
        let parsed = crate::acp::rpc::parse_spawn_command(command)?;
        let mut cmd = Command::new(parsed.program);
        cmd.args(parsed.args)
            .args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("PATH", crate::acp::child_path());
        #[cfg(unix)]
        cmd.process_group(0);
        crate::child_process::hide_tokio(&mut cmd);
        let launch = thread_sources::launch(directory, "claude", model)?;
        if clean_oauth || launch.is_some() {
            crate::acp::rpc::clear_native_oauth_environment(&mut cmd, "claude");
        }
        let source = if let Some(launch) = launch {
            let name = model.map(thread_sources::wire).unwrap_or_default();
            let env = [
                ("ANTHROPIC_BASE_URL", launch.url.as_str()),
                ("ANTHROPIC_AUTH_TOKEN", launch.token.as_str()),
                ("ANTHROPIC_API_KEY", ""),
                ("ANTHROPIC_CUSTOM_HEADERS", ""),
                ("CLAUDE_CODE_OAUTH_TOKEN", ""),
                ("ANTHROPIC_MODEL", name),
                ("CLAUDE_CODE_USE_BEDROCK", "0"),
                ("CLAUDE_CODE_USE_VERTEX", "0"),
                ("CLAUDE_CODE_USE_FOUNDRY", "0"),
                ("ANTHROPIC_DEFAULT_HAIKU_MODEL", name),
                ("ANTHROPIC_DEFAULT_SONNET_MODEL", name),
                ("ANTHROPIC_DEFAULT_OPUS_MODEL", name),
                (
                    "CLAUDE_CODE_SUBAGENT_MODEL",
                    launch.rules.subagent_model.as_deref().unwrap_or(name),
                ),
            ];
            let mut settings = tempfile::Builder::new().suffix(".json").tempfile()?;
            serde_json::to_writer(
                &mut settings,
                &json!({"env":env.into_iter().collect::<std::collections::BTreeMap<_,_>>(),"apiKeyHelper":""}),
            )?;
            cmd.envs(env).arg("--settings").arg(settings.path());
            Some((launch, settings))
        } else {
            cmd.envs(crate::upstreams::launch_environment("claude"));
            None
        };
        for key in crate::child_process::inherited_host_identity() {
            cmd.env_remove(key);
        }
        // A parent CLI's nested-session marker must not attach the new process to
        // the owner's session. Only the thread-scoped gateway identity is passed.
        cmd.env_remove("CLAUDECODE")
            .envs(SDK_ENV)
            .envs(crate::interaction::launch_env());
        let id = uuid::Uuid::new_v4().to_string();
        let child = crate::execution::host_process::spawn(&mut cmd, &id, true, false).await?;
        let guard = crate::execution::host_process::enabled_context();
        Self::attach(child, id, guard, source)
    }

    fn attach(
        mut child: Child,
        id: String,
        host_guard: Option<crate::execution::host_process::HostProcessContext>,
        source: Option<(thread_sources::Launch, tempfile::NamedTempFile)>,
    ) -> Result<Arc<Self>> {
        let pid = child.id();
        let stdin = child.stdin.take().context("Claude stdin missing")?;
        let stdout = child.stdout.take().context("Claude stdout missing")?;
        let stderr = child.stderr.take().context("Claude stderr missing")?;
        // Drain stderr without logging it: SDK errors can include provider secrets.
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut BufReader::new(stderr), &mut tokio::io::sink()).await;
        });
        let waiters: Waiters = Default::default();
        let pending = waiters.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let live = alive.clone();
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                // Bound each frame, including an unterminated or malicious line.
                use tokio::io::AsyncReadExt;
                match (&mut reader)
                    .take(32 * 1024 * 1024 + 1)
                    .read_until(b'\n', &mut bytes)
                    .await
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) if bytes.len() > 32 * 1024 * 1024 => break,
                    Ok(_) => {}
                }
                let Ok(value) = crate::acp::form_order::parse(&bytes) else {
                    break;
                };
                if value["type"] == "control_response" {
                    if let Some(id) = value["response"]["request_id"].as_str() {
                        if let Some(waiter) = pending.lock().await.remove(id) {
                            let _ = waiter.send(value["response"].clone());
                        }
                    }
                } else if tx.send(value).await.is_err() {
                    break;
                }
            }
            live.store(false, Ordering::SeqCst);
            pending.lock().await.clear();
        });
        Ok(Arc::new(Self {
            _source: source,
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            waiters,
            events: Mutex::new(rx),
            alive,
            id,
            pid,
            host_guard,
        }))
    }
    pub async fn write(&self, value: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&value)?;
        bytes.push(b'\n');
        let mut stdin = self.stdin.lock().await;
        tokio::time::timeout(Duration::from_secs(15), async {
            stdin.write_all(&bytes).await?;
            stdin.flush().await
        })
        .await
        .map_err(|_| Unconfirmed("Claude stdin timeout".into()))?
        .map_err(|error| Unconfirmed(format!("Claude stdin write failed: {error}")))?;
        Ok(())
    }
    pub async fn request(&self, request: Value) -> Result<Value> {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = oneshot::channel();
        self.waiters.lock().await.insert(id.clone(), tx);
        let result = async {
            self.write(json!({"type":"control_request", "request_id":id, "request":request}))
                .await?;
            let response = tokio::time::timeout(Duration::from_secs(45), rx)
                .await
                .context("Claude control timeout")?
                .context("Claude control connection closed")?;
            if response["subtype"] == "error" {
                bail!("Claude rejected control request");
            }
            Ok(response["response"].clone())
        }
        .await;
        self.waiters.lock().await.remove(&id);
        result
    }
    pub async fn stop(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let mut child = self.child.lock().await;
        if let Some(guard) = &self.host_guard {
            // SIGTERM to the guardian: it ends the harness's whole tree and
            // records the stop. A process-group SIGKILL would kill the guardian
            // first and leave no proof (and orphan the harness).
            if guard.quiesce_process(&self.id).await.is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                return;
            }
        }
        // Kill only this owned process group, never a name-based process search.
        #[cfg(unix)]
        if let Some(pid) = self.pid.and(child.id()) {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        // Dropping stdin closes the guardian transport; it reaps the harness
        // tree and writes its receipt, so it must not receive SIGKILL.
        if self.host_guard.is_some() {
            return;
        }
        #[cfg(unix)]
        if let Ok(child) = self.child.try_lock() {
            if let Some(pid) = self.pid.and(child.id()) {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
        }
    }
}
