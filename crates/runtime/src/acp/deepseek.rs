//! DSH bridge. A plugin inserted with DSH's `--patch` into the ACP-owned process
//! reverse-connects after `appReady`, before ACP initialize/new, so the provider
//! catalog is complete. ACP keeps prompts, tools, permissions and cancellation;
//! the bridge carries metadata, allowlisted DSH Remote calls, projection views,
//! live assistant text and human questions. It never writes to the ACP stdio.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use pockymoe_protocol::{AgentProviderCapabilitiesDto, ModelOptionDto, ThreadSubagentDto};
use serde_json::{json, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{tcp::OwnedWriteHalf, TcpListener},
    sync::{broadcast, oneshot, Mutex},
};

use super::modes::ProductSessionPolicy;
use crate::actor::{SteerMode, SteerOutcome, Unconfirmed};

/// DSH reads its process-wide sandbox default from this variable at boot.
pub(super) const PERMISSION_ENV: &str = "DSH_PERMISSION_MODE";
const PROTOCOL: u64 = 1;
const MAX_LINE: u64 = 2 * 1024 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const DISCONNECT_SETTLE: Duration = Duration::from_secs(2);
/// `/compact` summarizes with a model call; mode commands return at once.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(600);
/// Commands that only switch session state; callers may hold session locks.
const MODE_COMMANDS: [&str; 2] = ["/permission", "/plan"];

pub(super) struct Launch {
    listener: TcpListener,
    token: String,
    directory: tempfile::TempDir,
}

/// DSH's ACP bundle overlay applied on top of the `web` profile so DSH runs
/// the owner's `web` plugins and persists console settings into `profiles/web`,
/// taken from the installed release so it always matches its version.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Composition {
    pub profile: &'static str,
    pub patches: Vec<PathBuf>,
}

/// Find the ACP bundle (`@deepseek-ai/dsh-acp-app`) that ships with the `dsh`
/// executable so Pockymoe can boot `--profile web --patch <dsh-acp-app>`.
/// Any doubt (unknown layout, version skew) keeps the plain `--profile acp` composition.
pub(super) fn native_composition(executable: &Path) -> Option<Composition> {
    let acp_app = std::env::var_os("POCKYMOE_DSH_ACP_APP")
        .map(PathBuf::from)
        .or_else(|| {
            let package = dsh_package(executable)?;
            [
                package.join("node_modules/@deepseek-ai/dsh-acp-app"),
                package.parent()?.join("dsh-acp-app"),
            ]
            .into_iter()
            .find(|candidate| candidate.join("package.json").is_file())
            .filter(|candidate| same_release(&package, candidate))
        })?;
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(acp_app.join("package.json")).ok()?).ok()?;
    let patches = bundle_patches(&acp_app, &manifest["dsh"]["bundle"]["patch"])?;
    (!patches.is_empty() && patches.iter().all(|patch| patch.is_file())).then_some(Composition {
        profile: "web",
        patches,
    })
}

fn bundle_patches(bundle_dir: &Path, raw: &Value) -> Option<Vec<PathBuf>> {
    if let Some(single) = raw.as_str() {
        return Some(vec![bundle_dir.join(single)]);
    }
    raw.as_array()?
        .iter()
        .map(|patch| Some(bundle_dir.join(patch.as_str()?)))
        .collect()
}

/// Rewrite the launch command's `--profile acp` argument to `profile`.
pub(super) fn apply_profile(command: &mut String, profile: &str) {
    if let Some(mut words) = shell_words::split(command).ok() {
        let mut changed = false;
        let mut index = 0;
        while index < words.len() {
            if words[index] == "--profile" && index + 1 < words.len() {
                if words[index + 1] != profile {
                    words[index + 1] = profile.to_string();
                    changed = true;
                }
                break;
            }
            if let Some(rest) = words[index].strip_prefix("--profile=") {
                if rest != profile {
                    words[index] = format!("--profile={profile}");
                    changed = true;
                }
                break;
            }
            index += 1;
        }
        if !changed
            && !words
                .iter()
                .any(|w| w == "--profile" || w.starts_with("--profile="))
        {
            words.push("--profile".into());
            words.push(profile.into());
            changed = true;
        }
        if changed {
            *command = shell_words::join(&words);
        }
    }
}

/// Carry over Pockymoe-managed upstream provider routes from a pre-P1 `acp`
/// profile into `profiles/web/cordis.patch.yml` without overwriting anything
/// the owner already configured in `web` and without modifying `profiles/acp`.
/// Returns `Ok(true)` if `profiles/web/cordis.patch.yml` was updated.
pub(super) fn sync_legacy_acp_to_web(dsh_home: &Path) -> Result<bool> {
    use serde_yaml::Value as Yaml;

    let acp_patch = dsh_home.join("profiles/acp/cordis.patch.yml");
    let Ok(acp_raw) = std::fs::read_to_string(&acp_patch) else {
        return Ok(false);
    };
    let acp_doc: Yaml = serde_yaml::from_str(&acp_raw).context("parse legacy acp patch")?;
    let Some(acp_rows) = acp_doc.as_sequence() else {
        return Ok(false);
    };

    // Collect Pockymoe-managed routes from profiles/acp:
    // - `llm-pi-ai` providers named `remote-codex` or `remote-codex-*`
    // - `llm-deepseek` configured with `apiKeyEnv: REMOTE_CODEX_DSH_*`
    // - `agent-default-model` pointing to a `remote-codex*` provider
    let mut managed_pi_ai: Vec<(Yaml, Yaml)> = Vec::new();
    let mut managed_deepseek: Option<Yaml> = None;
    let mut managed_default_model: Option<Yaml> = None;
    for row in acp_rows {
        if row.get("insert").is_some() {
            continue;
        }
        match row.get("id").and_then(Yaml::as_str) {
            Some("llm-pi-ai") => {
                if let Some(providers) = row
                    .get("config")
                    .and_then(|c| c.get("providers"))
                    .and_then(Yaml::as_mapping)
                {
                    for (k, v) in providers {
                        if let Some(name) = k.as_str() {
                            if name == "remote-codex" || name.starts_with("remote-codex-") {
                                managed_pi_ai.push((k.clone(), v.clone()));
                            }
                        }
                    }
                }
            }
            Some("llm-deepseek") => {
                let managed_key = row
                    .get("config")
                    .and_then(|c| c.get("apiKeyEnv"))
                    .and_then(Yaml::as_str)
                    .is_some_and(|env| env.starts_with("REMOTE_CODEX_DSH_"));
                if managed_key {
                    managed_deepseek = Some(row.clone());
                }
            }
            Some("agent-default-model") => {
                let is_managed = row
                    .get("config")
                    .and_then(|c| c.get("provider"))
                    .and_then(Yaml::as_str)
                    .is_some_and(|p| p == "remote-codex" || p.starts_with("remote-codex-"));
                if is_managed {
                    managed_default_model = Some(row.clone());
                }
            }
            _ => {}
        }
    }

    if managed_pi_ai.is_empty() && managed_deepseek.is_none() && managed_default_model.is_none() {
        return Ok(false);
    }

    let web_dir = dsh_home.join("profiles/web");
    let web_patch = web_dir.join("cordis.patch.yml");
    let existed = web_patch.is_file();
    let mut web_doc: Yaml = if existed {
        let raw = std::fs::read_to_string(&web_patch).context("read web patch")?;
        if raw.trim().is_empty() {
            Yaml::Sequence(Vec::new())
        } else {
            serde_yaml::from_str(&raw).context("parse web patch")?
        }
    } else {
        Yaml::Sequence(Vec::new())
    };
    let Some(web_rows) = web_doc.as_sequence_mut() else {
        return Ok(false);
    };

    let mut changed = false;

    if !managed_pi_ai.is_empty() {
        let existing_keys: std::collections::HashSet<String> = web_rows
            .iter()
            .filter(|r| {
                r.get("insert").is_none() && r.get("id").and_then(Yaml::as_str) == Some("llm-pi-ai")
            })
            .filter_map(|r| {
                r.get("config")
                    .and_then(|c| c.get("providers"))
                    .and_then(Yaml::as_mapping)
            })
            .flat_map(|m| m.keys().filter_map(|k| k.as_str().map(str::to_string)))
            .collect();
        let missing: Vec<(Yaml, Yaml)> = managed_pi_ai
            .into_iter()
            .filter(|(k, _)| k.as_str().is_some_and(|name| !existing_keys.contains(name)))
            .collect();
        if !missing.is_empty() {
            if let Some(row) = web_rows.iter_mut().rev().find(|r| {
                r.get("insert").is_none() && r.get("id").and_then(Yaml::as_str) == Some("llm-pi-ai")
            }) {
                if let Some(map) = row.as_mapping_mut() {
                    let config = map
                        .entry(Yaml::String("config".into()))
                        .or_insert_with(|| Yaml::Mapping(Default::default()));
                    if let Some(cfg_map) = config.as_mapping_mut() {
                        let providers = cfg_map
                            .entry(Yaml::String("providers".into()))
                            .or_insert_with(|| Yaml::Mapping(Default::default()));
                        if let Some(prov_map) = providers.as_mapping_mut() {
                            for (k, v) in missing {
                                prov_map.insert(k, v);
                                changed = true;
                            }
                        }
                    }
                }
            } else {
                let mut prov_map = serde_yaml::Mapping::new();
                for (k, v) in missing {
                    prov_map.insert(k, v);
                }
                let mut cfg_map = serde_yaml::Mapping::new();
                cfg_map.insert(Yaml::String("providers".into()), Yaml::Mapping(prov_map));
                let mut row = serde_yaml::Mapping::new();
                row.insert(Yaml::String("id".into()), Yaml::String("llm-pi-ai".into()));
                row.insert(Yaml::String("config".into()), Yaml::Mapping(cfg_map));
                web_rows.push(Yaml::Mapping(row));
                changed = true;
            }
        }
    }

    if let Some(deepseek_row) = managed_deepseek {
        let has_deepseek = web_rows.iter().any(|r| {
            r.get("insert").is_none() && r.get("id").and_then(Yaml::as_str) == Some("llm-deepseek")
        });
        if !has_deepseek {
            web_rows.push(deepseek_row);
            changed = true;
        }
    }

    if let Some(default_row) = managed_default_model {
        let has_default = web_rows.iter().any(|r| {
            r.get("insert").is_none()
                && r.get("id").and_then(Yaml::as_str) == Some("agent-default-model")
        });
        if !has_default {
            web_rows.push(default_row);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    std::fs::create_dir_all(&web_dir)?;
    if existed {
        let backup_dir = web_dir.join(".remote-codex/backups/acp-migration");
        let _ = std::fs::create_dir_all(&backup_dir);
        let backup_path = backup_dir.join("cordis.patch.yml");
        if !backup_path.exists() {
            let _ = std::fs::copy(&web_patch, &backup_path);
        }
    }
    std::fs::write(&web_patch, serde_yaml::to_string(&web_doc)?)?;
    Ok(true)
}

fn dsh_package(executable: &Path) -> Option<PathBuf> {
    let resolved = std::fs::canonicalize(executable).ok()?;
    // npm links bin/dsh to <package>/lib/bin.js; Windows shims sit beside node_modules.
    [
        resolved.parent()?.parent().map(Path::to_path_buf),
        resolved
            .parent()
            .map(|dir| dir.join("node_modules/@deepseek-ai/dsh")),
    ]
    .into_iter()
    .flatten()
    .find(|candidate| package_name(candidate).as_deref() == Some("@deepseek-ai/dsh"))
}

fn package_name(dir: &Path) -> Option<String> {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(dir.join("package.json")).ok()?).ok()?;
    manifest["name"].as_str().map(str::to_string)
}

fn same_release(dsh: &Path, web_app: &Path) -> bool {
    let version = |dir: &Path| -> Option<String> {
        let manifest: Value =
            serde_json::from_slice(&std::fs::read(dir.join("package.json")).ok()?).ok()?;
        manifest["version"].as_str().map(str::to_string)
    };
    version(dsh).is_some() && version(dsh) == version(web_app)
}

/// Read the configured default `(provider, model)` route from `profiles/web/cordis.patch.yml`.
/// Because `profiles/web/cordis.patch.yml` runs before `--patch dsh-acp-app`, any `id: acp`
/// row inside `profiles/web` is skipped by Cordis; passing the route via our trailing
/// `patch.json` ensures default-model sessions also initialize ACP with the user's route.
pub(super) fn default_web_route(dsh_home: &Path) -> Option<(String, String)> {
    use serde_yaml::Value as Yaml;
    let raw = std::fs::read_to_string(dsh_home.join("profiles/web/cordis.patch.yml")).ok()?;
    let doc: Yaml = serde_yaml::from_str(&raw).ok()?;
    let rows = doc.as_sequence()?;
    let read_pair = |target_id: &str| {
        rows.iter().rev().find_map(|row| {
            if row.get("insert").is_some()
                || row.get("id").and_then(Yaml::as_str) != Some(target_id)
            {
                return None;
            }
            let cfg = row.get("config")?;
            let provider = cfg.get("provider")?.as_str()?.trim();
            let model = cfg.get("model")?.as_str()?.trim();
            (!provider.is_empty() && !model.is_empty())
                .then(|| (provider.to_string(), model.to_string()))
        })
    };
    read_pair("agent-default-model").or_else(|| read_pair("acp"))
}

impl Launch {
    pub async fn prepare_with_default_route(
        command: &mut String,
        composition: Option<&Composition>,
        inspection: bool,
        model: Option<&str>,
        default_route: Option<(String, String)>,
        effort_patch: Option<Value>,
    ) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let token = uuid::Uuid::new_v4().to_string();
        #[cfg(unix)]
        let directory = {
            use std::os::unix::fs::PermissionsExt;
            tempfile::Builder::new()
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir()?
        };
        #[cfg(not(unix))]
        let directory = tempfile::tempdir()?;
        let plugin = directory.path().join("remote-codex-bridge.mjs");
        std::fs::write(&plugin, include_str!("deepseek-bridge.mjs"))?;
        let mut patches: Vec<PathBuf> = Vec::new();
        if let Some(composition) = composition {
            apply_profile(command, composition.profile);
            patches.extend(composition.patches.iter().cloned());
            // The Web host stays private to this process: an OS-chosen loopback
            // port, no URL on stdout (ACP framing) and no browser launch.
            // Keep overrides minimal so user UI/plugin settings in profiles/web remain editable.
            let overrides = directory.path().join("native.json");
            std::fs::write(
                &overrides,
                serde_json::to_vec(&json!([
                    {"id":"webserver","config":{"host":"127.0.0.1","port":0,"compression":"gzip",
                        "compressionLevel":1,"compressionThresholdBytes":1024}},
                    {"id":"web-runtime","config":{"openBrowser":false,"printUrl":false,
                        "surfaceContext":false,"trustedHosts":[]}},
                    {"id":"connection","config":{"trustedHosts":[]}}
                ]))?,
            )?;
            patches.push(overrides);
        }
        let mut entries = vec![json!({"insert":[{
            "id":"remote-codex-bridge", "name":plugin,
            "config":{"port":listener.local_addr()?.port(),"token":token,"contextInspection":inspection}
        }]})];
        // DSH's ACP advertises image prompts at `initialize` from its configured
        // model, which the bundle sets to a stale id. Boot it with the thread's
        // route (or the web profile's configured default route when none was given).
        if let Some((provider, model)) = model.and_then(route).or(default_route) {
            entries.push(json!({"id":"acp","config":{"provider":provider,"model":model}}));
        }
        entries.extend(effort_patch);
        let patch = directory.path().join("patch.json");
        std::fs::write(&patch, serde_json::to_vec(&entries)?)?;
        patches.push(patch);
        for patch in patches {
            command.push_str(" --patch ");
            if cfg!(windows) {
                // cmd.exe does not interpret POSIX single-quoted arguments.
                command.push_str(&format!("\"{}\"", patch.to_string_lossy()));
            } else {
                command.push_str(&shell_words::quote(&patch.to_string_lossy()));
            }
        }
        Ok(Self {
            listener,
            token,
            directory,
        })
    }

    /// Wait for the plugin's hello. Strangers without the token are dropped.
    pub async fn connect(self) -> Result<(Bridge, Value)> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            let (read, writer) = stream.into_split();
            let mut reader = BufReader::new(read);
            let mut line = String::new();
            if !matches!(
                tokio::time::timeout(
                    Duration::from_secs(3),
                    (&mut reader).take(MAX_LINE).read_line(&mut line)
                )
                .await,
                Ok(Ok(_))
            ) {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value["token"].as_str() != Some(self.token.as_str()) {
                continue;
            }
            if let Some(error) = value["error"].as_str() {
                bail!("DSH bridge: {error}");
            }
            let hello = value
                .get("hello")
                .cloned()
                .context("DSH bridge sent no hello")?;
            if hello["protocol"].as_u64() != Some(PROTOCOL) {
                bail!("DSH bridge protocol {} is not supported", hello["protocol"]);
            }
            let (events, _) = broadcast::channel(1024);
            let bridge = Bridge {
                writer: Arc::new(Mutex::new(writer)),
                pending: Default::default(),
                next_id: AtomicU64::new(1),
                events,
                failures: Default::default(),
                closed: Default::default(),
                _directory: self.directory,
            };
            // Keep the buffered reader: events may already follow the hello.
            bridge.spawn_reader(reader);
            return Ok((bridge, hello));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Activity {
    pub running: bool,
    pub root_running: bool,
    pub agents: Vec<ThreadSubagentDto>,
}

impl Activity {
    pub fn parse(message: &Value) -> Option<Self> {
        let running =
            message["running"]
                .as_bool()
                .or_else(|| match message["status"].as_str()? {
                    "running" => Some(true),
                    "idle" => Some(false),
                    _ => None,
                })?;
        let root_running = message["rootRunning"].as_bool().unwrap_or(running);
        let agents = message
            .get("activeSubagents")
            .and_then(|rows| serde_json::from_value(rows.clone()).ok())
            .unwrap_or_default();
        Some(Self {
            running,
            root_running,
            agents,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum BridgeEvent {
    Stream {
        session_id: String,
        attempt_id: String,
        kind: String,
        text: Option<String>,
        outcome: Option<String>,
    },
    Status {
        session_id: String,
        activity: Activity,
    },
    Projection {
        session_id: String,
        key: String,
        value: Value,
    },
    Context {
        session_id: String,
        value: Value,
    },
    Question {
        id: u64,
        session_id: String,
        questions: Value,
    },
    QuestionCancelled {
        id: u64,
    },
    /// DSH asks to approve a tool call (sandbox escalation) for the session
    /// or one of its subagents.
    Approval {
        id: u64,
        session_id: String,
        request: Value,
    },
    /// One model call's tokens (the session's or a descendant subagent's),
    /// as a delta report for the turn's usage accumulator.
    Usage {
        session_id: String,
        report: Value,
    },
    /// A slow subscriber missed events; re-read the session state.
    Lagged,
    Closed,
}

impl BridgeEvent {
    fn parse(message: &Value) -> Option<Self> {
        let session_id = || message["sessionId"].as_str().map(str::to_string);
        let text = |key: &str| message[key].as_str().map(str::to_string);
        Some(match message["event"].as_str()? {
            "stream" => Self::Stream {
                session_id: session_id()?,
                attempt_id: text("attemptId")?,
                kind: text("kind")?,
                text: text("text"),
                outcome: text("outcome"),
            },
            "status" => Self::Status {
                session_id: session_id()?,
                activity: Activity::parse(message)?,
            },
            "projection" => Self::Projection {
                session_id: session_id()?,
                key: text("key")?,
                value: message["value"].clone(),
            },
            "context" => Self::Context {
                session_id: session_id()?,
                value: message["value"].clone(),
            },
            "question" => Self::Question {
                id: message["questionId"].as_u64()?,
                session_id: session_id()?,
                questions: message["questions"].clone(),
            },
            "question-cancelled" => Self::QuestionCancelled {
                id: message["questionId"].as_u64()?,
            },
            "approval" => Self::Approval {
                id: message["questionId"].as_u64()?,
                session_id: session_id()?,
                request: message["request"].clone(),
            },
            "usage" => Self::Usage {
                session_id: session_id()?,
                report: usage_report(message)?,
            },
            _ => return None,
        })
    }
}

/// A DSH approval as an ACP-shaped permission request: one-shot choices only,
/// like DSH's own ACP bridge offers.
pub(super) fn approval_permission(asked: &Value) -> Value {
    let tool = asked["toolName"].as_str().unwrap_or("tool");
    let reason = asked["reason"]
        .as_str()
        .filter(|reason| !reason.trim().is_empty());
    let who = if asked["subagent"] == true {
        "A DSH subagent"
    } else {
        "DSH"
    };
    json!({
        "toolCall": {
            "toolCallId": asked["callId"],
            "title": format!("{who} asks to run {tool} with more access"),
            "kind": "execute",
            "rawInput": {"command": reason.unwrap_or(tool)},
        },
        "options": [
            {"optionId":"allow-once","name":"Allow once","kind":"allow_once"},
            {"optionId":"reject-once","name":"Reject","kind":"reject_once"},
        ],
    })
}

/// DSH counts input disjointly from cache reads and writes; the ACP-style
/// `cached*` names tell the usage parser to add them back into input.
fn usage_report(message: &Value) -> Option<Value> {
    let usage = &message["usage"];
    let number = |key: &str| usage[key].as_u64();
    let mut total = json!({
        "inputTokens": number("inputTokens")?,
        "outputTokens": number("outputTokens")?,
        "cachedReadTokens": number("cacheReadTokens").unwrap_or(0),
        "cachedWriteTokens": number("cacheWriteTokens").unwrap_or(0),
        "reasoningOutputTokens": number("reasoningTokens").unwrap_or(0),
    });
    if let Some(sum) = number("totalTokens") {
        total["totalTokens"] = json!(sum);
    }
    let mut report = json!({
        "total": total,
        "reportKind": "delta",
        "reportId": message["reportId"],
        "parent": message["parent"].as_bool().unwrap_or(true),
    });
    if let Some(model) = message["model"].as_str() {
        report["model"] = json!(model);
    }
    Some(report)
}

type Pending = std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value>>>>;
type FailureWatches = std::sync::Mutex<HashMap<(String, String), oneshot::Sender<String>>>;

pub(super) struct TurnWatch {
    failures: Arc<FailureWatches>,
    key: (String, String),
    receiver: oneshot::Receiver<String>,
}

impl Drop for TurnWatch {
    fn drop(&mut self) {
        self.failures.lock().unwrap().remove(&self.key);
    }
}

impl TurnWatch {
    pub async fn failure(&mut self) -> Option<String> {
        match (&mut self.receiver).await {
            Ok(message) => Some(message),
            Err(_) => {
                tokio::time::sleep(DISCONNECT_SETTLE).await;
                None
            }
        }
    }
}

pub(super) struct Bridge {
    writer: Arc<Mutex<OwnedWriteHalf>>,
    pending: Arc<Pending>,
    next_id: AtomicU64,
    events: broadcast::Sender<BridgeEvent>,
    failures: Arc<FailureWatches>,
    closed: Arc<AtomicBool>,
    _directory: tempfile::TempDir,
}

impl Bridge {
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    pub async fn watch_turn(&self, session_id: &str, turn_id: &str) -> Result<TurnWatch> {
        let (sender, receiver) = oneshot::channel();
        let watch = TurnWatch {
            failures: self.failures.clone(),
            key: (session_id.into(), turn_id.into()),
            receiver,
        };
        self.failures
            .lock()
            .unwrap()
            .insert(watch.key.clone(), sender);
        self.call(
            "watchTurn",
            json!({"sessionId":session_id,"turnId":turn_id}),
        )
        .await?;
        Ok(watch)
    }

    fn spawn_reader(&self, mut reader: BufReader<tokio::net::tcp::OwnedReadHalf>) {
        let pending = self.pending.clone();
        let events = self.events.clone();
        let failures = self.failures.clone();
        let closed = self.closed.clone();
        let writer = self.writer.clone();
        tokio::spawn(async move {
            loop {
                let mut line = String::new();
                match (&mut reader).take(MAX_LINE).read_line(&mut line).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) if !line.ends_with('\n') => break,
                    Ok(_) => {}
                }
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(id) = message.get("id").and_then(Value::as_u64) {
                    let result = match message.get("error") {
                        Some(error) => Err(anyhow!(
                            "{}",
                            error["message"]
                                .as_str()
                                .unwrap_or("DSH bridge call failed")
                        )),
                        None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    if let Some(sender) = pending.lock().unwrap().remove(&id) {
                        let _ = sender.send(result);
                    }
                } else if message["event"] == "turnFailed" {
                    if let (Some(session), Some(turn), Some(detail)) = (
                        message["sessionId"].as_str(),
                        message["turnId"].as_str(),
                        message["message"].as_str(),
                    ) {
                        if let Some(sender) = failures
                            .lock()
                            .unwrap()
                            .remove(&(session.into(), turn.into()))
                        {
                            let _ = sender.send(detail.into());
                        }
                    }
                } else if let Some(event) = BridgeEvent::parse(&message) {
                    let _ = events.send(event);
                }
            }
            // New calls fail at once; closing our side stops DSH from writing
            // questions and events that nobody reads.
            closed.store(true, Ordering::SeqCst);
            failures.lock().unwrap().clear();
            for (_, sender) in pending.lock().unwrap().drain() {
                let _ = sender.send(Err(Unconfirmed("DSH bridge disconnected".into()).into()));
            }
            let _ = events.send(BridgeEvent::Closed);
            let _ = writer.lock().await.shutdown().await;
        });
    }

    async fn write(&self, message: &Value) -> Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let mut writer = self.writer.lock().await;
        tokio::time::timeout(CALL_TIMEOUT, writer.write_all(&line))
            .await
            .map_err(|_| Unconfirmed("DSH bridge write timed out".into()))?
            .map_err(|error| Unconfirmed(format!("DSH bridge write failed: {error}")))?;
        Ok(())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_with_timeout(method, params, CALL_TIMEOUT).await
    }

    async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        if self.is_closed() {
            bail!("DSH bridge disconnected");
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, sender);
        let result = async {
            self.write(&json!({"id":id,"method":method,"params":params}))
                .await?;
            tokio::time::timeout(timeout, receiver)
                .await
                .map_err(|_| Unconfirmed(format!("DSH bridge {method} timed out")))?
                .map_err(|_| Unconfirmed("DSH bridge disconnected".into()))?
        }
        .await;
        self.pending.lock().unwrap().remove(&id);
        result
    }

    pub async fn steer(
        &self,
        session_id: &str,
        turn_id: &str,
        prompt: &str,
    ) -> Result<SteerOutcome> {
        let result = self
            .call(
                "steer",
                json!({"sessionId":session_id,"turnId":turn_id,"prompt":prompt}),
            )
            .await?;
        match result["outcome"].as_str() {
            Some("injected") => Ok(SteerOutcome::acknowledged(SteerMode::Injected)),
            Some("awakened") => Ok(SteerOutcome::acknowledged(SteerMode::Awakened)),
            Some("promptRequired") => bail!(
                "conflict: DSH did not take the message: {}",
                match result["reason"].as_str() {
                    Some("turnChanged") => "it is working on another turn",
                    _ => "the turn is no longer running",
                }
            ),
            _ => Err(Unconfirmed(format!(
                "conflict: DSH did not confirm steering delivery: {result}"
            ))
            .into()),
        }
    }

    pub async fn command(&self, session_id: &str, line: &str) -> Result<Value> {
        let timeout = if MODE_COMMANDS.iter().any(|mode| line.starts_with(mode)) {
            CALL_TIMEOUT
        } else {
            COMMAND_TIMEOUT
        };
        let response = self
            .call_with_timeout(
                "command",
                json!({"sessionId":session_id,"line":line}),
                timeout,
            )
            .await?;
        command_result(line, response)
    }

    pub async fn answer(&self, question: u64, result: Result<Value, String>) -> Result<()> {
        self.write(&match result {
            Ok(value) => json!({"answer":question,"result":value}),
            Err(error) => json!({"answer":question,"error":error}),
        })
        .await
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BridgeEvent> {
        self.events.subscribe()
    }
}

/// Standalone `dsh --profile web` console process for Settings -> Harnesses ->
/// DeepSeek Harness (no ACP thread attached). Holds the bridge's loopback proxy
/// port (where DSH's session cookie is kept device-side) and shuts down the
/// child cleanly on drop or idle reap.
pub struct StandaloneConsole {
    child: tokio::process::Child,
    _bridge: Bridge,
    port: u16,
    path: String,
}

impl StandaloneConsole {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub async fn stop(&mut self) {
        let _ = self.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await;
    }
}

/// Resolve the `dsh` executable on PATH (including Pockymoe's augmented PATH).
pub fn resolve_dsh_executable() -> Option<PathBuf> {
    super::catalog::resolve_executable("dsh")
}

/// Launch a standalone `dsh --profile web` process with only our private loopback
/// host overrides and bridge plugin, then start its device-side cookie-injecting
/// console proxy.
pub async fn spawn_standalone_console(
    dsh_executable: &Path,
    dsh_home: Option<&Path>,
) -> Result<StandaloneConsole> {
    if let Some(home) = dsh_home {
        if let Err(error) = sync_legacy_acp_to_web(home) {
            tracing::warn!(%error, "carrying over legacy DSH acp upstream routes to web failed");
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let token = uuid::Uuid::new_v4().to_string();
    let directory = tempfile::tempdir()?;
    let plugin = directory.path().join("remote-codex-bridge.mjs");
    std::fs::write(&plugin, include_str!("deepseek-bridge.mjs"))?;
    let overrides = directory.path().join("native.json");
    std::fs::write(
        &overrides,
        serde_json::to_vec(&json!([
            {"id":"webserver","config":{"host":"127.0.0.1","port":0,"compression":"gzip",
                "compressionLevel":1,"compressionThresholdBytes":1024}},
            {"id":"web-runtime","config":{"openBrowser":false,"printUrl":false,
                "surfaceContext":false,"trustedHosts":[]}},
            {"id":"connection","config":{"trustedHosts":[]}}
        ]))?,
    )?;
    let bridge_patch = directory.path().join("patch.json");
    std::fs::write(
        &bridge_patch,
        serde_json::to_vec(&json!([
            {"insert":[{
                "id":"remote-codex-bridge", "name":plugin,
                "config":{"port":listener.local_addr()?.port(),"token":token,"contextInspection":false}
            }]}
        ]))?,
    )?;
    let launch = Launch {
        listener,
        token,
        directory,
    };
    let mut cmd = tokio::process::Command::new(dsh_executable);
    cmd.args(["--profile", "web", "--patch"])
        .arg(&overrides)
        .arg("--patch")
        .arg(&bridge_patch)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    super::catalog::augment_path();
    if let Some(home) = dsh_home {
        cmd.env("DSH_HOME", home);
    }
    let mut child = cmd.spawn().context("Failed to start DeepSeek Harness")?;
    let connected = tokio::time::timeout(Duration::from_secs(45), launch.connect()).await;
    let (bridge, _hello) = match connected {
        Ok(Ok(pair)) => pair,
        other => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            match other {
                Ok(Err(error)) => return Err(error),
                Err(_) => bail!("Timed out waiting for DeepSeek Harness console startup"),
                _ => unreachable!(),
            }
        }
    };
    let reply = match bridge.call("console", json!({})).await {
        Ok(reply) => reply,
        Err(error) => {
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            return Err(error);
        }
    };
    let port = reply["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| anyhow!("DSH console returned no loopback port"))?;
    let path = reply["path"].as_str().unwrap_or("/").to_string();
    Ok(StandaloneConsole {
        child,
        _bridge: bridge,
        port,
        path,
    })
}

/// DSH answers an unregistered command with no result; that is not success.
fn command_result(line: &str, response: Value) -> Result<Value> {
    match response["result"]["kind"].as_str() {
        Some("success") => Ok(response),
        Some("error") => bail!(
            "DSH {line}: {}",
            response["result"]["text"].as_str().unwrap_or("failed")
        ),
        _ => bail!(
            "This DSH session has no command for {line} (its run mode or profile leaves it out)"
        ),
    }
}

/// ACP options are the selectable truth, including an uncatalogued current
/// model. Discovery adds each model's own reasoning levels and provider name;
/// ACP's reasoning option only describes the current model.
pub(super) fn catalog(
    acp: Vec<ModelOptionDto>,
    discovered: &Value,
    current_effort: Option<&str>,
) -> Vec<ModelOptionDto> {
    let discovered: Vec<ModelOptionDto> =
        serde_json::from_value(discovered.clone()).unwrap_or_default();
    acp.into_iter()
        .map(|mut model| {
            if let Some(known) = discovered.iter().find(|known| known.model == model.model) {
                model.display_name = known.display_name.clone();
                if !known.description.is_empty() {
                    model.description = known.description.clone();
                }
                model.supported_reasoning_efforts = known.supported_reasoning_efforts.clone();
                model.default_reasoning_effort = known.default_reasoning_effort.clone();
                model.input = known.input.clone();
            } else if model.is_default {
                model.default_reasoning_effort = current_effort.map(str::to_string);
            } else {
                model.supported_reasoning_efforts.clear();
                model.default_reasoning_effort = None;
            }
            model
        })
        .collect()
}

/// A DSH model value, `["provider","model"]`, split into its parts.
pub fn route(model: &str) -> Option<(String, String)> {
    serde_json::from_str::<[String; 2]>(model)
        .ok()
        .filter(|[provider, model]| !provider.is_empty() && !model.is_empty())
        .map(|[provider, model]| (provider, model))
}

/// Keep legacy IDs resumable while preferring isolated routes in a thread's
/// menu. The requesting thread's current ID may differ from the discovery
/// session's default, so callers supply it explicitly.
pub fn visible_models(models: &mut Vec<ModelOptionDto>, current: Option<&str>) {
    let has_isolated_routes = models.iter().any(|model| {
        serde_json::from_str::<[String; 2]>(&model.model)
            .is_ok_and(|[provider, _]| provider.starts_with("remote-codex-"))
    });
    models.retain(|model| {
        // A discovery session's default is not necessarily this thread's model.
        current == Some(model.model.as_str())
            || (current.is_none() && model.is_default)
            || !has_isolated_routes
            || serde_json::from_str::<[String; 2]>(&model.model)
                .map(|[provider, _]| provider != "remote-codex")
                .unwrap_or(true)
    });
}

/// Typed panel actions. The HTTP body never reaches DSH as a raw Remote call.
#[derive(Debug, PartialEq)]
pub(super) enum PanelAction {
    Refresh,
    Settings,
    UpdateSetting {
        ns: String,
        key: String,
        value: Value,
        revision: u64,
    },
    SetPluginEnabled {
        id: String,
        enabled: bool,
    },
    SetBundleEnabled {
        name: String,
        enabled: bool,
    },
    /// Stop autonomous work (goal rounds, background wakeups) outside a turn.
    Stop,
    /// Restart the idle session process so saved profile changes load.
    Restart,
    /// Switch the run mode (agent preset) before the first turn.
    SelectRunMode {
        id: String,
    },
    /// Address of DSH's native Web UI in this session's process.
    Console,
    /// Run a DSH command (built-in or plugin-registered) without a model turn.
    Command {
        line: String,
    },
}

impl PanelAction {
    pub fn parse(action: &Value) -> Result<Self> {
        let text = |key: &str| {
            action[key]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .map(str::to_string)
                .ok_or_else(|| anyhow!("{key} is required"))
        };
        let enabled = || {
            action["enabled"]
                .as_bool()
                .ok_or_else(|| anyhow!("enabled must be a boolean"))
        };
        Ok(match action["kind"].as_str() {
            Some("refresh") => Self::Refresh,
            Some("settings") => Self::Settings,
            Some("updateSetting") => {
                let value = action.get("value").cloned().unwrap_or(Value::Null);
                if value.is_array() || value.is_object() {
                    bail!("DSH settings accept JSON scalars only");
                }
                Self::UpdateSetting {
                    ns: text("ns")?,
                    key: text("key")?,
                    value,
                    revision: action["revision"]
                        .as_u64()
                        .ok_or_else(|| anyhow!("revision is required"))?,
                }
            }
            Some("setPluginEnabled") => Self::SetPluginEnabled {
                id: text("id")?,
                enabled: enabled()?,
            },
            Some("setBundleEnabled") => Self::SetBundleEnabled {
                name: text("name")?,
                enabled: enabled()?,
            },
            Some("stop") => Self::Stop,
            Some("restart") => Self::Restart,
            Some("selectRunMode") => Self::SelectRunMode { id: text("id")? },
            Some("console") => Self::Console,
            Some("command") => {
                let line = text("line")?;
                let name = line.trim().split_whitespace().next().unwrap_or_default();
                if !name.starts_with('/') {
                    bail!("A DSH command starts with /");
                }
                // Pockymoe owns these session controls; the panel must not desync them.
                if PRODUCT_COMMANDS.contains(&&name[1..]) {
                    bail!("Use the thread's own control for {name}");
                }
                Self::Command {
                    line: line.trim().to_string(),
                }
            }
            other => bail!("Unknown DSH panel action {other:?}"),
        })
    }
}

/// Controls the bridge provides through DSH's own commands and goal service.
pub(super) fn patch_capabilities(
    caps: &mut AgentProviderCapabilitiesDto,
    hello: &Value,
    meta: &Value,
) {
    let features = &hello["features"];
    let commands = features["commands"].as_bool().unwrap_or(false);
    // Once the session is known, its run mode decides: Minimal has no plan
    // mode, goals or compaction. Before that the process features apply.
    let has = |name: &str| {
        meta["commands"].as_array().map_or(true, |list| {
            list.iter().any(|command| command["name"] == name)
        })
    };
    caps.turns.steer = features["steer"].as_bool().unwrap_or(false);
    caps.controls.plan_mode = commands && has("plan");
    caps.turns.compact = commands && has("compact");
    caps.controls.goals = commands && features["goals"].as_bool().unwrap_or(false) && has("goal");
    // The bridge forks through DSH's own session controller, at any turn.
    if features["fork"].as_bool().unwrap_or(false) {
        caps.branching.fork = true;
        caps.branching.fork_at = true;
        // A quick ask is that fork plus one hidden prompt (`acp/quick_ask.rs`).
        caps.controls.quick_ask = true;
        caps.controls.quick_ask_conversations = true;
    }
}

/// DSH commands mirrored by thread controls (plan mode, sandbox, goals,
/// compaction). Running them from the panel would desync the thread.
pub(super) const PRODUCT_COMMANDS: [&str; 4] = ["plan", "permission", "goal", "compact"];

/// Run modes and features for thread creation forms, without session data.
pub(super) fn catalog_view(hello: &Value) -> Value {
    json!({
        "kind": "dsh",
        "version": hello["version"],
        "profile": hello["profile"],
        "gatewayContract": hello["gatewayContract"],
        "compatibility": hello["compatibility"],
        "composition": hello["composition"],
        "compositionError": hello["compositionError"],
        "runModes": hello["runModes"],
        "features": hello["features"],
    })
}

/// Panel metadata from a bridge `session` reply: the session's commands
/// (built-in and plugin-registered), any call errors, and whether its run mode is fixed.
pub(super) fn session_meta(state: &Value) -> Value {
    json!({
        "presetLocked": state["presetLocked"].as_bool().unwrap_or(true),
        // Null when DSH could not list them: unknown, not "none".
        "commands": state["commands"].as_array().map(|commands| Value::Array(commands.clone())).unwrap_or(Value::Null),
        "errors": state["errors"].as_object().cloned().map(Value::Object).unwrap_or_else(|| json!({})),
    })
}

/// Panel metadata: the startup snapshot without the model catalog (served by
/// the model list) plus this session's live projection views and merged errors.
pub(super) fn harness_view(
    hello: &Value,
    projections: &serde_json::Map<String, Value>,
    meta: &Value,
    running: bool,
) -> Value {
    let mut view = hello.clone();
    if let Some(object) = view.as_object_mut() {
        object.remove("models");
        object.insert("kind".into(), json!("dsh"));
        let mut errors = object
            .get("errors")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(session_errors) = meta["errors"].as_object() {
            for (key, value) in session_errors {
                errors.insert(key.clone(), value.clone());
            }
        }
        object.insert("errors".into(), Value::Object(errors));
        object.insert(
            "session".into(),
            json!({
                "projections": projections,
                "running": running,
                "presetLocked": meta["presetLocked"].as_bool().unwrap_or(true),
                "commands": meta["commands"].clone(),
            }),
        );
    }
    view
}

/// Diagnostics extracted from a DSH bridge snapshot and session reply,
/// deduplicated per session so repeated polls do not spam logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BridgeDiagnostic {
    VersionNewer {
        version: String,
        tested_range: String,
        gateway_contract: String,
    },
    CallFailed {
        part: String,
        endpoint: String,
        code: Option<String>,
        message: String,
    },
}

pub(super) fn collect_new_diagnostics(
    logged: &mut std::collections::HashSet<String>,
    hello: &Value,
    meta: &Value,
) -> Vec<BridgeDiagnostic> {
    let mut fresh = Vec::new();
    if hello["compatibility"]["status"].as_str() == Some("newer") {
        let version = hello["version"].as_str().unwrap_or("unknown").to_string();
        let tested_range = hello["compatibility"]["testedRange"]
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let gateway_contract = hello["gatewayContract"]
            .as_str()
            .or_else(|| hello["compatibility"]["gatewayContract"].as_str())
            .unwrap_or("unknown")
            .to_string();
        if logged.insert(format!("version-newer:{version}")) {
            fresh.push(BridgeDiagnostic::VersionNewer {
                version,
                tested_range,
                gateway_contract,
            });
        }
    }
    for source in [&hello["errors"], &meta["errors"]] {
        let Some(map) = source.as_object() else {
            continue;
        };
        let mut parts: Vec<(&String, &Value)> = map.iter().collect();
        parts.sort_by_key(|(part, _)| *part);
        for (part, entry) in parts {
            let Some(message) = entry["message"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            else {
                continue;
            };
            let endpoint = entry["endpoint"]
                .as_str()
                .unwrap_or(part.as_str())
                .to_string();
            let code = entry["code"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            if logged.insert(format!("error:{part}:{message}")) {
                fresh.push(BridgeDiagnostic::CallFailed {
                    part: part.clone(),
                    endpoint,
                    code,
                    message: message.to_string(),
                });
            }
        }
    }
    fresh
}

/// Log each distinct DSH bridge error and version warning once per session.
pub(super) fn log_diagnostics_once(
    logged: &mut std::collections::HashSet<String>,
    session_id: &str,
    hello: &Value,
    meta: &Value,
) {
    let dsh_version = hello["version"].as_str().unwrap_or("unknown");
    let gateway_contract = hello["gatewayContract"].as_str().unwrap_or("unknown");
    for diag in collect_new_diagnostics(logged, hello, meta) {
        match diag {
            BridgeDiagnostic::VersionNewer {
                version,
                tested_range,
                gateway_contract,
            } => {
                tracing::warn!(
                    session_id,
                    dsh_version = %version,
                    tested_range = %tested_range,
                    gateway_contract = %gateway_contract,
                    "DSH version is newer than the bridge's tested range"
                );
            }
            BridgeDiagnostic::CallFailed {
                part,
                endpoint,
                code,
                message,
            } => {
                tracing::warn!(
                    session_id,
                    dsh_version,
                    gateway_contract,
                    part = %part,
                    endpoint = %endpoint,
                    code = code.as_deref().unwrap_or(""),
                    error = %message,
                    "DSH bridge call failed"
                );
            }
        }
    }
}

/// DSH permission preset (sandbox + approval) for the product policy.
pub(super) fn permission_preset(policy: &ProductSessionPolicy) -> &'static str {
    if policy.allows_writes_outside_workspace() {
        "danger-full-access"
    } else if policy.sandbox_mode.as_deref() == Some("read-only") {
        "read-only"
    } else {
        "workspace-write"
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum PermissionStep {
    Applied,
    Switch,
    /// Never run a session with a wider sandbox than the thread asked for.
    Refuse,
}

/// How to reach the wanted preset. Without the permission plugin only the
/// launch environment confines the process, so it must already match.
pub(super) fn permission_step(
    current: Option<&str>,
    wanted: &str,
    can_switch: bool,
    launch: Option<&str>,
) -> PermissionStep {
    if current == Some(wanted) || current.is_none() && !can_switch && launch == Some(wanted) {
        PermissionStep::Applied
    } else if can_switch {
        PermissionStep::Switch
    } else {
        PermissionStep::Refuse
    }
}

pub(super) fn wants_plan(policy: &ProductSessionPolicy) -> bool {
    policy.collaboration_mode.as_deref() == Some("plan")
}

/// DSH questions in the product's native question shape. A plan review keeps
/// its plan in `detail`; the reviewer must see it beside the choice.
pub(super) fn questions(questions: &Value) -> Vec<Value> {
    questions
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|question| {
            let id = question["id"].as_str()?;
            let prompt = question["question"].as_str().unwrap_or(id);
            let text = match question["detail"].as_str() {
                Some(detail) if !detail.trim().is_empty() => format!("{prompt}\n\n{detail}"),
                _ => prompt.to_string(),
            };
            let options = question["options"]
                .as_array()
                .filter(|options| !options.is_empty());
            Some(json!({
                "id": id,
                "header": question["header"].as_str().unwrap_or("Question"),
                "question": text,
                // Plan reviews accept feedback; generic questions accept free text.
                "isOther": true,
                "isSecret": false,
                "multiSelect": question["multiSelect"].as_bool().unwrap_or(false),
                "options": options.map(|options| json!(options.iter().map(|option| json!({
                    "label": option["label"],
                    "description": option["description"].as_str().unwrap_or(""),
                })).collect::<Vec<_>>())).unwrap_or(Value::Null),
            }))
        })
        .collect()
}

/// Product answers (`{id:{answers:[…]}}`) as a DSH answer batch. Values that
/// are not offered options become the single free-text `custom` reply.
pub(super) fn answer(questions: &Value, answers: &Value) -> Result<Value> {
    let mut batch = Vec::new();
    for question in questions.as_array().into_iter().flatten() {
        let id = question["id"]
            .as_str()
            .ok_or_else(|| anyhow!("DSH question has no id"))?;
        let labels: Vec<&str> = question["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|option| option["label"].as_str())
            .collect();
        let values: Vec<&str> = answers[id]["answers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .collect();
        if values.is_empty() {
            bail!("Answer required for {id}");
        }
        let (selected, custom): (Vec<&str>, Vec<&str>) =
            values.into_iter().partition(|value| labels.contains(value));
        let mut item = json!({"id":id,"selected":selected});
        if !custom.is_empty() {
            item["custom"] = json!(custom.join("\n"));
        }
        batch.push(item);
    }
    Ok(json!({"answers":batch}))
}

/// DSH `todos` projection as product plan steps.
pub(super) fn todo_steps(value: &Value) -> Option<Vec<(String, String)>> {
    let todos = value.as_array()?;
    Some(
        todos
            .iter()
            .filter_map(|todo| {
                let step = todo["content"].as_str()?.to_string();
                let status = match todo["status"].as_str() {
                    Some("completed") => "completed",
                    Some("in_progress") => "inProgress",
                    _ => "pending",
                };
                Some((step, status.to_string()))
            })
            .collect(),
    )
}

/// DSH `goal` projection as the product goal state. `blocked` keeps the goal
/// live but stopped, which the product represents as paused.
pub(super) fn goal_state(value: &Value) -> Option<crate::actor::GoalState> {
    let goal = &value["goal"];
    let objective = goal["objective"].as_str()?;
    let status = match goal["phase"].as_str() {
        Some("complete") => "complete",
        Some("paused" | "blocked") => "paused",
        _ => "active",
    };
    Some(crate::actor::GoalState {
        objective: objective.into(),
        status: status.into(),
        tokens_used: 0,
        time_used_seconds: 0,
    })
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn steering_requires_confirmation_of_injection_or_wake() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let launch = Launch {
            listener,
            token: "fixture".into(),
            directory: tempfile::tempdir().unwrap(),
        };
        let native = tokio::spawn(async move {
            let socket = tokio::net::TcpStream::connect(address).await.unwrap();
            let (read, mut write) = socket.into_split();
            write
                .write_all(b"{\"token\":\"fixture\",\"hello\":{\"protocol\":1}}\n")
                .await
                .unwrap();
            let mut reader = BufReader::new(read);
            for outcome in [
                json!({"outcome":"injected"}),
                json!({"outcome":"awakened"}),
                json!({"outcome":"promptRequired","reason":"noRunningTurn"}),
                json!({"outcome":"queued"}),
            ] {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let call: Value = serde_json::from_str(&line).unwrap();
                assert_eq!(call["method"], "steer");
                assert_eq!(
                    call["params"],
                    json!({"sessionId":"session","turnId":"turn","prompt":"correction"})
                );
                write
                    .write_all(
                        format!("{}\n", json!({"id":call["id"],"result":outcome})).as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        });
        let (bridge, _) = launch.connect().await.unwrap();
        for mode in [SteerMode::Injected, SteerMode::Awakened] {
            assert_eq!(
                bridge.steer("session", "turn", "correction").await.unwrap(),
                SteerOutcome::acknowledged(mode)
            );
        }
        // Refused by DSH is known not to be delivered; an answer that says
        // neither is not.
        let refused = bridge
            .steer("session", "turn", "correction")
            .await
            .unwrap_err();
        assert!(refused.to_string().contains("no longer running"));
        assert!(!refused.is::<Unconfirmed>());
        let unclear = bridge
            .steer("session", "turn", "correction")
            .await
            .unwrap_err();
        assert!(unclear.to_string().contains("queued"));
        assert!(unclear.is::<Unconfirmed>());
        native.await.unwrap();
        assert!(bridge.steer("session", "turn", "correction").await.is_err());
    }

    #[test]
    fn steering_requires_the_bridge_capability() {
        for enabled in [false, true] {
            let mut caps = AgentProviderCapabilitiesDto::conversational();
            patch_capabilities(
                &mut caps,
                &json!({"features":{"steer":enabled}}),
                &Value::Null,
            );
            assert_eq!(caps.turns.steer, enabled);
        }
        let mut caps = AgentProviderCapabilitiesDto::conversational();
        patch_capabilities(&mut caps, &json!({"features":{}}), &Value::Null);
        assert!(!caps.turns.steer);
    }

    #[test]
    fn the_bridge_fork_feature_enables_fork_at_any_turn() {
        let mut caps = AgentProviderCapabilitiesDto::conversational();
        patch_capabilities(&mut caps, &json!({"features":{}}), &Value::Null);
        assert!(!caps.branching.fork && !caps.branching.fork_at);
        patch_capabilities(&mut caps, &json!({"features":{"fork":true}}), &Value::Null);
        assert!(caps.branching.fork && caps.branching.fork_at);
        assert!(caps.controls.quick_ask);
    }

    use super::*;

    #[test]
    fn product_policy_selects_the_matching_dsh_preset() {
        let policy = |sandbox: Option<&str>, approval: &str| ProductSessionPolicy {
            collaboration_mode: None,
            sandbox_mode: sandbox.map(str::to_string),
            approval_mode: Some(approval.into()),
        };
        assert_eq!(
            permission_preset(&policy(Some("read-only"), "guarded")),
            "read-only"
        );
        assert_eq!(
            permission_preset(&policy(Some("workspace-write"), "yolo")),
            "workspace-write"
        );
        assert_eq!(
            permission_preset(&policy(None, "guarded")),
            "workspace-write"
        );
        assert_eq!(
            permission_preset(&policy(None, "yolo")),
            "danger-full-access"
        );
        assert_eq!(
            permission_preset(&policy(Some("danger-full-access"), "guarded")),
            "danger-full-access"
        );
    }

    #[test]
    fn permission_changes_fail_closed_without_the_preset_plugin() {
        use PermissionStep::*;
        assert_eq!(
            permission_step(Some("read-only"), "read-only", true, None),
            Applied
        );
        assert_eq!(
            permission_step(Some("workspace-write"), "read-only", true, None),
            Switch
        );
        // No presets plugin: the launch environment is the only confinement.
        assert_eq!(
            permission_step(None, "read-only", false, Some("read-only")),
            Applied
        );
        assert_eq!(
            permission_step(None, "read-only", false, Some("workspace-write")),
            Refuse
        );
        // A presets service without its command cannot switch live either.
        assert_eq!(
            permission_step(
                Some("workspace-write"),
                "read-only",
                false,
                Some("read-only")
            ),
            Refuse
        );
    }

    #[test]
    fn plan_review_keeps_the_plan_and_round_trips_feedback() {
        let asked = json!([{
            "id":"plan-review","header":"Plan review",
            "question":"Approve this plan and leave plan mode?","detail":"# Plan\n- ship",
            "options":[{"label":"Approve","description":"Leave plan mode"},{"label":"Keep planning"}],
            "intent":{"kind":"plan-review","approve":"Approve"}
        }]);
        let shown = questions(&asked);
        assert_eq!(
            shown[0]["question"],
            "Approve this plan and leave plan mode?\n\n# Plan\n- ship"
        );
        assert_eq!(shown[0]["options"][1]["description"], "");
        assert_eq!(shown[0]["isOther"], true);
        assert_eq!(
            answer(&asked, &json!({"plan-review":{"answers":["Approve"]}})).unwrap(),
            json!({"answers":[{"id":"plan-review","selected":["Approve"]}]})
        );
        assert_eq!(
            answer(
                &asked,
                &json!({"plan-review":{"answers":["Add tests first"]}})
            )
            .unwrap(),
            json!({"answers":[{"id":"plan-review","selected":[],"custom":"Add tests first"}]})
        );
        assert!(answer(&asked, &json!({"plan-review":{"answers":[" "]}})).is_err());
    }

    #[test]
    fn projections_map_to_product_plan_and_goal() {
        assert_eq!(
            todo_steps(&json!([
                {"content":"a","status":"completed"},
                {"content":"b","status":"in_progress"},
                {"content":"c","status":"pending"}
            ])),
            Some(vec![
                ("a".into(), "completed".into()),
                ("b".into(), "inProgress".into()),
                ("c".into(), "pending".into()),
            ])
        );
        assert_eq!(todo_steps(&Value::Null), None);
        let goal =
            goal_state(&json!({"goal":{"objective":"ship","phase":"blocked"},"roundsStarted":2}))
                .unwrap();
        assert_eq!(
            (goal.objective.as_str(), goal.status.as_str()),
            ("ship", "paused")
        );
        assert!(goal_state(&Value::Null).is_none());
    }

    #[test]
    fn acp_options_stay_authoritative_and_discovery_adds_per_model_reasoning() {
        // DSH 0.2.0-rc.2: the acp row's default is not in the provider catalog.
        let options = json!([
            {"id":"model","category":"model","type":"select",
             "currentValue":"[\"deepseek-official\",\"deepseek-v4-flash\"]",
             "options":[{"group":"deepseek-official","name":"DeepSeek","options":[
                {"value":"[\"deepseek-official\",\"deepseek-v4-flash\"]","name":"deepseek-v4-flash"},
                {"value":"[\"deepseek-official\",\"deepseek-v4-pro\"]","name":"DeepSeek-V4-Pro"},
                {"value":"[\"custom\",\"plain\"]","name":"Plain"}]}]},
            {"id":"reasoning_effort","category":"thought_level","type":"select","currentValue":"high",
             "options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}
        ]);
        let discovered = json!([{
            "id":"[\"deepseek-official\",\"deepseek-v4-pro\"]","model":"[\"deepseek-official\",\"deepseek-v4-pro\"]",
            "displayName":"DeepSeek · DeepSeek-V4-Pro","description":"Stronger","isDefault":false,"hidden":false,
            "supportedReasoningEfforts":[{"reasoningEffort":"off","description":"Off"},{"reasoningEffort":"max","description":"Max"}],
            "defaultReasoningEffort":"max","selectionKind":"model","acpAgent":null
        }]);
        let models = catalog(
            super::super::runtime::models_from_config_options(&options),
            &discovered,
            Some("high"),
        );
        assert_eq!(models.len(), 3);
        assert!(models[0].is_default);
        assert_eq!(models[0].default_reasoning_effort.as_deref(), Some("high"));
        assert_eq!(models[0].supported_reasoning_efforts.len(), 2);
        assert_eq!(models[1].display_name, "DeepSeek · DeepSeek-V4-Pro");
        assert_eq!(models[1].default_reasoning_effort.as_deref(), Some("max"));
        assert!(models[2].supported_reasoning_efforts.is_empty());
        assert_eq!(models[2].default_reasoning_effort, None);
    }

    #[test]
    fn reapplied_connections_replace_duplicate_legacy_choices_without_rerouting_current_session() {
        let current = r#"["remote-codex","current"]"#;
        let ids = [
            current,
            r#"["remote-codex","duplicate"]"#,
            r#"["remote-codex","legacy-only"]"#,
            r#"["remote-codex-first","duplicate"]"#,
            r#"["remote-codex-second","duplicate"]"#,
            r#"["remote-codex-first","current"]"#,
        ];
        let options = json!([{"id":"model","category":"model","type":"select","currentValue":current,
            "options":ids.iter().map(|id| json!({"value":id,"name":id})).collect::<Vec<_>>()}]);
        let mut models = catalog(
            super::super::runtime::models_from_config_options(&options),
            &Value::Null,
            None,
        );
        // The requesting thread need not be the live session used for discovery.
        models[0].is_default = false;
        models[2].is_default = true;
        visible_models(&mut models, Some(current));
        let models: Vec<_> = models.iter().map(|m| m.model.as_str()).collect();
        assert_eq!(models, [ids[0], ids[3], ids[4], ids[5]]);
    }

    #[test]
    fn native_composition_comes_from_the_matching_installed_release() {
        let root = tempfile::tempdir().unwrap();
        let scope = root.path().join("lib/node_modules/@deepseek-ai");
        let dsh = scope.join("dsh");
        let acp_app = dsh.join("node_modules/@deepseek-ai/dsh-acp-app");
        std::fs::create_dir_all(dsh.join("lib")).unwrap();
        std::fs::create_dir_all(&acp_app).unwrap();
        std::fs::write(dsh.join("lib/bin.js"), "").unwrap();
        std::fs::write(
            dsh.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5"}"#,
        )
        .unwrap();
        std::fs::write(acp_app.join("cordis.patch.yml"), "[]").unwrap();
        // dsh-acp-app declares `patch` as a single string (unlike web-app's array).
        let manifest = |version: &str| {
            format!(
                r#"{{"name":"@deepseek-ai/dsh-acp-app","version":"{version}","dsh":{{"bundle":{{"patch":"./cordis.patch.yml"}}}}}}"#
            )
        };
        std::fs::write(acp_app.join("package.json"), manifest("0.2.2-rc.5")).unwrap();
        let composition = native_composition(&dsh.join("lib/bin.js")).unwrap();
        assert_eq!(composition.profile, "web");
        assert_eq!(composition.patches.len(), 1);
        assert!(composition.patches[0].ends_with("cordis.patch.yml"));

        // Array `patch` manifests are accepted too.
        std::fs::write(acp_app.join("extra.patch.yml"), "[]").unwrap();
        std::fs::write(
            acp_app.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh-acp-app","version":"0.2.2-rc.5","dsh":{"bundle":{"patch":["./cordis.patch.yml","./extra.patch.yml"]}}}"#,
        )
        .unwrap();
        let composition = native_composition(&dsh.join("lib/bin.js")).unwrap();
        assert_eq!(composition.patches.len(), 2);

        // A different release would mix incompatible host rows.
        std::fs::write(acp_app.join("package.json"), manifest("0.2.1-rc.2")).unwrap();
        assert_eq!(native_composition(&dsh.join("lib/bin.js")), None);
    }

    #[test]
    fn apply_profile_rewrites_acp_to_web_and_preserves_other_flags() {
        let mut cmd = "dsh --profile acp".to_string();
        apply_profile(&mut cmd, "web");
        assert_eq!(cmd, "dsh --profile web");

        let mut eq_cmd = "dsh --profile=acp --flag".to_string();
        apply_profile(&mut eq_cmd, "web");
        assert_eq!(
            shell_words::split(&eq_cmd).unwrap(),
            ["dsh", "--profile=web", "--flag"]
        );

        let mut bare = "dsh".to_string();
        apply_profile(&mut bare, "web");
        assert_eq!(bare, "dsh --profile web");
    }

    #[test]
    fn sync_legacy_acp_to_web_copies_missing_managed_routes_without_overwriting_web() {
        let temp = tempfile::tempdir().unwrap();
        let dsh_home = temp.path();
        let acp_dir = dsh_home.join("profiles/acp");
        let web_dir = dsh_home.join("profiles/web");
        std::fs::create_dir_all(&acp_dir).unwrap();
        std::fs::create_dir_all(&web_dir).unwrap();
        let acp_yaml = r#"
- id: llm-pi-ai
  config:
    providers:
      remote-codex-one:
        displayName: Managed One
        baseURL: https://one.example/v1
        apiKeyEnv: REMOTE_CODEX_DSH_ONE
      remote-codex-existing:
        displayName: Old ACP Copy
        baseURL: https://old.example/v1
        apiKeyEnv: REMOTE_CODEX_DSH_EXISTING
      personal-acp-only:
        displayName: Personal
        baseURL: https://personal.example/v1
- id: llm-deepseek
  config:
    baseURL: https://api.deepseek.com/anthropic
    apiKeyEnv: REMOTE_CODEX_DSH_OFFICIAL
- id: agent-default-model
  config:
    provider: remote-codex-one
    model: m1
"#;
        let web_yaml = r#"
- id: llm-pi-ai
  config:
    providers:
      remote-codex-existing:
        displayName: Newer Web Copy
        baseURL: https://web.example/v1
        apiKeyEnv: REMOTE_CODEX_DSH_EXISTING
      web-user-route:
        displayName: Web Route
- id: dsh-purge-community
  config:
    autoApplyOnStart: false
"#;
        std::fs::write(acp_dir.join("cordis.patch.yml"), acp_yaml).unwrap();
        std::fs::write(web_dir.join("cordis.patch.yml"), web_yaml).unwrap();

        assert!(sync_legacy_acp_to_web(dsh_home).unwrap());
        // Second call is a no-op (idempotent).
        assert!(!sync_legacy_acp_to_web(dsh_home).unwrap());
        // Legacy acp patch is untouched.
        assert_eq!(
            std::fs::read_to_string(acp_dir.join("cordis.patch.yml")).unwrap(),
            acp_yaml
        );
        // Backup of original web patch was preserved.
        assert!(web_dir
            .join(".remote-codex/backups/acp-migration/cordis.patch.yml")
            .is_file());

        let merged: Value = serde_yaml::from_str(
            &std::fs::read_to_string(web_dir.join("cordis.patch.yml")).unwrap(),
        )
        .unwrap();
        let rows = merged.as_array().unwrap();
        let pi = rows.iter().find(|r| r["id"] == "llm-pi-ai").unwrap();
        let providers = &pi["config"]["providers"];
        // Missing managed route carried over:
        assert_eq!(
            providers["remote-codex-one"]["baseURL"],
            "https://one.example/v1"
        );
        // Existing web route was NOT overwritten:
        assert_eq!(
            providers["remote-codex-existing"]["baseURL"],
            "https://web.example/v1"
        );
        // Unrelated web route and plugin config preserved:
        assert_eq!(providers["web-user-route"]["displayName"], "Web Route");
        assert!(rows.iter().any(|r| r["id"] == "dsh-purge-community"));
        // Non-Pockymoe personal acp route was NOT copied:
        assert!(providers.get("personal-acp-only").is_none());
        // Managed deepseek & default model carried over:
        assert!(rows.iter().any(|r| r["id"] == "llm-deepseek"));
        assert!(rows.iter().any(|r| r["id"] == "agent-default-model"));
    }

    #[test]
    fn session_run_mode_decides_plan_goal_and_compact_controls() {
        let hello = json!({"features":{"commands":true,"goals":true}});
        let session = |names: &[&str]| {
            session_meta(&json!({
                "presetLocked": false,
                "commands": names.iter().map(|name| json!({"name": name})).collect::<Vec<_>>(),
            }))
        };
        let caps = |meta: &Value| {
            let mut caps = AgentProviderCapabilitiesDto::conversational();
            patch_capabilities(&mut caps, &hello, meta);
            (
                caps.controls.plan_mode,
                caps.controls.goals,
                caps.turns.compact,
            )
        };
        // Before the session is read, the process features apply.
        assert_eq!(caps(&Value::Null), (true, true, true));
        assert_eq!(
            caps(&session(&["plan", "goal", "compact", "permission"])),
            (true, true, true)
        );
        // Minimal mode registers none of them.
        assert_eq!(
            caps(&session(&["export", "feedback", "permission"])),
            (false, false, false)
        );
    }

    #[test]
    fn unknown_or_failed_commands_are_errors() {
        let ok = json!({"commandId":"c","result":{"kind":"success","text":"preset read-only"}});
        assert!(command_result("/permission read-only", ok).is_ok());
        // A profile without the permission plugin answers with no result.
        let missing = json!(null);
        assert!(command_result("/permission read-only", missing)
            .unwrap_err()
            .to_string()
            .contains("no command"));
        let failed = json!({"result":{"kind":"error","text":"unknown preset"}});
        assert!(command_result("/permission x", failed)
            .unwrap_err()
            .to_string()
            .contains("unknown preset"));
    }

    #[test]
    fn panel_actions_are_typed_and_reject_structured_setting_values() {
        assert_eq!(
            PanelAction::parse(
                &json!({"kind":"setPluginEnabled","id":"include:web","enabled":false})
            )
            .unwrap(),
            PanelAction::SetPluginEnabled {
                id: "include:web".into(),
                enabled: false
            }
        );
        assert!(
            PanelAction::parse(&json!({"kind":"setPluginEnabled","id":"x","enabled":"no"}))
                .is_err()
        );
        assert!(
            PanelAction::parse(&json!({"kind":"updateSetting","ns":"agent-loop","key":"k",
            "value":{"__jsExpr":"process.exit()"}}))
            .is_err()
        );
        assert!(PanelAction::parse(&json!({"kind":"invoke","namespace":"credentials"})).is_err());
        // DSH skips its conflict check for an absent revision; require one.
        assert!(PanelAction::parse(
            &json!({"kind":"updateSetting","ns":"agent-loop","key":"k","value":1})
        )
        .is_err());
        assert_eq!(
            PanelAction::parse(&json!({"kind":"restart"})).unwrap(),
            PanelAction::Restart
        );
        assert_eq!(
            PanelAction::parse(&json!({"kind":"command","line":" /export now "})).unwrap(),
            PanelAction::Command {
                line: "/export now".into()
            }
        );
        // Product-owned controls stay with Pockymoe.
        assert!(PanelAction::parse(
            &json!({"kind":"command","line":"/permission danger-full-access"})
        )
        .is_err());
        assert!(PanelAction::parse(&json!({"kind":"command","line":"compact"})).is_err());
        assert!(PanelAction::parse(&json!({"kind":"command","line":"/compact"})).is_err());
        assert_eq!(
            PanelAction::parse(&json!({"kind":"selectRunMode","id":"ptc"})).unwrap(),
            PanelAction::SelectRunMode { id: "ptc".into() }
        );
        // A reply without the lock bit never offers a run-mode switch.
        assert_eq!(session_meta(&json!({}))["presetLocked"], true);
    }

    #[test]
    fn dsh_usage_becomes_a_delta_report_with_cache_in_input() {
        let event = BridgeEvent::parse(&json!({
            "event":"usage","sessionId":"s","reportId":"s:7",
            "usage":{"inputTokens":100,"outputTokens":20,"cacheReadTokens":900,"totalTokens":1020}
        }))
        .unwrap();
        let BridgeEvent::Usage { session_id, report } = event else {
            panic!("usage event")
        };
        assert_eq!(session_id, "s");
        assert_eq!(report["reportKind"], "delta");
        let tokens = crate::usage::normalize_usage(&report).unwrap();
        assert_eq!(tokens["total"]["inputTokens"], 1000);
        assert_eq!(tokens["total"]["cachedInputTokens"], 900);
        assert_eq!(tokens["total"]["totalTokens"], 1020);
        assert!(BridgeEvent::parse(&json!({"event":"usage","sessionId":"s","usage":{}})).is_none());
    }

    #[test]
    fn bridge_events_require_their_identity_fields() {
        assert_eq!(
            BridgeEvent::parse(&json!({"event":"status","sessionId":"s","status":"running"})),
            Some(BridgeEvent::Status {
                session_id: "s".into(),
                activity: Activity {
                    running: true,
                    root_running: true,
                    agents: vec![]
                }
            })
        );
        assert_eq!(
            BridgeEvent::parse(&json!({"event":"status","status":"running"})),
            None
        );
        assert_eq!(
            BridgeEvent::parse(&json!({"event":"unknown","sessionId":"s"})),
            None
        );
    }

    #[test]
    fn harness_view_merges_snapshot_and_session_errors_and_compatibility() {
        let hello = json!({
            "version": "0.2.9-rc.1",
            "profile": "acp",
            "gatewayContract": "peer-required",
            "compatibility": {
                "status": "newer",
                "testedMin": "0.2.0-rc.2",
                "testedMax": "0.2.2-rc.5",
                "testedRange": "0.2.0-rc.2 – 0.2.2-rc.5",
                "gatewayContract": "peer-required"
            },
            "models": [{"id": "hidden-from-harness-view"}],
            "errors": {
                "plugins": {
                    "endpoint": "pluginManager/listPlugins",
                    "message": "Peer rejected",
                    "code": "FORBIDDEN"
                }
            }
        });
        let meta = session_meta(&json!({
            "presetLocked": false,
            "commands": null,
            "errors": {
                "commands": {
                    "endpoint": "commands/list",
                    "message": "commands denied",
                    "code": null
                }
            }
        }));
        let view = harness_view(&hello, &serde_json::Map::new(), &meta, false);
        assert!(view.get("models").is_none());
        assert_eq!(view["gatewayContract"], "peer-required");
        assert_eq!(view["compatibility"]["status"], "newer");
        assert_eq!(view["errors"]["plugins"]["code"], "FORBIDDEN");
        assert_eq!(view["errors"]["commands"]["message"], "commands denied");
        assert!(view["session"]["commands"].is_null());

        let catalog = catalog_view(&hello);
        assert_eq!(catalog["gatewayContract"], "peer-required");
        assert_eq!(catalog["compatibility"]["status"], "newer");
    }

    #[test]
    fn diagnostics_deduplicate_per_session_across_repeated_polls() {
        let mut logged = std::collections::HashSet::new();
        let hello = json!({
            "version": "0.2.9-rc.1",
            "gatewayContract": "peer-required",
            "compatibility": {
                "status": "newer",
                "testedRange": "0.2.0-rc.2 – 0.2.2-rc.5",
                "gatewayContract": "peer-required"
            },
            "errors": {
                "plugins": {
                    "endpoint": "pluginManager/listPlugins",
                    "message": "peer missing",
                    "code": "FORBIDDEN"
                }
            }
        });
        let meta = session_meta(&json!({
            "errors": {
                "commands": {
                    "endpoint": "commands/list",
                    "message": "commands failed",
                    "code": null
                }
            }
        }));
        let first = collect_new_diagnostics(&mut logged, &hello, &meta);
        assert_eq!(first.len(), 3);
        assert!(matches!(
            &first[0],
            BridgeDiagnostic::VersionNewer { version, .. } if version == "0.2.9-rc.1"
        ));
        assert!(matches!(
            &first[1],
            BridgeDiagnostic::CallFailed { part, .. } if part == "plugins"
        ));
        assert!(matches!(
            &first[2],
            BridgeDiagnostic::CallFailed { part, .. } if part == "commands"
        ));

        // Repeated polls with identical failures emit nothing new.
        assert!(collect_new_diagnostics(&mut logged, &hello, &meta).is_empty());

        // A newly appearing failure later in the session IS logged once.
        let later_hello = json!({
            "version": "0.2.9-rc.1",
            "gatewayContract": "peer-required",
            "compatibility": {
                "status": "newer",
                "testedRange": "0.2.0-rc.2 – 0.2.2-rc.5"
            },
            "errors": {
                "plugins": {
                    "endpoint": "pluginManager/listPlugins",
                    "message": "peer missing",
                    "code": "FORBIDDEN"
                },
                "bundles": {
                    "endpoint": "pluginManager/listBundles",
                    "message": "bundle store locked",
                    "code": null
                }
            }
        });
        let second = collect_new_diagnostics(&mut logged, &later_hello, &meta);
        assert_eq!(second.len(), 1);
        assert!(matches!(
            &second[0],
            BridgeDiagnostic::CallFailed { part, .. } if part == "bundles"
        ));
        assert!(collect_new_diagnostics(&mut logged, &later_hello, &meta).is_empty());
    }

    #[tokio::test]
    async fn web_profile_launch_patches_acp_after_dsh_acp_app_for_explicit_and_default_routes() {
        let dir = tempfile::tempdir().unwrap();
        let web_dir = dir.path().join("profiles/web");
        std::fs::create_dir_all(&web_dir).unwrap();
        std::fs::write(
            web_dir.join("cordis.patch.yml"),
            "- id: agent-default-model\n  config:\n    provider: remote-codex-1\n    model: deepseek-v4-1-flash-1017\n",
        )
        .unwrap();
        let fallback = default_web_route(dir.path());
        assert_eq!(
            fallback,
            Some((
                "remote-codex-1".to_string(),
                "deepseek-v4-1-flash-1017".to_string()
            ))
        );
        let composition = Composition {
            profile: "web",
            patches: vec![dir.path().join("dsh-acp-app/cordis.patch.yml")],
        };

        // 1. Default route (model = None) still patches `acp` AFTER `dsh-acp-app`.
        let mut cmd_default = "dsh --profile acp".to_string();
        let launch_default = Launch::prepare_with_default_route(
            &mut cmd_default,
            Some(&composition),
            false,
            None,
            fallback.clone(),
            None,
        )
        .await
        .unwrap();
        let words_default = shell_words::split(&cmd_default).unwrap();
        let patch_args: Vec<&str> = words_default
            .windows(2)
            .filter_map(|w| (w[0] == "--patch").then_some(w[1].as_str()))
            .collect();
        assert_eq!(patch_args.len(), 3);
        assert!(patch_args[0].ends_with("dsh-acp-app/cordis.patch.yml"));
        assert!(patch_args[2].ends_with("patch.json"));
        let patch_json: Value =
            serde_json::from_str(&std::fs::read_to_string(patch_args[2]).unwrap()).unwrap();
        assert_eq!(
            patch_json[1],
            json!({"id":"acp","config":{"provider":"remote-codex-1","model":"deepseek-v4-1-flash-1017"}})
        );
        drop(launch_default);

        // 2. Explicit thread route overrides the default route in the trailing patch.
        let mut cmd_explicit = "dsh --profile acp".to_string();
        let effort_patch = json!({"id":"llm-pi-ai", "config":{"providers":{}}});
        let launch_explicit = Launch::prepare_with_default_route(
            &mut cmd_explicit,
            Some(&composition),
            false,
            Some(r#"["e2e-scripted","vision"]"#),
            fallback,
            Some(effort_patch.clone()),
        )
        .await
        .unwrap();
        let words_explicit = shell_words::split(&cmd_explicit).unwrap();
        let trailing = words_explicit.last().unwrap();
        let patch_json: Value =
            serde_json::from_str(&std::fs::read_to_string(trailing).unwrap()).unwrap();
        assert_eq!(
            patch_json[1],
            json!({"id":"acp","config":{"provider":"e2e-scripted","model":"vision"}})
        );
        assert_eq!(patch_json[2], effort_patch);
        drop(launch_explicit);
    }

    #[test]
    fn catalog_propagates_input_modalities_from_dsh_bridge_discovery() {
        let acp_models = vec![
            ModelOptionDto {
                id: r#"["e2e-scripted","vision"]"#.into(),
                model: r#"["e2e-scripted","vision"]"#.into(),
                display_name: "Vision".into(),
                description: String::new(),
                is_default: true,
                hidden: false,
                supported_reasoning_efforts: vec![],
                default_reasoning_effort: None,
                input: vec![],
                context_window: None,
                auto_approval: None,
                selection_kind: None,
                acp_agent: None,
            },
            ModelOptionDto {
                id: r#"["e2e-scripted","scripted"]"#.into(),
                model: r#"["e2e-scripted","scripted"]"#.into(),
                display_name: "Scripted".into(),
                description: String::new(),
                is_default: false,
                hidden: false,
                supported_reasoning_efforts: vec![],
                default_reasoning_effort: None,
                input: vec![],
                context_window: None,
                auto_approval: None,
                selection_kind: None,
                acp_agent: None,
            },
        ];
        let hello = json!({
            "models": [
                {
                    "id": r#"["e2e-scripted","vision"]"#,
                    "model": r#"["e2e-scripted","vision"]"#,
                    "displayName": "Vision",
                    "description": "",
                    "isDefault": true,
                    "hidden": false,
                    "supportedReasoningEfforts": [],
                    "input": ["text", "image"]
                },
                {
                    "id": r#"["e2e-scripted","scripted"]"#,
                    "model": r#"["e2e-scripted","scripted"]"#,
                    "displayName": "Scripted",
                    "description": "",
                    "isDefault": false,
                    "hidden": false,
                    "supportedReasoningEfforts": [],
                    "input": ["text"]
                }
            ]
        });
        let merged = catalog(acp_models, &hello["models"], None);
        assert_eq!(merged[0].input, ["text", "image"]);
        assert_eq!(merged[1].input, ["text"]);
    }
}
