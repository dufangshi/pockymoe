use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{anyhow, Result};
use pockymoe_protocol::now_rfc3339;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::{json, Value};
use tokio::sync::broadcast;
use uuid::Uuid;

/// Bytes kept per shell so a reattaching viewer (reload, reconnect, a second
/// pane) sees the recent screen instead of a blank terminal.
const REPLAY_LIMIT: usize = 256 * 1024;

/// Per-shell output channel capacity. Isolating each terminal keeps a noisy
/// shell from lagging or dropping output in another terminal.
const SHELL_OUTPUT_CAPACITY: usize = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShellDiagnostics {
    pub pty_bytes_read: u64,
    pub pty_chunks_read: u64,
    pub replay_bytes: usize,
    pub replay_trimmed: bool,
    pub lagged_chunks: u64,
}

impl ShellDiagnostics {
    pub(crate) fn to_json(self) -> Value {
        json!({
            "ptyBytesRead": self.pty_bytes_read,
            "ptyChunksRead": self.pty_chunks_read,
            "replayBytes": self.replay_bytes,
            "replayTrimmed": self.replay_trimmed,
            "laggedChunks": self.lagged_chunks,
        })
    }
}

#[derive(Default)]
struct ShellCounters {
    pty_bytes_read: AtomicU64,
    pty_chunks_read: AtomicU64,
    lagged_chunks: AtomicU64,
}

#[derive(Clone)]
pub struct ShellOutput {
    pub shell_id: String,
    pub thread_id: String,
    pub data: String,
    /// Per-shell order. Attach replays everything up to a sequence number and
    /// skips broadcast chunks at or below it, so no output is shown twice.
    pub seq: u64,
    pub exited: bool,
    pub diagnostics: ShellDiagnostics,
}

pub(crate) struct ShellAttachment {
    pub replay: String,
    pub seq: u64,
    pub diagnostics: ShellDiagnostics,
    pub receiver: broadcast::Receiver<ShellOutput>,
}

#[derive(Default)]
struct ReplayBuffer {
    data: String,
    seq: u64,
    /// Private modes (`CSI ? N h/l`) in effect at the end of `data`, in the
    /// order they were first set. Full-screen programs such as Codex set the
    /// alternate screen and mouse tracking once at startup and then only
    /// repaint, so those switches leave the window after enough output.
    modes: Vec<(u16, bool)>,
    /// The tail of the last chunk when it ended inside a mode sequence.
    pending: String,
    /// Whether the start of the output has been dropped.
    trimmed: bool,
}

/// Modes a terminal rebuilt from the replay must know: the alternate screen,
/// mouse tracking and encodings, alternate scroll, application cursor keys,
/// bracketed paste, focus reports and cursor visibility. Without them a
/// reattached viewer of a full-screen program shows its repaints in the
/// normal buffer and the wheel never reaches the program.
const REPLAYED_MODES: [u16; 14] = [
    1, 25, 47, 1047, 1049, 1000, 1002, 1003, 1004, 1005, 1006, 1007, 1015, 2004,
];

impl ReplayBuffer {
    fn push(&mut self, chunk: &str) -> u64 {
        self.track_modes(chunk);
        self.data.push_str(chunk);
        if self.data.len() > REPLAY_LIMIT {
            let mut cut = self.data.len() - REPLAY_LIMIT;
            while !self.data.is_char_boundary(cut) {
                cut += 1;
            }
            // Start at a line or at an escape sequence, never inside one:
            // repaint-only output has no newlines for long stretches.
            if let Some(next) = self.data[cut..].find(['\n', '\x1b']) {
                cut += next;
                if self.data[cut..].starts_with('\n') {
                    cut += 1;
                }
            }
            self.data.drain(..cut);
            self.trimmed = true;
        }
        self.seq += 1;
        self.seq
    }

    fn track_modes(&mut self, chunk: &str) {
        let text = std::mem::take(&mut self.pending) + chunk;
        let bytes = text.as_bytes();
        let mut i = 0;
        while let Some(found) = bytes[i..].iter().position(|&b| b == 0x1b) {
            let start = i + found;
            if start + 1 == bytes.len() {
                self.pending = text[start..].to_string();
                return;
            }
            match bytes[start + 1] {
                // RIS (ESC c): full terminal reset clears tracked private modes.
                b'c' => {
                    self.modes.clear();
                    i = start + 2;
                }
                b'[' => {
                    if start + 2 == bytes.len() {
                        self.pending = text[start..].to_string();
                        return;
                    }
                    match bytes[start + 2] {
                        // DECSTR (CSI ! p): soft terminal reset clears tracked private modes.
                        b'!' => {
                            if start + 3 == bytes.len() {
                                self.pending = text[start..].to_string();
                                return;
                            }
                            if bytes[start + 3] == b'p' {
                                self.modes.clear();
                                i = start + 4;
                            } else {
                                i = if bytes[start + 3] == 0x1b {
                                    start + 3
                                } else {
                                    start + 4
                                };
                            }
                        }
                        b'?' => {
                            let mut end = start + 3;
                            while end < bytes.len()
                                && (bytes[end].is_ascii_digit() || bytes[end] == b';')
                            {
                                end += 1;
                            }
                            if end == bytes.len() {
                                // Cut across chunks: finish it with the next one (bounded).
                                if end - start <= 64 {
                                    self.pending = text[start..].to_string();
                                }
                                return;
                            }
                            let on = match bytes[end] {
                                b'h' => Some(true),
                                b'l' => Some(false),
                                _ => None,
                            };
                            if let Some(on) = on {
                                for mode in text[start + 3..end]
                                    .split(';')
                                    .filter_map(|m| m.parse::<u16>().ok())
                                {
                                    if !REPLAYED_MODES.contains(&mode) {
                                        continue;
                                    }
                                    match self.modes.iter_mut().find(|(m, _)| *m == mode) {
                                        Some(entry) => entry.1 = on,
                                        None => self.modes.push((mode, on)),
                                    }
                                }
                            }
                            i = if bytes[end] == 0x1b { end } else { end + 1 };
                        }
                        0x1b => i = start + 2,
                        _ => i = start + 3,
                    }
                }
                0x1b => i = start + 1,
                _ => i = start + 2,
            }
        }
    }

    /// What a new viewer replays: once the start has been dropped, the modes in
    /// effect come first, so the rebuilt terminal is in the program's state.
    fn snapshot(&self) -> String {
        if !self.trimmed {
            return self.data.clone();
        }
        let preamble: String = self
            .modes
            .iter()
            .filter(|(_, on)| *on)
            .map(|(mode, _)| format!("\x1b[?{mode}h"))
            .collect();
        preamble + &self.data
    }
}

struct LiveShell {
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    child: Mutex<Box<dyn Child + Send + Sync>>,
    output: broadcast::Sender<ShellOutput>,
    thread_id: String,
    /// The harness a sign-in terminal signs in; such a terminal belongs to no thread.
    sign_in: Option<String>,
    /// The person whose profile a sign-in terminal signs in (their user ID);
    /// `None` for the owner's.
    profile: Option<String>,
    /// Set when the terminal is ended for good (its profile was deleted or
    /// disabled): its `on_exit` check does not run.
    skip_on_exit: Arc<std::sync::atomic::AtomicBool>,
    host_receipt: Option<std::path::PathBuf>,
    workspace_id: String,
    cwd: String,
    /// `cwd` with symbolic links resolved.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    real_cwd: std::path::PathBuf,
    tmux_session_name: String,
    created_at: String,
    metadata: Arc<Mutex<ShellMetadata>>,
    replay: Arc<Mutex<ReplayBuffer>>,
    counters: Arc<ShellCounters>,
}

struct ShellMetadata {
    label: Option<String>,
    cols: u16,
    rows: u16,
    updated_at: String,
    last_activity_at: Option<String>,
}

#[derive(Default)]
struct HubState {
    shells: HashMap<String, LiveShell>,
    /// Profile sign-in terminals that ended recently, by id, with their
    /// profile: the holder still receives the `shell.exited` that follows.
    ended_profile_sign_ins: std::collections::VecDeque<(String, String)>,
}

/// How many ended profile sign-in terminals `HubState` remembers.
const ENDED_PROFILE_SIGN_INS: usize = 64;

impl HubState {
    /// Takes a shell out of the hub, remembering a profile sign-in's profile.
    fn remove(&mut self, id: &str) -> Option<LiveShell> {
        let removed = self.shells.remove(id)?;
        if let Some(profile) = removed.profile.clone() {
            if self.ended_profile_sign_ins.len() == ENDED_PROFILE_SIGN_INS {
                self.ended_profile_sign_ins.pop_front();
            }
            self.ended_profile_sign_ins
                .push_back((id.to_string(), profile));
        }
        Some(removed)
    }
}

pub struct ShellHub {
    inner: Arc<Mutex<HubState>>,
}

impl Default for ShellHub {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(HubState::default())),
        }
    }
}

/// A program a terminal runs in place of the owner's shell: a harness's
/// sign-in command from the catalog, never a command line from a client.
pub struct ShellProgram {
    pub program: String,
    pub args: Vec<String>,
    /// Added to the terminal's usual environment.
    pub env: Vec<(String, String)>,
    /// Removed from it (applied before `env`).
    pub env_remove: Vec<String>,
    /// The harness it signs in (`signIn` in the terminal's JSON).
    pub sign_in: String,
    /// The person's profile it signs in (their user ID, `profile` in the
    /// terminal's JSON); `None` for the owner's.
    pub profile: Option<String>,
    /// The terminal's whole environment, replacing the Supervisor's (a
    /// profile launch environment); `env` and `env_remove` then apply on top.
    pub full_env: Option<Vec<(String, String)>>,
}

/// The hub is one per process: tests that open sign-in terminals (which
/// replace one another by harness and profile) run in turn.
#[cfg(test)]
pub(crate) static SIGN_IN_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub fn hub() -> &'static ShellHub {
    static HUB: std::sync::OnceLock<ShellHub> = std::sync::OnceLock::new();
    HUB.get_or_init(ShellHub::default)
}

impl ShellHub {
    pub fn create(
        &self,
        thread_id: &str,
        workspace_id: &str,
        cwd: &str,
        cols: u16,
        rows: u16,
        label: Option<String>,
    ) -> Result<(String, Value)> {
        self.spawn(thread_id, workspace_id, cwd, cols, rows, label, None, None)
    }

    /// A terminal on this device, outside any thread,
    /// that runs a harness's sign-in command and ends with it. One per harness
    /// and profile: a new one replaces a sign-in of the same harness in the
    /// same profile left open elsewhere, never another profile's. `on_exit`
    /// runs once the process has ended, whether it exited or was terminated.
    pub fn create_sign_in(
        &self,
        program: ShellProgram,
        cwd: &str,
        cols: u16,
        rows: u16,
        on_exit: Box<dyn FnOnce(Option<u32>) + Send>,
    ) -> Result<(String, Value)> {
        let open = self
            .inner
            .lock()
            .unwrap()
            .shells
            .iter()
            .filter(|(_, shell)| {
                shell.sign_in.as_deref() == Some(program.sign_in.as_str())
                    && shell.profile == program.profile
            })
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for id in open {
            let _ = self.terminate(&id);
        }
        self.spawn("", "", cwd, cols, rows, None, Some(program), Some(on_exit))
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn(
        &self,
        thread_id: &str,
        workspace_id: &str,
        cwd: &str,
        cols: u16,
        rows: u16,
        label: Option<String>,
        program: Option<ShellProgram>,
        on_exit: Option<Box<dyn FnOnce(Option<u32>) + Send>>,
    ) -> Result<(String, Value)> {
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let id = Uuid::new_v4().to_string();
        let guardian = pockymoe_runtime::execution::host_process::terminal(&id)?;
        let sign_in = program.as_ref().map(|program| program.sign_in.clone());
        let profile = program.as_ref().and_then(|program| program.profile.clone());
        let mut program_env = Vec::new();
        let mut program_env_remove = Vec::new();
        let mut full_env = None;
        let mut cmd = if let Some(program) = program {
            let mut command = CommandBuilder::new(&program.program);
            command.args(&program.args);
            program_env = program.env;
            program_env_remove = program.env_remove;
            full_env = program.full_env;
            command
        } else if let Some((exe, path)) = &guardian {
            let mut command = CommandBuilder::new(exe);
            command.args(["host-guardian", "shell", &id, &default_shell()]);
            command.env("POCKYMOE_HOST_PROCESS_RECEIPT", path);
            command
        } else {
            CommandBuilder::new(default_shell())
        };
        if let Some(env) = &full_env {
            // A profile's terminal: its launch environment only (it carries
            // PATH), with the terminal's own switches.
            cmd.env_clear();
            for (key, value) in env {
                cmd.env(key, value);
            }
        }
        // The owner's shell, but not the Supervisor's own credentials.
        for key in pockymoe_runtime::supervisor_secret_env() {
            cmd.env_remove(key);
        }
        cmd.cwd(cwd);
        let base = full_env.unwrap_or_default();
        terminal_env(&mut cmd, |name| match base.is_empty() {
            true => std::env::var_os(name),
            false => base
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into()),
        });
        if base.is_empty() {
            // `codex`, `claude` and their Node right after a first install.
            cmd.env("PATH", pockymoe_runtime::acp::child_path());
        }
        for key in program_env_remove {
            cmd.env_remove(key);
        }
        for (key, value) in program_env {
            cmd.env(key, value);
        }
        let child = pair.slave.spawn_command(cmd)?;
        let skip_on_exit = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let skip_exit_check = skip_on_exit.clone();
        let host_receipt = guardian.map(|(_, path)| path);
        if let Some(path) = &host_receipt {
            pockymoe_runtime::execution::host_process::register_terminal(
                path,
                child
                    .process_id()
                    .ok_or_else(|| anyhow!("Host terminal PID missing"))?,
            )?;
        }
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let (output_tx, _) = broadcast::channel(SHELL_OUTPUT_CAPACITY);
        let reader_output = output_tx.clone();

        let hub_state = self.inner.clone();
        let output_id = id.clone();
        let output_thread = thread_id.to_string();
        let replay = Arc::new(Mutex::new(ReplayBuffer::default()));
        let output_replay = replay.clone();
        let counters = Arc::new(ShellCounters::default());
        let output_counters = counters.clone();
        let now = now_rfc3339();
        let metadata = Arc::new(Mutex::new(ShellMetadata {
            label: label.and_then(|label| {
                let label = label.trim();
                (!label.is_empty()).then(|| label.to_string())
            }),
            cols,
            rows,
            updated_at: now.clone(),
            last_activity_at: None,
        }));
        let output_metadata = metadata.clone();
        let read_output = move || {
            let mut buf = [0u8; 4096];
            let mut pending = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        output_counters
                            .pty_bytes_read
                            .fetch_add(n as u64, Ordering::Relaxed);
                        // Keep an incomplete UTF-8 sequence for the next read instead
                        // of replacing it, so split CJK/emoji output stays intact.
                        pending.extend_from_slice(&buf[..n]);
                        let valid = match std::str::from_utf8(&pending) {
                            Ok(_) => pending.len(),
                            Err(error) if error.error_len().is_none() => error.valid_up_to(),
                            Err(_) => pending.len(),
                        };
                        if valid == 0 {
                            continue;
                        }
                        let data = String::from_utf8_lossy(&pending[..valid]).into_owned();
                        pending.drain(..valid);
                        let activity_at = now_rfc3339();
                        let mut metadata = output_metadata.lock().unwrap();
                        metadata.updated_at = activity_at.clone();
                        metadata.last_activity_at = Some(activity_at);
                        drop(metadata);
                        // Sequence and broadcast under the replay lock; attach snapshots
                        // and subscribes under the same lock, which makes the split exact.
                        let mut replay = output_replay.lock().unwrap();
                        let seq = replay.push(&data);
                        let pty_chunks_read = output_counters
                            .pty_chunks_read
                            .fetch_add(1, Ordering::Relaxed)
                            + 1;
                        let diagnostics = ShellDiagnostics {
                            pty_bytes_read: output_counters.pty_bytes_read.load(Ordering::Relaxed),
                            pty_chunks_read,
                            replay_bytes: replay.data.len(),
                            replay_trimmed: replay.trimmed,
                            lagged_chunks: output_counters.lagged_chunks.load(Ordering::Relaxed),
                        };
                        let _ = reader_output.send(ShellOutput {
                            shell_id: output_id.clone(),
                            thread_id: output_thread.clone(),
                            data,
                            seq,
                            exited: false,
                            diagnostics,
                        });
                    }
                }
            }
            // The process ended (`exit`, a crash or terminate). Drop the entry so it
            // no longer lists as running, reap it, and tell attached viewers.
            let removed = hub_state.lock().unwrap().remove(&output_id);
            let mut exit_code = None;
            if let Some(shell) = removed {
                if let Some(path) = &shell.host_receipt {
                    let _ = pockymoe_runtime::execution::host_process::stop_terminal(path);
                }
                let mut child = shell.child.lock().unwrap();
                if child.try_wait().ok().flatten().is_none() {
                    if shell.host_receipt.is_none() {
                        let _ = child.kill();
                    }
                }
                exit_code = child.wait().ok().map(|status| status.exit_code());
            }
            // Before viewers hear of the exit, so what they read next is current.
            if let Some(on_exit) = on_exit.filter(|_| !skip_exit_check.load(Ordering::SeqCst)) {
                on_exit(exit_code);
            }
            let replay = output_replay.lock().unwrap();
            let seq = replay.seq + 1;
            let diagnostics = ShellDiagnostics {
                pty_bytes_read: output_counters.pty_bytes_read.load(Ordering::Relaxed),
                pty_chunks_read: output_counters.pty_chunks_read.load(Ordering::Relaxed),
                replay_bytes: replay.data.len(),
                replay_trimmed: replay.trimmed,
                lagged_chunks: output_counters.lagged_chunks.load(Ordering::Relaxed),
            };
            drop(replay);
            let _ = reader_output.send(ShellOutput {
                shell_id: output_id,
                thread_id: output_thread,
                data: String::new(),
                seq,
                exited: true,
                diagnostics,
            });
        };
        self.inner.lock().unwrap().shells.insert(
            id.clone(),
            LiveShell {
                writer: Mutex::new(writer),
                master: Mutex::new(pair.master),
                child: Mutex::new(child),
                output: output_tx,
                host_receipt,
                thread_id: thread_id.into(),
                sign_in,
                profile,
                skip_on_exit,
                workspace_id: workspace_id.into(),
                cwd: cwd.into(),
                real_cwd: std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.into()),
                tmux_session_name: format!("pockymoe-pty-{id}"),
                created_at: now,
                metadata,
                replay,
                counters,
            },
        );
        // Start reading only once the entry exists, so an immediate exit removes it.
        thread::spawn(read_output);
        Ok((id.clone(), self.shell_json(&id)?))
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        let hub = self.inner.lock().unwrap();
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        shell.writer.lock().unwrap().write_all(data.as_bytes())?;
        let now = now_rfc3339();
        let mut metadata = shell.metadata.lock().unwrap();
        metadata.updated_at = now.clone();
        metadata.last_activity_at = Some(now);
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        let hub = self.inner.lock().unwrap();
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        shell.master.lock().unwrap().resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut metadata = shell.metadata.lock().unwrap();
        metadata.cols = cols;
        metadata.rows = rows;
        metadata.updated_at = now_rfc3339();
        Ok(())
    }

    pub fn update_label(&self, id: &str, label: Option<String>) -> Result<Value> {
        let hub = self.inner.lock().unwrap();
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        let mut metadata = shell.metadata.lock().unwrap();
        metadata.label = label.and_then(|label| {
            let label = label.trim();
            (!label.is_empty()).then(|| label.to_string())
        });
        metadata.updated_at = now_rfc3339();
        drop(metadata);
        self.shell_json_locked(&hub, id)
    }

    pub fn terminate(&self, id: &str) -> Result<Value> {
        // Remove the handle even if its generation has already been fenced. Only
        // cleanup may use the captured old container; no new input is admitted.
        let shell = self
            .inner
            .lock()
            .unwrap()
            .remove(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        if let Some(path) = &shell.host_receipt {
            pockymoe_runtime::execution::host_process::stop_terminal(path)?;
        }
        let mut child = shell.child.lock().unwrap();
        if child.try_wait()?.is_none() {
            let _ = child.kill();
        }
        let _ = child.wait();
        let mut terminated = Self::shell_value(&shell, id);
        terminated["status"] = json!("exited");
        terminated["updatedAt"] = json!(now_rfc3339());
        Ok(terminated)
    }

    /// Ends every sign-in terminal of `profile` (deleted, or its grant
    /// ended) without the sign-in check that would follow: nothing launches
    /// in that profile any more. Answers how many it ended.
    pub fn terminate_profile(&self, profile: &str) -> usize {
        let ids = {
            let hub = self.inner.lock().unwrap();
            hub.shells
                .iter()
                .filter(|(_, shell)| shell.profile.as_deref() == Some(profile))
                .map(|(id, shell)| {
                    shell.skip_on_exit.store(true, Ordering::SeqCst);
                    id.clone()
                })
                .collect::<Vec<_>>()
        };
        ids.iter().filter(|id| self.terminate(id).is_ok()).count()
    }

    pub fn list_for_thread(&self, thread_id: &str) -> Vec<Value> {
        let hub = self.inner.lock().unwrap();
        hub.shells
            .iter()
            .filter(|(_, shell)| shell.thread_id == thread_id)
            .filter_map(|(id, _)| self.shell_json_locked(&hub, id).ok())
            .collect()
    }

    pub(crate) fn get(&self, id: &str) -> Result<Value> {
        self.shell_json(id)
    }

    /// The profile a sign-in terminal signs in, live or ended recently
    /// (`None` for any other terminal, an owner's sign-in, or an unknown one).
    pub(crate) fn sign_in_profile(&self, id: &str) -> Option<String> {
        let hub = self.inner.lock().unwrap();
        match hub.shells.get(id) {
            Some(shell) => shell.sign_in.as_ref().and(shell.profile.clone()),
            None => hub
                .ended_profile_sign_ins
                .iter()
                .find(|(ended, _)| ended == id)
                .map(|(_, profile)| profile.clone()),
        }
    }

    /// Snapshot recent output and subscribe to live output for this shell under
    /// the same replay lock so no chunk can fall between replay and streaming.
    pub(crate) fn attach(&self, id: &str) -> Result<ShellAttachment> {
        let hub = self.inner.lock().unwrap();
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        let replay = shell.replay.lock().unwrap();
        let receiver = shell.output.subscribe();
        let diagnostics = ShellDiagnostics {
            pty_bytes_read: shell.counters.pty_bytes_read.load(Ordering::Relaxed),
            pty_chunks_read: shell.counters.pty_chunks_read.load(Ordering::Relaxed),
            replay_bytes: replay.data.len(),
            replay_trimmed: replay.trimmed,
            lagged_chunks: shell.counters.lagged_chunks.load(Ordering::Relaxed),
        };
        Ok(ShellAttachment {
            replay: replay.snapshot(),
            seq: replay.seq,
            diagnostics,
            receiver,
        })
    }

    pub(crate) fn record_lag(&self, id: &str, skipped: u64) {
        let hub = self.inner.lock().unwrap();
        if let Some(shell) = hub.shells.get(id) {
            shell
                .counters
                .lagged_chunks
                .fetch_add(skipped, Ordering::Relaxed);
        }
    }

    /// Recent output for a new viewer and the last sequence it covers.
    #[cfg(test)]
    pub(crate) fn replay(&self, id: &str) -> Result<(String, u64)> {
        let hub = self.inner.lock().unwrap();
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        let replay = shell.replay.lock().unwrap();
        Ok((replay.snapshot(), replay.seq))
    }

    #[cfg(test)]
    pub(crate) fn push_synthetic_output_for_test(&self, id: &str, count: usize) -> Result<()> {
        let hub = self.inner.lock().unwrap();
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        let mut replay = shell.replay.lock().unwrap();
        for index in 0..count {
            let data = format!("synthetic-chunk-{index}\r\n");
            let bytes = data.len() as u64;
            let pty_bytes_read = shell
                .counters
                .pty_bytes_read
                .fetch_add(bytes, Ordering::Relaxed)
                + bytes;
            let pty_chunks_read = shell
                .counters
                .pty_chunks_read
                .fetch_add(1, Ordering::Relaxed)
                + 1;
            let seq = replay.push(&data);
            let diagnostics = ShellDiagnostics {
                pty_bytes_read,
                pty_chunks_read,
                replay_bytes: replay.data.len(),
                replay_trimmed: replay.trimmed,
                lagged_chunks: shell.counters.lagged_chunks.load(Ordering::Relaxed),
            };
            let _ = shell.output.send(ShellOutput {
                shell_id: id.to_string(),
                thread_id: shell.thread_id.clone(),
                data,
                seq,
                exited: false,
                diagnostics,
            });
        }
        Ok(())
    }

    fn shell_json(&self, id: &str) -> Result<Value> {
        let hub = self.inner.lock().unwrap();
        self.shell_json_locked(&hub, id)
    }

    fn shell_json_locked(&self, hub: &HubState, id: &str) -> Result<Value> {
        let shell = hub
            .shells
            .get(id)
            .ok_or_else(|| anyhow!("shell not found"))?;
        Ok(Self::shell_value(shell, id))
    }

    /// Whether a command, not the shell's prompt, owns the terminal now; `None`
    /// when this cannot be told (a container shell).
    pub fn command_running(&self, id: &str) -> Option<bool> {
        let hub = self.inner.lock().unwrap();
        hub.shells.get(id).and_then(LiveShell::command_running)
    }

    /// The folder the terminal is in now; `None` where this cannot be told.
    pub fn current_dir(&self, id: &str) -> Option<String> {
        let hub = self.inner.lock().unwrap();
        hub.shells.get(id).and_then(LiveShell::current_dir)
    }

    fn shell_value(shell: &LiveShell, id: &str) -> Value {
        let command_running = shell.command_running();
        let metadata = shell.metadata.lock().unwrap();
        let replay = shell.replay.lock().unwrap();
        let diagnostics = ShellDiagnostics {
            pty_bytes_read: shell.counters.pty_bytes_read.load(Ordering::Relaxed),
            pty_chunks_read: shell.counters.pty_chunks_read.load(Ordering::Relaxed),
            replay_bytes: replay.data.len(),
            replay_trimmed: replay.trimmed,
            lagged_chunks: shell.counters.lagged_chunks.load(Ordering::Relaxed),
        };
        drop(replay);
        json!({
            "id": id,
            // Empty for a sign-in terminal, which belongs to no thread.
            "threadId": shell.thread_id,
            "signIn": shell.sign_in,
            // The person's profile a sign-in terminal signs in.
            "profile": shell.profile,
            "workspaceId": shell.workspace_id,
            "label": metadata.label,
            "tmuxSessionName": shell.tmux_session_name,
            "backend": "pty",
            "cwd": shell.cwd,
            "status": "running",
            "attachedViewerId": Value::Null,
            "createdAt": shell.created_at,
            "updatedAt": metadata.updated_at,
            "lastActivityAt": metadata.last_activity_at,
            "cols": metadata.cols,
            "rows": metadata.rows,
            "commandRunning": command_running,
            "diagnostics": diagnostics.to_json()
        })
    }
}

impl LiveShell {
    /// A job-control shell hands the terminal's foreground process group to the
    /// command it runs and takes it back at the prompt. The prompt belongs to the
    /// spawned shell, or, under the host guardian, to the shell the guardian
    /// started as its child.
    #[cfg(not(unix))]
    fn command_running(&self) -> Option<bool> {
        None
    }

    #[cfg(unix)]
    fn command_running(&self) -> Option<bool> {
        let foreground = self.master.lock().unwrap().process_group_leader()?;
        let child = i32::try_from(self.child.lock().unwrap().process_id()?).ok()?;
        if foreground == child {
            return Some(false);
        }
        if self.host_receipt.is_some() {
            return Some(parent_pid(foreground)? != child);
        }
        Some(true)
    }

    /// The folder of the process that owns the terminal: the shell at its
    /// prompt, else the command it runs. Read from `/proc`, so only on Linux.
    #[cfg(not(target_os = "linux"))]
    fn current_dir(&self) -> Option<String> {
        None
    }

    #[cfg(target_os = "linux")]
    fn current_dir(&self) -> Option<String> {
        let foreground = self.master.lock().unwrap().process_group_leader()?;
        let current = std::fs::read_link(format!("/proc/{foreground}/cwd")).ok()?;
        // A removed folder reads as `/path (deleted)`.
        if !current.is_dir() {
            return None;
        }
        // The kernel names the real folder; a workspace reached through a
        // symbolic link keeps the name it was opened under.
        let current = match current.strip_prefix(&self.real_cwd) {
            Ok(rest) if rest.as_os_str().is_empty() => std::path::PathBuf::from(&self.cwd),
            Ok(rest) => std::path::Path::new(&self.cwd).join(rest),
            Err(_) => current,
        };
        current.to_str().map(str::to_owned)
    }
}

/// The parent of a process, from `/proc` (the host guardian is Linux-only).
#[cfg(unix)]
fn parent_pid(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) state ppid ...`; the command name may itself contain `)`.
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// The shell's terminal is xterm.js, whatever terminal (if any) started the
/// Supervisor. A service manager starts it with no TERM and no locale: zsh then
/// has no way to move the cursor left, so a deletion redraws as spaces after the
/// text, and multibyte input breaks. Variables naming the Supervisor's own
/// terminal (an enclosing tmux, Terminal.app) would mislead programs here.
fn terminal_env(cmd: &mut CommandBuilder, get: impl Fn(&str) -> Option<std::ffi::OsString>) {
    if cfg!(windows) {
        return;
    }
    for name in [
        "TMUX",
        "TMUX_PANE",
        "TERM_PROGRAM",
        "TERM_PROGRAM_VERSION",
        "TERM_SESSION_ID",
    ] {
        cmd.env_remove(name);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|name| get(name).is_some_and(|value| !value.is_empty()));
    if !has_locale {
        // macOS ships no C.UTF-8; Linux may lack en_US.UTF-8.
        cmd.env(
            "LANG",
            if cfg!(target_os = "macos") {
                "en_US.UTF-8"
            } else {
                "C.UTF-8"
            },
        );
    }
}

fn default_shell() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
    }
}

#[cfg(all(test, not(windows)))]
mod terminal_env_tests {
    use super::*;
    use std::ffi::{OsStr, OsString};

    #[test]
    fn the_shell_gets_an_xterm_and_a_utf8_locale() {
        let mut cmd = CommandBuilder::new("/bin/sh");
        for key in pockymoe_runtime::supervisor_secret_env() {
            cmd.env_remove(key);
        }
        cmd.env("TERM", "dumb");
        cmd.env("TMUX", "/tmp/tmux-1000/default,1,0");
        terminal_env(&mut cmd, |_| None);
        assert_eq!(cmd.get_env("TERM"), Some(OsStr::new("xterm-256color")));
        assert_eq!(cmd.get_env("COLORTERM"), Some(OsStr::new("truecolor")));
        assert_eq!(cmd.get_env("TMUX"), None);
        assert!(cmd
            .get_env("LANG")
            .is_some_and(|lang| lang.to_string_lossy().ends_with("UTF-8")));
    }

    #[test]
    fn a_locale_the_supervisor_has_is_kept() {
        let mut cmd = CommandBuilder::new("/bin/sh");
        for key in pockymoe_runtime::supervisor_secret_env() {
            cmd.env_remove(key);
        }
        cmd.env("LANG", "zh_CN.UTF-8");
        terminal_env(&mut cmd, |name| {
            (name == "LANG").then(|| OsString::from("zh_CN.UTF-8"))
        });
        assert_eq!(cmd.get_env("LANG"), Some(OsStr::new("zh_CN.UTF-8")));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod command_running_tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for(hub: &ShellHub, id: &str, expected: bool) -> Option<bool> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let running = hub.command_running(id);
            if running == Some(expected) || Instant::now() > deadline {
                return running;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn a_running_command_is_told_apart_from_the_prompt() {
        let hub = ShellHub::default();
        let cwd = std::env::temp_dir();
        let (id, _) = hub
            .create("thread", "workspace", cwd.to_str().unwrap(), 80, 24, None)
            .unwrap();
        assert_eq!(wait_for(&hub, &id, false), Some(false));
        hub.write(&id, "sleep 5\n").unwrap();
        assert_eq!(wait_for(&hub, &id, true), Some(true));
        assert_eq!(hub.get(&id).unwrap()["commandRunning"], true);
        hub.write(&id, "\u{3}").unwrap();
        assert_eq!(wait_for(&hub, &id, false), Some(false));
        hub.terminate(&id).unwrap();
    }

    #[test]
    fn the_current_folder_follows_cd_under_the_name_the_workspace_was_opened_with() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir_all(real.join("src/inner")).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let link = link.to_str().unwrap().to_owned();
        let hub = ShellHub::default();
        let (id, _) = hub
            .create("thread", "workspace", &link, 80, 24, None)
            .unwrap();
        let wait = |expected: String| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let current = hub.current_dir(&id);
                if current.as_deref() == Some(&expected) || Instant::now() > deadline {
                    assert_eq!(current, Some(expected));
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        };
        wait(link.clone());
        hub.write(&id, "cd src/inner\n").unwrap();
        wait(format!("{link}/src/inner"));
        hub.write(&id, "cd /\n").unwrap();
        wait("/".into());
        hub.terminate(&id).unwrap();
    }
}

#[cfg(test)]
mod replay_tests {
    use super::*;

    #[test]
    fn a_trimmed_replay_restores_the_modes_a_full_screen_program_set_at_startup() {
        let mut replay = ReplayBuffer::default();
        // Codex: alternate screen, mouse tracking, SGR encoding, bracketed paste;
        // the last sequence is split across two chunks.
        replay.push("$ codex\r\n\x1b[?2004h\x1b[?1049h\x1b[?1007l\x1b[?1000h\x1b[?10");
        replay.push("02h\x1b[?1003h\x1b[?1006h\x1b[?25l");
        assert_eq!(
            replay.snapshot(),
            replay.data,
            "nothing dropped, nothing added"
        );
        // Then it only repaints, past the window, without newlines.
        let frame = format!("\x1b[3;1H\x1b[Kredraw {}", "x".repeat(60));
        for _ in 0..(REPLAY_LIMIT / frame.len() + 50) {
            replay.push(&frame);
        }
        let snapshot = replay.snapshot();
        assert!(
            snapshot
                .starts_with("\x1b[?2004h\x1b[?1049h\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h"),
            "{:?}",
            &snapshot[..80]
        );
        assert!(
            !snapshot.contains("\x1b[?1007h") && !snapshot.contains("\x1b[?25h"),
            "modes turned off stay off"
        );
        // The kept output starts at an escape sequence, not inside one.
        let body = &snapshot[snapshot.find("\x1b[3;1H").unwrap()..];
        assert_eq!(body.len(), replay.data.len());
        assert!(replay.data.starts_with('\x1b'), "{:?}", &replay.data[..20]);
        assert!(replay.data.len() <= REPLAY_LIMIT);

        // Leaving the program turns them off again.
        replay.push("\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?1049l\x1b[?25h$ ");
        let snapshot = replay.snapshot();
        assert!(
            snapshot.starts_with("\x1b[?2004h\x1b[?25h"),
            "{:?}",
            &snapshot[..40]
        );
        assert!(!snapshot[..40].contains("1049h"));
    }

    #[test]
    fn ris_and_decstr_clear_tracked_modes_even_across_chunk_boundaries() {
        let mut replay = ReplayBuffer::default();
        replay.push("\x1b[?2004h\x1b[?1049h\x1b[?1000h");
        // Full reset (RIS = ESC c) split across two reads.
        replay.push("before\x1b");
        replay.push("cafter\r\n");
        let filler = format!("normal line {}\r\n", "a".repeat(64));
        for _ in 0..(REPLAY_LIMIT / filler.len() + 20) {
            replay.push(&filler);
        }
        let snapshot = replay.snapshot();
        assert!(
            !snapshot.starts_with("\x1b[?"),
            "RIS should clear prior private modes, got {:?}",
            &snapshot[..40]
        );

        // Soft reset (DECSTR = CSI ! p) split across reads.
        replay.push("\x1b[?1049h\x1b[?1006h\x1b[!");
        replay.push("pback-to-normal\r\n");
        for _ in 0..(REPLAY_LIMIT / filler.len() + 20) {
            replay.push(&filler);
        }
        let snapshot = replay.snapshot();
        assert!(
            !snapshot.starts_with("\x1b[?"),
            "DECSTR should clear prior private modes, got {:?}",
            &snapshot[..40]
        );
    }
}

#[cfg(all(test, unix))]
mod isolation_and_diagnostics_tests {
    use super::*;
    use std::time::{Duration, Instant};
    use tokio::sync::broadcast::error::TryRecvError;

    #[test]
    fn noisy_terminal_does_not_lag_or_drop_output_from_another_terminal() {
        let hub = ShellHub::default();
        let cwd = std::env::temp_dir();
        let (quiet_id, _) = hub
            .create("t-iso", "w-iso", cwd.to_str().unwrap(), 80, 24, None)
            .unwrap();
        let (noisy_id, _) = hub
            .create("t-iso", "w-iso", cwd.to_str().unwrap(), 80, 24, None)
            .unwrap();

        let mut attached = hub.attach(&quiet_id).unwrap();

        // Flood the second terminal well past the old global 256-slot channel.
        hub.push_synthetic_output_for_test(&noisy_id, 600).unwrap();

        hub.write(&quiet_id, "printf 'isolated-output-marker\\n'\n")
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut collected = attached.replay;
        while Instant::now() < deadline && !collected.contains("isolated-output-marker") {
            match attached.receiver.try_recv() {
                Ok(chunk) => {
                    assert_eq!(chunk.shell_id, quiet_id);
                    if chunk.seq > attached.seq {
                        collected.push_str(&chunk.data);
                    }
                }
                Err(TryRecvError::Empty) => thread::sleep(Duration::from_millis(20)),
                Err(TryRecvError::Lagged(skipped)) => {
                    panic!("quiet terminal receiver lagged by {skipped} chunks because of another terminal");
                }
                Err(TryRecvError::Closed) => panic!("quiet terminal channel closed early"),
            }
        }
        assert!(
            collected.contains("isolated-output-marker"),
            "quiet terminal output missing; saw {collected:?}"
        );

        let info = hub.get(&quiet_id).unwrap();
        let diag = &info["diagnostics"];
        assert!(
            diag["ptyBytesRead"].as_u64().unwrap() >= "isolated-output-marker".len() as u64,
            "expected ptyBytesRead to count output bytes, got {diag:?}"
        );
        assert!(diag["ptyChunksRead"].as_u64().unwrap() >= 1);
        assert!(diag["replayBytes"].as_u64().unwrap() >= "isolated-output-marker".len() as u64);
        assert_eq!(diag["laggedChunks"].as_u64().unwrap(), 0);

        hub.terminate(&quiet_id).unwrap();
        hub.terminate(&noisy_id).unwrap();
    }
}
