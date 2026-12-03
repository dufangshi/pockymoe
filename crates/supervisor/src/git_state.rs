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
use pockymoe_runtime::source_control::git_state::{self, GitStateError};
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
        .route(
            "/api/source-control/ssh-key/import",
            // The JSON envelope around a key of at most MAX_IMPORTED_KEY_BYTES.
            post(import_ssh_key).layer(axum::extract::DefaultBodyLimit::max(
                git_state::MAX_IMPORTED_KEY_BYTES * 2,
            )),
        )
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

pub(crate) fn git_err(error: anyhow::Error) -> ApiErr {
    match error.downcast_ref::<GitStateError>() {
        Some(e @ GitStateError::Invalid(_)) => {
            err(StatusCode::BAD_REQUEST, "invalid_input", e.to_string())
        }
        Some(e @ GitStateError::KeyPassphrase) => {
            err(StatusCode::BAD_REQUEST, "ssh_key_passphrase", e.to_string())
        }
        Some(e @ GitStateError::KeyExists(name)) => {
            // `details.name`: the file under ~/.ssh the device would replace,
            // so a confirmation names what the device decided, not a guess.
            err(StatusCode::CONFLICT, "ssh_key_exists", e.to_string())
                .with_details(serde_json::json!({ "name": name }))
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

/// The channel a secret body may arrive on, checked before the body is read:
/// through the Relay only inside the encrypted device envelope (so the Relay
/// sees ciphertext), and directly only from a loopback peer that is not a
/// proxy (this Supervisor serves plain HTTP; it has no TLS of its own).
pub(crate) struct SecretChannel;

impl<S: Send + Sync> axum::extract::FromRequestParts<S> for SecretChannel {
    type Rejection = ApiErr;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let relayed = parts
            .extensions
            .get::<crate::auth::TrustedRelayForward>()
            .is_some();
        if relayed {
            if parts.extensions.get::<EncryptedOwnerRequest>().is_none() {
                return Err(err(
                    StatusCode::FORBIDDEN,
                    "encryption_required",
                    "A secret (token or key) is accepted through the Relay only over the encrypted device channel.",
                ));
            }
            return Ok(Self);
        }
        let loopback = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .is_some_and(|peer| peer.0.ip().is_loopback());
        let proxied = ["forwarded", "x-forwarded-for", "x-real-ip"]
            .iter()
            .any(|name| parts.headers.contains_key(*name));
        if !loopback || proxied {
            return Err(err(
                StatusCode::FORBIDDEN,
                "encryption_required",
                "A secret (token or key) is accepted only on this device itself (loopback) or over the encrypted device channel.",
            ));
        }
        Ok(Self)
    }
}

/// `POST /api/source-control/github-token`. `SecretChannel` decides where the
/// token may come from before the body is read.
async fn github_token(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
    _channel: SecretChannel,
    Json(body): Json<GithubTokenBody>,
) -> Result<Json<Value>, ApiErr> {
    Caller { principal, scope }.require_owner()?;
    s.save_github_token(&body.token, body.hostname.as_deref())
        .await
        .map(Json)
        .map_err(git_err)
}

/// No `Debug`: the key must not reach a log line by accident.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImportSshKeyBody {
    private_key: String,
    #[serde(default)]
    replace: bool,
}

/// `POST /api/source-control/ssh-key/import`. Like the token, the key may
/// come only over `SecretChannel`; the body is overwritten once it is used.
async fn import_ssh_key(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    scope: Option<Extension<crate::treer::Scope>>,
    _channel: SecretChannel,
    Json(mut body): Json<ImportSshKeyBody>,
) -> Result<Json<Value>, ApiErr> {
    let answer = match (Caller { principal, scope }).require_owner() {
        Ok(()) => s
            .import_ssh_key(&body.private_key, body.replace)
            .await
            .map(Json)
            .map_err(git_err),
        Err(refused) => Err(refused),
    };
    git_state::wipe(&mut body.private_key);
    answer
}

#[cfg(all(test, unix))]
#[path = "git_state_tests.rs"]
mod tests;
