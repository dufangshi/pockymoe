//! Read-only host file previews. Besides the owner, only a whole-device grant with
//! workspace write access reaches them (`access::linked_files_allowed`).
use crate::{
    file_documents::{actor, FileActor},
    http::{err, map_err, static_content_type, stream_file, ApiErr, AppState},
};
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use pockymoe_runtime::execution::spawn_blocking;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct LocationQuery {
    root: String,
    path: String,
}

fn check_owner(
    scope: Option<Extension<crate::treer::Scope>>,
    principal: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
) -> Result<(), ApiErr> {
    if scope.is_some() || principal.is_some_and(|caller| !caller.0.is_owner()) {
        return Err(err(
            StatusCode::FORBIDDEN,
            "owner_required",
            "Owner access required",
        ));
    }
    Ok(())
}

pub(crate) async fn locations(
    Path((thread, action)): Path<(String, String)>,
    State(state): State<AppState>,
    scope: Option<Extension<crate::treer::Scope>>,
    principal: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    caller: Option<Extension<FileActor>>,
    Query(query): Query<LocationQuery>,
) -> Result<Response, ApiErr> {
    check_owner(scope, principal)?;
    if action == "archive" {
        let download = spawn_blocking(move || {
            state.get_thread(&thread)?;
            let root = std::path::Path::new(&query.root);
            anyhow::ensure!(root.is_absolute() && root.is_dir(), "invalidRoot");
            pockymoe_runtime::files::prepare_download(root, "")
        })
        .await
        .map_err(|error| map_err(error.into()))?
        .map_err(map_err)?;
        return crate::http::workspace_download_response(download);
    }
    let result = spawn_blocking(move || {
        if action == "deliveries" {
            state.thread_deliveries(&thread)
        } else if action == "snapshot" {
            state.delivery_snapshot(&thread, &query.path)
        } else if action == "index" {
            state.thread_files(&thread)
        } else {
            state.thread_file_read(
                &thread,
                &query.root,
                &action,
                &query.path,
                &actor(&state, caller),
            )
        }
    })
    .await
    .map_err(|error| map_err(error.into()))?
    .map_err(map_err)?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(result)).into_response())
}

pub(crate) async fn update_location(
    Path((thread, action)): Path<(String, String)>,
    State(state): State<AppState>,
    scope: Option<Extension<crate::treer::Scope>>,
    principal: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    trusted: Option<Extension<crate::auth::TrustedRelayForward>>,
    caller: Option<Extension<FileActor>>,
    Query(query): Query<LocationQuery>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    check_owner(scope, principal)?;
    if trusted.is_some() && caller.is_none() {
        return Err(err(
            StatusCode::FORBIDDEN,
            "actorUnavailable",
            "Update the relay before using external folders.",
        ));
    }
    let result = spawn_blocking(move || {
        if action == "publish" {
            state.publish_file(&thread, &body)
        } else if action == "save" {
            state.thread_file_save(
                &thread,
                &query.root,
                &actor(&state, caller),
                serde_json::from_value(body)?,
            )
        } else {
            state.set_thread_location(&thread, body["path"].as_str().unwrap_or_default(), &action)
        }
    })
    .await
    .map_err(|error| map_err(error.into()))?
    .map_err(|error| {
        if error.to_string() == "externalFolderReadOnly" {
            err(
                StatusCode::FORBIDDEN,
                "externalFolderReadOnly",
                error.to_string(),
            )
        } else {
            err(
                StatusCode::BAD_REQUEST,
                "locationUnavailable",
                error.to_string(),
            )
        }
    })?;
    Ok(Json(result))
}

#[derive(Deserialize)]
pub(crate) struct FileQuery {
    path: String,
    offset: Option<u64>,
    limit: Option<usize>,
}

pub(crate) async fn read(
    Path((id, action)): Path<(String, String)>,
    Query(query): Query<FileQuery>,
    State(state): State<AppState>,
) -> Response {
    async fn handle(
        state: AppState,
        id: String,
        action: String,
        query: FileQuery,
    ) -> anyhow::Result<Response> {
        state.get_thread(&id)?;
        anyhow::ensure!(
            matches!(action.as_str(), "stat" | "preview" | "raw"),
            "Unknown file action"
        );
        let path = std::path::PathBuf::from(&query.path);
        anyhow::ensure!(path.is_absolute(), "Linked file path must be absolute");
        let mut file = tokio::fs::File::open(&path).await?;
        let metadata = file.metadata().await?;
        anyhow::ensure!(
            metadata.is_file(),
            "Linked path must point to a regular file"
        );
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if action == "stat" {
            return Ok(Json(
                json!({"path":query.path,"name":name,"kind":"file","size":metadata.len()}),
            )
            .into_response());
        }
        if action == "preview" {
            let offset = query.offset.unwrap_or(0).min(metadata.len());
            let limit = query.limit.unwrap_or(24_000).clamp(1, 100_000);
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            let mut bytes = Vec::new();
            file.take(limit as u64).read_to_end(&mut bytes).await?;
            let next = offset + bytes.len() as u64;
            return Ok(Json(json!({"path":query.path,"name":name,"content":String::from_utf8_lossy(&bytes),"language":pockymoe_runtime::files::language_for(&name),"size":metadata.len(),"truncated":next<metadata.len(),"nextOffset":next})).into_response());
        }
        Ok(Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, static_content_type(&path))
            .header(header::CONTENT_LENGTH, metadata.len())
            .header(header::CACHE_CONTROL, "private, no-store")
            .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
            .header(
                "content-security-policy",
                "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:",
            )
            .header("referrer-policy", "no-referrer")
            .body(stream_file(file, ()))?)
    }
    match handle(state, id, action, query).await {
        Ok(response) => response,
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"code":"file_unavailable","message":format!("Cannot preview linked file: {error}")}))).into_response(),
    }
}
