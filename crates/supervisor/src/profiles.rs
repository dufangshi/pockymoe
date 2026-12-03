//! Personal profiles on a shared device: which profile a new thread gets, the
//! owner's list and delete, and the release of a profile whose grant ended
//! (docs/device-profiles.md). The store itself is `pockymoe_runtime::profiles`.
use crate::owner_trust::{self, BrowserPrincipal};
use anyhow::Result;
use axum::{
    extract::{Path, Query, State},
    response::Response,
    Extension,
};
use pockymoe_runtime::Supervisor;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

/// The profile a thread started by `p` is pinned to: the caller's own, created
/// on first use, when a live grant gives them one; else the owner's (`None`).
pub(crate) fn start_profile(state: &Supervisor, p: &BrowserPrincipal) -> Result<Option<String>> {
    let holder = state
        .db
        .with(|c| crate::grants::live_profile_holder(c, p, owner_trust::now()))?;
    let Some(holder) = holder else {
        return Ok(None);
    };
    Ok(Some(state.ensure_profile(&holder)?.user_id))
}

/// Ends the harness processes of every profile whose grant is no longer live,
/// after a grant changed or was removed. Their threads turn read-only through
/// the runtime's checks; this only stops what is already running.
pub(crate) async fn release_disabled(state: &Supervisor) {
    let Ok(records) = state.profile_records() else {
        return;
    };
    for record in records {
        if !state.profile_live(&record.user_id).unwrap_or(false) {
            if let Err(error) = state.release_profile_threads(&record.user_id).await {
                tracing::warn!(%error, "could not release a disabled profile");
            }
            // Its sign-in terminals too, without their sign-in check.
            crate::shells::hub().terminate_profile(&record.user_id);
        }
    }
}

/// Grants also end by expiry, and `pockymoe bind --reset` removes them from
/// outside the process: once a minute, end the harness processes of profiles
/// that are no longer live. Holds the Supervisor weakly.
pub(crate) fn start_release_watch(state: &Arc<Supervisor>) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let weak = Arc::downgrade(state);
    runtime.spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(state) = weak.upgrade() else {
                return;
            };
            release_disabled(&state).await;
        }
    });
}

async fn summary(
    state: &Supervisor,
    record: &pockymoe_runtime::profiles::ProfileRecord,
) -> Result<Value> {
    // The coarse git summary of the profile's home (`GitTools::for_profile`):
    // whether an identity is set and which kinds of credential exist, never
    // the name, e-mail, account or key.
    let profile = pockymoe_runtime::profiles::launch::LaunchProfile {
        home: state.profile_dir(&record.user_id).join("home"),
        user_id: record.user_id.clone(),
    };
    let git = state
        .git_state_summary_of(
            pockymoe_runtime::source_control::git_state::GitHome::Profile(&profile),
        )
        .await?;
    let live = state.profile_live(&record.user_id)?;
    let key_mismatch = state.db.with(|c| {
        crate::grants::profile_key_mismatch(c, &record.user_id, &record.account_key_id)
    })?;
    Ok(json!({
        "userId": record.user_id,
        // A live grant names this person with another account key than the
        // profile was created for; the profile stays disabled until deleted.
        "keyMismatch": key_mismatch,
        "label": record.label,
        "state": if live { "active" } else { "disabled" },
        "createdAt": record.created_at,
        "lastUsedAt": record.last_used_at,
        "sizeBytes": state.profile_size(&record.user_id),
        "harnessHomes": state.profile_homes(&record.user_id),
        "pinnedThreads": state.profile_threads(&record.user_id)?.len(),
        "git": git,
    }))
}

/// `GET /api/transport/profiles`: coarse state only, never names, emails,
/// accounts or keys from the files.
pub(crate) async fn list_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
) -> Response {
    owner_trust::response(if p.is_owner() {
        async {
            let records = state.profile_records()?;
            let profiles = futures_util::future::try_join_all(
                records.iter().map(|record| summary(&state, record)),
            )
            .await?;
            Ok(json!({ "profiles": profiles }))
        }
        .await
    } else {
        owner_trust::reject(403, "owner_required")
    })
}

#[derive(Deserialize)]
pub(crate) struct DeleteQuery {
    #[serde(default)]
    force: bool,
}

/// `DELETE /api/transport/profiles/{userId}[?force=true]`: removes the files
/// and keeps the row, so pinned threads stay as read-only history. While the
/// person's grant still gives them the profile, only with `force`; never while
/// one of its threads runs (`profile_busy`).
pub(crate) async fn delete_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(user_id): Path<String>,
    Query(query): Query<DeleteQuery>,
) -> Response {
    if !p.is_owner() {
        return owner_trust::response(owner_trust::reject(403, "owner_required"));
    }
    let result = async {
        let present = state
            .profile_record(&user_id)?
            .is_some_and(|record| record.deleted_at.is_none());
        if !present {
            return owner_trust::reject(404, "profile_not_found");
        }
        if !query.force && state.profile_live(&user_id)? {
            return Err(pockymoe_runtime::profiles::ProfileRefusal::enabled().into());
        }
        match delete_with_terminals(&state, &user_id).await {
            Ok(()) => Ok(json!({})),
            Err(error) if error.is::<pockymoe_runtime::profiles::ProfileRefusal>() => Err(error),
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "could not delete a profile");
                owner_trust::reject(500, "profile_delete_failed")
            }
        }
    }
    .await;
    owner_trust::response(result)
}

/// Deletes a profile (`Supervisor::delete_profile`) after ending its sign-in
/// terminals without their sign-in check, and again after, for one opened
/// meanwhile.
pub(crate) async fn delete_with_terminals(state: &Supervisor, user_id: &str) -> Result<()> {
    crate::shells::hub().terminate_profile(user_id);
    let deleted = state.delete_profile(user_id).await;
    crate::shells::hub().terminate_profile(user_id);
    deleted
}

#[cfg(test)]
#[path = "profiles_tests.rs"]
pub(crate) mod tests;
