//! Unified account-scoped Site Inbox on Relay: aggregates actionable invitations,
//! safety-code confirmations, org genesis/admin promotions, sandbox assignments,
//! and project member approvals alongside their history.
//!
//! Unread count rule: every `actionable: true` item ALWAYS counts toward
//! `unreadCount` until the user explicitly accepts, declines, or resolves it.
//! `POST /relay/inbox/read` only marks non-actionable informational items read.
use super::*;
use std::collections::{HashMap, HashSet};

pub(super) fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS relay_site_inbox_reads (
          user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          item_id TEXT NOT NULL,
          read_at TEXT NOT NULL,
          PRIMARY KEY (user_id, item_id)
        );
        CREATE TABLE IF NOT EXISTS relay_site_inbox_decisions (
          user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          item_id TEXT NOT NULL,
          status TEXT NOT NULL CHECK (status IN ('declined')),
          updated_at TEXT NOT NULL,
          PRIMARY KEY (user_id, item_id)
        );
        -- What the member of a declined project approval reads: a snapshot of
        -- the names, so the notice still reads right after a rename or detach.
        CREATE TABLE IF NOT EXISTS relay_project_approval_declines (
          attachment_id TEXT NOT NULL,
          certificate_hash TEXT NOT NULL,
          member_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          owner_user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
          org_id TEXT NOT NULL,
          org_name TEXT NOT NULL,
          project_id TEXT NOT NULL,
          project_name TEXT NOT NULL,
          device_id TEXT NOT NULL,
          device_name TEXT NOT NULL,
          scope TEXT NOT NULL,
          workspace_label TEXT,
          role TEXT NOT NULL,
          declined_at TEXT NOT NULL,
          PRIMARY KEY (attachment_id, certificate_hash)
        );
        CREATE INDEX IF NOT EXISTS relay_project_approval_declines_member_idx
          ON relay_project_approval_declines(member_user_id, declined_at);
        ",
    )?;
    Ok(())
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/relay/inbox", get(get_inbox))
        .route("/relay/inbox/read", post(mark_read))
        .route(
            "/relay/inbox/project-approvals/{attachment_id}/{certificate_hash}/decline",
            post(decline_project_approval),
        )
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SiteInboxItemDto {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub actionable: bool,
    pub unread: bool,
    pub created_at: String,
    pub updated_at: String,
    pub title: String,
    pub summary: String,
    pub actor_username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub org_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_summary: Option<String>,
    pub payload: Value,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct MarkReadInput {
    #[serde(default)]
    item_ids: Option<Vec<String>>,
}

fn access_summary_text(
    thread_access: &str,
    workspace_access: &str,
    can_create_threads: bool,
) -> String {
    let mut parts = Vec::new();
    parts.push(if thread_access == "control" {
        "control"
    } else {
        "read"
    });
    if workspace_access == "write" {
        parts.push("files:write");
    } else if workspace_access == "read" {
        parts.push("files:read");
    }
    if can_create_threads {
        parts.push("new-threads");
    }
    parts.join(" · ")
}

fn load_read_ids(conn: &Connection, user_id: &str) -> HashSet<String> {
    conn.prepare("SELECT item_id FROM relay_site_inbox_reads WHERE user_id=?1")
        .and_then(|mut stmt| {
            stmt.query_map([user_id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<HashSet<_>>>()
        })
        .unwrap_or_default()
}

fn load_decisions(conn: &Connection, user_id: &str) -> HashMap<String, (String, String)> {
    conn.prepare(
        "SELECT item_id,status,updated_at FROM relay_site_inbox_decisions WHERE user_id=?1",
    )
    .and_then(|mut stmt| {
        stmt.query_map([user_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, String>(1)?, row.get::<_, String>(2)?),
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()
    })
    .unwrap_or_default()
}

fn collect_items(conn: &Connection, user_id: &str) -> Vec<SiteInboxItemDto> {
    let now = now_rfc3339();
    let read_ids = load_read_ids(conn, user_id);
    let decisions = load_decisions(conn, user_id);
    let mut items = Vec::new();

    collect_incoming_shares(conn, user_id, &now, &read_ids, &mut items);
    collect_incoming_grants(conn, user_id, &now, &read_ids, &mut items);
    collect_owner_share_confirms(conn, user_id, &now, &read_ids, &mut items);
    collect_org_invites(conn, user_id, &now, &read_ids, &mut items);
    collect_org_invite_approvals(conn, user_id, &now, &mut items);
    collect_org_genesis(conn, user_id, &mut items);
    collect_org_admin_invites(conn, user_id, &now, &read_ids, &mut items);
    collect_sandbox_invites(conn, user_id, &mut items);
    items.extend(sandbox_offers::inbox_items(conn, user_id));
    collect_project_approvals(conn, user_id, &decisions, &mut items);
    collect_project_approval_declines(conn, user_id, &read_ids, &mut items);

    // Enforce invariant: every actionable item is ALWAYS unread.
    for item in &mut items {
        if item.actionable {
            item.unread = true;
        }
    }

    // Sort newest-first by updatedAt, then createdAt, then id.
    items.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| b.created_at.cmp(&a.created_at))
            .then_with(|| b.id.cmp(&a.id))
    });

    // Keep all actionable items and up to 150 newest history items.
    let mut history_kept = 0usize;
    items.retain(|item| {
        if item.actionable {
            true
        } else if history_kept < 150 {
            history_kept += 1;
            true
        } else {
            false
        }
    });
    items
}

fn collect_incoming_shares(
    conn: &Connection,
    user_id: &str,
    now: &str,
    read_ids: &HashSet<String>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    let Ok(mut stmt) = conn.prepare(
        "SELECT s.id,s.owner_user_id,s.owner_username,s.device_id,COALESCE(d.name,s.device_name),
                s.thread_id,s.thread_title,s.workspace_id,s.workspace_label,s.label,
                s.thread_access,s.workspace_access,s.created_at,s.revoked_at,s.expires_at,
                s.pending,s.verified_at,s.acceptance_state,s.accepted_at,s.declined_at
         FROM relay_shares s LEFT JOIN relay_devices d ON d.id=s.device_id
         WHERE s.target_user_id=?1
         ORDER BY (s.acceptance_state='pending' AND s.revoked_at IS NULL) DESC, s.created_at DESC
         LIMIT 100",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, String>(12)?,
            row.get::<_, Option<String>>(13)?,
            row.get::<_, Option<String>>(14)?,
            row.get::<_, i64>(15)? != 0,
            row.get::<_, Option<String>>(16)?,
            row.get::<_, String>(17)?,
            row.get::<_, Option<String>>(18)?,
            row.get::<_, Option<String>>(19)?,
        ))
    }) else {
        return;
    };
    for row in rows.flatten() {
        let (
            id,
            owner_user_id,
            owner_username,
            device_id,
            device_name,
            thread_id,
            thread_title,
            workspace_id,
            workspace_label,
            label,
            thread_access,
            workspace_access,
            created_at,
            revoked_at,
            expires_at,
            pending,
            verified_at,
            acceptance_state,
            accepted_at,
            declined_at,
        ) = row;
        let expired = expires_at.as_deref().is_some_and(|exp| exp <= now);
        let item_id = format!("share_invite:{id}");
        // The owner's safety-code check finishing is news the recipient did
        // not cause: it stays unread until they look at it.
        let started = acceptance_state == "accepted" && !pending && verified_at.is_some();
        let (status, actionable, updated_at) = if acceptance_state == "pending" {
            if revoked_at.is_some() || expired {
                continue;
            }
            ("pending", true, created_at.clone())
        } else if acceptance_state == "declined" {
            (
                "declined",
                false,
                declined_at
                    .clone()
                    .or_else(|| revoked_at.clone())
                    .unwrap_or_else(|| created_at.clone()),
            )
        } else if accepted_at.is_some() && revoked_at.is_none() && !expired {
            let status = if pending {
                "accepted_waiting_confirm"
            } else {
                "accepted"
            };
            (
                status,
                false,
                verified_at
                    .clone()
                    .or_else(|| accepted_at.clone())
                    .unwrap_or_else(|| created_at.clone()),
            )
        } else {
            // Skip legacy pre-acceptance rows or silently revoked rows without acceptance history.
            continue;
        };
        let owner = owner_username.unwrap_or_else(|| "unknown".to_string());
        let dev_name = device_name.unwrap_or_else(|| "Pockymoe device".to_string());
        let resource = thread_title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| label.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| thread_id.chars().take(8).collect());
        let access = access_summary_text(&thread_access, &workspace_access, false);
        items.push(SiteInboxItemDto {
            unread: actionable || (started && !read_ids.contains(&item_id)),
            id: item_id,
            kind: "share_invite".to_string(),
            status: status.to_string(),
            actionable,
            created_at,
            updated_at,
            title: format!("{owner} shared thread \"{resource}\""),
            summary: format!("On {dev_name} · {access}"),
            actor_username: Some(owner.clone()),
            org_id: None,
            org_name: None,
            device_id: Some(device_id.clone()),
            device_name: Some(dev_name.clone()),
            resource_label: Some(resource.clone()),
            scope: Some("thread".to_string()),
            access_summary: Some(access),
            payload: json!({
                "shareId": id,
                "kind": "share",
                "scope": "thread",
                "ownerUserId": owner_user_id,
                "ownerUsername": owner,
                "deviceId": device_id,
                "deviceName": dev_name,
                "threadId": thread_id,
                "threadTitle": thread_title,
                "workspaceId": workspace_id,
                "workspaceLabel": workspace_label,
                "label": label,
                "threadAccess": thread_access,
                "workspaceAccess": workspace_access,
                "pending": pending,
                "requireSafetyCode": pending,
                "acceptanceState": acceptance_state,
                "acceptedAt": accepted_at,
                "declinedAt": declined_at,
                "expiresAt": expires_at,
            }),
        });
    }
}

fn collect_incoming_grants(
    conn: &Connection,
    user_id: &str,
    now: &str,
    read_ids: &HashSet<String>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    let Ok(mut stmt) = conn.prepare(
        "SELECT g.id,g.owner_user_id,g.owner_username,g.device_id,COALESCE(d.name,g.device_name),
                g.scope,g.thread_id,g.thread_title,g.workspace_id,g.workspace_label,
                g.workspace_scope,g.workspace_ids,g.label,g.thread_access,g.workspace_access,
                g.can_create_threads,g.created_at,g.revoked_at,g.expires_at,
                g.pending,g.verified_at,g.acceptance_state,g.accepted_at,g.declined_at
         FROM relay_access_grants g LEFT JOIN relay_devices d ON d.id=g.device_id
         WHERE g.target_user_id=?1
         ORDER BY (g.acceptance_state='pending' AND g.revoked_at IS NULL) DESC, g.created_at DESC
         LIMIT 100",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, Option<String>>(12)?,
            row.get::<_, String>(13)?,
            row.get::<_, String>(14)?,
            row.get::<_, i64>(15)? != 0,
            row.get::<_, String>(16)?,
            row.get::<_, Option<String>>(17)?,
            row.get::<_, Option<String>>(18)?,
            row.get::<_, i64>(19)? != 0,
            row.get::<_, Option<String>>(20)?,
            row.get::<_, String>(21)?,
            row.get::<_, Option<String>>(22)?,
            row.get::<_, Option<String>>(23)?,
        ))
    }) else {
        return;
    };
    for row in rows.flatten() {
        let (
            id,
            owner_user_id,
            owner_username,
            device_id,
            device_name,
            scope,
            thread_id,
            thread_title,
            workspace_id,
            workspace_label,
            workspace_scope,
            workspace_ids,
            label,
            thread_access,
            workspace_access,
            can_create_threads,
            created_at,
            revoked_at,
            expires_at,
            pending,
            verified_at,
            acceptance_state,
            accepted_at,
            declined_at,
        ) = row;
        let expired = expires_at.as_deref().is_some_and(|exp| exp <= now);
        let item_id = format!("grant_invite:{id}");
        // The owner's safety-code check finishing is news the recipient did
        // not cause: it stays unread until they look at it.
        let started = acceptance_state == "accepted" && !pending && verified_at.is_some();
        let (status, actionable, updated_at) = if acceptance_state == "pending" {
            if revoked_at.is_some() || expired {
                continue;
            }
            ("pending", true, created_at.clone())
        } else if acceptance_state == "declined" {
            (
                "declined",
                false,
                declined_at
                    .clone()
                    .or_else(|| revoked_at.clone())
                    .unwrap_or_else(|| created_at.clone()),
            )
        } else if accepted_at.is_some() && revoked_at.is_none() && !expired {
            let status = if pending {
                "accepted_waiting_confirm"
            } else {
                "accepted"
            };
            (
                status,
                false,
                verified_at
                    .clone()
                    .or_else(|| accepted_at.clone())
                    .unwrap_or_else(|| created_at.clone()),
            )
        } else {
            continue;
        };
        let owner = owner_username.unwrap_or_else(|| "unknown".to_string());
        let dev_name = device_name.unwrap_or_else(|| "Pockymoe device".to_string());
        let resource = match scope.as_str() {
            "device" => dev_name.clone(),
            "workspace" => workspace_label
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| workspace_id.as_deref().map(|s| s.chars().take(8).collect()))
                .unwrap_or_else(|| dev_name.clone()),
            _ => thread_title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| label.clone().filter(|s| !s.trim().is_empty()))
                .or_else(|| thread_id.as_deref().map(|s| s.chars().take(8).collect()))
                .unwrap_or_else(|| dev_name.clone()),
        };
        let access = access_summary_text(&thread_access, &workspace_access, can_create_threads);
        let title = match scope.as_str() {
            "device" => format!("{owner} shared device \"{dev_name}\""),
            "workspace" => format!("{owner} shared workspace \"{resource}\""),
            _ => format!("{owner} shared thread \"{resource}\""),
        };
        items.push(SiteInboxItemDto {
            unread: actionable || (started && !read_ids.contains(&item_id)),
            id: item_id,
            kind: "grant_invite".to_string(),
            status: status.to_string(),
            actionable,
            created_at,
            updated_at,
            title,
            summary: format!("On {dev_name} · {access}"),
            actor_username: Some(owner.clone()),
            org_id: None,
            org_name: None,
            device_id: Some(device_id.clone()),
            device_name: Some(dev_name.clone()),
            resource_label: Some(resource),
            scope: Some(scope.clone()),
            access_summary: Some(access),
            payload: json!({
                "grantId": id,
                "kind": "grant",
                "scope": scope,
                "ownerUserId": owner_user_id,
                "ownerUsername": owner,
                "deviceId": device_id,
                "deviceName": dev_name,
                "threadId": thread_id,
                "threadTitle": thread_title,
                "workspaceId": workspace_id,
                "workspaceLabel": workspace_label,
                "workspaceScope": workspace_scope,
                "workspaceIds": serde_json::from_str::<Vec<String>>(&workspace_ids).unwrap_or_default(),
                "label": label,
                "threadAccess": thread_access,
                "workspaceAccess": workspace_access,
                "canCreateThreads": can_create_threads,
                "pending": pending,
                "requireSafetyCode": pending,
                "acceptanceState": acceptance_state,
                "acceptedAt": accepted_at,
                "declinedAt": declined_at,
                "expiresAt": expires_at,
            }),
        });
    }
}

fn collect_owner_share_confirms(
    conn: &Connection,
    user_id: &str,
    now: &str,
    read_ids: &HashSet<String>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    // Shares owned by this user.
    if let Ok(mut stmt) = conn.prepare(
        "SELECT s.id,s.owner_user_id,s.owner_username,s.target_user_id,s.target_username,
                s.device_id,COALESCE(d.name,s.device_name),s.thread_id,s.thread_title,
                s.workspace_id,s.workspace_label,s.label,s.thread_access,s.workspace_access,
                s.created_at,s.revoked_at,s.expires_at,s.pending,s.verified_at,
                s.acceptance_state,s.accepted_at,s.declined_at,
                v.account_key_id,v.account_public_key
         FROM relay_shares s
         LEFT JOIN relay_devices d ON d.id=s.device_id
         LEFT JOIN relay_account_vaults v ON v.user_id=s.target_user_id
         WHERE s.owner_user_id=?1
         ORDER BY (s.acceptance_state='accepted' AND s.pending=1 AND s.revoked_at IS NULL) DESC,
                  s.created_at DESC
         LIMIT 100",
    ) {
        if let Ok(rows) = stmt.query_map([user_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, Option<String>>(11)?,
                row.get::<_, String>(12)?,
                row.get::<_, String>(13)?,
                row.get::<_, String>(14)?,
                row.get::<_, Option<String>>(15)?,
                row.get::<_, Option<String>>(16)?,
                row.get::<_, i64>(17)? != 0,
                row.get::<_, Option<String>>(18)?,
                row.get::<_, String>(19)?,
                row.get::<_, Option<String>>(20)?,
                row.get::<_, Option<String>>(21)?,
                row.get::<_, Option<String>>(22)?,
                row.get::<_, Option<String>>(23)?,
            ))
        }) {
            for row in rows.flatten() {
                let (
                    id,
                    owner_user_id,
                    owner_username,
                    target_user_id,
                    target_username,
                    device_id,
                    device_name,
                    thread_id,
                    thread_title,
                    workspace_id,
                    workspace_label,
                    label,
                    thread_access,
                    workspace_access,
                    created_at,
                    revoked_at,
                    expires_at,
                    pending,
                    verified_at,
                    acceptance_state,
                    accepted_at,
                    declined_at,
                    recipient_key_id,
                    recipient_public_key,
                ) = row;
                let expired = expires_at.as_deref().is_some_and(|exp| exp <= now);
                let target = target_username.unwrap_or_else(|| "unknown".to_string());
                let owner = owner_username.unwrap_or_else(|| "unknown".to_string());
                let dev_name = device_name.unwrap_or_else(|| "Pockymoe device".to_string());
                let resource = thread_title
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| label.clone().filter(|s| !s.trim().is_empty()))
                    .unwrap_or_else(|| thread_id.chars().take(8).collect());
                let access = access_summary_text(&thread_access, &workspace_access, false);

                let (item_id, status, actionable, unread, updated_at, title) = if acceptance_state
                    == "accepted"
                    && pending
                    && revoked_at.is_none()
                    && !expired
                {
                    (
                        format!("share_confirm:share:{id}"),
                        "pending",
                        true,
                        true,
                        accepted_at.clone().unwrap_or_else(|| created_at.clone()),
                        format!("Confirm safety code for {target}"),
                    )
                } else if acceptance_state == "declined" {
                    let item_id = format!("share_confirm:share:{id}:declined");
                    let unread = !read_ids.contains(&item_id);
                    (
                        item_id,
                        "declined",
                        false,
                        unread,
                        declined_at
                            .clone()
                            .or_else(|| revoked_at.clone())
                            .unwrap_or_else(|| created_at.clone()),
                        format!("{target} declined thread \"{resource}\""),
                    )
                } else if acceptance_state == "accepted"
                    && !pending
                    && accepted_at.is_some()
                    && revoked_at.is_none()
                    && !expired
                {
                    if verified_at.is_some() {
                        (
                            format!("share_confirm:share:{id}"),
                            "approved",
                            false,
                            false,
                            verified_at.clone().unwrap_or_else(|| created_at.clone()),
                            format!("Confirmed safety code for {target}"),
                        )
                    } else {
                        let item_id = format!("share_confirm:share:{id}:accepted");
                        let unread = !read_ids.contains(&item_id);
                        (
                            item_id,
                            "accepted",
                            false,
                            unread,
                            accepted_at.clone().unwrap_or_else(|| created_at.clone()),
                            format!("{target} accepted thread \"{resource}\""),
                        )
                    }
                } else {
                    continue;
                };

                let share_row = json!({
                    "id": id,
                    "ownerUserId": owner_user_id,
                    "ownerUsername": owner,
                    "targetUserId": target_user_id,
                    "targetUsername": target,
                    "deviceId": device_id,
                    "deviceName": dev_name,
                    "threadId": thread_id,
                    "threadTitle": thread_title,
                    "workspaceId": workspace_id,
                    "workspaceLabel": workspace_label,
                    "label": label,
                    "threadAccess": thread_access,
                    "workspaceAccess": workspace_access,
                    "createdAt": created_at,
                    "revokedAt": revoked_at,
                    "expiresAt": expires_at,
                    "pending": pending,
                    "verifiedAt": verified_at,
                    "acceptanceState": acceptance_state,
                    "acceptedAt": accepted_at,
                    "declinedAt": declined_at,
                    "deviceConnected": false,
                });

                items.push(SiteInboxItemDto {
                    id: item_id,
                    kind: "share_confirm".to_string(),
                    status: status.to_string(),
                    actionable,
                    unread,
                    created_at,
                    updated_at,
                    title,
                    summary: format!("Thread \"{resource}\" on {dev_name} · {access}"),
                    actor_username: Some(target.clone()),
                    org_id: None,
                    org_name: None,
                    device_id: Some(device_id.clone()),
                    device_name: Some(dev_name),
                    resource_label: Some(resource),
                    scope: Some("thread".to_string()),
                    access_summary: Some(access),
                    payload: json!({
                        "shareKind": "share",
                        "shareId": id,
                        "recipientUserId": target_user_id,
                        "recipientUsername": target,
                        "recipientHasAccountKey": recipient_key_id.is_some(),
                        "recipientAccountKeyId": recipient_key_id,
                        "recipientAccountPublicKey": recipient_public_key,
                        "row": share_row,
                    }),
                });
            }
        }
    }

    // Grants owned by this user.
    if let Ok(mut stmt) = conn.prepare(
        "SELECT g.id,g.owner_user_id,g.owner_username,g.target_user_id,g.target_username,
                g.device_id,COALESCE(d.name,g.device_name),g.scope,g.thread_id,g.thread_title,
                g.workspace_id,g.workspace_label,g.workspace_scope,g.workspace_ids,g.label,
                g.thread_access,g.workspace_access,g.can_create_threads,
                g.created_at,g.revoked_at,g.expires_at,g.pending,g.verified_at,
                g.acceptance_state,g.accepted_at,g.declined_at,
                v.account_key_id,v.account_public_key
         FROM relay_access_grants g
         LEFT JOIN relay_devices d ON d.id=g.device_id
         LEFT JOIN relay_account_vaults v ON v.user_id=g.target_user_id
         WHERE g.owner_user_id=?1
         ORDER BY (g.acceptance_state='accepted' AND g.pending=1 AND g.revoked_at IS NULL) DESC,
                  g.created_at DESC
         LIMIT 100",
    ) {
        if let Ok(rows) = stmt.query_map([user_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
                row.get::<_, Option<String>>(11)?,
                row.get::<_, String>(12)?,
                row.get::<_, String>(13)?,
                row.get::<_, Option<String>>(14)?,
                row.get::<_, String>(15)?,
                row.get::<_, String>(16)?,
                row.get::<_, i64>(17)? != 0,
                row.get::<_, String>(18)?,
                row.get::<_, Option<String>>(19)?,
                row.get::<_, Option<String>>(20)?,
                row.get::<_, i64>(21)? != 0,
                row.get::<_, Option<String>>(22)?,
                row.get::<_, String>(23)?,
                row.get::<_, Option<String>>(24)?,
                row.get::<_, Option<String>>(25)?,
                row.get::<_, Option<String>>(26)?,
                row.get::<_, Option<String>>(27)?,
            ))
        }) {
            for row in rows.flatten() {
                let (
                    id,
                    owner_user_id,
                    owner_username,
                    target_user_id,
                    target_username,
                    device_id,
                    device_name,
                    scope,
                    thread_id,
                    thread_title,
                    workspace_id,
                    workspace_label,
                    workspace_scope,
                    workspace_ids,
                    label,
                    thread_access,
                    workspace_access,
                    can_create_threads,
                    created_at,
                    revoked_at,
                    expires_at,
                    pending,
                    verified_at,
                    acceptance_state,
                    accepted_at,
                    declined_at,
                    recipient_key_id,
                    recipient_public_key,
                ) = row;
                let expired = expires_at.as_deref().is_some_and(|exp| exp <= now);
                let target = target_username.unwrap_or_else(|| "unknown".to_string());
                let owner = owner_username.unwrap_or_else(|| "unknown".to_string());
                let dev_name = device_name.unwrap_or_else(|| "Pockymoe device".to_string());
                let resource = match scope.as_str() {
                    "device" => dev_name.clone(),
                    "workspace" => workspace_label
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| workspace_id.as_deref().map(|s| s.chars().take(8).collect()))
                        .unwrap_or_else(|| dev_name.clone()),
                    _ => thread_title
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| label.clone().filter(|s| !s.trim().is_empty()))
                        .unwrap_or_else(|| dev_name.clone()),
                };
                let access =
                    access_summary_text(&thread_access, &workspace_access, can_create_threads);

                let (item_id, status, actionable, unread, updated_at, title) = if acceptance_state
                    == "accepted"
                    && pending
                    && revoked_at.is_none()
                    && !expired
                {
                    (
                        format!("share_confirm:grant:{id}"),
                        "pending",
                        true,
                        true,
                        accepted_at.clone().unwrap_or_else(|| created_at.clone()),
                        format!("Confirm safety code for {target}"),
                    )
                } else if acceptance_state == "declined" {
                    let item_id = format!("share_confirm:grant:{id}:declined");
                    let unread = !read_ids.contains(&item_id);
                    (
                        item_id,
                        "declined",
                        false,
                        unread,
                        declined_at
                            .clone()
                            .or_else(|| revoked_at.clone())
                            .unwrap_or_else(|| created_at.clone()),
                        format!("{target} declined access to \"{resource}\""),
                    )
                } else if acceptance_state == "accepted"
                    && !pending
                    && accepted_at.is_some()
                    && revoked_at.is_none()
                    && !expired
                {
                    if verified_at.is_some() {
                        (
                            format!("share_confirm:grant:{id}"),
                            "approved",
                            false,
                            false,
                            verified_at.clone().unwrap_or_else(|| created_at.clone()),
                            format!("Confirmed safety code for {target}"),
                        )
                    } else {
                        let item_id = format!("share_confirm:grant:{id}:accepted");
                        let unread = !read_ids.contains(&item_id);
                        (
                            item_id,
                            "accepted",
                            false,
                            unread,
                            accepted_at.clone().unwrap_or_else(|| created_at.clone()),
                            format!("{target} accepted access to \"{resource}\""),
                        )
                    }
                } else {
                    continue;
                };

                let grant_row = json!({
                    "id": id,
                    "ownerUserId": owner_user_id,
                    "ownerUsername": owner,
                    "targetUserId": target_user_id,
                    "targetUsername": target,
                    "deviceId": device_id,
                    "deviceName": dev_name,
                    "scope": scope,
                    "threadId": thread_id,
                    "threadTitle": thread_title,
                    "workspaceId": workspace_id,
                    "workspaceLabel": workspace_label,
                    "workspaceScope": workspace_scope,
                    "workspaceIds": serde_json::from_str::<Vec<String>>(&workspace_ids).unwrap_or_default(),
                    "label": label,
                    "threadAccess": thread_access,
                    "workspaceAccess": workspace_access,
                    "canCreateThreads": can_create_threads,
                    "createdAt": created_at,
                    "revokedAt": revoked_at,
                    "expiresAt": expires_at,
                    "pending": pending,
                    "verifiedAt": verified_at,
                    "acceptanceState": acceptance_state,
                    "acceptedAt": accepted_at,
                    "declinedAt": declined_at,
                    "deviceConnected": false,
                });

                items.push(SiteInboxItemDto {
                    id: item_id,
                    kind: "share_confirm".to_string(),
                    status: status.to_string(),
                    actionable,
                    unread,
                    created_at,
                    updated_at,
                    title,
                    summary: format!("{scope} \"{resource}\" on {dev_name} · {access}"),
                    actor_username: Some(target.clone()),
                    org_id: None,
                    org_name: None,
                    device_id: Some(device_id.clone()),
                    device_name: Some(dev_name),
                    resource_label: Some(resource),
                    scope: Some(scope),
                    access_summary: Some(access),
                    payload: json!({
                        "shareKind": "grant",
                        "shareId": id,
                        "recipientUserId": target_user_id,
                        "recipientUsername": target,
                        "recipientHasAccountKey": recipient_key_id.is_some(),
                        "recipientAccountKeyId": recipient_key_id,
                        "recipientAccountPublicKey": recipient_public_key,
                        "row": grant_row,
                    }),
                });
            }
        }
    }
}

fn collect_org_invites(
    conn: &Connection,
    user_id: &str,
    now: &str,
    read_ids: &HashSet<String>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    let Ok(mut stmt) = conn.prepare(
        "SELECT i.id,i.org_id,i.role,i.status,inv.username,i.created_at,i.accepted_at,i.approved_at,i.expires_at
         FROM relay_org_invitations i
         LEFT JOIN relay_users inv ON inv.id=i.invited_by_user_id
         WHERE i.invited_user_id=?1
         ORDER BY i.created_at DESC LIMIT 100",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, String>(8)?,
        ))
    }) else {
        return;
    };
    for row in rows.flatten() {
        let (id, org_id, role, raw_status, by, created_at, accepted_at, approved_at, expires_at) =
            row;
        let Some(org) = orgs::load_org(conn, &org_id) else {
            continue;
        };
        let expired =
            matches!(raw_status.as_str(), "sent" | "accepted") && expires_at.as_str() <= now;
        let item_id = format!("org_invite:{id}");

        let (status, actionable, unread, updated_at, admins, roster_pin) =
            if raw_status == "sent" && !expired && org.writable().is_ok() {
                let Ok((admins, pin)) = orgs::roster_admins(conn, &org) else {
                    continue;
                };
                ("pending", true, true, created_at.clone(), admins, pin)
            } else if raw_status == "accepted" && !expired && org.writable().is_ok() {
                let (admins, pin) =
                    orgs::roster_admins(conn, &org).unwrap_or_else(|_| (json!([]), Value::Null));
                (
                    "accepted_waiting_approval",
                    false,
                    false,
                    accepted_at.clone().unwrap_or_else(|| created_at.clone()),
                    admins,
                    pin,
                )
            } else if raw_status == "approved" {
                let unread = !read_ids.contains(&item_id);
                (
                    "approved",
                    false,
                    unread,
                    approved_at
                        .clone()
                        .or_else(|| accepted_at.clone())
                        .unwrap_or_else(|| created_at.clone()),
                    json!([]),
                    Value::Null,
                )
            } else if raw_status == "declined" {
                (
                    "declined",
                    false,
                    false,
                    accepted_at.clone().unwrap_or_else(|| created_at.clone()),
                    json!([]),
                    Value::Null,
                )
            } else if raw_status == "cancelled" {
                let unread = !read_ids.contains(&item_id);
                (
                    "cancelled",
                    false,
                    unread,
                    created_at.clone(),
                    json!([]),
                    Value::Null,
                )
            } else {
                continue;
            };

        let title = match by.as_deref() {
            Some(actor) => format!("{actor} invited you to join \"{}\"", org.name),
            None => format!("Invitation to join \"{}\"", org.name),
        };
        items.push(SiteInboxItemDto {
            id: item_id,
            kind: "org_invite".to_string(),
            status: status.to_string(),
            actionable,
            unread,
            created_at,
            updated_at,
            title,
            summary: format!("Role: {role}"),
            actor_username: by.clone(),
            org_id: Some(org.id.clone()),
            org_name: Some(org.name.clone()),
            device_id: None,
            device_name: None,
            resource_label: Some(org.name.clone()),
            scope: Some("org".to_string()),
            access_summary: Some(role.clone()),
            payload: json!({
                "id": id,
                "orgId": org.id,
                "orgName": org.name,
                "role": role,
                "status": raw_status,
                "invitedByUsername": by,
                "expiresAt": expires_at,
                "requireSafetyCode": org.require_code,
                "admins": admins,
                "rosterPin": roster_pin,
            }),
        });
    }
}

fn collect_org_invite_approvals(
    conn: &Connection,
    user_id: &str,
    now: &str,
    items: &mut Vec<SiteInboxItemDto>,
) {
    let Ok(mut stmt) = conn.prepare(
        "SELECT i.id,i.org_id,o.name,o.require_safety_code,i.role,i.status,
                i.invited_user_id,u.username,i.created_at,i.accepted_at,i.approved_at,i.expires_at,
                v.account_key_id,v.account_public_key
         FROM relay_org_invitations i
         JOIN relay_orgs o ON o.id=i.org_id
         JOIN relay_org_members am ON am.org_id=i.org_id AND am.user_id=?1
           AND am.role='admin' AND am.removed_at IS NULL
         LEFT JOIN relay_users u ON u.id=i.invited_user_id
         LEFT JOIN relay_account_vaults v ON v.user_id=i.invited_user_id
         WHERE i.status IN ('accepted','approved')
           AND o.disabled_at IS NULL AND o.closed_at IS NULL AND o.roster_revision>0
         ORDER BY COALESCE(i.approved_at,i.accepted_at,i.created_at) DESC LIMIT 100",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)? == 1,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, Option<String>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, Option<String>>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, Option<String>>(12)?,
            row.get::<_, Option<String>>(13)?,
        ))
    }) else {
        return;
    };
    for row in rows.flatten() {
        let (
            id,
            org_id,
            org_name,
            require_code,
            role,
            raw_status,
            invited_user_id,
            invited_username,
            created_at,
            accepted_at,
            approved_at,
            expires_at,
            key_id,
            public_key,
        ) = row;
        let (status, actionable, updated_at) = if raw_status == "accepted" {
            if expires_at.as_str() <= now || invited_user_id.is_none() {
                continue;
            }
            (
                "pending",
                true,
                accepted_at.clone().unwrap_or_else(|| created_at.clone()),
            )
        } else {
            (
                "approved",
                false,
                approved_at
                    .clone()
                    .or_else(|| accepted_at.clone())
                    .unwrap_or_else(|| created_at.clone()),
            )
        };
        let invitee = invited_username
            .clone()
            .unwrap_or_else(|| "unknown".to_string());
        items.push(SiteInboxItemDto {
            id: format!("org_invite_approve:{id}"),
            kind: "org_invite_approve".to_string(),
            status: status.to_string(),
            actionable,
            unread: actionable,
            created_at,
            updated_at,
            title: format!("Approve {invitee} to join \"{org_name}\""),
            summary: format!("Role: {role}"),
            actor_username: Some(invitee.clone()),
            org_id: Some(org_id.clone()),
            org_name: Some(org_name.clone()),
            device_id: None,
            device_name: None,
            resource_label: Some(org_name.clone()),
            scope: Some("org".to_string()),
            access_summary: Some(role.clone()),
            payload: json!({
                "invitationId": id,
                "orgId": org_id,
                "orgName": org_name,
                "role": role,
                "invitedUserId": invited_user_id,
                "invitedUsername": invitee,
                "acceptedAt": accepted_at,
                "requireSafetyCode": require_code,
                "accountKeyId": key_id,
                "accountPublicKey": public_key,
            }),
        });
    }
}

fn collect_org_genesis(conn: &Connection, user_id: &str, items: &mut Vec<SiteInboxItemDto>) {
    let Ok(mut stmt) = conn.prepare(
        "SELECT o.id,u.username
         FROM relay_orgs o
         LEFT JOIN relay_users u ON u.id=o.created_by_user_id
         WHERE o.first_admin_user_id=?1 AND o.disabled_at IS NULL AND o.closed_at IS NULL
         ORDER BY o.created_at DESC LIMIT 50",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
    }) else {
        return;
    };
    for (org_id, creator) in rows.flatten() {
        let Some(org) = orgs::load_org(conn, &org_id) else {
            continue;
        };
        let (status, actionable, updated_at) =
            if org.revision == 0 && org.first_admin_declined_at.is_none() {
                ("pending", true, org.created_at.clone())
            } else if let Some(declined_at) = org.first_admin_declined_at.clone() {
                ("declined", false, declined_at)
            } else {
                // Already signed genesis by this user; keep in history as read.
                let genesis_at: Option<String> = conn
                    .query_row(
                        "SELECT created_at FROM relay_org_rosters WHERE org_id=?1 AND revision=1",
                        [&org.id],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten();
                (
                    "accepted",
                    false,
                    genesis_at.unwrap_or_else(|| org.created_at.clone()),
                )
            };
        let mut org_summary = orgs::org_json(
            conn,
            &org,
            if org.revision > 0 {
                Some("admin")
            } else {
                None
            },
        );
        org_summary["namedFirstAdmin"] =
            json!(org.revision == 0 && org.first_admin_declined_at.is_none());
        items.push(SiteInboxItemDto {
            id: format!("org_genesis:{}", org.id),
            kind: "org_genesis".to_string(),
            status: status.to_string(),
            actionable,
            unread: actionable,
            created_at: org.created_at.clone(),
            updated_at,
            title: format!("Sign first admin roster for \"{}\"", org.name),
            summary: "You were named the first admin of this organization".to_string(),
            actor_username: creator,
            org_id: Some(org.id.clone()),
            org_name: Some(org.name.clone()),
            device_id: None,
            device_name: None,
            resource_label: Some(org.name.clone()),
            scope: Some("org".to_string()),
            access_summary: Some("admin".to_string()),
            payload: json!({
                "org": org_summary,
            }),
        });
    }
}

fn collect_org_admin_invites(
    conn: &Connection,
    user_id: &str,
    now: &str,
    read_ids: &HashSet<String>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    // Incoming admin promotion invitations for this member.
    if let Ok(mut stmt) = conn.prepare(
        "SELECT a.id,a.org_id,o.name,a.invited_by_user_id,inv.username,
                a.roster_revision,a.roster_hash,a.status,a.created_at,a.responded_at,a.expires_at,
                (o.disabled_at IS NULL AND o.closed_at IS NULL AND o.roster_revision>0
                 AND o.forked_at_revision IS NULL AND m.user_id IS NOT NULL) AS org_live,
                o.roster_revision
         FROM relay_org_admin_invitations a
         JOIN relay_orgs o ON o.id=a.org_id
         LEFT JOIN relay_org_members m ON m.org_id=a.org_id AND m.user_id=?1 AND m.removed_at IS NULL
         LEFT JOIN relay_users inv ON inv.id=a.invited_by_user_id
         WHERE a.target_user_id=?1
         ORDER BY a.created_at DESC LIMIT 100",
    ) {
        if let Ok(rows) = stmt.query_map([user_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, i64>(11)? != 0,
                row.get::<_, i64>(12)?,
            ))
        }) {
            for row in rows.flatten() {
                let (
                    id,
                    org_id,
                    org_name,
                    invited_by_user_id,
                    invited_by,
                    roster_revision,
                    roster_hash,
                    raw_status,
                    created_at,
                    responded_at,
                    expires_at,
                    org_live,
                    head_revision,
                ) = row;
                let expired = raw_status == "pending" && expires_at.as_str() <= now;
                // A pre-signed revision only commits directly after the head
                // it was signed against; once the roster moved, accepting
                // would fail with `roster_changed`, so it is history.
                let current = roster_revision == head_revision + 1;
                let item_id = format!("org_admin_invite:{id}");
                let (status, actionable, unread, updated_at) =
                    if raw_status == "pending" && !expired && org_live && current {
                        ("pending", true, true, created_at.clone())
                    } else if raw_status == "pending" {
                        ("expired", false, false, created_at.clone())
                    } else if raw_status == "accepted" || raw_status == "declined" {
                        (
                            raw_status.as_str(),
                            false,
                            false,
                            responded_at.clone().unwrap_or_else(|| created_at.clone()),
                        )
                    } else if raw_status == "cancelled" {
                        let unread = !read_ids.contains(&item_id);
                        (
                            "cancelled",
                            false,
                            unread,
                            responded_at.clone().unwrap_or_else(|| created_at.clone()),
                        )
                    } else {
                        continue;
                    };
                let actor = invited_by.clone().unwrap_or_else(|| "An admin".to_string());
                items.push(SiteInboxItemDto {
                    id: item_id,
                    kind: "org_admin_invite".to_string(),
                    status: status.to_string(),
                    actionable,
                    unread,
                    created_at,
                    updated_at,
                    title: format!("{actor} invited you to become an admin of \"{org_name}\""),
                    summary: format!("Roster revision #{roster_revision}"),
                    actor_username: invited_by.clone(),
                    org_id: Some(org_id.clone()),
                    org_name: Some(org_name.clone()),
                    device_id: None,
                    device_name: None,
                    resource_label: Some(org_name.clone()),
                    scope: Some("org".to_string()),
                    access_summary: Some("admin".to_string()),
                    payload: json!({
                        "direction": "incoming",
                        "invitationId": id,
                        "orgId": org_id,
                        "orgName": org_name,
                        "invitedByUserId": invited_by_user_id,
                        "invitedByUsername": invited_by,
                        "rosterRevision": roster_revision,
                        "rosterHash": roster_hash,
                        "expiresAt": expires_at,
                    }),
                });
            }
        }
    }

    // Outgoing admin invitation outcomes for the inviting admin (informational history).
    if let Ok(mut stmt) = conn.prepare(
        "SELECT a.id,a.org_id,o.name,a.target_user_id,u.username,
                a.roster_revision,a.status,a.created_at,a.responded_at
         FROM relay_org_admin_invitations a
         JOIN relay_orgs o ON o.id=a.org_id
         JOIN relay_users u ON u.id=a.target_user_id
         WHERE a.invited_by_user_id=?1 AND a.status IN ('accepted','declined')
         ORDER BY COALESCE(a.responded_at,a.created_at) DESC LIMIT 50",
    ) {
        if let Ok(rows) = stmt.query_map([user_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        }) {
            for (
                id,
                org_id,
                org_name,
                target_user_id,
                target_username,
                roster_revision,
                status,
                created_at,
                responded_at,
            ) in rows.flatten()
            {
                let item_id = format!("org_admin_invite_outcome:{id}");
                let unread = !read_ids.contains(&item_id);
                let title = if status == "accepted" {
                    format!("{target_username} accepted your admin invitation for \"{org_name}\"")
                } else {
                    format!("{target_username} declined your admin invitation for \"{org_name}\"")
                };
                items.push(SiteInboxItemDto {
                    id: item_id,
                    kind: "org_admin_invite".to_string(),
                    status,
                    actionable: false,
                    unread,
                    created_at: created_at.clone(),
                    updated_at: responded_at.unwrap_or(created_at),
                    title,
                    summary: format!("Roster revision #{roster_revision}"),
                    actor_username: Some(target_username.clone()),
                    org_id: Some(org_id.clone()),
                    org_name: Some(org_name.clone()),
                    device_id: None,
                    device_name: None,
                    resource_label: Some(org_name.clone()),
                    scope: Some("org".to_string()),
                    access_summary: Some("admin".to_string()),
                    payload: json!({
                        "direction": "outgoing",
                        "invitationId": id,
                        "orgId": org_id,
                        "orgName": org_name,
                        "targetUserId": target_user_id,
                        "targetUsername": target_username,
                        "rosterRevision": roster_revision,
                    }),
                });
            }
        }
    }
}

fn collect_sandbox_invites(conn: &Connection, user_id: &str, items: &mut Vec<SiteInboxItemDto>) {
    for s in sandboxes::inbox_sandbox_assignments(conn, user_id) {
        let pending = s.deleted_at.is_none()
            && !s.enrolled
            && !matches!(s.provider_state.as_str(), "closed" | "deleted");
        let (status, actionable) = if pending {
            ("pending", true)
        } else if s.enrolled && s.deleted_at.is_none() {
            ("accepted", false)
        } else {
            ("declined", false)
        };
        let title = format!("Sandbox \"{}\" assigned in \"{}\"", s.name, s.org_name);
        items.push(SiteInboxItemDto {
            id: format!("sandbox_invite:{}:{}", s.sandbox_id, s.record_revision),
            kind: "sandbox_invite".to_string(),
            status: status.to_string(),
            actionable,
            unread: actionable,
            created_at: s.created_at,
            updated_at: s.deleted_at.unwrap_or(s.updated_at),
            title,
            summary: if pending {
                "Finish setup to enroll this sandbox device".to_string()
            } else if s.enrolled {
                "Sandbox enrolled".to_string()
            } else {
                "Sandbox closed".to_string()
            },
            actor_username: s.actor_username,
            org_id: Some(s.org_id.clone()),
            org_name: Some(s.org_name.clone()),
            device_id: Some(s.device_id.clone()),
            device_name: Some(s.name.clone()),
            resource_label: Some(s.name.clone()),
            scope: Some("sandbox".to_string()),
            access_summary: Some(s.provider_state.clone()),
            payload: json!({
                "sandboxId": s.sandbox_id,
                "orgId": s.org_id,
                "orgName": s.org_name,
                "deviceId": s.device_id,
                "name": s.name,
                "provider": s.provider,
                "providerState": s.provider_state,
                "provisionerDeviceId": s.provisioner_device_id,
                "recordRevision": s.record_revision,
                "enrolled": s.enrolled,
                "online": false,
                "provisionerOnline": false,
            }),
        });
    }
}

fn collect_project_approvals(
    conn: &Connection,
    user_id: &str,
    decisions: &HashMap<String, (String, String)>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    for c in org_access::owner_approval_candidates(conn, user_id) {
        let item_id = format!(
            "project_approval:{}:{}",
            c.attachment_id, c.certificate_hash
        );
        let (status, actionable, updated_at) = if let Some(approved_at) = c.approved_at.clone() {
            ("approved", false, approved_at)
        } else if let Some((decision, at)) = decisions.get(&item_id) {
            (decision.as_str(), false, at.clone())
        } else {
            ("pending", true, c.added_at.clone())
        };
        let access =
            access_summary_text(&c.thread_access, &c.workspace_access, c.can_create_threads);
        let resource = match c.workspace_label.as_deref() {
            Some(ws) if !ws.trim().is_empty() && c.scope == "workspace" => {
                format!("{} ({ws})", c.project_name)
            }
            _ => c.project_name.clone(),
        };
        items.push(SiteInboxItemDto {
            id: item_id,
            kind: "project_approval".to_string(),
            status: status.to_string(),
            actionable,
            unread: actionable,
            created_at: c.added_at,
            updated_at,
            title: format!(
                "Approve {} for project \"{}\"",
                c.member_username, c.project_name
            ),
            summary: format!("On {} · {} ({access})", c.device_name, c.role),
            actor_username: Some(c.member_username.clone()),
            org_id: Some(c.org_id.clone()),
            org_name: Some(c.org_name.clone()),
            device_id: Some(c.device_id.clone()),
            device_name: Some(c.device_name.clone()),
            resource_label: Some(resource),
            scope: Some(c.scope.clone()),
            access_summary: Some(access),
            payload: json!({
                "attachmentId": c.attachment_id,
                "orgId": c.org_id,
                "orgName": c.org_name,
                "projectId": c.project_id,
                "projectName": c.project_name,
                "deviceId": c.device_id,
                "deviceName": c.device_name,
                "scope": c.scope,
                "workspaceId": c.workspace_id,
                "workspaceLabel": c.workspace_label,
                "memberUserId": c.member_user_id,
                "memberUsername": c.member_username,
                "role": c.role,
                "threadAccess": c.thread_access,
                "workspaceAccess": c.workspace_access,
                "canCreateThreads": c.can_create_threads,
                "certificateHash": c.certificate_hash,
                "certificate": c.certificate,
            }),
        });
    }
}

/// The member's side of a declined project approval: an informational item,
/// unread until read. It goes away if the owner approves that certificate
/// after all.
fn collect_project_approval_declines(
    conn: &Connection,
    user_id: &str,
    read_ids: &HashSet<String>,
    items: &mut Vec<SiteInboxItemDto>,
) {
    let Ok(mut stmt) = conn.prepare(
        "SELECT n.attachment_id,n.certificate_hash,ou.username,n.org_id,n.org_name,n.project_id,
                n.project_name,n.device_id,n.device_name,n.scope,n.workspace_label,n.role,n.declined_at
         FROM relay_project_approval_declines n
         JOIN relay_users ou ON ou.id=n.owner_user_id
         WHERE n.member_user_id=?1 AND NOT EXISTS (
           SELECT 1 FROM relay_project_approvals ap
           WHERE ap.attachment_id=n.attachment_id AND ap.certificate_hash=n.certificate_hash)
         ORDER BY n.declined_at DESC LIMIT 50",
    ) else {
        return;
    };
    let Ok(rows) = stmt.query_map([user_id], |row| {
        Ok((
            [
                row.get::<_, String>(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
            ],
            row.get::<_, Option<String>>(10)?,
            row.get::<_, String>(11)?,
            row.get::<_, String>(12)?,
        ))
    }) else {
        return;
    };
    for (fields, workspace_label, role, declined_at) in rows.flatten() {
        let [attachment_id, certificate_hash, owner, org_id, org_name, project_id, project_name, device_id, device_name, scope] =
            fields;
        let item_id = format!("project_approval_declined:{attachment_id}:{certificate_hash}");
        let resource = match workspace_label.as_deref() {
            Some(ws) if !ws.trim().is_empty() && scope == "workspace" => {
                format!("{project_name} ({ws})")
            }
            _ => project_name.clone(),
        };
        items.push(SiteInboxItemDto {
            unread: !read_ids.contains(&item_id),
            id: item_id,
            kind: "project_approval".to_string(),
            status: "declined".to_string(),
            actionable: false,
            created_at: declined_at.clone(),
            updated_at: declined_at,
            title: format!(
                "{owner} did not approve you using {device_name} through project \"{project_name}\""
            ),
            summary: format!("Role: {role}"),
            actor_username: Some(owner.clone()),
            org_id: Some(org_id.clone()),
            org_name: Some(org_name.clone()),
            device_id: Some(device_id.clone()),
            device_name: Some(device_name.clone()),
            resource_label: Some(resource),
            scope: Some(scope.clone()),
            access_summary: None,
            payload: json!({
                "direction": "incoming",
                "attachmentId": attachment_id,
                "orgId": org_id,
                "orgName": org_name,
                "projectId": project_id,
                "projectName": project_name,
                "deviceId": device_id,
                "deviceName": device_name,
                "scope": scope,
                "workspaceLabel": workspace_label,
                "ownerUsername": owner,
                "role": role,
            }),
        });
    }
}

async fn mark_device_presence(state: &AppState, items: &mut [SiteInboxItemDto]) {
    let sockets = state.sockets.read().await;
    for item in items {
        if item.kind == "share_confirm" {
            if let Some(dev_id) = item.device_id.as_deref() {
                let connected = sockets.contains_key(dev_id);
                if let Some(row) = item.payload.get_mut("row").and_then(Value::as_object_mut) {
                    row.insert("deviceConnected".to_string(), json!(connected));
                }
            }
        } else if item.kind == "sandbox_offer" {
            sandbox_offers::mark_presence(&sockets, item);
        } else if item.kind == "sandbox_invite" {
            let online = item
                .device_id
                .as_deref()
                .is_some_and(|id| sockets.contains_key(id));
            let prov_online = item
                .payload
                .get("provisionerDeviceId")
                .and_then(Value::as_str)
                .is_some_and(|id| sockets.contains_key(id));
            if let Some(obj) = item.payload.as_object_mut() {
                obj.insert("online".to_string(), json!(online));
                obj.insert("provisionerOnline".to_string(), json!(prov_online));
            }
        }
    }
}

async fn get_inbox(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let mut items = {
        let conn = state.store.conn.lock().await;
        let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
        else {
            return unauthorized();
        };
        collect_items(&conn, &user.id)
    };
    mark_device_presence(&state, &mut items).await;
    let actionable_count = items.iter().filter(|i| i.actionable).count();
    let unread_count = items.iter().filter(|i| i.unread).count();
    Json(json!({
        "unreadCount": unread_count,
        "actionableCount": actionable_count,
        "items": items,
    }))
    .into_response()
}

async fn mark_read(
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
    bytes: Bytes,
) -> Response {
    let input: MarkReadInput = if bytes.is_empty() {
        MarkReadInput::default()
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(parsed) => parsed,
            Err(error) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiError::new(
                        "bad_request",
                        format!("Invalid request: {error}"),
                    )),
                )
                    .into_response();
            }
        }
    };
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let current = collect_items(&conn, &user.id);
    let filter: Option<HashSet<String>> = input
        .item_ids
        .filter(|ids| !ids.is_empty())
        .map(|ids| ids.into_iter().collect());
    let now = now_rfc3339();
    let mut marked = 0usize;
    for item in &current {
        // NEVER mark actionable items as read; they remain unread until acted on.
        if item.actionable || !item.unread {
            continue;
        }
        if let Some(ref allowed) = filter {
            if !allowed.contains(&item.id) {
                continue;
            }
        }
        if conn
            .execute(
                "INSERT OR IGNORE INTO relay_site_inbox_reads(user_id,item_id,read_at) VALUES (?1,?2,?3)",
                params![user.id, item.id, now],
            )
            .is_ok()
        {
            marked += 1;
        }
    }
    let after = collect_items(&conn, &user.id);
    let actionable_count = after.iter().filter(|i| i.actionable).count();
    let unread_count = after.iter().filter(|i| i.unread).count();
    Json(json!({
        "ok": true,
        "markedRead": marked,
        "unreadCount": unread_count,
        "actionableCount": actionable_count,
    }))
    .into_response()
}

async fn decline_project_approval(
    Path((attachment_id, certificate_hash)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let conn = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&conn, &state.store.session_secret, &headers, &query)
    else {
        return unauthorized();
    };
    let owned: bool = conn
        .query_row(
            "SELECT EXISTS(
               SELECT 1 FROM relay_project_attachments
               WHERE id=?1 AND owner_user_id=?2 AND revoked_at IS NULL
             )",
            params![attachment_id, user.id],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !owned {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiError::new("not_found", "Project attachment not found")),
        )
            .into_response();
    }
    if certificate_hash.is_empty()
        || certificate_hash.len() > 128
        || certificate_hash.chars().any(char::is_control)
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiError::new("bad_request", "Invalid certificate hash")),
        )
            .into_response();
    }
    let item_id = format!("project_approval:{attachment_id}:{certificate_hash}");
    let now = now_rfc3339();
    if conn
        .execute(
            "INSERT INTO relay_site_inbox_decisions(user_id,item_id,status,updated_at)
             VALUES (?1,?2,'declined',?3)
             ON CONFLICT(user_id,item_id) DO UPDATE SET status='declined',updated_at=excluded.updated_at",
            params![user.id, item_id, now],
        )
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    // Tell the member, unless this certificate is no longer waiting (an
    // approval of it exists, or it is not the member's current one).
    if let Some(c) = org_access::owner_approval_candidates(&conn, &user.id)
        .into_iter()
        .find(|c| {
            c.attachment_id == attachment_id
                && c.certificate_hash == certificate_hash
                && c.approved_at.is_none()
        })
    {
        let _ = conn.execute(
            "INSERT INTO relay_project_approval_declines(attachment_id,certificate_hash,member_user_id,owner_user_id,
               org_id,org_name,project_id,project_name,device_id,device_name,scope,workspace_label,role,declined_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
             ON CONFLICT(attachment_id,certificate_hash) DO NOTHING",
            params![
                c.attachment_id,
                c.certificate_hash,
                c.member_user_id,
                user.id,
                c.org_id,
                c.org_name,
                c.project_id,
                c.project_name,
                c.device_id,
                c.device_name,
                c.scope,
                c.workspace_label,
                c.role,
                now
            ],
        );
    }
    security::audit(
        &conn,
        Some(&user.id),
        "project.approval_declined",
        Some(&attachment_id),
    );
    Json(json!({
        "ok": true,
        "id": item_id,
        "status": "declined",
        "updatedAt": now,
    }))
    .into_response()
}

#[cfg(test)]
#[path = "site_inbox_tests.rs"]
mod tests;
