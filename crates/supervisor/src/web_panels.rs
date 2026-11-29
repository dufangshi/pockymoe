//! Web panels (docs/builtin-plugins.md#web-panels): a plugin's local web service
//! shown in a thread's dock. Opening one starts the service (one per device),
//! maps its loopback port as an owner-only, embeddable preview and returns what
//! the Web's `EmbeddedPreview` needs. A service nobody uses for the plugin's
//! idle period is stopped and its mapping removed.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::{
    extract::{Path, State},
    http::{header, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};

use crate::http::{err, map_err, ApiErr, AppState};
use crate::ports::MappingAuthority;

/// Mapping ids of panels, so a restarted Supervisor removes the ones whose
/// service ended with the previous process.
const MAPPINGS_KEY: &str = "webPanelMappings";
const REAP_EVERY: Duration = Duration::from_secs(30);

struct Running {
    mapping_id: String,
    port: u16,
    last_used: Instant,
}
type Key = (PathBuf, String, String);
fn running() -> &'static Mutex<HashMap<Key, Running>> {
    static RUNNING: OnceLock<Mutex<HashMap<Key, Running>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}
fn key(state: &Supervisor, plugin: &str, panel: &str) -> Key {
    (
        state.config.database_url.clone(),
        plugin.to_owned(),
        panel.to_owned(),
    )
}

/// Why a panel cannot open, with the code the Web shows it by.
#[derive(Debug)]
pub(crate) struct Unavailable {
    pub code: &'static str,
    pub message: String,
}
impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Unavailable {}
fn unavailable(code: &'static str, message: impl Into<String>) -> anyhow::Error {
    Unavailable {
        code,
        message: message.into(),
    }
    .into()
}

/// The device owner opens a panel (the route is owner-only, see
/// `pockymoe_protocol::access`): shares, read or control, never reach it.
pub(crate) async fn open(
    State(state): State<AppState>,
    Path((thread, plugin, panel)): Path<(String, String, String)>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
) -> Result<impl IntoResponse, ApiErr> {
    let authority = MappingAuthority::for_request(
        forwarded.as_ref().map(|f| &f.0),
        owner.as_ref().map(|p| &p.0),
    );
    match open_panel(&state, &thread, &plugin, &panel, authority).await {
        Ok(body) => Ok(([(header::CACHE_CONTROL, "no-store")], Json(body))),
        Err(error) => Err(match error.downcast_ref::<Unavailable>() {
            Some(reason) => err(StatusCode::CONFLICT, reason.code, reason.message.clone()),
            None => map_err(error),
        }),
    }
}

pub(crate) async fn open_panel(
    state: &Arc<Supervisor>,
    thread: &str,
    plugin_id: &str,
    panel_id: &str,
    authority: MappingAuthority<'_>,
) -> Result<Value> {
    let module = state.plugin_module(plugin_id)?;
    let panel = *module
        .web_panels()
        .iter()
        .find(|p| p.id == panel_id)
        .ok_or_else(|| anyhow::anyhow!("panel not found"))?;
    let detail = state.get_thread(thread)?;
    if !state
        .thread_plugin_settings(thread, plugin_id)?
        .effective
        .enabled
    {
        return Err(unavailable(
            "panel_disabled",
            format!("{} is turned off for this thread.", panel.label),
        ));
    }
    // A panel's service runs on the device, not inside a thread's isolated
    // environment, where the thread's files and processes are.
    if state.execution_context(thread)?.is_some() {
        return Err(unavailable(
            "panel_environment",
            format!(
                "{} is not available in threads that run in an isolated environment.",
                panel.label
            ),
        ));
    }
    if !state.host_capabilities.previews || state.config.relay_server_url.is_none() {
        return Err(unavailable(
            "panel_needs_relay",
            format!(
                "{} opens through the Relay's preview gateway; this device has no Relay or has previews off.",
                panel.label
            ),
        ));
    }
    let settings = state.plugin_settings(plugin_id)?.values;
    let service = module
        .start_web_panel(state, panel_id, &settings)
        .await
        .map_err(|error| {
            let message = error.to_string();
            match message.split_once(": ") {
                Some((code @ ("not_installed" | "not_ready"), text)) => unavailable(
                    if code == "not_installed" {
                        "panel_not_installed"
                    } else {
                        "panel_installing"
                    },
                    text,
                ),
                _ => error,
            }
        })?;
    let label = format!("{} ({plugin_id})", panel.label);
    let mapping = {
        let _guard = lock_panels().lock().await;
        // The previous run's mapping, on a port the service no longer uses.
        for stale in crate::ports::snapshot(state) {
            if stale.label == label && stale.port != service.port {
                remove_mapping(state, &stale.id);
            }
        }
        let mapping = crate::ports::create_panel_mapping(state, service.port, &label, authority)?;
        remember_mapping(state, &mapping.id)?;
        mapping
    };
    crate::ports::set_upstream_cookie(state, &mapping.id, service.upstream_cookie.clone());
    let mut body = json!({
        "mappingId": mapping.id,
        "path": module.web_panel_path(panel_id, state.session_cwd(&detail).as_deref()),
    });
    // A device that is not bound checks no lease, but the Web expects one;
    // a bound device only serves an owner browser's own.
    let lease_authority = match authority {
        MappingAuthority::Tunnel(None) if !crate::owner_trust::strict(state) => {
            Some(MappingAuthority::Local)
        }
        MappingAuthority::Tunnel(None) => None,
        other => Some(other),
    };
    if let Some(authority) = lease_authority {
        let lease = crate::ports::create_lease(state, &mapping.id, authority)?;
        body["leaseId"] = json!(lease.lease_id);
        body["expiresAt"] = json!(lease.expires_at);
    }
    running().lock().unwrap().insert(
        key(state, plugin_id, panel_id),
        Running {
            mapping_id: mapping.id,
            port: service.port,
            last_used: Instant::now(),
        },
    );
    spawn_reaper(state);
    Ok(body)
}

fn lock_panels() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

fn remembered(state: &Supervisor) -> Vec<String> {
    state
        .db
        .get_kv(MAPPINGS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}
fn remember_mapping(state: &Supervisor, id: &str) -> Result<()> {
    let mut ids = remembered(state);
    if !ids.iter().any(|known| known == id) {
        ids.push(id.to_owned());
        state
            .db
            .set_kv(MAPPINGS_KEY, &serde_json::to_string(&ids)?)?;
    }
    Ok(())
}
fn remove_mapping(state: &Supervisor, id: &str) {
    crate::ports::set_upstream_cookie(state, id, None);
    if let Err(error) = crate::ports::remove_mapping(state, id) {
        tracing::warn!(%error, mapping_id = %id, "removing a web panel mapping failed");
    }
    let mut ids = remembered(state);
    ids.retain(|known| known != id);
    let _ = state.db.set_kv(
        MAPPINGS_KEY,
        &serde_json::to_string(&ids).unwrap_or_default(),
    );
}

/// Stop every panel of a plugin (it was turned off or removed).
pub(crate) async fn stop_plugin(state: &Arc<Supervisor>, plugin_id: &str) {
    let stopped: Vec<(String, Running)> = {
        let mut running = running().lock().unwrap();
        let keys: Vec<Key> = running
            .keys()
            .filter(|(db, plugin, _)| db == &state.config.database_url && plugin == plugin_id)
            .cloned()
            .collect();
        keys.into_iter()
            .filter_map(|k| running.remove(&k).map(|r| (k.2, r)))
            .collect()
    };
    let Ok(module) = state.plugin_module(plugin_id) else {
        return;
    };
    for (panel, run) in stopped {
        module.stop_web_panel(&panel).await;
        remove_mapping(state, &run.mapping_id);
    }
}

/// Stop services that have been idle for their plugin's period: no open
/// preview connection (an editor page keeps its WebSocket) and no open request.
/// Also drops mappings a previous Supervisor process left behind.
pub(crate) async fn reap(state: &Arc<Supervisor>, now: Instant) {
    let mut idle = Vec::new();
    {
        let mut running = running().lock().unwrap();
        for ((db, plugin, panel), run) in running.iter_mut() {
            if db != &state.config.database_url {
                continue;
            }
            if crate::ports::active_connections(state, &run.mapping_id) > 0 {
                run.last_used = now;
                continue;
            }
            let period = state
                .plugin_module(plugin)
                .map(|m| {
                    m.web_panel_idle(
                        &state
                            .plugin_settings(plugin)
                            .map(|s| s.values)
                            .unwrap_or_default(),
                    )
                })
                .unwrap_or(Duration::ZERO);
            if now.saturating_duration_since(run.last_used) >= period {
                idle.push((plugin.clone(), panel.clone()));
            }
        }
    }
    for (plugin, panel) in idle {
        let Some(run) = running()
            .lock()
            .unwrap()
            .remove(&key(state, &plugin, &panel))
        else {
            continue;
        };
        tracing::info!(plugin = %plugin, panel = %panel, port = run.port, "stopping an idle web panel service");
        if let Ok(module) = state.plugin_module(&plugin) {
            module.stop_web_panel(&panel).await;
        }
        remove_mapping(state, &run.mapping_id);
    }
    let live: Vec<String> = running()
        .lock()
        .unwrap()
        .iter()
        .filter(|((db, _, _), _)| db == &state.config.database_url)
        .map(|(_, run)| run.mapping_id.clone())
        .collect();
    for id in remembered(state) {
        if !live.contains(&id) {
            remove_mapping(state, &id);
        }
    }
}

/// Whether a panel's service is running now (for tests and status).
#[cfg(test)]
pub(crate) fn is_running(state: &Supervisor, plugin: &str, panel: &str) -> bool {
    running()
        .lock()
        .unwrap()
        .contains_key(&key(state, plugin, panel))
}

pub(crate) fn spawn_reaper(state: &Arc<Supervisor>) {
    static STARTED: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
    if !STARTED
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(state.config.database_url.clone())
    {
        return;
    }
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(REAP_EVERY);
        loop {
            tick.tick().await;
            let Some(state) = weak.upgrade() else { return };
            reap(&state, Instant::now()).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use pockymoe_runtime::plugins::{BuiltinPlugin, WebPanel, WebPanelService};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A panel whose service is a loopback listener; counts starts and stops.
    #[derive(Default)]
    struct Probe {
        starts: AtomicUsize,
        stops: AtomicUsize,
        listener: Mutex<Option<std::net::TcpListener>>,
    }
    #[async_trait::async_trait]
    impl BuiltinPlugin for Probe {
        fn id(&self) -> &'static str {
            "test.panel"
        }
        fn descriptor(&self, _: &Supervisor) -> pockymoe_protocol::PluginDto {
            serde_json::from_value(json!({"id":"test.panel","name":"Probe","version":"1","description":"","remoteCodex":"*","capabilities":{},"enabled":false})).unwrap()
        }
        fn web_panels(&self) -> &'static [WebPanel] {
            &[WebPanel {
                id: "app",
                label: "App",
                icon: "code",
            }]
        }
        async fn start_web_panel(
            &self,
            _: &Arc<Supervisor>,
            _: &str,
            _: &Value,
        ) -> Result<WebPanelService> {
            let mut listener = self.listener.lock().unwrap();
            if listener.is_none() {
                self.starts.fetch_add(1, Ordering::SeqCst);
                *listener = Some(std::net::TcpListener::bind("127.0.0.1:0")?);
            }
            Ok(WebPanelService {
                port: listener.as_ref().unwrap().local_addr()?.port(),
                upstream_cookie: Some(("tkn".into(), "device-secret".into())),
            })
        }
        async fn stop_web_panel(&self, _: &str) {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.listener.lock().unwrap().take();
        }
        fn web_panel_path(&self, _: &str, folder: Option<&str>) -> String {
            format!("/?folder={}", folder.unwrap_or(""))
        }
        fn web_panel_idle(&self, _: &Value) -> Duration {
            Duration::from_secs(60)
        }
    }

    fn new_thread(state: &Supervisor) -> String {
        let workspace = match state.list_workspaces().unwrap().into_iter().next() {
            Some(workspace) => workspace,
            None => state
                .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                    abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
                    git_url: None,
                    label: None,
                })
                .unwrap(),
        };
        let id = uuid::Uuid::new_v4().to_string();
        state.db.with(|c| {
            c.execute("INSERT INTO threads(id,workspace_id,provider,title,source,status,created_at,updated_at) VALUES (?1,?2,'codex','t','web','idle',?3,?3)", rusqlite::params![id, workspace.id, pockymoe_protocol::now_rfc3339()])?;
            Ok(())
        }).unwrap();
        id
    }

    #[tokio::test]
    async fn a_panel_starts_on_open_and_stops_after_its_idle_period() {
        let probe = Arc::new(Probe::default());
        let (_dir, state) =
            crate::tunnel::tests::state_with_plugins("http://127.0.0.1:1", vec![probe.clone()]);
        let thread = new_thread(&state);

        let opened = open_panel(
            &state,
            &thread,
            "test.panel",
            "app",
            MappingAuthority::Local,
        )
        .await
        .unwrap();
        let id = opened["mappingId"].as_str().unwrap().to_owned();
        assert_eq!(
            opened["path"],
            format!(
                "/?folder={}",
                state
                    .config
                    .workspace_root
                    .canonicalize()
                    .unwrap()
                    .display()
            )
        );
        assert!(opened["leaseId"].is_string());
        let mapping = crate::ports::snapshot(&state)
            .into_iter()
            .find(|m| m.id == id)
            .unwrap();
        // Embeddable, owner-only (no thread), and the secret is not part of it.
        assert!(mapping.embed);
        assert_eq!(mapping.thread_id, None);
        assert!(!serde_json::to_string(&crate::ports::snapshot(&state))
            .unwrap()
            .contains("device-secret"));
        assert_eq!(
            crate::ports::upstream_cookie(&state, &id),
            Some(("tkn".into(), "device-secret".into()))
        );

        // One service per device: opening again (another thread too) reuses it.
        let other = new_thread(&state);
        let again = open_panel(&state, &other, "test.panel", "app", MappingAuthority::Local)
            .await
            .unwrap();
        assert_eq!(again["mappingId"], id);
        assert_eq!(probe.starts.load(Ordering::SeqCst), 1);

        let now = Instant::now();
        reap(&state, now + Duration::from_secs(30)).await;
        assert!(is_running(&state, "test.panel", "app"));
        reap(&state, now + Duration::from_secs(61)).await;
        assert!(!is_running(&state, "test.panel", "app"));
        assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
        assert!(crate::ports::snapshot(&state).iter().all(|m| m.id != id));
        assert_eq!(crate::ports::upstream_cookie(&state, &id), None);

        // The next open starts it again, on a new mapping.
        let reopened = open_panel(
            &state,
            &thread,
            "test.panel",
            "app",
            MappingAuthority::Local,
        )
        .await
        .unwrap();
        assert_ne!(reopened["mappingId"], id);
        assert_eq!(probe.starts.load(Ordering::SeqCst), 2);
        stop_plugin(&state, "test.panel").await;
        assert!(crate::ports::snapshot(&state).is_empty());
    }

    #[tokio::test]
    async fn a_panel_follows_the_threads_plugin_switch() {
        let probe = Arc::new(Probe::default());
        let (_dir, state) =
            crate::tunnel::tests::state_with_plugins("http://127.0.0.1:1", vec![probe.clone()]);
        let thread = new_thread(&state);
        state
            .save_thread_plugin_settings(
                &thread,
                "test.panel",
                pockymoe_runtime::plugins::ThreadPluginOverride {
                    revision: 0,
                    enabled: Some(false),
                    values: None,
                },
            )
            .unwrap();
        let error = open_panel(
            &state,
            &thread,
            "test.panel",
            "app",
            MappingAuthority::Local,
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Unavailable>().unwrap().code,
            "panel_disabled"
        );
        assert_eq!(probe.starts.load(Ordering::SeqCst), 0);
        let error = open_panel(
            &state,
            &thread,
            "test.panel",
            "nope",
            MappingAuthority::Local,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("not found"));
    }

    #[tokio::test]
    async fn the_vscode_plugin_declares_its_panel_and_is_off_until_the_owner_enables_it() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let plugin = state.get_plugin("pockymoe.vscode").unwrap();
        assert!(!plugin.enabled);
        assert_eq!(
            plugin.capabilities["webPanels"],
            json!([{"id":"editor","label":"VS Code","icon":"code"}])
        );
        assert_eq!(
            plugin.capabilities["deviceActions"],
            json!(["status", "install", "remove"])
        );
        let linux = cfg!(all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        ));
        assert_eq!(plugin.available, Some(linux));
        if linux {
            assert_eq!(plugin.capabilities["service"]["state"], "notInstalled");
            assert_eq!(plugin.capabilities["service"]["version"], "1.109.5");
            let thread = new_thread(&state);
            // Enabled but not installed: the panel says what to do.
            state.set_plugin_enabled("pockymoe.vscode", true).unwrap();
            let error = open_panel(
                &state,
                &thread,
                "pockymoe.vscode",
                "editor",
                MappingAuthority::Local,
            )
            .await
            .unwrap_err();
            assert_eq!(
                error.downcast_ref::<Unavailable>().unwrap().code,
                "panel_not_installed"
            );
        } else {
            assert!(plugin.unavailable_reason.is_some());
            assert!(state.set_plugin_enabled("pockymoe.vscode", true).is_err());
        }
    }

    #[tokio::test]
    async fn a_device_without_a_relay_has_no_panels() {
        let probe = Arc::new(Probe::default());
        let (_dir, mut state) =
            crate::tunnel::tests::state_with_plugins("http://127.0.0.1:1", vec![probe.clone()]);
        Arc::get_mut(&mut state).unwrap().config.relay_server_url = None;
        let thread = new_thread(&state);
        let error = open_panel(
            &state,
            &thread,
            "test.panel",
            "app",
            MappingAuthority::Local,
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<Unavailable>().unwrap().code,
            "panel_needs_relay"
        );
    }
}
