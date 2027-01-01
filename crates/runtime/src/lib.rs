pub mod acp;
pub mod actor;
pub mod antigravity_auth;
pub mod auto_review;
mod child_process;
pub mod native;
pub use child_process::supervisor_secret_env;
pub mod config;
pub mod context_inspection;
pub mod context_steps;
pub mod db;
pub mod device_metrics;
pub mod disk_cleanup;
mod dokploy;
pub mod environment;
pub mod execution;
pub mod fake;
pub mod file_documents;
pub mod file_search;
pub mod files;
pub mod history;
pub mod host_hooks;
pub mod host_messaging;
pub mod host_mode;
pub mod http_body;
pub mod import_id;
pub mod interaction;
pub mod local_access;
mod local_notifications;
pub mod local_sessions;
pub mod management;
mod node_runtime;
pub mod open_files;
mod owner_lock;
pub mod plugins;
pub mod profile_launch;
pub mod profiles;
pub mod publications;
pub mod quick_ask;
pub mod restart;
pub mod sandbox;
pub mod service;
pub mod thread_files;
pub mod thread_images;
pub mod upstreams;
pub mod vscode_tunnel;
pub mod worktrees;

pub use actor::{EventBus, SharedRuntime};
pub use config::RuntimeConfig;
pub use db::Database;
pub use restart::{RestartStrategy, HOST_MANAGED_RESTART_EXIT_CODE};
pub use service::{
    bootstrap_runtimes, prompt_attachment_file_name, NewThreadWorktree, PromptAttachmentDir,
    Supervisor, UploadedPromptAttachment, ALL_PAUSED,
};

use anyhow::Result;
use std::sync::Arc;

pub async fn boot() -> Result<Arc<Supervisor>> {
    crate::acp::augment_path();
    let config = RuntimeConfig::from_env()?;
    let db = Database::open(&config.database_url)?;
    let runtimes = bootstrap_runtimes(&config);
    for runtime in &runtimes {
        runtime.start().await?;
    }
    Ok(Arc::new(Supervisor::new(config, db, runtimes)))
}

mod usage;

mod harness_processes;
mod native_subagents;
mod port_listeners;
pub use port_listeners::{
    listener_identity, listener_processes, ListenerIdentity, ListenerProcess,
};
mod port_services;
pub use port_services::{managed_service, ManagedService};
mod usage_history;

mod pricing;

mod relay_notifications;
pub mod subscription;

pub mod source_control;
pub mod stats;

mod usage_accounting;
