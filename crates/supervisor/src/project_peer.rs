//! Project messaging (docs/orgs-and-projects.md, "Project messaging"): passive
//! inbox messages between threads on devices of different accounts in one
//! project, or in two projects an admin linked with a channel.
//!
//! Receiving: the tunnel hands a `relay.request` carrying the relay's
//! `projectPeer` object to [`forward`], never to the router, so none of the
//! same-owner `/api/peer/*` rules or exemptions apply. A bound device verifies
//! every record of the sender itself (§5.6 of the design); an unbound one has
//! no records and takes the relay's word. Only three routes exist: the key
//! handshake, the thread list and `send`, which stores one inbox message.
//!
//! Sending: [`threads`] and [`send`] back `pockymoe project threads` and
//! `pockymoe thread send project:DEVICE/THREAD`.
use crate::{
    owner_trust::{self, DeviceCertificate, PinnedAccount},
    peer_link,
    projects::{self, MessagingView},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64},
    Engine,
};
use p256::ecdsa::{signature::Verifier, Signature, VerifyingKey};
use pockymoe_protocol::org::{
    self, Attachment, AttachmentScope, MembershipCertificate, ProjectSender,
};
use pockymoe_runtime::{
    interaction::{AgentRequester, ProjectOrigin, RemoteSender, SendInput},
    Supervisor,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) const PREFIX: &str = "/api/project-peer/";
const KEY: &str = "/api/project-peer/transport/key";
const THREADS: &str = "/api/project-peer/threads";
const SEND: &str = "/api/project-peer/send";
const DOMAIN: &str = "pockymoe-project-peer-request-v1";
/// Passive kinds only: a task asks for work, which another person's thread
/// does not take from project messaging.
const KINDS: [&str; 3] = ["status", "result", "question"];
const MAX_TEXT: usize = 16 * 1024;
const MAX_THREADS: usize = 200;
const PER_MINUTE: usize = 30;
const PER_HOUR: usize = 300;

/// What the sender's identity signs: the request's AAD and ciphertext, under
/// a domain of its own so a same-owner peer signature never counts here.
pub(crate) fn signing_input(device: &str, aad: &str, sealed: &[u8]) -> String {
    format!("{DOMAIN}\n{device}\n{aad}\n{}", owner_trust::hash(sealed))
}

// ---------------------------------------------------------------------------
// The relay's caller identity

/// One of the receiving device's attachments the relay says the request may
/// reach. Only an unbound device relies on it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayTarget {
    pub project_id: String,
    #[serde(default)]
    pub attachment_id: String,
    pub scope: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

/// Built only by the tunnel from the relay's `projectPeer` object.
#[derive(Clone, Debug)]
pub(crate) struct ProjectPeerCaller {
    pub device_id: String,
    pub device_name: String,
    pub user_id: String,
    pub owner_username: String,
    pub org_id: String,
    pub from_project_id: String,
    pub targets: Vec<RelayTarget>,
}

pub(crate) fn caller(value: &Value) -> Option<ProjectPeerCaller> {
    let text = |key: &str| {
        value[key]
            .as_str()
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    Some(ProjectPeerCaller {
        device_id: text("deviceId")?,
        device_name: value["deviceName"].as_str()?.into(),
        user_id: text("userId")?,
        owner_username: text("ownerUsername")?,
        org_id: text("orgId")?,
        from_project_id: text("fromProjectId")?,
        targets: serde_json::from_value(value["targets"].clone()).ok()?,
    })
}

// ---------------------------------------------------------------------------
// Receiving

/// A refusal, answered as `{code, message}`.
struct Refusal {
    status: u16,
    code: &'static str,
    message: String,
}

fn refuse(status: u16, code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal {
        status,
        code,
        message: message.into(),
    }
}

fn refused(code: &'static str, message: impl Into<String>) -> Refusal {
    refuse(403, code, message)
}

fn reply(status: u16, body: Value) -> Value {
    json!({"statusCode": status, "headers": {"content-type": "application/json", "cache-control": "no-store"}, "body": body.to_string()})
}

impl Refusal {
    fn value(&self) -> Value {
        reply(
            self.status,
            json!({"code": self.code, "message": self.message}),
        )
    }
}

/// Who sent a request and where it may reach on this device, after the checks.
struct Sender {
    origin: ProjectOrigin,
    /// The receiving projects and the workspaces they cover here (`None`:
    /// the whole device).
    reach: Vec<(String, Option<String>)>,
}

impl Sender {
    fn covers(&self, workspace: &str) -> Option<&str> {
        self.reach
            .iter()
            .find(|(_, w)| w.as_deref().is_none_or(|w| w == workspace))
            .map(|(p, _)| p.as_str())
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn scope_of(a: &Attachment) -> Option<String> {
    match a.scope {
        AttachmentScope::Device => None,
        AttachmentScope::Workspace => a.workspace_id.clone(),
    }
}

fn org_refusal(error: org::OrgError) -> Refusal {
    refused(
        "project_peer_refused",
        format!("The sender's project records do not verify here: {error}"),
    )
}

/// §5.6 on a bound device: every record verified against what this device
/// holds; the relay's claims count for nothing.
fn verify_sender(
    state: &Supervisor,
    caller: &ProjectPeerCaller,
    headers: &Value,
    aad: &str,
    sealed: &[u8],
    proof: &Value,
) -> Result<Sender, Refusal> {
    if proof.is_null() {
        return Err(refused(
            "project_peer_proof_required",
            "This device is bound to an account key and accepts project messages only from bound devices that prove their membership.",
        ));
    }
    let parse = |key: &str| proof[key].clone();
    let certificate: DeviceCertificate =
        serde_json::from_value(parse("certificate")).map_err(|_| {
            refused(
                "project_peer_refused",
                "The sender's device certificate is malformed.",
            )
        })?;
    let attachment: Attachment =
        org::parse(&parse("attachment").to_string()).map_err(org_refusal)?;
    let membership: MembershipCertificate =
        org::parse(&parse("membership").to_string()).map_err(org_refusal)?;
    if headers["x-rcd-peer-device"].as_str() != Some(caller.device_id.as_str())
        || certificate.device_id != caller.device_id
    {
        return Err(refused(
            "project_peer_refused",
            "The request names another device than the one the relay forwarded it from.",
        ));
    }
    let now = now_ms();
    let view: MessagingView = state
        .db
        .with(|c| projects::messaging_view(c, now))
        .ok()
        .flatten()
        .ok_or_else(|| {
            refused(
                "project_peer_not_attached",
                "This device has no live project attachment.",
            )
        })?;
    if view.chain.org_id() != attachment.org_id {
        return Err(org_refusal(org::OrgError::OrgMismatch));
    }
    let key = org::verify_project_sender(
        &view.chain,
        &view.revocations,
        &ProjectSender {
            attachment: &attachment,
            membership: &membership,
        },
        &caller.device_id,
        now,
    )
    .map_err(org_refusal)?;
    owner_trust::verify_device_under(
        &PinnedAccount {
            account_key_id: key.account_key_id.clone(),
            account_public_key: key.account_public_key.clone(),
        },
        &certificate,
        &caller.device_id,
        &certificate.identity_key,
    )
    .map_err(|_| {
        refused(
            "project_peer_refused",
            "The sender's device certificate is not signed by its member key.",
        )
    })?;
    let signed = (|| -> Result<()> {
        VerifyingKey::from_sec1_bytes(&B64.decode(&certificate.identity_key)?)?.verify(
            signing_input(&caller.device_id, aad, sealed).as_bytes(),
            &Signature::from_slice(
                &B64.decode(headers["x-rcd-peer-signature"].as_str().unwrap_or(""))?,
            )?,
        )?;
        Ok(())
    })();
    if signed.is_err() {
        return Err(refused(
            "project_peer_refused",
            "The request is not signed by the sender's device.",
        ));
    }
    let from = attachment.project_id.clone();
    if from != caller.from_project_id {
        return Err(refused(
            "project_peer_refused",
            "The request names another sending project than its records.",
        ));
    }
    let mut no_route = None;
    let mut unapproved = false;
    let mut reach = Vec::new();
    for own in &view.attachments {
        match org::project_route(
            &view.chain,
            &view.revocations,
            &view.channels,
            &from,
            &own.project_id,
        ) {
            // "New members need my approval": such an attachment takes mail
            // only from a member of its own project whose exact certificate
            // the owner approved for it; over a channel it takes none.
            Ok(_)
                if own.require_approval
                    && !(own.project_id == from
                        && view.approvals.iter().any(|p| {
                            org::verify_approval(&view.owner, own, &membership, p).is_ok()
                        })) =>
            {
                unapproved = true
            }
            Ok(_) => reach.push((own.project_id.clone(), scope_of(own))),
            Err(error) => no_route = Some(error),
        }
    }
    if reach.is_empty() && unapproved {
        return Err(refused(
            "project_peer_approval_required",
            "This device's owner has not approved the sender for the attachment that would receive it.",
        ));
    }
    if reach.is_empty() {
        return Err(refused(
            "project_peer_no_channel",
            format!(
                "No project of this device accepts messages from the sender's project ({}).",
                no_route.map_or("no attachment".into(), |e| e.to_string())
            ),
        ));
    }
    Ok(Sender {
        origin: ProjectOrigin {
            org_id: attachment.org_id,
            project_id: from,
            user_id: membership.member.user_id,
            label: membership.member.label,
            verified: true,
        },
        reach,
    })
}

/// An unbound device keeps no records: the relay decides who may reach what.
fn relay_sender(caller: &ProjectPeerCaller) -> Sender {
    Sender {
        origin: ProjectOrigin {
            org_id: caller.org_id.clone(),
            project_id: caller.from_project_id.clone(),
            user_id: caller.user_id.clone(),
            label: caller.owner_username.clone(),
            verified: false,
        },
        reach: caller
            .targets
            .iter()
            .map(|t| {
                (
                    t.project_id.clone(),
                    (t.scope != "device").then(|| t.workspace_id.clone().unwrap_or_default()),
                )
            })
            .collect(),
    }
}

/// The receiving side of one project messaging request from the tunnel. The
/// answer is the relay payload (`statusCode`, `headers`, `body`), encrypted
/// for everything but the key handshake.
pub(crate) async fn forward(
    state: &Arc<Supervisor>,
    payload: Value,
    caller: ProjectPeerCaller,
) -> Value {
    let method = payload["method"].as_str().unwrap_or("");
    let full = payload["path"].as_str().unwrap_or("");
    let (path, query) = full.split_once('?').unwrap_or((full, ""));
    let key = method == "GET" && path == KEY;
    if !(key || (method == "POST" && matches!(path, THREADS | SEND) && query.is_empty()))
        || full.contains(['%', '\\', '#'])
    {
        return refused(
            "project_peer_forbidden",
            "Project messaging only lists threads and delivers inbox messages.",
        )
        .value();
    }
    // An isolated device answers nothing, not even the handshake.
    if state.ensure_peer_reaches_device().is_err() {
        return refused(
            "peer_access_disabled",
            "The target device is isolated: it accepts no requests from other devices.",
        )
        .value();
    }
    let transport = match crate::secure_transport::transport(state) {
        Ok(t) => t,
        Err(_) => return refuse(503, "unavailable", "Device encryption is unavailable").value(),
    };
    if key {
        let challenge = url::form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == "challenge")
            .map(|(_, v)| v.into_owned())
            .unwrap_or_default();
        if !(8..=128).contains(&challenge.len())
            || !challenge
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        {
            return refuse(400, "bad_request", "Invalid key challenge").value();
        }
        return match transport.descriptor(&challenge) {
            Ok(mut value) => {
                value["trust"] = owner_trust::hint(state).unwrap_or(Value::Null);
                value["certificate"] = json!(owner_trust::device_certificate(state).ok().flatten());
                value["projectProof"] = target_proof(state, &caller);
                reply(200, value)
            }
            Err(_) => refuse(503, "unavailable", "Device encryption is unavailable").value(),
        };
    }
    if !payload["headers"]["x-rcd-key"].is_string() {
        return refused(
            "project_peer_forbidden",
            "An encrypted request is required.",
        )
        .value();
    }
    if !transport.has_key(payload["headers"]["x-rcd-key"].as_str().unwrap_or("")) {
        return reply(
            409,
            json!({"code":"transport_reconnect_required","message":"The device reconnected. Retry this action to use its new encryption key."}),
        );
    }
    let Ok(opened) = transport.open(&payload) else {
        return reply(
            400,
            json!({"code":"transport_request_rejected","message":"Encrypted request is invalid, expired, or replayed. Reconnect to the device."}),
        );
    };
    let body: Value = opened.request["body"]
        .as_str()
        .and_then(|b| STANDARD.decode(b).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null);
    let answer = handle(state, &caller, &payload["headers"], &opened, path, &body)
        .await
        .unwrap_or_else(|refusal| refusal.value());
    opened
        .response(answer)
        .unwrap_or_else(|_| refuse(502, "unavailable", "Device response encryption failed").value())
}

async fn handle(
    state: &Arc<Supervisor>,
    caller: &ProjectPeerCaller,
    headers: &Value,
    opened: &crate::secure_transport::OpenedRequest,
    path: &str,
    body: &Value,
) -> Result<Value, Refusal> {
    if state.ensure_peer_reaches_device().is_err() {
        return Err(refused(
            "peer_access_disabled",
            "The target device is isolated: it accepts no requests from other devices.",
        ));
    }
    let sender = if owner_trust::bound(state) {
        verify_sender(
            state,
            caller,
            headers,
            &opened.aad,
            &opened.sealed,
            &body["proof"],
        )?
    } else {
        relay_sender(caller)
    };
    if body["fromProjectId"].as_str() != Some(sender.origin.project_id.as_str()) {
        return Err(refused(
            "project_peer_refused",
            "The request names another sending project than the relay routed.",
        ));
    }
    match path {
        THREADS => list(state, &sender),
        _ => deliver(state, caller, &sender, body),
    }
}

/// Open top-level threads in workspaces the sender may reach, newest first:
/// ID, title and workspace label only.
fn list(state: &Supervisor, sender: &Sender) -> Result<Value, Refusal> {
    let internal = |_| refuse(500, "internal", "Threads could not be listed");
    let workspaces = state.list_workspaces().map_err(internal)?;
    let mut threads = Vec::new();
    for workspace in workspaces.iter().filter(|w| !w.agent_isolated) {
        let Some(project) = sender.covers(&workspace.id) else {
            continue;
        };
        for thread in state
            .list_threads(Some(&workspace.id), false)
            .map_err(internal)?
        {
            if thread.closed_at.is_some() {
                continue;
            }
            threads.push((
                thread.updated_at.clone(),
                json!({
                    "threadId": thread.id,
                    "title": thread.title,
                    "workspaceId": workspace.id,
                    "workspaceLabel": workspace.label,
                    "projectId": project,
                }),
            ));
        }
    }
    threads.sort_by(|a, b| b.0.cmp(&a.0));
    threads.truncate(MAX_THREADS);
    Ok(reply(
        200,
        json!({"threads": threads.into_iter().map(|(_, t)| t).collect::<Vec<_>>()}),
    ))
}

/// Unread project mail one thread holds, and from one sender in it.
const MAX_UNREAD: i64 = 200;
const MAX_UNREAD_PER_SENDER: i64 = 50;

/// The limits, derived from the mail stored here, so a restart does not
/// reset them: at most 30 messages a minute and 300 an hour from one sending
/// device, 200 unread project messages in one thread and 50 from one sender
/// there.
///
/// The per-sender cap counts the sending device, and on a bound device also
/// the verified member, so neither rotating sending thread IDs nor spreading
/// over the member's devices gets past it.
fn admit(
    state: &Supervisor,
    device: &str,
    member: Option<&str>,
    thread: &str,
) -> Result<(), Refusal> {
    let counts = state.db.with(|c| {
        let recent = |seconds: i64| -> rusqlite::Result<i64> {
            c.query_row(
                "SELECT COUNT(*) FROM kv WHERE key GLOB 'cli:inbox:*'
                   AND json_extract(value,'$.fromProject') IS NOT NULL
                   AND json_extract(value,'$.fromDeviceId')=?1
                   AND julianday(json_extract(value,'$.createdAt')) > julianday(?3) - ?2/86400.0",
                rusqlite::params![device, seconds, chrono::Utc::now().to_rfc3339()],
                |r| r.get(0),
            )
        };
        let unread = |sender: bool| -> rusqlite::Result<i64> {
            c.query_row(
                "SELECT COUNT(*) FROM kv WHERE key GLOB ?1
                   AND json_extract(value,'$.fromProject') IS NOT NULL
                   AND json_extract(value,'$.acknowledgedAt') IS NULL
                   AND (NOT ?2 OR json_extract(value,'$.fromDeviceId')=?3
                        OR (?4 IS NOT NULL AND json_extract(value,'$.fromProject.verified')=1
                            AND json_extract(value,'$.fromProject.userId')=?4))",
                rusqlite::params![format!("cli:inbox:{thread}:*"), sender, device, member],
                |r| r.get(0),
            )
        };
        Ok((recent(60)?, recent(3600)?, unread(false)?, unread(true)?))
    });
    let Ok((minute, hour, unread, from_sender)) = counts else {
        return Err(refuse(500, "internal", "Limits could not be checked"));
    };
    if minute >= PER_MINUTE as i64 || hour >= PER_HOUR as i64 {
        return Err(refuse(
            429,
            "rate_limited",
            "Too many project messages from that device; retry later.",
        ));
    }
    if unread >= MAX_UNREAD || from_sender >= MAX_UNREAD_PER_SENDER {
        return Err(refuse(
            429,
            "project_peer_mailbox_full",
            "That thread holds the most unread project mail it takes (from you, or in all); retry after it reads its inbox.",
        ));
    }
    Ok(())
}

/// Whether the thread is one the directory would list for this sender: an
/// open top-level thread in a workspace a reachable attachment covers, not
/// isolated. Anything else answers like an unknown thread.
fn listable(state: &Supervisor, sender: &Sender, thread_id: &str) -> bool {
    let Ok(thread) = state.get_thread(thread_id) else {
        return false;
    };
    thread.closed_at.is_none()
        && thread.parent_thread_id.is_none()
        && sender.covers(&thread.workspace_id).is_some()
        && state.agent_reaches_workspace(AgentRequester::Peer, &thread.workspace_id)
        && state
            .ensure_agent_reaches_thread(AgentRequester::Peer, thread_id)
            .is_ok()
}

/// A sending thread ID another device chose: a plain token, so the
/// namespaced sender `project:DEVICE/THREAD` stays unambiguous.
fn valid_thread_token(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// One passive inbox message into a thread the sender may reach.
fn deliver(
    state: &Supervisor,
    caller: &ProjectPeerCaller,
    sender: &Sender,
    body: &Value,
) -> Result<Value, Refusal> {
    let invalid = |message: &str| refuse(400, "project_peer_invalid", message.to_string());
    let fields = body
        .as_object()
        .ok_or_else(|| invalid("A JSON object is required"))?;
    for name in fields.keys() {
        if !matches!(
            name.as_str(),
            "fromProjectId"
                | "threadId"
                | "fromThreadId"
                | "text"
                | "kind"
                | "subject"
                | "inReplyTo"
                | "clientRequestId"
                | "proof"
        ) {
            return Err(refused(
                "project_peer_operation_forbidden",
                format!("Project messages are passive inbox mail; `{name}` is not available."),
            ));
        }
    }
    let thread_id = body["threadId"]
        .as_str()
        .ok_or_else(|| invalid("threadId is required"))?;
    let from_thread = body["fromThreadId"]
        .as_str()
        .filter(|t| valid_thread_token(t))
        .ok_or_else(|| {
            invalid("fromThreadId is required: letters, digits, - and _, at most 128")
        })?;
    let text = body["text"].as_str().unwrap_or("");
    if text.trim().is_empty() || text.len() > MAX_TEXT {
        return Err(invalid("text must be nonempty and at most 16 KiB"));
    }
    let kind = body["kind"].as_str().unwrap_or("status");
    if !KINDS.contains(&kind) {
        return Err(refused(
            "project_peer_operation_forbidden",
            "Project messages are status, result or question mail; tasks are not delivered across people.",
        ));
    }
    // Unknown, closed, delegate, unattached and isolated threads answer
    // alike, so the sender learns nothing the directory does not show.
    if !listable(state, sender, thread_id) {
        return Err(refuse(404, "thread_not_found", "Thread not found"));
    }
    let remote = RemoteSender {
        device_id: caller.device_id.clone(),
        device_name: pockymoe_runtime::interaction::display_name(&caller.device_name),
        thread_id: Some(from_thread.to_string()),
        project: Some(sender.origin.clone()),
    };
    // Counting and storing happen under one lock, so concurrent requests
    // cannot overshoot the limits.
    static ADMISSION: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _admitted = ADMISSION.lock().unwrap_or_else(|e| e.into_inner());
    admit(
        state,
        &caller.device_id,
        sender
            .origin
            .verified
            .then_some(sender.origin.user_id.as_str()),
        thread_id,
    )?;
    let input: SendInput = serde_json::from_value(json!({
        "text": text,
        "delivery": "inbox",
        "kind": kind,
        "subject": body["subject"],
        "inReplyTo": body["inReplyTo"],
        "clientRequestId": body["clientRequestId"],
    }))
    .map_err(|_| invalid("Invalid message fields"))?;
    state
        .send_to_thread_from_peer(thread_id, input, remote)
        .map(|receipt| reply(200, receipt))
        .map_err(|error| {
            let message = error.to_string();
            if message.starts_with("conflict") {
                refuse(409, "conflict", message)
            } else {
                refuse(400, "project_peer_invalid", message)
            }
        })
}

/// The descriptor's `projectProof`: this device's live attachments to the
/// projects the relay named, and its owner's newest certificate in each, so a
/// bound sender verifies who it is writing to. `null` on an unbound device.
fn target_proof(state: &Supervisor, caller: &ProjectPeerCaller) -> Value {
    let Some(view) = state
        .db
        .with(|c| projects::messaging_view(c, now_ms()))
        .ok()
        .flatten()
    else {
        return Value::Null;
    };
    let wanted: Vec<&str> = caller
        .targets
        .iter()
        .map(|t| t.project_id.as_str())
        .collect();
    let attachments: Vec<&Attachment> = view
        .attachments
        .iter()
        .filter(|a| wanted.contains(&a.project_id.as_str()))
        .collect();
    let memberships: Vec<&MembershipCertificate> = attachments
        .iter()
        .filter_map(|a| {
            view.owner_memberships
                .iter()
                .find(|m| m.project_id == a.project_id)
        })
        .collect();
    json!({"attachments": attachments, "memberships": memberships})
}

// ---------------------------------------------------------------------------
// Sending

/// A bound sender's check of the target's descriptor: its device certificate
/// is signed by a key that holds a membership in a project the target is
/// attached to, which the sending project may reach, all on this device's
/// own records. An unbound sender checks nothing here (it pins on first use).
pub(crate) fn verify_target(
    state: &Supervisor,
    from: &str,
    device: &str,
    descriptor: &Value,
    identity: &str,
) -> Result<()> {
    if !owner_trust::bound(state) {
        return Ok(());
    }
    let unverified = || {
        peer_link::PeerError::Remote {
        status: 403,
        code: "project_peer_target_unverified".into(),
        message: format!("cannot verify device {device} as a member device of a project this one may reach; it must be bound to its owner's account key, attached and its owner a project member"),
    }
    };
    let certificate: DeviceCertificate =
        serde_json::from_value(descriptor["certificate"].clone()).map_err(|_| unverified())?;
    let now = now_ms();
    let view = state
        .db
        .with(|c| projects::messaging_view(c, now))?
        .ok_or_else(unverified)?;
    let parse = |key: &str| -> Vec<Value> {
        descriptor["projectProof"][key]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let attachments: Vec<Attachment> = parse("attachments")
        .iter()
        .take(64)
        .filter_map(|v| org::parse(&v.to_string()).ok())
        .collect();
    let memberships: Vec<MembershipCertificate> = parse("memberships")
        .iter()
        .take(64)
        .filter_map(|v| org::parse(&v.to_string()).ok())
        .collect();
    for a in &attachments {
        for m in memberships.iter().filter(|m| m.project_id == a.project_id) {
            let Ok(key) = org::verify_project_sender(
                &view.chain,
                &view.revocations,
                &ProjectSender {
                    attachment: a,
                    membership: m,
                },
                device,
                now,
            ) else {
                continue;
            };
            let signed = owner_trust::verify_device_under(
                &PinnedAccount {
                    account_key_id: key.account_key_id,
                    account_public_key: key.account_public_key,
                },
                &certificate,
                device,
                identity,
            );
            if signed.is_ok()
                && org::project_route(
                    &view.chain,
                    &view.revocations,
                    &view.channels,
                    from,
                    &a.project_id,
                )
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    Err(unverified().into())
}

/// This device's proof for sending as `project` from `workspace`: its device
/// certificate, the live attachment covering the workspace and its owner's
/// certificate there. `None` on an unbound device.
fn own_proof(state: &Supervisor, project: &str, workspace: Option<&str>) -> Result<Option<Value>> {
    if !owner_trust::bound(state) {
        return Ok(None);
    }
    let certificate = owner_trust::device_certificate(state)?
        .context("this device has no device certificate yet; finish binding it in the Web")?;
    let view = state
        .db
        .with(|c| projects::messaging_view(c, now_ms()))?
        .context("this device has no live project attachment it verified")?;
    let attachment = view
        .attachments
        .iter()
        .find(|a| {
            a.project_id == project && workspace.is_none_or(|w| scope_of(a).is_none_or(|s| s == w))
        })
        .context(
            "no live attachment of this device to that project covers this thread's workspace",
        )?;
    let membership = view
        .owner_memberships
        .iter()
        .find(|m| m.project_id == project)
        .context("this device's owner holds no membership certificate in that project")?;
    Ok(Some(
        json!({"certificate": certificate, "attachment": attachment, "membership": membership}),
    ))
}

/// The projects this device may send as from `workspace` (every one without
/// a workspace), from the relay's directory and, when bound, its own records.
fn sending_projects(state: &Supervisor, directory: &Value, workspace: Option<&str>) -> Vec<String> {
    let bound = owner_trust::bound(state);
    let mut out: Vec<String> = directory["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| {
            workspace.is_none_or(|w| p["scope"] == "device" || p["workspaceId"].as_str() == Some(w))
        })
        .filter_map(|p| p["projectId"].as_str().map(str::to_owned))
        .filter(|p| !bound || own_proof(state, p, workspace).is_ok_and(|x| x.is_some()))
        .collect();
    out.sort();
    out.dedup();
    out
}

fn sending_workspace(state: &Supervisor, from: Option<&str>) -> Result<Option<String>> {
    from.map(|id| state.get_thread(id).map(|t| t.workspace_id))
        .transpose()
}

/// `pockymoe project threads`: the threads this device (or the calling
/// thread) may write to, from every online device it reaches.
pub(crate) async fn threads(
    state: &Supervisor,
    caller: Option<&str>,
    input: &Value,
) -> Result<Value> {
    let directory = peer_link::project_directory(state).await?;
    let from = caller.or_else(|| input["fromThreadId"].as_str());
    let workspace = sending_workspace(state, from)?;
    let projects = sending_projects(state, &directory, workspace.as_deref());
    let only = input["projectId"].as_str();
    let mut threads = Vec::new();
    let mut unreachable = Vec::new();
    for route in directory["routes"].as_array().into_iter().flatten() {
        let (Some(device), Some(sending)) =
            (route["deviceId"].as_str(), route["fromProjectId"].as_str())
        else {
            continue;
        };
        if !projects.iter().any(|p| p == sending)
            || only.is_some_and(|p| p != sending && route["projectId"].as_str() != Some(p))
        {
            continue;
        }
        if route["online"] == false {
            unreachable.push(
                json!({"deviceId": device, "deviceName": route["deviceName"], "reason": "offline"}),
            );
            continue;
        }
        let mut body = json!({"fromProjectId": sending});
        if let Some(proof) = own_proof(state, sending, workspace.as_deref())? {
            body["proof"] = proof;
        }
        match peer_link::project_request(state, device, sending, THREADS, &body).await {
            Ok(listed) => {
                for t in listed["threads"].as_array().into_iter().flatten() {
                    let id = t["threadId"].as_str().unwrap_or_default();
                    if threads.iter().any(|x: &Value| {
                        x["deviceId"] == device && x["threadId"] == id
                    }) {
                        continue;
                    }
                    threads.push(json!({
                        "target": format!("project:{device}/{id}"),
                        "deviceId": device,
                        "deviceName": route["deviceName"],
                        "owner": route["ownerUsername"],
                        "projectId": t["projectId"],
                        "projectName": route["projectName"],
                        "fromProjectId": sending,
                        "threadId": id,
                        "title": t["title"],
                        "workspaceLabel": t["workspaceLabel"],
                    }));
                }
            }
            Err(error) => unreachable.push(
                json!({"deviceId": device, "deviceName": route["deviceName"], "reason": error.to_string()}),
            ),
        }
    }
    Ok(json!({"threads": threads, "unreachable": unreachable}))
}

/// `pockymoe thread send project:DEVICE/THREAD`: one passive inbox message
/// from the calling thread, as the first project of its workspace that
/// reaches the target. No outbox: a failure is reported, and a retry with the
/// same request ID is safe.
pub(crate) async fn send(state: &Supervisor, caller: Option<&str>, input: &Value) -> Result<Value> {
    let target = input["projectDeviceId"]
        .as_str()
        .filter(|d| !d.is_empty())
        .context("project target device is required")?;
    let thread = input["threadId"].as_str().context("threadId is required")?;
    let from = caller.or_else(|| input["fromThreadId"].as_str()).context(
        "project messages are sent from a thread; run this from a thread or pass --from THREAD",
    )?;
    if input["delivery"].as_str().is_some_and(|d| d != "inbox") {
        bail!(
            "forbidden: project messages are passive inbox mail; --delivery {} is not available",
            input["delivery"].as_str().unwrap_or("")
        );
    }
    ensure!(
        input["notifyOnComplete"] != true,
        "forbidden: project messages are passive inbox mail; --notify-on-complete is not available"
    );
    ensure!(
        input.get("attachments").is_none_or(Value::is_null),
        "forbidden: project messages carry no attachments"
    );
    ensure!(
        input["interruptReason"].is_null() && input["topicKey"].is_null(),
        "forbidden: project messages are passive inbox mail"
    );
    let kind = input["kind"].as_str().unwrap_or("status");
    ensure!(
        KINDS.contains(&kind),
        "forbidden: project messages are status, result or question mail, not {kind}"
    );
    let text = input["text"].as_str().unwrap_or("");
    ensure!(
        !text.trim().is_empty() && text.len() <= MAX_TEXT,
        "text must be nonempty and at most 16 KiB for a project message"
    );
    let workspace = sending_workspace(state, Some(from))?;
    let directory = peer_link::project_directory(state).await?;
    let routes: Vec<&Value> = directory["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let device = resolve(&routes, target)?;
    crate::interaction::ensure_reply_target(state, caller, input, Some(&device), true)?;
    let projects = sending_projects(state, &directory, workspace.as_deref());
    let sending = routes
        .iter()
        .filter(|r| r["deviceId"] == device)
        .filter_map(|r| r["fromProjectId"].as_str())
        .find(|p| projects.iter().any(|q| q == p))
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("project_peer_unreachable: no project of this thread's workspace reaches device {target}"))?;
    let mut body = json!({
        "fromProjectId": sending,
        "threadId": thread,
        "fromThreadId": from,
        "text": text,
        "kind": kind,
        "subject": input["subject"],
        "inReplyTo": input["inReplyTo"],
        "clientRequestId": input["clientRequestId"],
    });
    if let Some(proof) = own_proof(state, &sending, workspace.as_deref())? {
        body["proof"] = proof;
    }
    let mut receipt = peer_link::project_request(state, &device, &sending, SEND, &body).await?;
    receipt["deviceId"] = json!(device);
    receipt["fromProjectId"] = json!(sending);
    Ok(receipt)
}

/// A relay device ID, or a device name unique among the reachable devices.
fn resolve(routes: &[&Value], target: &str) -> Result<String> {
    if routes.iter().any(|r| r["deviceId"] == target) {
        return Ok(target.to_string());
    }
    let mut named: Vec<&str> = routes
        .iter()
        .filter(|r| {
            r["deviceName"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        })
        .filter_map(|r| r["deviceId"].as_str())
        .collect();
    named.dedup();
    match named.as_slice() {
        [one] => Ok(one.to_string()),
        [] => {
            bail!("project_peer_unreachable: no device {target} in a project this device reaches")
        }
        _ => bail!("device name is ambiguous: {target}; use its relay device ID"),
    }
}

#[cfg(test)]
#[path = "project_peer_tests.rs"]
mod tests;
