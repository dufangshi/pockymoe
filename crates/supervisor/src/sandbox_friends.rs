//! Standalone sandboxes offered to another account (docs/environments.md,
//! "Joining an account"). The owner names a friend when creating the
//! sandbox; it stays stopped and unregistered. While the offer waits, the
//! friend's browser may register here as a grantee that reaches only
//! `/api/transport/sandbox-offers/{id}` and below; accepting delivers the
//! friend's own device token and account-key enrolment over that encrypted,
//! signed channel, and the sandbox then starts with them.
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::{
    extract::{Path, State},
    response::{IntoResponse, Response},
    Extension, Json,
};
use pockymoe_protocol::{
    SandboxFriendDto, SandboxFriendInput, SandboxFriendState, SandboxResourceDto,
    SandboxResourcesDto, StandaloneRelayInput,
};
use pockymoe_runtime::Supervisor;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::owner_trust::{self, BrowserPrincipal, PinnedAccount};

const MAX_FIELD: usize = 256;

fn now() -> i64 {
    owner_trust::now()
}

fn state_name(state: SandboxFriendState) -> &'static str {
    match state {
        SandboxFriendState::Waiting => "waiting",
        SandboxFriendState::Accepted => "accepted",
        SandboxFriendState::Cancelled => "cancelled",
    }
}

fn parse_state(raw: &str) -> SandboxFriendState {
    match raw {
        "waiting" => SandboxFriendState::Waiting,
        "accepted" => SandboxFriendState::Accepted,
        _ => SandboxFriendState::Cancelled,
    }
}

struct Row {
    friend: SandboxFriendDto,
}

fn row(c: &Connection, sandbox_id: &str) -> Result<Option<Row>> {
    Ok(c.query_row(
        "SELECT friend_user_id,friend_username,friend_account_key_id,state,device_id,updated_at
         FROM sandbox_friend_offers WHERE sandbox_id=?1",
        [sandbox_id],
        |r| {
            Ok(Row {
                friend: SandboxFriendDto {
                    user_id: r.get(0)?,
                    username: r.get(1)?,
                    account_key_id: r.get(2)?,
                    state: parse_state(&r.get::<_, String>(3)?),
                    device_id: r.get(4)?,
                    updated_at: r.get(5)?,
                },
            })
        },
    )
    .optional()?)
}

/// Check what the owner's browser read from the relay: the key ID must be
/// the key's hash, so the enrolment the friend later delivers can be held
/// against it.
pub(crate) fn validate(friend: &SandboxFriendInput) -> Result<()> {
    let ok =
        |v: &str| !v.trim().is_empty() && v.len() <= MAX_FIELD && !v.contains(['\0', '\r', '\n']);
    anyhow::ensure!(
        ok(&friend.user_id) && ok(&friend.username),
        "invalid friend account"
    );
    let key_id = owner_trust::account_key_id(&friend.account_public_key)
        .context("invalid friend account key")?;
    anyhow::ensure!(
        key_id == friend.account_key_id,
        "the friend's account key does not match its key ID"
    );
    Ok(())
}

/// Record the offer of a sandbox that was just created (stopped).
pub(crate) fn insert(
    state: &Supervisor,
    sandbox_id: &str,
    friend: &SandboxFriendInput,
) -> Result<()> {
    let now = now();
    state.db.with(|c| {
        c.execute(
            "INSERT INTO sandbox_friend_offers(sandbox_id,friend_user_id,friend_username,friend_account_key_id,friend_account_public_key,state,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,'waiting',?6,?6)",
            params![
                sandbox_id,
                friend.user_id,
                friend.username,
                friend.account_key_id,
                friend.account_public_key,
                now
            ],
        )?;
        Ok(())
    })
}

/// Forget the offer of a deleted sandbox, and the friend's registration with it.
pub(crate) fn forget(state: &Supervisor, sandbox_id: &str) -> Result<()> {
    state.db.with(|c| {
        c.execute(
            "DELETE FROM sandbox_friend_offers WHERE sandbox_id=?1",
            [sandbox_id],
        )?;
        crate::grants::revoke_orphans(c, now())
    })
}

pub(crate) fn friend(state: &Supervisor, sandbox_id: &str) -> Result<Option<SandboxFriendDto>> {
    state.db.with(|c| Ok(row(c, sandbox_id)?.map(|r| r.friend)))
}

/// Fill `friend` from the database (the sidecar never holds it).
pub(crate) fn decorate(state: &Supervisor, mut dto: SandboxResourceDto) -> SandboxResourceDto {
    dto.friend = friend(state, &dto.id).ok().flatten();
    dto
}

pub(crate) fn decorate_all(
    state: &Supervisor,
    mut all: SandboxResourcesDto,
) -> SandboxResourcesDto {
    all.sandboxes = all
        .sandboxes
        .into_iter()
        .map(|dto| decorate(state, dto))
        .collect();
    all
}

/// A sandbox waiting for a friend has no Relay registration yet; started now,
/// its first boot would make it a local-only device that can never bind to
/// the friend's account.
pub(crate) fn ensure_startable(state: &Supervisor, sandbox_id: &str) -> Result<()> {
    if friend(state, sandbox_id)?.is_some_and(|f| f.state == SandboxFriendState::Waiting) {
        return owner_trust::reject(409, "sandbox_waiting_for_friend");
    }
    Ok(())
}

/// The owner withdraws a waiting offer: the sandbox becomes local only.
pub(crate) fn cancel(state: &Supervisor, sandbox_id: &str) -> Result<SandboxFriendDto> {
    let now = now();
    state.db.with(|c| {
        let Some(found) = row(c, sandbox_id)? else {
            return owner_trust::reject(404, "sandbox_offer_not_found");
        };
        if found.friend.state == SandboxFriendState::Accepted {
            return owner_trust::reject(409, "sandbox_offer_accepted");
        }
        c.execute(
            "UPDATE sandbox_friend_offers SET state='cancelled',updated_at=?2 WHERE sandbox_id=?1",
            params![sandbox_id, now],
        )?;
        crate::grants::revoke_orphans(c, now)?;
        Ok(row(c, sandbox_id)?
            .map(|r| r.friend)
            .context("offer vanished")?)
    })
}

/// The friend of a waiting offer, as a grantee principal (`grants::live_account`).
pub(crate) fn live_principal(
    c: &Connection,
    account_key_id: &str,
    _now: i64,
) -> Result<Option<(PinnedAccount, String)>> {
    Ok(c.query_row(
        "SELECT friend_account_key_id,friend_account_public_key,friend_user_id FROM sandbox_friend_offers
         WHERE friend_account_key_id=?1 AND state='waiting' ORDER BY created_at LIMIT 1",
        [account_key_id],
        |r| {
            Ok((
                PinnedAccount {
                    account_key_id: r.get(0)?,
                    account_public_key: r.get(1)?,
                },
                r.get(2)?,
            ))
        },
    )
    .optional()?)
}

/// The offer route class: nothing else is reachable for its principal.
pub(crate) fn route(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    path.starts_with("/api/transport/sandbox-offers/")
}

/// The owner, or a live offer principal; each handler checks the offer.
pub(crate) fn authorize(state: &Supervisor, p: &BrowserPrincipal) -> Result<()> {
    if p.is_owner() {
        return Ok(());
    }
    let live = state
        .db
        .with(|c| live_principal(c, &p.account_key_id, now()))?;
    if live.is_some_and(|(_, user)| Some(user) == p.grantee_user_id) {
        return Ok(());
    }
    owner_trust::reject(403, "sandbox_forbidden")
}

/// The offer as its friend may read it, after checking they are its friend.
fn friend_offer(state: &Supervisor, p: &BrowserPrincipal, sandbox_id: &str) -> Result<Row> {
    let found = state.db.with(|c| row(c, sandbox_id))?;
    let Some(found) = found else {
        return owner_trust::reject(404, "sandbox_offer_not_found");
    };
    if !p.is_owner()
        && (p.grantee_user_id.as_deref() != Some(found.friend.user_id.as_str())
            || p.account_key_id != found.friend.account_key_id)
    {
        return owner_trust::reject(404, "sandbox_offer_not_found");
    }
    Ok(found)
}

fn summary(sandbox: &SandboxResourceDto, friend: &SandboxFriendDto) -> Value {
    json!({
        "sandboxId": sandbox.id,
        "name": sandbox.name,
        "limits": sandbox.limits,
        "profile": sandbox.profile,
        "allowTun": sandbox.allow_tun,
        // What of the host the sandbox sees: the friend should know.
        "hostDirectories": sandbox.extra_mounts.len(),
        "hostSignIns": sandbox.sign_in_mounts.iter().map(|m| &m.harness).collect::<Vec<_>>(),
        "state": state_name(friend.state),
        "deviceId": friend.device_id,
    })
}

/// `GET /api/transport/sandbox-offers/{id}`.
fn show(state: &Supervisor, p: &BrowserPrincipal, sandbox_id: &str) -> Result<Value> {
    let found = friend_offer(state, p, sandbox_id)?;
    let sandbox = state
        .environments
        .sandboxes()
        .standalone(sandbox_id)
        .or_else(|_| owner_trust::reject(404, "sandbox_offer_not_found"))?;
    Ok(json!({ "offer": summary(&sandbox, &found.friend) }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AcceptInput {
    /// The friend's new Relay device, which the token belongs to.
    device_id: String,
    #[serde(flatten)]
    relay: StandaloneRelayInput,
}

/// `POST /api/transport/sandbox-offers/{id}/accept`: only the friend, signed
/// by a browser certified under the key the owner named. The enrolment must
/// bind to that same key. Repeating it with the same token answers again.
async fn accept(
    state: &Arc<Supervisor>,
    p: &BrowserPrincipal,
    sandbox_id: &str,
    input: AcceptInput,
) -> Result<Value> {
    if p.is_owner() {
        return owner_trust::reject(403, "sandbox_offer_friend_only");
    }
    let found = friend_offer(state, p, sandbox_id)?;
    let device_ok = !input.device_id.is_empty()
        && input.device_id.len() <= MAX_FIELD
        && !input.device_id.contains(['/', '?', '#', '\0', '\r', '\n']);
    if !device_ok {
        return owner_trust::reject(400, "invalid_sandbox_offer");
    }
    match owner_trust::account_key_id(&input.relay.account_key) {
        Ok(id) if id == found.friend.account_key_id => {}
        _ => return owner_trust::reject(409, "sandbox_offer_account_mismatch"),
    }
    match found.friend.state {
        SandboxFriendState::Waiting => {}
        SandboxFriendState::Accepted
            if found.friend.device_id.as_deref() == Some(input.device_id.as_str()) => {}
        _ => return owner_trust::reject(409, "sandbox_offer_closed"),
    }
    let sandboxes = state.environments.sandboxes();
    let configured = sandboxes
        .configure_standalone_relay(sandbox_id, &input.relay)
        .await
        .or_else(|error| {
            tracing::warn!(sandbox = sandbox_id, "sandbox offer refused: {error}");
            owner_trust::reject(409, "sandbox_offer_unavailable")
        })?;
    let now = now();
    let friend = state.db.with(|c| {
        c.execute(
            "UPDATE sandbox_friend_offers SET state='accepted',device_id=?2,updated_at=?3 WHERE sandbox_id=?1",
            params![sandbox_id, input.device_id, now],
        )?;
        // The friend's registration here ends with the offer.
        crate::grants::revoke_orphans(c, now)?;
        Ok(row(c, sandbox_id)?.map(|r| r.friend).context("offer vanished")?)
    })?;
    // Deploying takes a while; the friend's browser sees the device come online.
    if !matches!(
        configured.state,
        pockymoe_protocol::SandboxResourceState::Running
            | pockymoe_protocol::SandboxResourceState::Starting
    ) {
        let state = state.clone();
        let id = sandbox_id.to_owned();
        tokio::spawn(async move {
            if let Err(error) = state.environments.sandboxes().start(&id).await {
                tracing::warn!(sandbox = id, "starting an accepted sandbox failed: {error}");
            }
        });
    }
    Ok(json!({ "offer": summary(&configured, &friend) }))
}

pub(crate) async fn show_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
) -> Response {
    owner_trust::response(show(&state, &p, &id))
}

pub(crate) async fn accept_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
    input: Result<Json<AcceptInput>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(input)) = input else {
        return owner_trust::response(owner_trust::reject(400, "invalid_sandbox_offer"));
    };
    let result = accept(&state, &p, &id, input).await;
    if result.is_ok() {
        crate::secure_transport::invalidate_unauthorized_channels(&state);
    }
    owner_trust::response(result)
}

/// `DELETE /api/sandboxes/{id}/friend` (owner, `execution_scope`).
pub(crate) async fn cancel_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Response {
    match cancel(&state, &id) {
        Ok(friend) => {
            crate::secure_transport::invalidate_unauthorized_channels(&state);
            Json(json!({ "friend": friend })).into_response()
        }
        Err(error) => owner_trust::response(Err(error)),
    }
}

pub(crate) fn routes() -> axum::Router<Arc<Supervisor>> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/api/transport/sandbox-offers/{id}", get(show_endpoint))
        .route(
            "/api/transport/sandbox-offers/{id}/accept",
            post(accept_endpoint),
        )
        .route("/api/sandboxes/{id}/friend", delete(cancel_endpoint))
}

#[cfg(test)]
#[path = "sandbox_friends_tests.rs"]
mod tests;
