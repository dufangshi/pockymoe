//! `GET /api/threads/{id}/files/search`: file names for the composer's `@` list.
use crate::http::{err, map_err, ApiErr, AppState};
use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use pockymoe_runtime::{execution::spawn_blocking, file_search::DEFAULT_RESULTS};
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct SearchQuery {
    q: String,
    limit: Option<usize>,
}

/// The owner, and a whole-device grant with write access, search wherever the
/// thread works. Anybody else needs file access to the thread's workspace and
/// gets names only from inside it, also when the thread has a worktree
/// elsewhere.
pub(crate) async fn search_files(
    Path(id): Path<String>,
    State(state): State<AppState>,
    scope: Option<Extension<crate::treer::Scope>>,
    principal: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    Query(query): Query<SearchQuery>,
) -> Result<Response, ApiErr> {
    let caller = principal.map(|p| p.0).filter(|p| !p.is_owner());
    let hub = scope.is_some();
    let found = spawn_blocking(move || {
        let mut within_workspace = hub;
        if let Some(caller) = &caller {
            let workspace = state.get_thread(&id)?.workspace_id;
            if crate::grants::authorize_path(
                &state,
                caller,
                "GET",
                &format!("/api/workspaces/{workspace}/files/tree"),
            )
            .is_err()
            {
                return Ok(None);
            }
            within_workspace |= crate::grants::authorize_path(
                &state,
                caller,
                "GET",
                &format!("/api/threads/{id}/working-context"),
            )
            .is_err();
        }
        state.thread_file_search(
            &id,
            &query.q,
            query.limit.unwrap_or(DEFAULT_RESULTS),
            within_workspace,
        )
    })
    .await
    .map_err(|error| map_err(error.into()))?
    .map_err(map_err)?
    .ok_or_else(|| {
        err(
            StatusCode::FORBIDDEN,
            "files_not_shared",
            "The files of this thread are not shared with you",
        )
    })?;
    Ok(([(header::CACHE_CONTROL, "private, no-store")], Json(found)).into_response())
}
