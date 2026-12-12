//! Owner-signed device ACL. All authority and lineage come from the local database.
use crate::owner_trust::{self, BrowserPrincipal, PinnedAccount};
use anyhow::{Context, Result};
use axum::{
    extract::{Path, State},
    response::Response,
    Extension, Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use pockymoe_protocol::access::{self, EffectiveAccess};
use pockymoe_runtime::{
    db::Database,
    profiles::{ProfileAuthority, ProfileHolder, ProfileRefusal},
    Supervisor,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayRef {
    pub kind: String,
    pub id: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Grantee {
    pub user_id: String,
    pub label: String,
    pub account_key_id: String,
    pub account_public_key: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Grant {
    pub version: u32,
    pub grant_id: String,
    pub relay_ref: RelayRef,
    pub grantee: Grantee,
    pub scope: String,
    pub thread_id: Option<String>,
    pub workspace_id: Option<String>,
    pub workspace_scope: String,
    pub workspace_ids: Vec<String>,
    pub thread_access: String,
    pub workspace_access: String,
    pub can_create_threads: bool,
    pub expires_at: Option<i64>,
    /// The recipient's own profile on this device. Only a `version: 2` record
    /// carries it, so a device without profiles refuses the record with
    /// `invalid_grant` instead of storing it without the field.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_profile: bool,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredGrant {
    #[serde(flatten)]
    grant: Grant,
    created_at: i64,
    created_by: String,
}
fn rows(c: &Connection) -> Result<Vec<StoredGrant>> {
    let rows = c.prepare("SELECT grant_json,created_at,created_by FROM device_grants ORDER BY created_at DESC,grant_id")?
        .query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(s, created_at, created_by)| {
            Ok(StoredGrant {
                grant: serde_json::from_str(&s)?,
                created_at,
                created_by,
            })
        })
        .collect()
}
fn live_rows(c: &Connection, time: i64) -> Result<Vec<StoredGrant>> {
    Ok(rows(c)?
        .into_iter()
        .filter(|r| {
            supported_workspace_scope(&r.grant)
                && r.grant.expires_at.is_none_or(|expires| expires > time)
        })
        .collect())
}
/// A recipient account with live access here: a grant recipient (the owner
/// signed it), else a project member whose access the device verified
/// (`projects::live_member`), else a sandbox principal of this provisioner
/// (`sandboxes::live_principal`), which reaches only the sandbox routes, else
/// the friend of a waiting sandbox offer (`sandbox_friends::live_principal`),
/// which reaches only the offer routes.
/// Registration, principals and revocation pushes all use this union.
pub(crate) fn live_account(
    c: &Connection,
    id: &str,
    time: i64,
) -> Result<Option<(PinnedAccount, String)>> {
    if let Some(found) = live_grantee(c, id, time)? {
        return Ok(Some(found));
    }
    if let Some(found) = crate::projects::live_member(c, id, time)? {
        return Ok(Some(found));
    }
    if let Some(found) = crate::sandboxes::live_principal(c, id, time)? {
        return Ok(Some(found));
    }
    crate::sandbox_friends::live_principal(c, id, time)
}
fn live_grantee(c: &Connection, id: &str, time: i64) -> Result<Option<(PinnedAccount, String)>> {
    for row in live_rows(c, time)? {
        let g = row.grant.grantee;
        if g.account_key_id == id {
            return Ok(Some((
                PinnedAccount {
                    account_key_id: g.account_key_id,
                    account_public_key: g.account_public_key,
                },
                g.user_id,
            )));
        }
    }
    Ok(None)
}
/// The account name the owner signed for a grantee, from its newest grant, or
/// else the one an admin certified for a project member.
pub(crate) fn grantee_label(state: &Supervisor, user_id: &str) -> Option<String> {
    let usable = |label: &String| !label.trim().is_empty();
    state
        .db
        .with(|c| {
            let granted = rows(c)?
                .into_iter()
                .find(|row| row.grant.grantee.user_id == user_id)
                .map(|row| row.grant.grantee.label)
                .filter(usable);
            match granted {
                Some(label) => Ok(Some(label)),
                None => Ok(crate::projects::member_label(c, user_id)?.filter(usable)),
            }
        })
        .ok()
        .flatten()
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.contains(['\n', '\r', '/', '?', '#', '%', '\\'])
}
fn supported_workspace_scope(g: &Grant) -> bool {
    // The relay applies the same rule (docs/account-key-trust.md#grant-values).
    access::supported_grant_shape(&g.scope, &g.workspace_scope)
}
/// `ownProfile` on a grant that can carry it (docs/account-key-trust.md#grant-values);
/// a stored row without that shape gives no profile.
fn own_profile(g: &Grant) -> bool {
    g.own_profile && access::own_profile_shape(&g.scope, &g.thread_access, g.can_create_threads)
}
/// The verified caller's own profile: a live grant for this exact user and
/// account key that carries `ownProfile` (docs/device-profiles.md). Project
/// rows never do. The label is the newest such grant's account name.
pub(crate) fn live_profile_holder(
    c: &Connection,
    p: &BrowserPrincipal,
    time: i64,
) -> Result<Option<ProfileHolder>> {
    let Some(user) = &p.grantee_user_id else {
        return Ok(None);
    };
    Ok(live_rows(c, time)?
        .into_iter()
        .find(|r| {
            own_profile(&r.grant)
                && &r.grant.grantee.user_id == user
                && r.grant.grantee.account_key_id == p.account_key_id
        })
        .map(|r| ProfileHolder {
            user_id: r.grant.grantee.user_id,
            account_key_id: r.grant.grantee.account_key_id,
            label: r.grant.grantee.label,
        }))
}
/// The workspaces whose repositories a profile holder's git state lists:
/// `None` (all) with a live device grant, else the workspaces of their live
/// workspace grants. Thread shares reach no repository list.
pub(crate) fn profile_workspace_reach(
    c: &Connection,
    p: &BrowserPrincipal,
    time: i64,
) -> Result<Option<Vec<String>>> {
    let Some(user) = &p.grantee_user_id else {
        return Ok(Some(Vec::new()));
    };
    let mut reach = Vec::new();
    for row in live_rows(c, time)? {
        let g = row.grant;
        if g.relay_ref.kind != "grant"
            || &g.grantee.user_id != user
            || g.grantee.account_key_id != p.account_key_id
        {
            continue;
        }
        match g.scope.as_str() {
            "device" => return Ok(None),
            "workspace" => reach.extend(g.workspace_id),
            _ => {}
        }
    }
    Ok(Some(reach))
}
/// `grants::authorize_path` for the profile route class
/// (docs/device-profiles.md#profile-routes): the owner, or a recipient whose
/// live grant gives them their own profile. Everyone else: 403
/// `profile_required` with another live grant, else `grant_denied`.
fn authorize_profile_route(state: &Supervisor, p: &BrowserPrincipal) -> Result<()> {
    if p.is_owner() {
        return Ok(());
    }
    if state
        .db
        .with(|c| live_profile_holder(c, p, owner_trust::now()))?
        .is_some()
    {
        return Ok(());
    }
    if has_live_grant(state, p)? {
        return owner_trust::reject(403, "profile_required");
    }
    owner_trust::reject(403, "grant_denied")
}
/// A live grant gives `user_id` their own profile for `account_key_id`.
fn live_profile_user(
    c: &Connection,
    user_id: &str,
    account_key_id: &str,
    time: i64,
) -> Result<bool> {
    Ok(live_rows(c, time)?.iter().any(|r| {
        own_profile(&r.grant)
            && r.grant.grantee.user_id == user_id
            && r.grant.grantee.account_key_id == account_key_id
    }))
}
/// A live `ownProfile` grant names `user_id` with another account key than
/// `account_key_id`, the one their profile was created for.
pub(crate) fn profile_key_mismatch(
    c: &Connection,
    user_id: &str,
    account_key_id: &str,
) -> Result<bool> {
    Ok(live_rows(c, owner_trust::now())?.iter().any(|r| {
        own_profile(&r.grant)
            && r.grant.grantee.user_id == user_id
            && r.grant.grantee.account_key_id != account_key_id
    }))
}
/// The runtime's answer to "is this profile live": the device's own grants,
/// checked at every launch and prompt, so an expired grant disables it too.
pub(crate) struct GrantProfiles;
impl ProfileAuthority for GrantProfiles {
    fn live(&self, c: &Connection, user_id: &str, account_key_id: &str) -> Result<bool> {
        live_profile_user(c, user_id, account_key_id, owner_trust::now())
    }
}
/// The driving rule of a thread pinned to a person's profile
/// (docs/device-profiles.md): besides the owner, only its holder, while their
/// grant still gives them that profile, takes control actions on it.
fn profile_driving(state: &Supervisor, p: &BrowserPrincipal, thread: &str) -> Result<()> {
    // A thread the device cannot find has no profile to check: refuse rather
    // than let the handler resolve another name for it.
    let Ok(found) = state.get_thread(thread) else {
        return owner_trust::reject(404, "not_found");
    };
    let Some(profile) = found.profile_user_id else {
        return Ok(());
    };
    let label = state.profile_label(&profile);
    if p.grantee_user_id.as_deref() != Some(profile.as_str()) {
        return Err(ProfileRefusal::mismatch(&label).into());
    }
    // The holder, with the key the profile was created for, and the thread
    // of the profile's current generation.
    let holder = state
        .db
        .with(|c| live_profile_holder(c, p, owner_trust::now()))?;
    let created_for = state.profile_record(&profile)?.map(|r| r.account_key_id);
    if holder.is_none_or(|h| Some(h.account_key_id) != created_for)
        || !state.profile_live_at(&profile, Some(found.profile_generation.unwrap_or(0)))?
    {
        return Err(ProfileRefusal::disabled(&label).into());
    }
    Ok(())
}
fn validate(c: &Connection, id: &str, g: &Grant) -> Result<()> {
    // Version 2 exactly when the record carries `ownProfile`.
    let good = g.version == if g.own_profile { 2 } else { 1 }
        && (!g.own_profile || own_profile(g))
        && id == g.grant_id
        && B64
            .decode(id)
            .is_ok_and(|b| b.len() == 16 && B64.encode(b) == id)
        && matches!(g.relay_ref.kind.as_str(), "share" | "grant")
        && valid_id(&g.relay_ref.id)
        && valid_id(&g.grantee.user_id)
        && g.grantee.label.len() <= 1024
        && access::grant_scope_value(&g.scope).is_some()
        && access::workspace_scope_value(&g.workspace_scope).is_some()
        && supported_workspace_scope(g)
        && access::thread_access_value(&g.thread_access).is_some()
        && access::workspace_access_value(&g.workspace_access).is_some()
        && g.thread_id.as_deref().is_none_or(valid_id)
        && g.workspace_id.as_deref().is_none_or(valid_id)
        && g.workspace_ids.len() <= 256
        && g.workspace_ids.iter().all(|id| valid_id(id))
        && (g.scope != "thread" || g.thread_id.is_some())
        && (g.scope != "workspace" || g.workspace_id.is_some())
        && (g.relay_ref.kind != "share" || g.scope == "thread");
    if !good {
        return owner_trust::reject(400, "invalid_grant");
    }
    if owner_trust::account_key_id(&g.grantee.account_public_key)
        .ok()
        .as_deref()
        != Some(&g.grantee.account_key_id)
    {
        return owner_trust::reject(400, "invalid_grant");
    }
    let own: Option<String> = c.query_row(
        "SELECT account_key_id FROM device_owner_trust WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if own.as_deref() == Some(&g.grantee.account_key_id) {
        return owner_trust::reject(400, "grantee_is_owner");
    }
    for row in rows(c)? {
        if row.grant.grant_id != id
            && row.grant.grantee.account_key_id == g.grantee.account_key_id
            && (row.grant.grantee.user_id != g.grantee.user_id
                || row.grant.grantee.account_public_key != g.grantee.account_public_key)
        {
            return owner_trust::reject(400, "invalid_grant");
        }
    }
    Ok(())
}
pub(crate) fn revoke_orphans(c: &Connection, time: i64) -> Result<()> {
    let registrations = c
        .prepare(
            "SELECT browser_id,account_key_id,user_id FROM browser_registrations WHERE role='grantee'",
        )?
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?,r.get::<_,Option<String>>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, account, user) in registrations {
        if live_account(c, &account, time)?.is_none_or(|(_, live_user)| Some(live_user) != user) {
            c.execute(
                "DELETE FROM browser_registrations WHERE browser_id=?1",
                [id],
            )?;
        }
    }
    Ok(())
}
fn put(
    db: &Database,
    id: &str,
    grant: &Grant,
    principal: &BrowserPrincipal,
    time: i64,
) -> Result<Value> {
    if !principal.is_owner() {
        return owner_trust::reject(403, "owner_required");
    }
    db.with(|c| {
        let tx = Transaction::new_unchecked(c,TransactionBehavior::Immediate)?;
        validate(&tx,id,grant)?;
        let created: Option<i64> = tx.query_row("SELECT created_at FROM device_grants WHERE grant_id=?1",[id],|r|r.get(0)).optional()?;
        if created.is_none() && tx.query_row("SELECT count(*) FROM device_grants",[],|r|r.get::<_,u64>(0))? >= 256 { return owner_trust::reject(409,"grant_limit"); }
        tx.execute("INSERT INTO device_grants(grant_id,grant_json,created_at,created_by) VALUES(?1,?2,?3,?4) ON CONFLICT(grant_id) DO UPDATE SET grant_json=excluded.grant_json",params![id,serde_json::to_string(grant)?,created.unwrap_or(time),principal.actor()])?;
        revoke_orphans(&tx,time)?;
        let stored = rows(&tx)?.into_iter().find(|r| r.grant.grant_id == id).context("grant missing")?;
        tx.commit()?;
        Ok(json!({"grant": stored}))
    })
}
fn delete(db: &Database, id: &str, time: i64) -> Result<Value> {
    db.with(|c| {
        let tx = Transaction::new_unchecked(c, TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM device_grants WHERE grant_id=?1", [id])?;
        revoke_orphans(&tx, time)?;
        tx.commit()?;
        Ok(json!({}))
    })
}
fn row_access(g: &Grant) -> EffectiveAccess {
    EffectiveAccess {
        kind: "shared",
        grant_id: (g.relay_ref.kind == "grant").then(|| g.grant_id.clone()),
        share_id: (g.relay_ref.kind == "share").then(|| g.grant_id.clone()),
        scope: g.scope.clone(),
        thread_id: g.thread_id.clone(),
        workspace_id: g.workspace_id.clone(),
        workspace_scope: Some(g.workspace_scope.clone()),
        workspace_ids: g.workspace_ids.clone(),
        thread_access: g.thread_access.clone(),
        workspace_access: g.workspace_access.clone(),
        can_create_threads: g.can_create_threads,
        project_id: None,
        allow_terminal: false,
        own_profile: own_profile(g),
    }
}
fn lineage(c: &Connection, target: Option<&str>) -> Result<Vec<String>> {
    let Some(target) = target else {
        return Ok(Vec::new());
    };
    Ok(c.prepare("WITH RECURSIVE ancestors(id,depth) AS (SELECT parent_thread_id,1 FROM threads WHERE id=?1 UNION ALL SELECT t.parent_thread_id,a.depth+1 FROM threads t JOIN ancestors a ON t.id=a.id WHERE a.depth<3) SELECT id FROM ancestors WHERE id IS NOT NULL ORDER BY depth")?
        .query_map([target],|r|r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
}
/// The workspaces of a thread and of its ancestors (up to three levels), nearest
/// first, so a workspace grant reaches the conversations in its workspace.
fn thread_workspaces(c: &Connection, thread: &str, ancestors: &[String]) -> Result<Vec<String>> {
    let mut workspaces = Vec::new();
    for id in std::iter::once(thread).chain(ancestors.iter().map(String::as_str)) {
        if let Some(workspace) = c
            .query_row("SELECT workspace_id FROM threads WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
        {
            workspaces.push(workspace);
        }
    }
    Ok(workspaces)
}
pub(crate) fn effective_access(
    state: &Supervisor,
    principal: &BrowserPrincipal,
    thread: Option<&str>,
    workspace: Option<&str>,
) -> Result<Option<EffectiveAccess>> {
    if principal.is_owner() {
        return Ok(Some(access::owner_access()));
    }
    state.db.with(|c| {
        let ancestors = lineage(c, thread)?;
        let workspaces = match thread {
            Some(thread) => thread_workspaces(c, thread, &ancestors)?,
            None => Vec::new(),
        };
        let rows: Vec<_> = live_rows(c, owner_trust::now())?
            .into_iter()
            .filter(|r| {
                Some(&r.grant.grantee.user_id) == principal.grantee_user_id.as_ref()
                    && r.grant.grantee.account_key_id == principal.account_key_id
            })
            .collect();
        let shares: Vec<_> = rows
            .iter()
            .filter(|r| r.grant.relay_ref.kind == "share")
            .map(|r| row_access(&r.grant))
            .collect();
        let mut grants: Vec<_> = rows
            .iter()
            .filter(|r| r.grant.relay_ref.kind == "grant")
            .map(|r| row_access(&r.grant))
            .collect();
        // Verified project rows join the grants: a union, highest wins
        // (docs/orgs-and-projects.md, "Effective access").
        if let Some(user) = &principal.grantee_user_id {
            grants.extend(crate::projects::member_access(
                c,
                user,
                &principal.account_key_id,
                owner_trust::now(),
            )?);
        }
        Ok(access::effective_access_from_rows_in(
            false,
            &shares,
            &grants,
            thread,
            workspace,
            &ancestors,
            &workspaces,
        ))
    })
}
/// True if any turn in `thread`'s lineage came from a guest (share recipient or
/// project member), or if any live share, grant, or verified project membership
/// grants control or thread creation over `thread`, any ancestor, or any of
/// their workspaces. Used to ensure direct agent environment creation is
/// restricted to the device owner's own threads.
pub(crate) fn lineage_has_external_control(state: &Supervisor, thread: &str) -> Result<bool> {
    state.db.with(|c| {
        let ancestors: Vec<String> = c
            .prepare("WITH RECURSIVE ancestors(id,depth) AS (SELECT parent_thread_id,1 FROM threads WHERE id=?1 UNION ALL SELECT t.parent_thread_id,a.depth+1 FROM threads t JOIN ancestors a ON t.id=a.id WHERE a.depth<16) SELECT id FROM ancestors WHERE id IS NOT NULL ORDER BY depth")?
            .query_map([thread], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in std::iter::once(thread).chain(ancestors.iter().map(String::as_str)) {
            let has_guest_turn: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_turns WHERE thread_id=?1 AND origin='guest')",
                [id],
                |r| r.get(0),
            )?;
            if has_guest_turn {
                return Ok(true);
            }
        }
        let workspaces = thread_workspaces(c, thread, &ancestors)?;
        let now = owner_trust::now();
        let can_drive = |a: &EffectiveAccess| {
            a.thread_access == "control" || a.can_create_threads
        };
        let rows = live_rows(c, now)?;
        let shares: Vec<EffectiveAccess> = rows
            .iter()
            .filter(|r| r.grant.relay_ref.kind == "share")
            .map(|r| row_access(&r.grant))
            .filter(can_drive)
            .collect();
        let mut grants: Vec<EffectiveAccess> = rows
            .iter()
            .filter(|r| r.grant.relay_ref.kind == "grant")
            .map(|r| row_access(&r.grant))
            .filter(can_drive)
            .collect();
        grants.extend(
            crate::projects::all_member_access(c, now)?
                .into_iter()
                .filter(can_drive),
        );
        for target in std::iter::once(thread).chain(ancestors.iter().map(String::as_str)) {
            if shares
                .iter()
                .chain(grants.iter())
                .any(|a| a.thread_id.as_deref() == Some(target))
            {
                return Ok(true);
            }
        }
        for target_ws in &workspaces {
            if grants.iter().any(|g| {
                access::effective_access_from_rows_in(
                    false,
                    &[],
                    std::slice::from_ref(g),
                    Some(thread),
                    Some(target_ws),
                    &ancestors,
                    &workspaces,
                )
                .is_some_and(|a| can_drive(&a))
            }) {
                return Ok(true);
            }
        }
        if grants.iter().any(|g| {
            access::effective_access_from_rows_in(
                false,
                &[],
                std::slice::from_ref(g),
                Some(thread),
                workspaces.first().map(String::as_str),
                &ancestors,
                &workspaces,
            )
            .is_some_and(|a| can_drive(&a))
        }) {
            return Ok(true);
        }
        Ok(false)
    })
}
pub(crate) fn owner_only(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    (path.starts_with("/api/threads/") && path.contains("/file-locations/"))
        || (path.starts_with("/api/threads/") && path.ends_with("/environment"))
        // Another account's mail in the owner's thread (docs/orgs-and-projects.md#in-the-inbox).
        || (path.starts_with("/api/threads/") && path.ends_with("/project-mail"))
        // Side chats are the owner's own asides (docs/side-chats.md).
        || (path.starts_with("/api/threads/") && path.ends_with("/side-chats"))
        // Quick asks (docs/quick-ask.md): the owner's own asides too.
        || (path.starts_with("/api/threads/") && path.ends_with("/quick-ask"))
        || (path.starts_with("/api/threads/") && path.contains("/quick-asks"))
        || path.starts_with("/api/environments")
        || path.starts_with("/api/environment-requests")
        || path.starts_with("/api/transport/trust")
        || path.starts_with("/api/transport/device-certificate")
        || path.starts_with("/api/transport/grants")
        || path.starts_with("/api/transport/profiles")
        || path.starts_with("/api/transport/project-attachments")
        || path.starts_with("/api/transport/org-devices")
        || path.starts_with("/api/transport/sandbox-provisioner")
        || path == "/api/sandbox"
        || path.starts_with("/api/ports")
        || path.starts_with("/api/port-mappings")
        || path.starts_with("/api/config")
        || path.starts_with("/api/account")
        || path.starts_with("/api/management")
        || path.starts_with("/api/settings")
        || path.starts_with("/api/context-inspection")
        // Activity across every thread on the device, not one a grant names.
        || path.starts_with("/api/thread-activity")
        // Every automation on the device (the account Schedules view).
        || path.starts_with("/api/automations")
        || path.starts_with("/api/stats")
        || path.starts_with("/api/e2e")
}
pub(crate) fn authorize_path(
    state: &Supervisor,
    p: &BrowserPrincipal,
    method: &str,
    path: &str,
) -> Result<()> {
    if p.is_owner() {
        return Ok(());
    }
    if owner_only(path) {
        return owner_trust::reject(403, "owner_required");
    }
    // The profile route class acts on the caller's own profile; its handlers
    // resolve which (`profile_routes`).
    if access::profile_route(path) {
        return authorize_profile_route(state, p);
    }
    // The sandbox route class: its handlers check the role each operation
    // needs (docs/sandboxes.md, "On a device").
    if crate::sandboxes::route(path) {
        return crate::sandboxes::authorize(state, p);
    }
    // A standalone sandbox offered to this caller (docs/environments.md).
    if crate::sandbox_friends::route(path) {
        return crate::sandbox_friends::authorize(state, p);
    }
    // A shell route is authorized through the thread the shell belongs to; a
    // shell of no thread (a harness sign-in) or an unknown one is the owner's.
    let shell_route = path
        .strip_prefix("/api/shells/")
        .and_then(|rest| rest.split(['/', '?']).next())
        .filter(|id| !id.is_empty());
    let shell_thread = match shell_route {
        Some(shell_id) => match thread_shell(shell_id) {
            Some(thread) => Some(thread),
            None => return owner_trust::reject(403, "owner_required"),
        },
        None => None,
    };
    let thread = access::resource_id_from_path(path, "threads").or(shell_thread);
    let workspace = access::resource_id_from_path(path, "workspaces");
    if effective_access(state, p, thread.as_deref(), workspace.as_deref())?
        .is_some_and(|a| access::access_allows(&a, method, path))
    {
        // A control action (a write a read grant could not make) on a thread
        // pinned to someone's profile follows the driving rule; reads do not.
        let pathname = path.split('?').next().unwrap_or(path);
        if let Some(thread) = thread.as_deref().filter(|t| {
            method != "GET" && !access::shared_thread_path_allowed(method, pathname, t, false)
        }) {
            profile_driving(state, p, thread)?;
        }
        return Ok(());
    }
    // Runtime metadata names no thread or workspace: any live grant reads it,
    // like the relay (`device_request_access`).
    let pathname = path.split('?').next().unwrap_or(path);
    if access::shared_runtime_metadata_allowed(method, pathname) && has_live_grant(state, p)? {
        return Ok(());
    }
    owner_trust::reject(403, "grant_denied")
}
/// The thread a live shell belongs to; `None` for an unknown shell and for a
/// sign-in terminal, which belongs to no thread and stays the owner's.
fn thread_shell(shell_id: &str) -> Option<String> {
    let shell = crate::shells::hub().get(shell_id).ok()?;
    if !shell["signIn"].is_null() {
        return None;
    }
    shell["threadId"]
        .as_str()
        .filter(|thread| !thread.is_empty())
        .map(str::to_owned)
}
fn has_live_grant(state: &Supervisor, p: &BrowserPrincipal) -> Result<bool> {
    state.db.with(|c| {
        let now = owner_trust::now();
        if live_rows(c, now)?.into_iter().any(|r| {
            Some(&r.grant.grantee.user_id) == p.grantee_user_id.as_ref()
                && r.grant.grantee.account_key_id == p.account_key_id
        }) {
            return Ok(true);
        }
        Ok(match &p.grantee_user_id {
            Some(user) => {
                !crate::projects::member_access(c, user, &p.account_key_id, now)?.is_empty()
            }
            None => false,
        })
    })
}
pub(crate) fn websocket_message_allowed(
    state: &Supervisor,
    p: &BrowserPrincipal,
    configured_thread: Option<&str>,
    message: &Value,
) -> bool {
    if p.is_owner() {
        return true;
    }
    let kind = message["type"].as_str().unwrap_or_default();
    // The one terminal a recipient reaches: the sign-in terminal of their own
    // profile (docs/device-profiles.md#sign-in-terminal), while a live grant
    // gives them that profile. Any other sign-in terminal stays the owner's.
    if kind.starts_with("shell.") {
        if let Some(profile) = message["shellId"]
            .as_str()
            .and_then(|shell| crate::shells::hub().sign_in_profile(shell))
        {
            return own_profile_shell(state, p, &profile);
        }
    }
    let shell_thread = message["shellId"].as_str().and_then(thread_shell);
    if kind.starts_with("shell.") && shell_thread.is_none() {
        return false;
    }
    let target = shell_thread
        .as_deref()
        .or(configured_thread)
        .or(message["threadId"].as_str());
    if configured_thread.zip(target).is_some_and(|(a, b)| a != b) {
        return false;
    }
    effective_access(state, p, target, None)
        .ok()
        .flatten()
        .is_some_and(|mut a| {
            // `ownProfile` reaches only the profile's own sign-in terminal
            // (above), never a thread's shell.
            a.own_profile = false;
            access::client_message_allowed(&a, kind)
        })
}
/// `profile` (a sign-in terminal's) is the caller's own, live profile.
fn own_profile_shell(state: &Supervisor, p: &BrowserPrincipal, profile: &str) -> bool {
    p.grantee_user_id.as_deref() == Some(profile)
        && state
            .db
            .with(|c| live_profile_holder(c, p, owner_trust::now()))
            .ok()
            .flatten()
            .is_some_and(|holder| holder.user_id == profile)
}
pub(crate) fn websocket_event_allowed(
    state: &Supervisor,
    p: &BrowserPrincipal,
    configured_thread: Option<&str>,
    event: &Value,
) -> bool {
    if p.is_owner() {
        return true;
    }
    // The owner's quick asks are theirs alone (docs/quick-ask.md).
    if event["type"]
        .as_str()
        .is_some_and(|kind| kind.starts_with("thread.quickAsk."))
    {
        return false;
    }
    let shell = event["shellId"].as_str();
    // The output of the caller's own profile sign-in terminal.
    if let Some(profile) = shell.and_then(|shell| crate::shells::hub().sign_in_profile(shell)) {
        return own_profile_shell(state, p, &profile);
    }
    let shell_thread = shell.and_then(thread_shell);
    let thread = shell_thread
        .as_deref()
        .or(event["threadId"].as_str())
        .or(event["payload"]["threadId"].as_str());
    let mut scope_event = event.clone();
    if let Some(thread) = thread {
        scope_event["threadId"] = json!(thread);
    }
    if !access::outbound_event_in_scope(configured_thread, None, &scope_event) {
        return false;
    }
    if shell.is_some() && thread.is_none() {
        return false;
    }
    let control = matches!(
        event["type"].as_str(),
        Some("supervisor.connected" | "supervisor.pong")
    );
    if !control && thread.is_none() {
        return false;
    }
    effective_access(state, p, thread.or(configured_thread), None)
        .ok()
        .flatten()
        // Terminal output is owner-only unless an org device explicitly grants
        // `allow_terminal` with control (`access::shared_terminal_path_allowed`).
        .is_some_and(|a| {
            (shell.is_none() || (a.allow_terminal && a.thread_access == "control"))
                && (control || thread.is_some())
        })
}
pub(crate) async fn list_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
) -> Response {
    owner_trust::response(if p.is_owner() {
        state.db.with(|c| Ok(json!({"grants":rows(c)?})))
    } else {
        owner_trust::reject(403, "owner_required")
    })
}
pub(crate) async fn put_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
    input: Result<Json<Grant>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(g)) = input else {
        return owner_trust::response(owner_trust::reject(400, "invalid_grant"));
    };
    let result = put(&state.db, &id, &g, &p, owner_trust::now());
    if result.is_ok() {
        crate::secure_transport::invalidate_unauthorized_channels(&state);
        crate::profiles::release_disabled(&state).await;
    }
    owner_trust::response(result)
}
pub(crate) async fn delete_endpoint(
    State(state): State<Arc<Supervisor>>,
    Extension(_): Extension<owner_trust::EncryptedOwnerRequest>,
    Extension(p): Extension<BrowserPrincipal>,
    Path(id): Path<String>,
) -> Response {
    let result = if p.is_owner() {
        delete(&state.db, &id, owner_trust::now())
    } else {
        owner_trust::reject(403, "owner_required")
    };
    if result.is_ok() {
        crate::secure_transport::invalidate_unauthorized_channels(&state);
        crate::profiles::release_disabled(&state).await;
    }
    owner_trust::response(result)
}

#[cfg(test)]
#[path = "grants_tests.rs"]
pub(crate) mod tests;
