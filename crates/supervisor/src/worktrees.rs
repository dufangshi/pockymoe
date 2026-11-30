use crate::http::{map_err, ApiErr};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use pockymoe_runtime::Supervisor;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GitQuery {
    working_copy_id: Option<String>,
    area: Option<String>,
    base: Option<String>,
    path: Option<String>,
    original_path: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    turn_id: Option<String>,
    ignore_whitespace: Option<String>,
    refs: Option<String>,
    remotes: Option<String>,
    cursor: Option<String>,
}
pub(crate) async fn context(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiErr> {
    pockymoe_runtime::execution::spawn_blocking(move || state.worktree_context(&id))
        .await
        .map_err(|e| map_err(e.into()))?
        .map(Json)
        .map_err(map_err)
}
pub(crate) async fn read_git(
    State(state): State<Arc<Supervisor>>,
    Path((id, action)): Path<(String, String)>,
    Query(query): Query<GitQuery>,
    principal: Option<axum::Extension<crate::owner_trust::BrowserPrincipal>>,
    treer_scope: Option<axum::Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    let shared = principal.map(|p| p.0).filter(|p| !p.is_owner());
    let treer_scope = treer_scope.map(|s| s.0);
    pockymoe_runtime::execution::spawn_blocking(move || match action.as_str() {
        "status" => state.worktree_git_status(&id, query.working_copy_id.as_deref()),
        "stashes" => state.worktree_git_stashes(&id, query.working_copy_id.as_deref()),
        "textSettings" => state.text_generation_settings(),
        "branches" => state.worktree_git_branches(&id, query.working_copy_id.as_deref()),
        "diff" if query.area.as_deref() == Some("turn") => state.checkpoint_diff(
            &id,
            query.working_copy_id.as_deref(),
            query.turn_id.as_deref().unwrap_or(""),
            query.path.as_deref(),
            query.ignore_whitespace.as_deref() == Some("1"),
        ),
        "diff" => state.worktree_git_diff_options(
            &id,
            query.working_copy_id.as_deref(),
            query.area.as_deref().unwrap_or("worktree"),
            query.base.as_deref(),
            query.path.as_deref(),
            query.original_path.as_deref(),
            query.ignore_whitespace.as_deref() == Some("1"),
        ),
        "commits" => state.worktree_git_commits(
            &id,
            query.working_copy_id.as_deref(),
            query.limit.unwrap_or(30),
            query.offset.unwrap_or(0),
        ),
        "graph" => {
            let graph_query = pockymoe_runtime::worktrees::GitGraphQuery {
                working_copy_id: query.working_copy_id,
                refs: query.refs,
                remotes: query.remotes.as_deref() == Some("1"),
                limit: query.limit,
                cursor: query.cursor,
            };
            let restrict = shared.is_some() || treer_scope.is_some();
            let may_view = |other: &str| {
                treer_scope.as_ref().is_none_or(|s| s.allows(other))
                    && shared.as_ref().is_none_or(|p| {
                        crate::grants::authorize_path(
                            &state,
                            p,
                            "GET",
                            &format!("/api/threads/{other}"),
                        )
                        .is_ok()
                    })
            };
            state.worktree_git_graph(
                &id,
                &graph_query,
                restrict.then_some(&may_view as &(dyn Fn(&str) -> bool + Send + Sync)),
                restrict,
            )
        }
        _ => anyhow::bail!("unknown Git action"),
    })
    .await
    .map_err(|e| map_err(e.into()))?
    .map(Json)
    .map_err(map_err)
}
pub(crate) async fn rewind(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    state
        .rewind_thread(&id, &input)
        .await
        .map(Json)
        .map_err(map_err)
}
pub(crate) async fn write_git(
    State(state): State<Arc<Supervisor>>,
    Path((id, action)): Path<(String, String)>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    if action == "commitMessage" {
        return state
            .generate_commit_message(&id, &input)
            .await
            .map(Json)
            .map_err(map_err);
    }
    if action == "textSettings" {
        return state
            .set_text_generation_settings(&input)
            .map(Json)
            .map_err(map_err);
    }
    if action == "forgetWorkingCopy" {
        return pockymoe_runtime::execution::spawn_blocking(move || {
            state.worktree_forget_missing(&id, input["workingCopyId"].as_str().unwrap_or(""))
        })
        .await
        .map_err(|e| map_err(e.into()))?
        .map(Json)
        .map_err(map_err);
    }
    pockymoe_runtime::execution::spawn_blocking(move || {
        state.worktree_git_write(&id, &action, &input)
    })
    .await
    .map_err(|e| map_err(e.into()))?
    .map(Json)
    .map_err(map_err)
}
pub(crate) async fn checkpoints(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiErr> {
    pockymoe_runtime::execution::spawn_blocking(move || state.checkpoints_list(&id))
        .await
        .map_err(|e| map_err(e.into()))?
        .map(Json)
        .map_err(map_err)
}
pub(crate) async fn checkpoint_action(
    State(state): State<Arc<Supervisor>>,
    Path((id, action)): Path<(String, String)>,
    Json(input): Json<Value>,
) -> Result<Json<Value>, ApiErr> {
    let result = match action.as_str() {
        "preview" => {
            return pockymoe_runtime::execution::spawn_blocking(move || {
                state.checkpoint_preview(&id, &input)
            })
            .await
            .map_err(|e| map_err(e.into()))?
            .map(Json)
            .map_err(map_err);
        }
        "restore" => {
            state
                .checkpoint_restore(&id, &input, action == "preview")
                .await
        }
        "undo" => {
            state
                .checkpoint_undo(&id, input["undoId"].as_str().unwrap_or(""))
                .await
        }
        _ => Err(anyhow::anyhow!("unknown checkpoint action")),
    };
    result.map(Json).map_err(map_err)
}
#[derive(Deserialize)]
pub(crate) struct StartInWorktree {
    #[serde(flatten)]
    thread: pockymoe_protocol::CreateThreadInput,
    #[serde(default)]
    worktree: pockymoe_runtime::NewThreadWorktree,
}
/// `POST /api/threads/start-worktree`: a new thread in its own managed worktree
/// (docs/worktrees.md). Owner-only (`access.rs`); not offered to host-integrated
/// browser scopes, which create threads through their hub.
pub(crate) async fn start_in_worktree(
    State(state): State<Arc<Supervisor>>,
    scope: Option<axum::Extension<crate::treer::Scope>>,
    Json(body): Json<StartInWorktree>,
) -> Result<Json<Value>, ApiErr> {
    if scope.is_some() {
        return Err(map_err(anyhow::anyhow!(
            "unsupported_host_worktree: host-integrated browser threads cannot create worktrees"
        )));
    }
    state
        .start_thread_in_worktree(body.thread, body.worktree)
        .await
        .map(Json)
        .map_err(map_err)
}
pub(crate) async fn cli(state: &Arc<Supervisor>, input: Value) -> anyhow::Result<Value> {
    let thread = input["threadId"].as_str().unwrap_or("").to_owned();
    if input["operation"] == "threadRewind" {
        return state.rewind_thread(&thread, &input).await;
    }
    if input["operation"] == "checkpointRestore" && input["preview"] == true {
        let state = state.clone();
        return pockymoe_runtime::execution::spawn_blocking(move || {
            state.checkpoint_preview(&thread, &input)
        })
        .await?;
    }
    if input["operation"] == "checkpointRestore" {
        return state
            .checkpoint_restore(&thread, &input, input["preview"] == true)
            .await;
    }
    if input["operation"] == "checkpointUndo" {
        return state
            .checkpoint_undo(&thread, input["undoId"].as_str().unwrap_or(""))
            .await;
    }
    if input["operation"] == "worktreeUse" {
        return state
            .worktree_use(&thread, input["workingCopyId"].as_str().unwrap_or(""))
            .await;
    }
    let state = state.clone();
    pockymoe_runtime::execution::spawn_blocking(move||{
        let id=input["workingCopyId"].as_str().unwrap_or("");
        let cwd=input["cwd"].as_str().unwrap_or("");
        Ok(match input["operation"].as_str().unwrap_or("") {
            "checkpointList"=>state.checkpoints_list(&thread)?,
            "checkpointDiff"=>state.checkpoint_diff(&thread,input["workingCopyId"].as_str(),input["turnId"].as_str().unwrap_or(""),None,false)?,
            "worktreeCreate"=>state.worktree_create(&thread,&input)?,
            "worktreeList"=>state.worktree_context(&thread)?,
            "worktreeCurrent"=>state.worktree_current(&thread,cwd)?,
            "worktreeShow"=>json!({"workingCopy":state.worktree_copy(&thread,id)?}),
            "worktreeAdopt"=>json!({"workingCopy":state.worktree_adopt(&thread,input["path"].as_str().unwrap_or(""))?}),
            "worktreeRemove"=>state.worktree_remove(&thread,id)?,
            _=>anyhow::bail!("unknown worktree operation"),
        })
    }).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn worktree_cli_binds_operations_to_the_authenticated_thread() {
        let fixture = crate::isolation_tests::setup().await;
        let state = &fixture.state;
        let open = crate::isolation_tests::thread(state, &fixture.open).await;
        let isolated = crate::isolation_tests::thread(state, &fixture.isolated).await;
        let input = json!({"operation":"worktreeList","threadId":open,"fromThreadId":isolated});
        assert!(
            crate::interaction::run(state, input, Some(isolated.clone()))
                .await
                .unwrap_err()
                .to_string()
                .contains("authenticated thread")
        );
        let input = json!({"operation":"worktreeList","threadId":open,"fromThreadId":isolated});
        assert!(crate::interaction::run(state, input, Some(open.clone()))
            .await
            .unwrap_err()
            .to_string()
            .contains("authenticated thread"));
        let input = json!({"operation":"worktreeList","threadId":open,"fromThreadId":open});
        let context = crate::interaction::run(state, input, Some(open.clone()))
            .await
            .unwrap();
        assert!(context["workingCopies"].is_array());
        assert!(crate::interaction::run_from_peer(
            state,
            json!({"operation":"worktreeList","threadId":open})
        )
        .await
        .is_err());
    }
    #[tokio::test]
    async fn worktree_http_reads_and_controlled_command_use_the_selected_checkout() {
        use axum::{
            body::{to_bytes, Body},
            http::Request,
        };
        use tower::ServiceExt;
        let fixture = crate::isolation_tests::setup().await;
        let state = &fixture.state;
        let repo = state.get_workspace(&fixture.open).unwrap().abs_path;
        for args in [
            vec!["init", "-q"],
            vec!["add", "notes.txt"],
            vec![
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "initial",
            ],
        ] {
            let output = std::process::Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let thread = crate::isolation_tests::thread(state, &fixture.open).await;
        let created=crate::interaction::run(state,json!({"operation":"worktreeCreate","threadId":thread,"name":"http-check","cwd":repo,"clientRequestId":"one"}),Some(thread.clone())).await.unwrap();
        let copy = &created["workingCopy"];
        let id = copy["id"].as_str().unwrap();
        let path = copy["path"].as_str().unwrap();
        std::fs::write(
            std::path::Path::new(path).join("notes.txt"),
            "selected checkout\n",
        )
        .unwrap();
        std::fs::write(
            std::path::Path::new(path).join("new file.txt"),
            "new content\n",
        )
        .unwrap();
        let router = crate::http::router(state.clone());
        for (suffix, expected) in [
            ("working-context".to_owned(), "workingCopies"),
            (format!("git/status?workingCopyId={id}"), "files"),
            (
                format!("git/diff?workingCopyId={id}&area=worktree&path=new%20file.txt"),
                "patch",
            ),
            (format!("git/commits?workingCopyId={id}&limit=1"), "commits"),
            (
                format!("git/graph?workingCopyId={id}&refs=all&remotes=0&limit=50"),
                "workingCopies",
            ),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(format!("/api/threads/{thread}/{suffix}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), axum::http::StatusCode::OK);
            let data: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
                    .unwrap();
            assert!(data.get(expected).is_some(), "{data}");
            if expected == "patch" {
                assert!(data["patch"].as_str().unwrap().contains("+new content"));
            }
            if expected == "files" {
                assert_eq!(data["files"].as_array().unwrap().len(), 2);
            }
        }
        let executed=crate::interaction::run(state,json!({"operation":"commandRun","threadId":thread,"input":{"workingCopyId":id,"argv":["git","rev-parse","--show-toplevel"]}}),Some(thread.clone())).await.unwrap();
        assert_eq!(executed["exitCode"], 0);
        assert_eq!(executed["stdout"].as_str().unwrap().trim(), path);
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&repo).join("notes.txt")).unwrap(),
            "secret"
        );
        // Observe a temporary repo, delete it, verify status fails cleanly (not 404), then forget it over HTTP.
        let temp_clone = tempfile::tempdir().unwrap();
        let temp_path = temp_clone.path().join("ephemeral-repo");
        std::fs::create_dir_all(&temp_path).unwrap();
        let init = std::process::Command::new("git")
            .current_dir(&temp_path)
            .args(["init", "-q", "-b", "main"])
            .output()
            .unwrap();
        assert!(init.status.success());
        state
            .observe_worktree_location(
                &thread,
                temp_path.to_str().unwrap(),
                "commandCwd",
                "t-ephemeral",
                "",
            )
            .unwrap();
        let ctx_before = state.worktree_context(&thread).unwrap();
        let missing_id = ctx_before["workingCopies"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["repositoryName"] == "ephemeral-repo")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        std::fs::remove_dir_all(&temp_path).unwrap();

        let status_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/threads/{thread}/git/status?workingCopyId={missing_id}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(status_resp.status(), axum::http::StatusCode::BAD_REQUEST);

        let forget_resp = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/threads/{thread}/git/forgetWorkingCopy"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&json!({ "workingCopyId": missing_id })).unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forget_resp.status(), axum::http::StatusCode::OK);
        let ctx_after = state.worktree_context(&thread).unwrap();
        assert!(ctx_after["workingCopies"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["id"] != missing_id));
    }
}
