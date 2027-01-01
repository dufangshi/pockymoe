mod auth;
mod automations;
mod bounded_channel;
mod connections;
pub mod distribution;
mod dsh_console;
mod environments;
mod export;
mod file_documents;
mod file_search;
mod git_state;
mod grants;
mod host_policy;
mod http;
mod interaction;
mod isolation;
#[cfg(test)]
mod isolation_tests;
mod linked_files;
mod local_hosts;
#[cfg(test)]
mod local_passcode_tests;
mod management;
mod mcp;
mod message_sender;
mod model_admin;
mod model_catalog;
mod model_proxy;
mod notifications;
mod owner_trust;
mod plane_cli;
mod preview_cli;
mod source_control;
mod source_control_review;
mod thread_batch;
#[cfg(test)]
mod thread_batch_tests;
mod thread_templates;
mod worktrees;
// Device-to-device messaging and files (docs/cross-device-peer.zh.md).
mod peer_api;
mod peer_files;
mod peer_link;
mod peer_send;
mod peer_shared;
mod plugins;
mod ports;
mod preview_cookie;
mod profile_routes;
mod profiles;
mod project_peer;
mod projects;
mod remote_delegates;
mod sandbox_friends;
mod sandboxes;
mod secure_transport;
mod shells;
mod sign_in_shell;
mod socket;
mod thread_uploads;
mod treer;
mod tunnel;
mod upstreams;
mod vscode_tunnel;
mod web_panels;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use pockymoe_runtime::Supervisor;
use tokio::net::TcpListener;
use tokio_util::task::AbortOnDropHandle;

pub use http::router;
pub use owner_trust::{
    bind_account, binding_status, reset_account_trust, validate_binding, validate_web_origin,
};
pub use tunnel::run_relay_tunnel;

pub async fn serve(state: Arc<Supervisor>) -> Result<()> {
    auth::validate_config(&state.config)?;
    state.spawn_live_item_persister();
    state.spawn_execution_observer();
    state.spawn_lost_turn_confirmation();
    state.spawn_harness_release();
    state.spawn_storage_retention();
    state.spawn_thread_deletions();
    let addr: SocketAddr = format!("{}:{}", state.config.host, state.config.port).parse()?;
    let listener = TcpListener::bind(addr).await?;
    let cli = state.configure_cli(format!(
        "http://127.0.0.1:{}",
        listener.local_addr()?.port()
    ));
    let path = state.config.database_url.with_extension("cli.json");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    use std::io::Write;
    options.open(&path)?.write_all(
        serde_json::to_string(&serde_json::json!({"url":cli.url,"token":cli.token,"hostMode":state.config.host_mode,"hostCapabilities":state.host_capabilities}))?.as_bytes(),
    )?;
    tracing::info!("supervisor listening on {addr}");
    let app = http::HttpApp::new(state.clone(), listener.local_addr()?.port())?;
    let _tunnel = (state.host_capabilities.relay
        && state.config.mode == pockymoe_protocol::Mode::Relay)
        .then(|| {
            let app = app.clone();
            AbortOnDropHandle::new(tokio::spawn(async move {
                if let Err(err) = tunnel::run_with_app(app, tunnel::RelayTimers::PRODUCTION).await {
                    tracing::error!(error = %err, "relay tunnel exited");
                }
            }))
        });
    let _sweeper = AbortOnDropHandle::new(tokio::spawn(thread_uploads::run_sweeper(state.clone())));
    // SSH key staging directories a crash left behind (docs/source-control.md).
    {
        let state = state.clone();
        tokio::spawn(async move { state.sweep_ssh_staging().await });
    }
    // A tunnel the owner left on starts again with the Supervisor (docs/vscode.md).
    pockymoe_runtime::vscode_tunnel::spawn_autostart(state.clone());
    web_panels::spawn_reaper(&state);
    let _port_monitor = AbortOnDropHandle::new(tokio::spawn(ports::monitor(state.clone())));
    let _cleanup = distribution::spawn_disk_cleanup(state.clone());
    // A restart with no active turns still needs its startup outcome recorded.
    if state.defer_update_recovery() || distribution::host_managed_pending(&state) {
        tokio::spawn(management::recover_after_update(state.clone()));
    } else {
        state.spawn_inbox_recovery();
    }
    axum::serve(
        listener,
        app.router()
            .into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// Load or create the identity's public fingerprint without booting a runtime or listener.
pub fn relay_device_fingerprint(database: &std::path::Path) -> anyhow::Result<String> {
    secure_transport::fingerprint(database)
}
