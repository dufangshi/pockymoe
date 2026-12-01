//! Device-level DeepSeek Harness console for Settings -> Harnesses -> DeepSeek Harness.
//! Starts one idle-reaped `dsh --profile web` console process per device, keeps
//! DSH's session cookie strictly device-side inside the bridge's loopback proxy,
//! and exposes it behind an owner-only, embeddable preview mapping (`embed: true`)
//! when the device is connected to a Relay.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use pockymoe_runtime::acp::{
    resolve_dsh_executable, spawn_standalone_console, DshStandaloneConsole,
};
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::http::{err, map_err, ApiErr, AppState};
use crate::ports::MappingAuthority;

const IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const REAP_EVERY: Duration = Duration::from_secs(30);

struct Running {
    console: DshStandaloneConsole,
    mapping_id: Option<String>,
    last_used: Instant,
}

type Store = Mutex<HashMap<PathBuf, Running>>;

fn running() -> &'static Store {
    static RUNNING: OnceLock<Store> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

fn spawn_reaper(state: &Arc<Supervisor>) {
    static STARTED: OnceLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
        OnceLock::new();
    let db = state.config.database_url.clone();
    if !STARTED
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(db.clone())
    {
        return;
    }
    let state = Arc::downgrade(state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(REAP_EVERY);
        interval.tick().await;
        loop {
            interval.tick().await;
            let Some(state) = state.upgrade() else {
                if let Some(mut entry) = running().lock().await.remove(&db) {
                    entry.console.stop().await;
                }
                return;
            };
            reap(&state, Instant::now()).await;
        }
    });
}

async fn reap(state: &Arc<Supervisor>, now: Instant) {
    let mut store = running().lock().await;
    let Some(entry) = store.get_mut(&state.config.database_url) else {
        return;
    };
    let alive = entry.console.is_alive();
    let active = entry
        .mapping_id
        .as_deref()
        .is_some_and(|id| crate::ports::active_connections(state, id) > 0);
    if alive && active {
        entry.last_used = now;
        return;
    }
    if !alive || now.saturating_duration_since(entry.last_used) >= IDLE_TIMEOUT {
        if let Some(mut removed) = store.remove(&state.config.database_url) {
            tracing::info!(
                port = removed.console.port(),
                alive,
                "stopping idle standalone DSH console"
            );
            removed.console.stop().await;
            if let Some(id) = removed.mapping_id {
                let _ = crate::ports::remove_mapping(state, &id);
            }
        }
    }
}

/// Owner-only route: `POST /api/management/harnesses/deepseek/console`.
/// Shares, project members, and guests are refused by `pockymoe_protocol::access`.
pub(crate) async fn open(
    State(state): State<AppState>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
) -> Result<impl IntoResponse, ApiErr> {
    let Some(executable) = resolve_dsh_executable() else {
        return Err(err(
            StatusCode::CONFLICT,
            "dsh_not_installed",
            "DeepSeek Harness (dsh) is not installed on this device.",
        ));
    };
    let authority = MappingAuthority::for_request(
        forwarded.as_ref().map(|f| &f.0),
        owner.as_ref().map(|p| &p.0),
    );
    let (port, path) = {
        let mut store = running().lock().await;
        let alive_existing = if let Some(entry) = store.get_mut(&state.config.database_url) {
            if entry.console.is_alive() {
                entry.last_used = Instant::now();
                Some((entry.console.port(), entry.console.path().to_string()))
            } else {
                None
            }
        } else {
            None
        };
        if let Some(pair) = alive_existing {
            pair
        } else {
            if let Some(mut stale) = store.remove(&state.config.database_url) {
                stale.console.stop().await;
                if let Some(id) = stale.mapping_id {
                    let _ = crate::ports::remove_mapping(&state, &id);
                }
            }
            let dsh_home = std::env::var_os("DSH_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".dsh")));
            let console = spawn_standalone_console(&executable, dsh_home.as_deref())
                .await
                .map_err(map_err)?;
            let port = console.port();
            let path = console.path().to_string();
            store.insert(
                state.config.database_url.clone(),
                Running {
                    console,
                    mapping_id: None,
                    last_used: Instant::now(),
                },
            );
            (port, path)
        }
    };
    spawn_reaper(&state);

    let mut target = json!({
        "port": port,
        "path": path,
    });
    attach_preview_mapping(&state, "settings", port, authority, &mut target)
        .await
        .map_err(map_err)?;
    if let Some(id) = target["mappingId"].as_str() {
        if let Some(entry) = running().lock().await.get_mut(&state.config.database_url) {
            entry.mapping_id = Some(id.to_string());
        }
    }
    Ok((
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "console": target })),
    ))
}

/// Attach an owner-only, embeddable (`embed: true`) Relay preview mapping and
/// lease to a DSH console target when Relay previews are enabled on this device.
pub(crate) async fn attach_preview_mapping(
    state: &Supervisor,
    scope: &str,
    port: u16,
    authority: MappingAuthority<'_>,
    target: &mut Value,
) -> anyhow::Result<()> {
    if !state.host_capabilities.previews || state.config.relay_server_url.is_none() {
        return Ok(());
    }
    let mapping = crate::ports::dsh_console_mapping(state, scope, port, authority).await?;
    let lease_authority = match authority {
        MappingAuthority::Tunnel(None) if !crate::owner_trust::strict(state) => {
            Some(MappingAuthority::Local)
        }
        MappingAuthority::Tunnel(None) => None,
        other => Some(other),
    };
    if let Some(lease_authority) = lease_authority {
        let lease = crate::ports::create_lease(state, &mapping.id, lease_authority)?;
        target["leaseId"] = json!(lease.lease_id);
        target["expiresAt"] = json!(lease.expires_at);
    }
    target["mappingId"] = json!(mapping.id);
    target["embed"] = json!(mapping.embed);
    Ok(())
}
