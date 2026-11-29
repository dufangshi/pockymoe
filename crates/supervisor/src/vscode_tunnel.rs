//! `/api/management/vscode-tunnel`: the owner's VS Code Remote Tunnel
//! (`pockymoe_runtime::vscode_tunnel`, docs/vscode.md). Owner only: no share
//! or grant reaches `/api/management/*` (`access::access_allows`), and a
//! scoped agent interface (Treer) is refused here as well as by its gate.
use axum::{extract::State, http::StatusCode, Extension, Json};
use pockymoe_runtime::{vscode_tunnel, Supervisor};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::http::{err, ApiErr};

fn unscoped(scope: &Option<Extension<crate::treer::Scope>>) -> Result<(), ApiErr> {
    if scope.is_some() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "A scoped agent interface cannot manage the VS Code tunnel.",
        ));
    }
    Ok(())
}

pub(crate) async fn status(
    State(state): State<Arc<Supervisor>>,
    scope: Option<Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    unscoped(&scope)?;
    Ok(Json(vscode_tunnel::status(&state).await))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TunnelAction {
    action: String,
    /// The owner accepted the Visual Studio Code Server License Terms (install).
    #[serde(default)]
    accept_license: bool,
}

/// `install` (also the update: it installs Microsoft's latest build), `start`,
/// `stop`, `signOut` and `uninstall`. Install answers 202 and runs as the
/// `vscode-tunnel` job; the others answer with the new status.
pub(crate) async fn action(
    State(state): State<Arc<Supervisor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Json(body): Json<TunnelAction>,
) -> Result<(StatusCode, Json<Value>), ApiErr> {
    unscoped(&scope)?;
    let conflict =
        |error: anyhow::Error| err(StatusCode::CONFLICT, "conflict", format!("{error:#}"));
    match body.action.as_str() {
        "install" => {
            if !body.accept_license
                && vscode_tunnel::load(&vscode_tunnel::Paths::for_supervisor(&state))
                    .license_accepted_at
                    .is_none()
            {
                return Err(err(
                    StatusCode::BAD_REQUEST,
                    "license_not_accepted",
                    "Accept the Visual Studio Code Server License Terms first.",
                ));
            }
            vscode_tunnel::begin_install(state.clone(), body.accept_license).map_err(conflict)?;
            return Ok((StatusCode::ACCEPTED, Json(json!({"state":"running"}))));
        }
        "start" => {
            vscode_tunnel::start(state.clone())
                .await
                .map_err(conflict)?;
        }
        "stop" => vscode_tunnel::stop(&state).await.map_err(conflict)?,
        "signOut" => vscode_tunnel::sign_out(&state).await.map_err(conflict)?,
        "uninstall" => vscode_tunnel::uninstall(&state).await.map_err(conflict)?,
        _ => {
            return Err(err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Unknown VS Code tunnel action.",
            ))
        }
    }
    Ok((StatusCode::OK, Json(vscode_tunnel::status(&state).await)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;

    async fn call(
        state: &crate::http::AppState,
        method: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let token = crate::auth::login(&state.config, "admin", "secret123")
            .unwrap()
            .0;
        let response = crate::router(state.clone())
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/api/management/vscode-tunnel")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(
                        body.map(|b| Body::from(b.to_string()))
                            .unwrap_or_else(Body::empty),
                    )
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    #[test]
    fn no_share_or_grant_reaches_the_tunnel() {
        use pockymoe_protocol::access;
        for scope in ["device", "workspace", "thread"] {
            let mut shared = access::owner_access();
            shared.kind = "shared";
            shared.scope = scope.into();
            shared.thread_access = "control".into();
            shared.workspace_access = "write".into();
            for method in ["GET", "POST"] {
                assert!(
                    !access::access_allows(&shared, method, "/api/management/vscode-tunnel"),
                    "{scope} {method}"
                );
            }
        }
        assert!(access::access_allows(
            &access::owner_access(),
            "POST",
            "/api/management/vscode-tunnel"
        ));
        // A Treer Agent UI keeps only hub maintenance.
        assert!(!pockymoe_treer::gate(
            "GET",
            "/api/management/vscode-tunnel",
            |_| true
        ));
        assert!(!pockymoe_treer::gate(
            "POST",
            "/api/management/vscode-tunnel",
            |_| true
        ));
    }

    #[tokio::test]
    async fn the_owner_reads_the_state_and_cannot_install_without_accepting_the_terms() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let (status, body) = call(&state, "GET", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["state"], "notInstalled");
        assert_eq!(body["licenseUrl"], vscode_tunnel::LICENSE_URL);
        assert_eq!(body["licenseAcceptedAt"], Value::Null);

        let (status, body) = call(&state, "POST", Some(json!({"action":"install"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "license_not_accepted");
        let (status, body) = call(&state, "POST", Some(json!({"action":"start"}))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        let (status, _) = call(&state, "POST", Some(json!({"action":"run","command":"sh"}))).await;
        assert!(status.is_client_error());
        let (status, _) = call(&state, "POST", Some(json!({"action":"explode"}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
