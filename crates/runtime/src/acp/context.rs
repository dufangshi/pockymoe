use crate::context_inspection::{CodexTraceReader, InspectionState};
use anyhow::Result;
use serde_json::Value;
use std::{path::Path, sync::Arc, time::Duration};

/// Where adapter releases keep the ACP v1 application, newest layout last.
const CLAUDE_V1_MODULES: [&str; 2] = ["dist/acp-agent.js", "dist/v1/acp-agent.js"];

/// Only wrap the known installed package. Custom executables keep their own
/// protocol, and so does a release whose layout this build does not know: the
/// bridge is optional, and a session must start without it.
pub(super) fn claude_command(command: &str, root: &Path) -> Result<Option<String>> {
    let parsed = super::rpc::parse_spawn_command(command)?;
    if !parsed.args.is_empty() {
        return Ok(None);
    }
    let Ok(executable) = std::fs::canonicalize(&parsed.program) else {
        return Ok(None);
    };
    let Some(directory) = executable.parent().and_then(Path::parent) else {
        return Ok(None);
    };
    let package = std::fs::read(directory.join("package.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if package
        .as_ref()
        .is_none_or(|v| v["name"] != "@agentclientprotocol/claude-agent-acp")
        || !["dist/managed-policy.js", "dist/utils.js"]
            .iter()
            .all(|module| directory.join(module).is_file())
    {
        return Ok(None);
    }
    let Some(module) = CLAUDE_V1_MODULES.into_iter().find(|module| {
        std::fs::read_to_string(directory.join(module))
            .is_ok_and(|source| source.contains("export function v1AgentApp"))
    }) else {
        tracing::warn!(
            adapter = %directory.display(),
            version = package.as_ref().and_then(|v| v["version"].as_str()).unwrap_or("unknown"),
            "Claude adapter layout is not recognized; context inspection is unavailable for it"
        );
        return Ok(None);
    };
    std::fs::create_dir_all(root)?;
    let script = root.join("claude-context-bridge.mjs");
    let body = include_str!("claude-context-bridge.mjs");
    if std::fs::read_to_string(&script).ok().as_deref() != Some(body) {
        std::fs::write(&script, body)?;
    }
    Ok(Some(shell_words::join([
        "node",
        &script.to_string_lossy(),
        &directory.to_string_lossy(),
        module,
    ])))
}

/// How soon the Codex trace is read again after it last grew. Each usage report
/// reads the trace itself (`native_usage`), so this timer only catches a
/// request whose completion no report follows, or one written just after the
/// report. A step's composition only has to arrive before the next request's
/// usage, seconds later, so a quarter of a second is plenty.
const OBSERVE_ACTIVE: Duration = Duration::from_millis(250);
/// The longest wait between reads of a trace that stopped growing. Each quiet
/// read doubles the wait up to this (250 ms, 0.5 s, 1 s, 2 s), so approval
/// waits, plan reviews and long tool runs cost one cheap read every 2 s.
const OBSERVE_IDLE: Duration = Duration::from_secs(2);

/// What reading one process's Codex trace needs, to publish what it finds.
#[derive(Clone)]
struct TraceWatch {
    reader: Arc<std::sync::Mutex<CodexTraceReader>>,
    state: Arc<InspectionState>,
    session: String,
    thread: String,
    bus: crate::actor::EventBus,
}

impl TraceWatch {
    /// Reads what the trace gained, publishes the snapshots it completes and
    /// returns the reader's progress afterwards.
    async fn read(&self) -> Option<u64> {
        let reader = self.reader.clone();
        let (snapshots, progress) = tokio::task::spawn_blocking(move || {
            let mut reader = reader.lock().unwrap();
            (reader.poll(), reader.progress())
        })
        .await
        .ok()?;
        for snapshot in snapshots {
            crate::context_inspection::emit(
                &self.state,
                &self.session,
                &self.thread,
                &self.bus,
                snapshot,
            );
        }
        Some(progress)
    }
}

/// Reads a Codex trace on a timer while a turn runs. Dropping it stops the
/// timer, so a turn that is abandoned midway cannot leave it running.
pub(crate) struct ContextObserver {
    watch: TraceWatch,
    _stop: tokio_util::sync::DropGuard,
    #[cfg(test)]
    task: tokio::task::JoinHandle<()>,
}

impl ContextObserver {
    /// The turn ended: stop the timer and read the trace once more, so a
    /// request that completed after the last usage report still shows.
    pub(crate) fn finish(self) {
        let watch = self.watch.clone();
        drop(self);
        if watch.state.enabled() {
            tokio::spawn(async move {
                watch.read().await;
            });
        }
    }
}

/// `None` while inspection is off: nothing would be shown, so nothing is read.
pub(crate) fn observer(
    reader: Arc<std::sync::Mutex<CodexTraceReader>>,
    state: Arc<InspectionState>,
    session: String,
    thread: String,
    bus: crate::actor::EventBus,
) -> Option<ContextObserver> {
    if !state.enabled() {
        return None;
    }
    let watch = TraceWatch {
        reader,
        state,
        session,
        thread,
        // A snapshot describes the session; it may land after the turn closed.
        bus: bus.session_observation(),
    };
    let stop = tokio_util::sync::CancellationToken::new();
    let cancel = stop.clone();
    let timer = watch.clone();
    let task = tokio::spawn(async move {
        let mut wait = OBSERVE_ACTIVE;
        let mut seen = None;
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => break,
                _ = tokio::time::sleep(wait) => {}
            }
            // Turned off during the turn: nothing more is shown, so stop.
            if !timer.state.enabled() {
                break;
            }
            let progress = timer.read().await;
            wait = if progress != seen {
                OBSERVE_ACTIVE
            } else {
                (wait * 2).min(OBSERVE_IDLE)
            };
            seen = progress;
        }
    });
    #[cfg(not(test))]
    drop(task);
    Some(ContextObserver {
        watch,
        _stop: stop.drop_guard(),
        #[cfg(test)]
        task,
    })
}

/// A native usage report: learn the window, read the trace (the response it
/// counts is usually recorded by now, and showing its snapshot at once keeps
/// the panel from marking details stale until the next timed read), and
/// otherwise re-offer the snapshot whose total the report confirms.
pub(crate) fn native_usage(
    reader: Option<&Arc<std::sync::Mutex<CodexTraceReader>>>,
    usage: &Value,
    state: Option<&Arc<InspectionState>>,
    session: &str,
    thread: &str,
    bus: &crate::actor::EventBus,
) {
    if let (Some(reader), Some(state)) = (reader, state.filter(|s| s.enabled())) {
        let (reader, state, usage, session, thread, bus) = (
            reader.clone(),
            state.clone(),
            usage.clone(),
            session.to_string(),
            thread.to_string(),
            bus.session_observation(),
        );
        tokio::spawn(async move {
            let snapshots = tokio::task::spawn_blocking(move || {
                let mut reader = reader.lock().unwrap();
                reader.native_usage(&usage);
                let mut snapshots = reader.poll();
                if snapshots.is_empty() {
                    snapshots.extend(reader.matching_native_snapshot(&usage));
                }
                snapshots
            })
            .await
            .unwrap_or_default();
            for snapshot in snapshots {
                crate::context_inspection::emit(&state, &session, &thread, &bus, snapshot);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::claude_command;
    use std::path::Path;

    mod trace {
        use super::super::*;
        use crate::context_inspection::{save_settings, InspectionState};
        use serde_json::json;
        use std::io::Write;

        struct Fixture {
            _dir: tempfile::TempDir,
            bundle: std::path::PathBuf,
            reader: Arc<std::sync::Mutex<CodexTraceReader>>,
            state: Arc<InspectionState>,
            bus: crate::actor::EventBus,
        }

        /// A trace holding one started request; `complete` writes its response.
        fn fixture(enabled: bool) -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            let db_path = dir.path().join("db.sqlite");
            let db = crate::db::Database::open(&db_path).unwrap();
            save_settings(&db, enabled).unwrap();
            let state = Arc::new(InspectionState::new(&db, &db_path));
            let bundle = dir.path().join("traces/bundle");
            std::fs::create_dir_all(bundle.join("payloads")).unwrap();
            let request =
                json!({"input":[{"type":"message","role":"user","content":[{"text":"hello"}]}]});
            std::fs::write(bundle.join("payloads/1.json"), request.to_string()).unwrap();
            let started = json!({"thread_id":"session","payload":{"type":"inference_started","thread_id":"session","inference_call_id":"call","codex_turn_id":"turn","model":"m","request_payload":{"path":"payloads/1.json"}}});
            std::fs::write(bundle.join("trace.jsonl"), format!("{started}\n")).unwrap();
            let reader = Arc::new(std::sync::Mutex::new(CodexTraceReader::new(
                dir.path().join("traces"),
                "session".into(),
            )));
            reader
                .lock()
                .unwrap()
                .native_usage(&json!({"modelContextWindow":1000}));
            Fixture {
                _dir: dir,
                bundle,
                reader,
                state,
                bus: crate::actor::EventBus::new(),
            }
        }

        impl Fixture {
            fn complete(&self) {
                std::fs::write(
                    self.bundle.join("payloads/2.json"),
                    json!({"token_usage":{"input_tokens":100,"total_tokens":110},"output_items":[]})
                        .to_string(),
                )
                .unwrap();
                let completed = json!({"thread_id":"session","payload":{"type":"inference_completed","inference_call_id":"call","response_payload":{"path":"payloads/2.json"}}});
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(self.bundle.join("trace.jsonl"))
                    .unwrap()
                    .write_all(format!("{completed}\n").as_bytes())
                    .unwrap();
            }
            fn observer(&self) -> Option<ContextObserver> {
                observer(
                    self.reader.clone(),
                    self.state.clone(),
                    "session".into(),
                    "thread".into(),
                    self.bus.clone(),
                )
            }
        }

        async fn snapshot(
            events: &mut tokio::sync::broadcast::Receiver<pockymoe_protocol::ThreadEventEnvelope>,
            within: Duration,
        ) -> Option<serde_json::Value> {
            tokio::time::timeout(within, async {
                loop {
                    let event = events.recv().await.unwrap();
                    if let Some(details) = event.payload.pointer("/contextUsage/details") {
                        return details.clone();
                    }
                }
            })
            .await
            .ok()
        }

        #[tokio::test]
        async fn the_observer_runs_only_while_inspection_is_on() {
            let off = fixture(false);
            assert!(off.observer().is_none(), "nothing to show, nothing to read");

            let on = fixture(true);
            let ContextObserver { task, .. } = on.observer().unwrap();
            on.state.set_enabled(false);
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .expect("turning inspection off stops the observer")
                .unwrap();

            // A turn dropped midway (never reaching `finish`) stops it too.
            on.state.set_enabled(true);
            let ContextObserver { task, _stop, .. } = on.observer().unwrap();
            drop(_stop);
            tokio::time::timeout(Duration::from_millis(500), task)
                .await
                .expect("dropping the observer stops its timer")
                .unwrap();
        }

        #[tokio::test]
        async fn a_usage_report_reads_the_trace_so_its_snapshot_is_current() {
            let fixture = fixture(true);
            let mut events = fixture.bus.subscribe();
            fixture.complete();
            // No observer: the report alone reads the response it counts.
            native_usage(
                Some(&fixture.reader),
                &json!({"modelContextWindow":1000,"used":110,"size":1000}),
                Some(&fixture.state),
                "session",
                "thread",
                &fixture.bus,
            );
            let details = snapshot(&mut events, Duration::from_secs(2))
                .await
                .expect("the report publishes the matching snapshot");
            assert_eq!(details["usedTokens"], 110);
        }

        #[tokio::test]
        async fn finishing_a_turn_reads_what_the_trace_still_holds() {
            let fixture = fixture(true);
            let mut events = fixture.bus.subscribe();
            let observer = fixture.observer().unwrap();
            fixture.complete();
            // Before the observer's first timed read, which then never comes.
            observer.finish();
            let details = snapshot(&mut events, Duration::from_secs(2))
                .await
                .expect("the final read publishes the completed request");
            assert_eq!(details["usedTokens"], 110);
        }
    }

    fn adapter(root: &Path, files: &[(&str, &str)]) -> String {
        std::fs::create_dir_all(root.join("dist")).unwrap();
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"@agentclientprotocol/claude-agent-acp","version":"0.0.0"}"#,
        )
        .unwrap();
        std::fs::write(root.join("dist/index.js"), "").unwrap();
        for (path, body) in files {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
        root.join("dist/index.js").to_string_lossy().into_owned()
    }

    #[test]
    fn the_claude_bridge_follows_the_adapter_layout_and_is_skipped_for_an_unknown_one() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = dir.path().join("bridge");
        let app = "export function v1AgentApp(logger, onAgent) {}";
        let common = [("dist/managed-policy.js", ""), ("dist/utils.js", "")];
        let with = |name: &str, extra: &[(&str, &str)]| {
            let files: Vec<_> = common.iter().chain(extra).copied().collect();
            claude_command(&adapter(&dir.path().join(name), &files), &bridge).unwrap()
        };
        // Through 0.102 the application sat in dist/; 0.104 moved it under dist/v1/.
        let old = with("old", &[("dist/acp-agent.js", app)]).unwrap();
        assert!(old.ends_with(" dist/acp-agent.js"), "{old}");
        let new = with("new", &[("dist/v1/acp-agent.js", app)]).unwrap();
        assert!(new.ends_with(" dist/v1/acp-agent.js"), "{new}");
        assert!(bridge.join("claude-context-bridge.mjs").is_file());
        // A layout this build does not know, a module without the export, a
        // missing executable: the adapter starts as installed, never an error.
        assert_eq!(with("moved", &[("dist/elsewhere.js", app)]), None);
        assert_eq!(
            with(
                "renamed",
                &[("dist/v1/acp-agent.js", "export function other() {}")]
            ),
            None
        );
        assert_eq!(
            claude_command("/nonexistent/claude-agent-acp", &bridge).unwrap(),
            None
        );
        assert_eq!(
            claude_command("claude-agent-acp --flag", &bridge).unwrap(),
            None
        );
    }
}
