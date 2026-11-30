//! The device's git state routes (docs/source-control.md, "Git identity,
//! keys and sign-in"). Owner-only: they live under `/api/source-control/`,
//! which no share, grant, project member or peer reaches
//! (`access::access_allows`), a local agent's CLI token opens only `/api/cli`,
//! and a scoped agent interface (Treer) is refused here as well.
use axum::{
    extract::State,
    http::StatusCode,
    routing::{get, post, put},
    Extension, Json, Router,
};
use pockymoe_runtime::source_control::git_state::GitStateError;
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;

use crate::http::{err, map_err, ApiErr, AppState};
use crate::owner_trust::{BrowserPrincipal, EncryptedOwnerRequest};
use pockymoe_runtime::Supervisor;

pub(crate) fn routes() -> Router<Arc<Supervisor>> {
    Router::new()
        .route("/api/source-control/git-state", get(state))
        .route("/api/source-control/identity", put(identity))
        .route("/api/source-control/ssh-key", post(ssh_key))
        .route("/api/source-control/github-token", post(github_token))
}

/// Who called: the route ACL already admits only the owner; this repeats it
/// for the principal and refuses a scoped agent interface.
struct Caller {
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
}

impl Caller {
    fn require_owner(&self) -> Result<(), ApiErr> {
        if self.scope.is_some() || self.principal.as_ref().is_some_and(|p| !p.is_owner()) {
            return Err(err(
                StatusCode::FORBIDDEN,
                "owner_required",
                "Only the device owner can read or change its git sign-in.",
            ));
        }
        Ok(())
    }
}

fn git_err(error: anyhow::Error) -> ApiErr {
    match error.downcast_ref::<GitStateError>() {
        Some(e @ GitStateError::Invalid(_)) => {
            err(StatusCode::BAD_REQUEST, "invalid_input", e.to_string())
        }
        Some(e @ GitStateError::KeyExists) => {
            err(StatusCode::CONFLICT, "ssh_key_exists", e.to_string())
        }
        Some(e @ GitStateError::NotInstalled(_)) => {
            err(StatusCode::CONFLICT, "not_installed", e.to_string())
        }
        Some(e @ GitStateError::Failed(_)) => {
            err(StatusCode::BAD_GATEWAY, "command_failed", e.to_string())
        }
        None => map_err(error),
    }
}

async fn state(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    Caller { principal, scope }.require_owner()?;
    s.git_state().await.map(Json).map_err(git_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdentityBody {
    name: Option<String>,
    email: Option<String>,
}

async fn identity(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Json(body): Json<IdentityBody>,
) -> Result<Json<Value>, ApiErr> {
    Caller { principal, scope }.require_owner()?;
    s.set_git_identity(body.name.as_deref(), body.email.as_deref())
        .await
        .map(Json)
        .map_err(git_err)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SshKeyBody {
    comment: Option<String>,
    #[serde(default)]
    replace: bool,
}

async fn ssh_key(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Json(body): Json<SshKeyBody>,
) -> Result<Json<Value>, ApiErr> {
    Caller { principal, scope }.require_owner()?;
    s.generate_ssh_key(body.comment.as_deref(), body.replace)
        .await
        .map(Json)
        .map_err(git_err)
}

/// No `Debug`: the token must not reach a log line by accident.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GithubTokenBody {
    token: String,
    hostname: Option<String>,
}

/// `POST /api/source-control/github-token`. Through the Relay only as an
/// encrypted device request, so the Relay never sees the token; a local
/// request (loopback or this Supervisor's own sign-in) never crosses it.
async fn github_token(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
    relay: Option<Extension<crate::auth::TrustedRelayForward>>,
    encrypted: Option<Extension<EncryptedOwnerRequest>>,
    Json(body): Json<GithubTokenBody>,
) -> Result<Json<Value>, ApiErr> {
    Caller { principal, scope }.require_owner()?;
    if relay.is_some() && encrypted.is_none() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "encryption_required",
            "A token is accepted through the Relay only over the encrypted device channel.",
        ));
    }
    s.save_github_token(&body.token, body.hostname.as_deref())
        .await
        .map(Json)
        .map_err(git_err)
}

#[cfg(all(test, unix))]
#[path = "git_state_tests.rs"]
mod tests;
