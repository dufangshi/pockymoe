//! The caller-scoped profile routes, `/api/profile/*`
//! (docs/device-profiles.md#profile-routes): the git state, identity, SSH key,
//! GitHub token and harness sign-ins of the caller's own profile. For the
//! owner they act on the device's HOME, like the owner-only
//! `/api/source-control/*` git-state routes; for a recipient whose live grant
//! gives them their own profile, on that profile's pseudo-HOME with the
//! profile launch environment (`GitTools::for_profile`).
//!
//! `grants::authorize_path` admits only those two (a route class, like the
//! sandbox routes); the handlers resolve the profile again. A device that is
//! not bound to an account key cannot verify who acts, so a recipient there
//! gets 403 `device_unprotected`. A scoped agent interface (Treer) is refused.
use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use pockymoe_runtime::{
    profiles::{launch::LaunchProfile, ProfileHolder},
    source_control::git_state::{self, GitHome},
    Supervisor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

use crate::git_state::{git_err, SecretChannel};
use crate::http::{err, map_err, ApiErr, AppState};
use crate::message_sender::RelayActor;
use crate::owner_trust::{self, BrowserPrincipal};

pub(crate) fn routes() -> Router<Arc<Supervisor>> {
    Router::new()
        .route("/api/profile", get(summary).delete(delete_own))
        .route("/api/profile/git-state", get(state))
        .route("/api/profile/identity", put(identity))
        .route("/api/profile/ssh-key", post(ssh_key))
        .route(
            "/api/profile/ssh-key/import",
            // The JSON envelope around a key of at most MAX_IMPORTED_KEY_BYTES.
            post(import_ssh_key).layer(axum::extract::DefaultBodyLimit::max(
                git_state::MAX_IMPORTED_KEY_BYTES * 2,
            )),
        )
        .route("/api/profile/github-token", post(github_token))
        .route("/api/profile/sign-in", post(sign_in))
        .route("/api/profile/sign-in/{shell_id}", delete(end_sign_in))
}

/// Whose profile a request acts on.
enum Caller {
    Owner,
    Person {
        holder: ProfileHolder,
        profile: LaunchProfile,
        /// The workspaces whose repositories the person's git state lists;
        /// `None` for all (a device grant).
        reach: Option<Vec<String>>,
    },
}

impl Caller {
    /// The workspaces whose repositories this caller's git state probes and
    /// lists (`None`: all).
    fn reach(&self) -> Option<&[String]> {
        match self {
            Self::Person {
                reach: Some(reach), ..
            } => Some(reach),
            _ => None,
        }
    }
    fn home(&self) -> GitHome<'_> {
        match self {
            Self::Owner => GitHome::Owner,
            Self::Person { profile, .. } => GitHome::Profile(profile),
        }
    }
}

/// The request's identity, as the extractors give it.
struct Who {
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
}

fn forbidden(code: &'static str, message: &str) -> ApiErr {
    err(StatusCode::FORBIDDEN, code, message)
}

/// The caller's profile: the owner's for the owner, else the profile a live
/// grant gives the verified recipient (created on first use).
fn resolve(state: &Supervisor, who: Who) -> Result<Caller, ApiErr> {
    if who.scope.is_some() {
        return Err(forbidden(
            "forbidden",
            "A scoped agent interface cannot use a personal profile.",
        ));
    }
    let Some(Extension(p)) = who.principal else {
        // No verified browser: the device is not bound, or the request is
        // local. The Relay's word that a recipient acts is not enough to pick
        // a profile.
        if who.actor.is_some_and(|actor| actor.owner == Some(false)) {
            return Err(forbidden(
                "device_unprotected",
                "Personal profiles need a device bound to its owner's account key.",
            ));
        }
        return Ok(Caller::Owner);
    };
    if p.is_owner() {
        return Ok(Caller::Owner);
    }
    let now = owner_trust::now();
    let (holder, reach) = state
        .db
        .with(|c| {
            Ok((
                crate::grants::live_profile_holder(c, &p, now)?,
                crate::grants::profile_workspace_reach(c, &p, now)?,
            ))
        })
        .map_err(map_err)?;
    let Some(holder) = holder else {
        return Err(forbidden(
            "profile_required",
            "Your access to this device does not include your own profile.",
        ));
    };
    let record = state.ensure_profile(&holder).map_err(map_err)?;
    let profile = LaunchProfile {
        home: state.profile_dir(&record.user_id).join("home"),
        user_id: record.user_id,
    };
    Ok(Caller::Person {
        holder,
        profile,
        reach,
    })
}

/// A person's git state lists only the repositories of the workspaces their
/// grant reaches (all of them with a device grant).
fn within_reach(mut value: Value, caller: &Caller) -> Value {
    let Caller::Person {
        reach: Some(reach), ..
    } = caller
    else {
        return value;
    };
    if let Some(repositories) = value["repositories"].as_array_mut() {
        repositories.retain(|repository| {
            repository["workspaceId"]
                .as_str()
                .is_some_and(|id| reach.iter().any(|reached| reached == id))
        });
    }
    value
}

/// `GET /api/profile/git-state`: `GET /api/source-control/git-state` of the
/// caller's profile.
async fn state(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    let value = s
        .git_state_within(caller.home(), caller.reach())
        .await
        .map_err(git_err)?;
    Ok(Json(within_reach(value, &caller)))
}

/// `GET /api/profile`: which profile the caller has, whether it is active,
/// the harnesses with their sign-in state in it, and the coarse git summary.
async fn summary(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    use pockymoe_runtime::management::{sign_in_job_key, PROFILE_SIGN_INS};
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    let git = s
        .git_state_within(caller.home(), caller.reach())
        .await
        .map_err(git_err)?;
    let git = git_state::summarize(&within_reach(git, &caller));
    let profile = match &caller {
        Caller::Owner => None,
        Caller::Person { profile, .. } => Some(profile.clone()),
    };
    let defs = pockymoe_runtime::acp::builtin_agents(s.config.acp_command.as_deref());
    let mut harnesses = Vec::new();
    for def in defs.iter().filter(|def| def.sign_in_command.is_some()) {
        let supported =
            profile.is_none() || pockymoe_runtime::profiles::launch::harness_supported(&def.id);
        let can_sign_in = profile.is_none() || PROFILE_SIGN_INS.contains(&def.id.as_str());
        let job = s
            .management_jobs
            .lock()
            .unwrap()
            .get(&sign_in_job_key(&def.id, profile.as_ref()))
            .cloned();
        let error = pockymoe_runtime::interaction::with_launch_profile(profile.clone(), async {
            s.harness_sign_in_error(&def.id)
        })
        .await;
        let sign_in = if error.is_some() {
            "needed"
        } else if job
            .as_ref()
            .is_some_and(|job| job["signedIn"] == Value::Bool(true))
        {
            "signedIn"
        } else {
            "unknown"
        };
        harnesses.push(json!({
            "id": def.id,
            "name": def.display_name,
            "supported": supported,
            "signInAvailable": can_sign_in,
            "signIn": sign_in,
            "job": job,
        }));
    }
    let github_job = s
        .management_jobs
        .lock()
        .unwrap()
        .get(&sign_in_job_key(git_state::GITHUB_CLI, profile.as_ref()))
        .cloned();
    Ok(Json(match &caller {
        Caller::Owner => json!({
            "kind": "owner",
            "state": "active",
            "harnesses": harnesses,
            "githubCliJob": github_job,
            "git": git,
        }),
        Caller::Person { holder, .. } => json!({
            "kind": "person",
            "userId": holder.user_id,
            "label": holder.label,
            "state": if s.profile_live(&holder.user_id).map_err(map_err)? { "active" } else { "disabled" },
            "harnesses": harnesses,
            "githubCliJob": github_job,
            "git": git,
        }),
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdentityBody {
    name: Option<String>,
    email: Option<String>,
}

/// `PUT /api/profile/identity {name?, email?}`: the profile's global git
/// identity.
async fn identity(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Json(body): Json<IdentityBody>,
) -> Result<Json<Value>, ApiErr> {
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    s.set_git_identity_of(caller.home(), body.name.as_deref(), body.email.as_deref())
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

/// `POST /api/profile/ssh-key {comment?, replace?}`: an ed25519 key in the
/// profile's `~/.ssh`.
async fn ssh_key(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Json(body): Json<SshKeyBody>,
) -> Result<Json<Value>, ApiErr> {
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    s.generate_ssh_key_of(caller.home(), body.comment.as_deref(), body.replace)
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

/// `POST /api/profile/ssh-key/import {privateKey, replace?}`: only over the
/// encrypted device channel or loopback (`SecretChannel`, checked before the
/// body is read); the body is overwritten once used.
async fn import_ssh_key(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    _channel: SecretChannel,
    Json(mut body): Json<ImportSshKeyBody>,
) -> Result<Json<Value>, ApiErr> {
    let answer = match resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    ) {
        Ok(caller) => s
            .import_ssh_key_of(caller.home(), &body.private_key, body.replace)
            .await
            .map(Json)
            .map_err(git_err),
        Err(refused) => Err(refused),
    };
    git_state::wipe(&mut body.private_key);
    answer
}

/// No `Debug`: the token must not reach a log line by accident.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GithubTokenBody {
    token: String,
    hostname: Option<String>,
}

/// `POST /api/profile/github-token {token, hostname?}`: like the owner's,
/// over `SecretChannel` only; a profile's gh keeps it in the profile's
/// `hosts.yml` (`--insecure-storage`).
async fn github_token(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    _channel: SecretChannel,
    Json(mut body): Json<GithubTokenBody>,
) -> Result<Json<Value>, ApiErr> {
    let answer = match resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    ) {
        Ok(caller) => s
            .save_github_token_of(caller.home(), &body.token, body.hostname.as_deref())
            .await
            .map(Json)
            .map_err(git_err),
        Err(refused) => Err(refused),
    };
    git_state::wipe(&mut body.token);
    answer
}

/// Only a harness id and a size: the command comes from the catalog.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignInBody {
    agent_id: String,
    cols: Option<u16>,
    rows: Option<u16>,
}

/// `POST /api/profile/sign-in {agentId, cols?, rows?}`: a sign-in terminal
/// in the caller's profile (`sign_in_shell::start_profile`). The owner's is
/// the device's own sign-in, as `POST /api/shells/sign-in`.
async fn sign_in(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Json(body): Json<SignInBody>,
) -> Result<Json<Value>, ApiErr> {
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    match caller {
        Caller::Person { profile, .. } => {
            crate::sign_in_shell::start_profile(&s, profile, &body.agent_id, body.cols, body.rows)
                .map(Json)
        }
        Caller::Owner => {
            if !cfg!(unix) {
                return Err(err(
                    StatusCode::NOT_IMPLEMENTED,
                    "terminal_unavailable",
                    "This device has no Web terminal.",
                ));
            }
            if body.agent_id == git_state::GITHUB_CLI {
                return crate::sign_in_shell::start_github_cli(&s, None, body.cols, body.rows)
                    .map(Json);
            }
            let def = pockymoe_runtime::acp::builtin_agents(s.config.acp_command.as_deref())
                .into_iter()
                .find(|def| def.id == body.agent_id)
                .ok_or_else(|| err(StatusCode::NOT_FOUND, "not_found", "Unknown harness."))?;
            crate::sign_in_shell::start(&s, &def, body.cols, body.rows).map(Json)
        }
    }
}

/// `DELETE /api/profile/sign-in/{shellId}`: ends a sign-in terminal of the
/// caller's profile (the owner: of the device's own sign-ins). Any other
/// terminal is 404 `shell_not_found`, as an unknown one.
async fn end_sign_in(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
    Path(shell_id): Path<String>,
) -> Result<Json<Value>, ApiErr> {
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    let hub = crate::shells::hub();
    let not_found = || {
        err(
            StatusCode::NOT_FOUND,
            "shell_not_found",
            "No such sign-in terminal.",
        )
    };
    let shell = hub.get(&shell_id).map_err(|_| not_found())?;
    let profile = hub.sign_in_profile(&shell_id);
    let own = match &caller {
        Caller::Owner => !shell["signIn"].is_null() && profile.is_none(),
        Caller::Person { holder, .. } => profile.as_deref() == Some(holder.user_id.as_str()),
    };
    if !own {
        return Err(not_found());
    }
    hub.terminate(&shell_id).map(Json).map_err(|_| not_found())
}

/// `DELETE /api/profile`: the holder deletes their own profile's files
/// (`Supervisor::delete_profile`: 409 `profile_busy` while one of its
/// threads runs). Their threads stay as read-only history; their next
/// conversation starts an empty profile. The owner's is the device itself.
async fn delete_own(
    State(s): State<AppState>,
    principal: Option<Extension<BrowserPrincipal>>,
    actor: Option<Extension<RelayActor>>,
    scope: Option<Extension<crate::treer::Scope>>,
) -> Result<Json<Value>, ApiErr> {
    let caller = resolve(
        &s,
        Who {
            principal,
            actor,
            scope,
        },
    )?;
    let Caller::Person { holder, .. } = caller else {
        return Err(err(
            StatusCode::BAD_REQUEST,
            "owner_profile",
            "The device owner's setup is the device itself; it cannot be deleted.",
        ));
    };
    crate::profiles::delete_with_terminals(&s, &holder.user_id)
        .await
        .map(|()| Json(json!({})))
        .map_err(map_err)
}

#[cfg(all(test, unix))]
#[path = "profile_routes_tests.rs"]
mod tests;
