//! Host process guardian support (Linux subreaper + durable exit receipts for
//! host harnesses, PTYs, and automation commands).
use serde::{Deserialize, Serialize};

pub mod guardian;
pub mod host_process;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub id: String,
    pub argv: Vec<String>,
    pub cwd: String,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Keep the transport pipe alive while the finite command observes EOF.
    #[serde(default)]
    pub stdin_closed: bool,
}

/// Propagates the active host process guardian scope onto a blocking task.
pub async fn spawn_blocking<T: Send + 'static>(
    action: impl FnOnce() -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let host = host_process::current();
    tokio::task::spawn_blocking(move || host_process::blocking_scope(host, action)).await
}
