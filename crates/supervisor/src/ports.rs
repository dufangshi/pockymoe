//! Explicitly approved, device-local HTTP ports. Traffic uses separate outbound
//! WebSockets, so page downloads never occupy the chat/control message queue.
use anyhow::{bail, Result};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use futures_util::{SinkExt, StreamExt};
use pockymoe_runtime::Supervisor;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
use uuid::Uuid;

mod guests;
#[cfg(test)]
mod kept_tests;
mod lifecycle;
mod long_term;
pub(crate) use guests::{grant_endpoint, share, share_endpoint, Terms};
pub(crate) use lifecycle::{
    active_count, catalog, check_endpoint, monitor, pin_if_running, record_probe, view,
};
pub(crate) use long_term::{promote, promote_endpoint, rebind, rebind_endpoint};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Mapping {
    pub id: String,
    pub port: u16,
    /// Set only on mappings saved for the removed thread execution
    /// environments. Such a mapping is refused, never served from host loopback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_generation: Option<u64>,
    pub label: String,
    pub created_at: String,
    /// The last conversation whose own CLI credential approved the port. The
    /// Relay also opens such a mapping to people that conversation is shared
    /// with. Owner approvals (machine credential, Web, DSH console) leave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// The Relay forwards the browser's own Origin instead of the loopback
    /// upstream, for applications that check their public origin. Set from the
    /// CLI (`--origin preserve`); other approvals keep it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub preserve_origin: bool,
    /// The Pockymoe Web may show the mapping in a frame: the Relay replaces
    /// the application's own X-Frame-Options and frame-ancestors with a policy
    /// that lets only the Web frame it. Set from the CLI (`--embed`) or by
    /// the system for a panel it embeds; other approvals keep it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub embed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listener: Option<Vec<u64>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub managed: bool,
    /// Long-term: kept with its address until someone stops it. When its
    /// service goes or changes it pauses instead of ending. A temporary mapping
    /// with a dated guest link behaves the same until that date.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub persistent: bool,
    /// Where it was created: `cli`, `web` or `panel`. Older records do not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,

    // The device's own state, in this record so that it ends with the mapping
    // and an older Supervisor, which does not know it, drops it on its next
    // write. `lifecycle::metadata` removes it from everything that leaves the
    // device.
    /// What makes `listener` unique (`ListenerIdentity::epoch`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listener_epoch: Option<String>,
    /// The systemd unit that served the port, which can vouch for a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<Service>,
    /// When the wait for a long-term mapping's first listener began (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reserved_at: Option<i64>,
    /// The relay device a long-term mapping belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_device: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guest: Option<guests::Guest>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Service {
    pub unit: String,
    pub fingerprint: String,
}

/// Mapping settings a local caller chooses. `None` keeps an existing mapping's
/// setting (a new mapping starts with it off).
#[derive(Clone, Copy, Default)]
pub(crate) struct MappingOptions {
    pub managed: bool,
    pub preserve_origin: Option<bool>,
    pub embed: Option<bool>,
    /// A new mapping starts long-term. An existing one changes only through
    /// [`promote`], which checks its service.
    pub persistent: bool,
    pub source: Option<&'static str>,
}

/// Concurrent preview streams one mapping accepts. Reported to the Relay in
/// each heartbeat as `previewStreamLimit`; a Relay assumes 32 without it.
pub(crate) const PREVIEW_STREAMS_PER_MAPPING: usize = 128;

const KEY: &str = "devicePortMappings";
const LOCAL_KEY: &str = "deviceLocalPortMappings";
/// Origin comes from server-side extensions, never a forwarded HTTP header.
#[derive(Clone, Copy)]
pub(crate) enum MappingAuthority<'a> {
    Local,
    Tunnel(Option<&'a crate::owner_trust::BrowserPrincipal>),
}
impl<'a> MappingAuthority<'a> {
    pub(crate) fn for_request(
        forwarded: Option<&crate::auth::TrustedRelayForward>,
        owner: Option<&'a crate::owner_trust::BrowserPrincipal>,
    ) -> Self {
        if forwarded.is_some() {
            Self::Tunnel(owner)
        } else {
            Self::Local
        }
    }
}
struct ActiveConnection {
    handle: tokio::task::AbortHandle,
    lease_id: Option<String>,
}
type Active = Mutex<HashMap<(std::path::PathBuf, String), Vec<ActiveConnection>>>;
fn active() -> &'static Active {
    static ACTIVE: OnceLock<Active> = OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

const LEASE_LIFETIME_MS: i64 = 8 * 60 * 60 * 1000;
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lease {
    pub lease_id: String,
    pub expires_at: i64,
}
fn owner_in(c: &rusqlite::Connection, p: &crate::owner_trust::BrowserPrincipal) -> Result<bool> {
    Ok(p.is_owner() && c.query_row("SELECT EXISTS(SELECT 1 FROM browser_registrations b JOIN device_owner_trust t ON t.account_key_id=b.account_key_id WHERE b.browser_id=?1 AND b.account_key_id=?2 AND b.role='owner' AND NOT EXISTS(SELECT 1 FROM account_revocations r WHERE r.account_key_id=b.account_key_id AND r.kind='browser' AND r.subject_id=b.browser_id))", rusqlite::params![p.browser_id,p.account_key_id], |r|r.get::<_,bool>(0))?)
}
pub(crate) fn create_lease(
    state: &Supervisor,
    id: &str,
    authority: MappingAuthority<'_>,
) -> Result<Lease> {
    pockymoe_runtime::host_mode::require_feature(state.host_capabilities.previews, "previews")?;
    state.db.with(|c| {
        let tx = rusqlite::Transaction::new_unchecked(c,rusqlite::TransactionBehavior::Immediate)?;
        let principal = match authority {
            MappingAuthority::Local => None,
            MappingAuthority::Tunnel(Some(p)) if owner_in(&tx,p)? => Some(p),
            _ => return crate::owner_trust::reject(403,"owner_required"),
        };
        let saved: String = tx.query_row("SELECT COALESCE((SELECT value FROM kv WHERE key=?1),'[]')", [KEY], |r|r.get(0))?;
        let mappings: Vec<Mapping> = serde_json::from_str(&saved)?;
        if !mappings.iter().any(|m|m.id==id) { return crate::owner_trust::reject(404,"mapping_not_found") }
        let lease = Lease { lease_id: crate::owner_trust::hash(rand::random::<[u8;32]>()), expires_at: crate::owner_trust::now()+LEASE_LIFETIME_MS };
        tx.execute("DELETE FROM preview_leases WHERE expires_at<=?1", [crate::owner_trust::now()])?;
        // Repeated approval from the same authority extends its existing capability.
        let existing: Option<String> = tx.query_row("SELECT lease_id FROM preview_leases WHERE mapping_id=?1 AND browser_id IS ?2 AND account_key_id IS ?3", rusqlite::params![id,principal.map(|p| &p.browser_id),principal.map(|p| &p.account_key_id)], |r|r.get(0)).optional()?;
        let lease = Lease {lease_id: existing.unwrap_or(lease.lease_id), ..lease};
        tx.execute("INSERT INTO preview_leases(lease_id,mapping_id,browser_id,account_key_id,expires_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(lease_id) DO UPDATE SET expires_at=excluded.expires_at", rusqlite::params![lease.lease_id,id,principal.map(|p| &p.browser_id),principal.map(|p| &p.account_key_id),lease.expires_at])?;
        tx.commit()?; Ok(lease)
    })
}
pub(crate) fn local_lease(state: &Supervisor, id: &str) -> Result<Option<Lease>> {
    state.db.with(|c| Ok(c.query_row("SELECT lease_id,expires_at FROM preview_leases WHERE mapping_id=?1 AND browser_id IS NULL AND expires_at>?2", rusqlite::params![id,crate::owner_trust::now()], |r|Ok(Lease{lease_id:r.get(0)?,expires_at:r.get(1)?})).optional()?))
}
fn lease_live(state: &Supervisor, mapping: &str, lease: Option<&str>) -> bool {
    if let Some(key) = lease.and_then(|value| value.strip_prefix("guest:")) {
        return guests::admits(state, mapping, key);
    }
    if !crate::owner_trust::strict(state) {
        return true;
    }
    let Some(lease) = lease else { return false };
    lease_record_live(state, mapping, lease)
}
fn lease_record_live(state: &Supervisor, mapping: &str, lease: &str) -> bool {
    state.db.with(|c| Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM preview_leases l WHERE l.mapping_id=?1 AND l.lease_id=?2 AND l.expires_at>?3 AND (l.browser_id IS NULL OR EXISTS(SELECT 1 FROM browser_registrations b JOIN device_owner_trust t ON t.account_key_id=b.account_key_id WHERE b.browser_id=l.browser_id AND b.account_key_id=l.account_key_id AND b.role='owner' AND NOT EXISTS(SELECT 1 FROM account_revocations r WHERE r.account_key_id=b.account_key_id AND r.kind='browser' AND r.subject_id=b.browser_id))))", rusqlite::params![mapping,lease,crate::owner_trust::now()], |r|r.get::<_,bool>(0))?)).unwrap_or(false)
}
pub(crate) async fn lease_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    encrypted: Option<Extension<crate::owner_trust::EncryptedOwnerRequest>>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
) -> Response {
    crate::owner_trust::response(if encrypted.is_none() || owner.is_none() {
        crate::owner_trust::reject(401, "browser_registration_required")
    } else {
        create_lease(
            &state,
            &id,
            MappingAuthority::Tunnel(owner.as_ref().map(|p| &p.0)),
        )
        .and_then(|l| Ok(serde_json::to_value(l)?))
    })
}

pub(crate) fn snapshot(state: &Supervisor) -> Vec<Mapping> {
    if !state.host_capabilities.previews {
        return Vec::new();
    }
    let mappings: Vec<Mapping> = state
        .db
        .get_kv(KEY)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if !crate::owner_trust::strict(state) {
        return mappings;
    }
    state
        .db
        .with(|c| {
            let local = local_mappings(c)?;
            let mut allowed = Vec::new();
            for mapping in mappings {
                if local.contains(&mapping.id)
                    || c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM owner_port_mappings m
                         JOIN browser_registrations b USING(browser_id) JOIN device_owner_trust t ON t.account_key_id=b.account_key_id WHERE mapping_id=?1 AND b.role='owner')",
                        [&mapping.id],
                        |r| r.get::<_, bool>(0),
                    )?
                {
                    allowed.push(mapping);
                }
            }
            Ok(allowed)
        })
        .unwrap_or_default()
}

fn local_mappings(conn: &rusqlite::Connection) -> Result<Vec<String>> {
    let saved: String = conn.query_row(
        "SELECT COALESCE((SELECT value FROM kv WHERE key=?1),'[]')",
        [LOCAL_KEY],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&saved)?)
}

pub(crate) async fn list(State(state): State<Arc<Supervisor>>) -> Json<Value> {
    let mappings: Vec<_> = snapshot(&state)
        .iter()
        .map(|mapping| lifecycle::view(&state, mapping))
        .collect();
    Json(json!({"activeCount":active_count(&state, &mappings),"mappings":mappings}))
}

#[derive(Deserialize)]
pub(crate) struct Create {
    port: u16,
    #[serde(default)]
    label: String,
}

pub(crate) async fn create(
    State(state): State<Arc<Supervisor>>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    Json(input): Json<Create>,
) -> Response {
    match create_mapping(
        &state,
        input.port,
        &input.label,
        MappingAuthority::for_request(
            forwarded.as_ref().map(|f| &f.0),
            owner.as_ref().map(|p| &p.0),
        ),
        None,
        MappingOptions {
            source: Some("web"),
            ..MappingOptions::default()
        },
    ) {
        Ok(mapping) => match pin_if_running(&state, &mapping).await {
            Ok(saved) => Json(view(&state, &saved)).into_response(),
            Err(error) => (
                StatusCode::CONFLICT,
                Json(json!({"message":error.to_string()})),
            )
                .into_response(),
        },
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"message":error.to_string()})),
        )
            .into_response(),
    }
}

fn changed(state: &Supervisor) {
    state.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
        event_type: pockymoe_protocol::ThreadEventType::DevicePortsChanged,
        thread_id: String::new(),
        timestamp: pockymoe_protocol::now_rfc3339(),
        payload: json!({"reason":"port_mappings_changed"}),
    });
}

/// Called by the authenticated local CLI, which the tunnel cannot access.
/// `thread` comes from the caller's own thread credential, never a claimed
/// `--from`; the machine credential passes `None`.
#[cfg(test)]
pub(crate) fn create_local_mapping(
    state: &Supervisor,
    port: u16,
    label: &str,
    thread: Option<&str>,
) -> Result<Mapping> {
    create_local_mapping_with(state, port, label, thread, MappingOptions::default())
}

/// As `create_local_mapping`, also choosing the mapping's settings.
pub(crate) fn create_local_mapping_with(
    state: &Supervisor,
    port: u16,
    label: &str,
    thread: Option<&str>,
    options: MappingOptions,
) -> Result<Mapping> {
    pockymoe_runtime::host_mode::require_feature(state.host_capabilities.previews, "previews")?;
    let mapping = create_mapping(state, port, label, MappingAuthority::Local, thread, options)?;
    create_lease(state, &mapping.id, MappingAuthority::Local)?;
    Ok(mapping)
}
/// A web panel's service (`web_panels`): embeddable and owner-only. Its
/// provenance follows the request as for the DSH console.
pub(crate) fn create_panel_mapping(
    state: &Supervisor,
    port: u16,
    label: &str,
    authority: MappingAuthority<'_>,
) -> Result<Mapping> {
    create_mapping(
        state,
        port,
        label,
        authority,
        None,
        MappingOptions {
            managed: true,
            embed: Some(true),
            source: Some("panel"),
            ..MappingOptions::default()
        },
    )
}

type Cookies = Mutex<HashMap<(std::path::PathBuf, String), (String, String)>>;
fn upstream_cookies() -> &'static Cookies {
    static COOKIES: OnceLock<Cookies> = OnceLock::new();
    COOKIES.get_or_init(Default::default)
}
/// A cookie the device adds to every request to a mapping's service. Kept in
/// memory only, never stored with the mapping or reported to the Relay.
pub(crate) fn set_upstream_cookie(state: &Supervisor, id: &str, cookie: Option<(String, String)>) {
    let key = (state.config.database_url.clone(), id.to_owned());
    let mut cookies = upstream_cookies().lock().unwrap();
    match cookie {
        Some(cookie) => {
            cookies.insert(key, cookie);
        }
        None => {
            cookies.remove(&key);
        }
    }
}
pub(crate) fn upstream_cookie(state: &Supervisor, id: &str) -> Option<(String, String)> {
    upstream_cookies()
        .lock()
        .unwrap()
        .get(&(state.config.database_url.clone(), id.to_owned()))
        .cloned()
}

/// Preview connections a mapping serves now.
pub(crate) fn active_connections(state: &Supervisor, id: &str) -> usize {
    let mut active = active().lock().unwrap();
    active
        .get_mut(&(state.config.database_url.clone(), id.to_owned()))
        .map_or(0, |handles| {
            handles.retain(|h| !h.handle.is_finished());
            handles.len()
        })
}

#[cfg(test)]
fn create_authorized_mapping(
    state: &Supervisor,
    port: u16,
    label: &str,
    authority: MappingAuthority<'_>,
    thread: Option<&str>,
) -> Result<Mapping> {
    create_mapping(
        state,
        port,
        label,
        authority,
        thread,
        MappingOptions::default(),
    )
}
fn create_mapping(
    state: &Supervisor,
    port: u16,
    label: &str,
    authority: MappingAuthority<'_>,
    thread: Option<&str>,
    options: MappingOptions,
) -> Result<Mapping> {
    pockymoe_runtime::host_mode::require_feature(state.host_capabilities.previews, "previews")?;
    if port == 0 || port == state.config.port || label.len() > 120 {
        bail!(
            "Choose an HTTP service port from 1–65535, excluding the Supervisor port. Labels may contain up to 120 bytes."
        );
    }
    let mapping = state.db.with(|conn| {
        // Serialize provenance and mapping creation with local binding/reset writes.
        let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let strict: bool = tx.query_row("SELECT strict FROM device_owner_trust WHERE singleton=1", [], |r| r.get(0))?;
        let valid_owner = match authority {
            MappingAuthority::Tunnel(Some(p)) => tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM browser_registrations b JOIN device_owner_trust t ON t.account_key_id=b.account_key_id WHERE browser_id=?1 AND b.account_key_id=?2 AND role='owner')",
                rusqlite::params![p.browser_id, p.account_key_id],
                |r| r.get::<_,bool>(0),
            )?,
            _ => false,
        };
        let requires_owner = match authority {
            MappingAuthority::Local => false,
            MappingAuthority::Tunnel(owner) => strict || owner.is_some(),
        };
        if requires_owner && !valid_owner {
            bail!("An owner browser is required to create a port mapping");
        }
        let saved: String = tx.query_row(
            "SELECT COALESCE((SELECT value FROM kv WHERE key=?1),'[]')", [KEY], |r| r.get(0),
        )?;
        let mut mappings: Vec<Mapping> = serde_json::from_str(&saved)?;
        let mut local = local_mappings(&tx)?;
        // A panel's port is assigned by the system and can coincide with one a
        // long-term address was kept for. That address must not show the panel,
        // so the panel gets a mapping of its own.
        let existing = mappings.iter().position(|m| m.port == port && m.environment_id.is_none()
            && !(options.managed && !m.managed && lifecycle::kept(m)));
        let mapping = if let Some(existing) = existing.map(|index| &mut mappings[index]) {
            if existing.managed && !options.managed { bail!("This port is reserved for a device panel"); }
            // A port number is not a claim to what someone else keeps there.
            if thread.is_some() && existing.thread_id.as_deref() != thread
                && (options.persistent || lifecycle::kept(existing)) {
                let holder = existing.thread_id.as_ref().map_or("the device owner".into(), |id| format!("thread {id}"));
                bail!("conflict: port {port} has a {} mapping held by {holder}. Another thread cannot take it over; \
                       use a different port, or ask its holder or the device owner.",
                    if lifecycle::kept(existing) { "long-term or shared" } else { "preview" });
            }
            // Creating it again is the reservation a later first listener needs.
            if existing.persistent && existing.listener.is_none() {
                existing.reserved_at = Some(crate::owner_trust::now());
            }
            if options.managed {
                existing.managed = true;
                existing.thread_id = None;
            }
            // The latest thread to approve the port decides who else opens it;
            // owner approvals never take it away from that thread's recipients.
            if let Some(thread) = thread {
                existing.thread_id = Some(thread.to_owned());
            }
            if let Some(preserve) = options.preserve_origin {
                existing.preserve_origin = preserve;
            }
            if let Some(embed) = options.embed {
                existing.embed = embed;
            }
            existing.clone()
        } else {
            if mappings.len() >= 32 { bail!("At most 32 port mappings can be enabled on a device"); }
            let mapping = Mapping {
                id: Uuid::new_v4().simple().to_string(), port,
                label: label.trim().to_string(), created_at: pockymoe_protocol::now_rfc3339(),
                thread_id: thread.map(str::to_owned),
                preserve_origin: options.preserve_origin.unwrap_or(false),
                embed: options.embed.unwrap_or(false),
                managed: options.managed,
                persistent: options.persistent,
                source: options.source.map(str::to_owned),
                reserved_at: options.persistent.then(crate::owner_trust::now),
                ..Mapping::default()
            };
            if options.persistent && lifecycle::internal(&mapping) {
                bail!("Labels starting with \"DSH console\" are reserved for device panels");
            }
            mappings.push(mapping.clone());
            mapping
        };
        if matches!(authority, MappingAuthority::Local) {
            if !local.contains(&mapping.id) { local.push(mapping.id.clone()); }
            tx.execute("DELETE FROM owner_port_mappings WHERE mapping_id=?1", [&mapping.id])?;
            tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [LOCAL_KEY, &serde_json::to_string(&local)?])?;
        } else if let MappingAuthority::Tunnel(Some(p)) = authority {
            // An owner request reusing a locally approved port cannot demote its provenance.
            if !local.contains(&mapping.id) {
                tx.execute(
                    "INSERT INTO owner_port_mappings(mapping_id,browser_id) VALUES(?1,?2)
                     ON CONFLICT(mapping_id) DO UPDATE SET browser_id=excluded.browser_id",
                    [&mapping.id, &p.browser_id],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [KEY, &serde_json::to_string(&mappings)?],
        )?;
        tx.commit()?;
        Ok(mapping)
    })?;
    lifecycle::reconcile(state, &mapping);
    changed(state);
    Ok(mapping)
}

pub(crate) fn remove_browser_mappings(c: &rusqlite::Connection, browser: &str) -> Result<()> {
    let ids = c
        .prepare("SELECT mapping_id FROM owner_port_mappings WHERE browser_id=?1")?
        .query_map([browser], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let saved: String = c.query_row(
        "SELECT COALESCE((SELECT value FROM kv WHERE key=?1),'[]')",
        [KEY],
        |r| r.get(0),
    )?;
    let mut mappings: Vec<Mapping> = serde_json::from_str(&saved)?;
    mappings.retain(|m| !ids.contains(&m.id));
    for id in ids {
        c.execute("DELETE FROM preview_leases WHERE mapping_id=?1", [id])?;
    }
    c.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [KEY, &serde_json::to_string(&mappings)?])?;
    c.execute(
        "DELETE FROM owner_port_mappings WHERE browser_id=?1",
        [browser],
    )?;
    Ok(())
}

pub(crate) fn close_unauthorized(state: &Supervisor) {
    // The relay tunnel checks every 3 seconds; with no open preview connection
    // there is nothing to read the database for.
    let open = active()
        .lock()
        .unwrap()
        .keys()
        .any(|(database, _)| database == &state.config.database_url);
    if !open {
        return;
    }
    let allowed = snapshot(state);
    active().lock().unwrap().retain(|(database, id), handles| {
        if database != &state.config.database_url {
            return true;
        }
        handles.retain(|connection| {
            let authorized = allowed.iter().any(|m| &m.id == id)
                && lease_live(state, id, connection.lease_id.as_deref());
            if !authorized {
                connection.handle.abort();
            }
            authorized && !connection.handle.is_finished()
        });
        !handles.is_empty()
    });
}

/// Changes one stored mapping. Fails when it was stopped meanwhile.
fn edit<T>(
    state: &Supervisor,
    id: &str,
    change: impl FnOnce(&rusqlite::Connection, &mut Mapping) -> Result<T>,
) -> Result<T> {
    state.db.with(|conn| {
        let tx =
            rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let saved: String = tx.query_row(
            "SELECT COALESCE((SELECT value FROM kv WHERE key=?1),'[]')",
            [KEY],
            |row| row.get(0),
        )?;
        let mut mappings: Vec<Mapping> = serde_json::from_str(&saved)?;
        let Some(entry) = mappings.iter_mut().find(|entry| entry.id == id) else {
            return Err(Refusal::MappingStopped.into());
        };
        let result = change(&tx, entry)?;
        tx.execute(
            "UPDATE kv SET value=?1 WHERE key=?2",
            [&serde_json::to_string(&mappings)?, KEY],
        )?;
        tx.commit()?;
        Ok(result)
    })
}

/// Ends a mapping's open connections: all of them, or only its guests'.
fn close_connections(state: &Supervisor, id: &str, guests_only: bool) {
    let mut active = active().lock().unwrap();
    if let Some(handles) = active.get_mut(&(state.config.database_url.clone(), id.to_owned())) {
        handles.retain(|entry| {
            let guest = entry
                .lease_id
                .as_deref()
                .is_some_and(|lease| lease.starts_with("guest:"));
            if guest || !guests_only {
                entry.handle.abort();
            }
            guests_only && !guest
        });
    }
}

pub(crate) fn refresh_owner_permissions(state: &Supervisor) {
    guests::drop_ended(state);
    close_unauthorized(state);
    changed(state);
}

const DSH_CONSOLE: &str = "DSH console ";

/// A thread's (or Settings') native DSH console behind an owner-only,
/// embeddable preview (`embed: true`, `thread_id: None`). Console ports are
/// ephemeral, so mappings of consoles that stopped listening are dropped first
/// and they never pile up against the mapping limit.
pub(crate) async fn dsh_console_mapping(
    state: &Supervisor,
    thread_id: &str,
    port: u16,
    authority: MappingAuthority<'_>,
) -> Result<Mapping> {
    for mapping in snapshot(state) {
        if !mapping.label.starts_with(DSH_CONSOLE) || mapping.port == port {
            continue;
        }
        let listening = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, mapping.port)),
        )
        .await
        .is_ok_and(|connected| connected.is_ok());
        if !listening {
            remove_mapping(state, &mapping.id)?;
        }
    }
    let short: String = thread_id.chars().take(8).collect();
    let mapping = create_panel_mapping(state, port, &format!("{DSH_CONSOLE}{short}"), authority)?;
    Ok(mapping)
}

pub(crate) async fn remove(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
) -> Response {
    match remove_mapping(&state, &id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub(crate) fn remove_mapping(state: &Supervisor, id: &str) -> Result<()> {
    remove_mapping_handles(state, id).map(|_| ())
}

fn remove_mapping_handles(state: &Supervisor, id: &str) -> Result<Vec<tokio::task::AbortHandle>> {
    state.db.with(|conn| {
        let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let saved: String = tx.query_row("SELECT COALESCE((SELECT value FROM kv WHERE key=?1),'[]')", [KEY], |r| r.get(0))?;
        let mut mappings: Vec<Mapping> = serde_json::from_str(&saved)?;
        mappings.retain(|m| m.id != id);
        tx.execute("DELETE FROM owner_port_mappings WHERE mapping_id=?1", [id])?;
        tx.execute("DELETE FROM preview_leases WHERE mapping_id=?1", [id])?;
        let mut local = local_mappings(&tx)?;
        local.retain(|local_id| local_id != id);
        tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [LOCAL_KEY, &serde_json::to_string(&local)?])?;
        tx.execute("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [KEY, &serde_json::to_string(&mappings)?])?;
        tx.commit()?;
        Ok(())
    })?;
    lifecycle::forget(state, id);
    let mut pending = Vec::new();
    if let Some(handles) = active()
        .lock()
        .unwrap()
        .remove(&(state.config.database_url.clone(), id.to_owned()))
    {
        for handle in handles {
            handle.handle.abort();
            pending.push(handle.handle);
        }
    }
    changed(state);
    Ok(pending)
}

/// Enabled host previews whose web service runs in `thread`'s process tree, and
/// so ends when that thread is closed, deleted or released. The mapping itself
/// may belong to another thread: creating a port again moves the mapping, not
/// the process that serves it.
pub(crate) async fn served_by_thread(state: &Supervisor, thread: &str) -> Vec<Value> {
    let mappings: Vec<Mapping> = snapshot(state)
        .into_iter()
        .filter(|mapping| mapping.environment_id.is_none())
        .collect();
    let ports: Vec<u16> = mappings.iter().map(|mapping| mapping.port).collect();
    state
        .thread_port_listeners(thread, &ports)
        .await
        .into_iter()
        .filter_map(|listener| {
            let mapping = mappings.iter().find(|m| m.port == listener.port)?;
            Some(
                json!({"port":listener.port,"mappingId":mapping.id,"label":mapping.label,
                "mappingThreadId":mapping.thread_id,"process":listener.name,"pid":listener.pid}),
            )
        })
        .collect()
}

/// The refusal an agent reads when ending `thread` would stop preview services.
pub(crate) fn serving_previews_refusal(action: &str, served: &[Value]) -> String {
    let services = served
        .iter()
        .map(|service| {
            format!(
                "port {} ({}, pid {})",
                service["port"],
                service["process"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or("process"),
                service["pid"]
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "conflict: this thread's processes serve a web preview on {services}; to {action} it ends them and the preview link stops working. \
         Start the service again from a thread that stays open (it must not be a child process of this thread), \
         or repeat with --stop-preview-servers to end it. `pockymoe preview check PORT` shows whether a preview's service is up."
    )
}

/// Why this device will not serve a `preview.open`. The Relay turns it into the
/// page or status the browser sees, so a stopped local service is not mistaken
/// for a broken Relay ([port previews](../../../docs/port-previews.md)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// Nothing accepts connections on the mapped loopback port.
    ServiceNotRunning,
    /// A bound device needs a live lease for this mapping.
    LeaseRequired,
    /// The mapping was stopped, or belongs to a removed owner browser.
    MappingStopped,
    /// The mapping was saved for a removed thread execution environment.
    EnvironmentUnavailable,
    /// The mapping already serves `PREVIEW_STREAMS_PER_MAPPING` connections.
    Busy,
    /// This host mode has previews turned off.
    PreviewsDisabled,
    /// A kept mapping whose service changed or cannot be identified: the port
    /// may answer, but nobody confirmed what does.
    Paused,
}
impl Refusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::ServiceNotRunning => "serviceNotRunning",
            Self::LeaseRequired => "leaseRequired",
            Self::MappingStopped => "mappingStopped",
            Self::EnvironmentUnavailable => "environmentUnavailable",
            Self::Busy => "busy",
            Self::PreviewsDisabled => "previewsDisabled",
            Self::Paused => "paused",
        }
    }
}

/// Tell the Relay at once, so the browser does not wait out the data-channel
/// deadline. A Relay that predates `preview.refused` ignores the frame.
fn refuse(
    outgoing: &crate::bounded_channel::Sender<Value>,
    ticket: &str,
    mapping: &str,
    port: Option<u16>,
    refusal: Refusal,
) {
    // One line per mapping and reason a minute: a page retries many requests.
    static LOGGED: std::sync::OnceLock<Mutex<HashMap<(String, &'static str), std::time::Instant>>> =
        std::sync::OnceLock::new();
    let mut logged = LOGGED.get_or_init(Default::default).lock().unwrap();
    let now = std::time::Instant::now();
    logged.retain(|_, at| now.duration_since(*at) < std::time::Duration::from_secs(60));
    if logged.len() < 256
        && logged
            .insert((mapping.to_owned(), refusal.code()), now)
            .is_none()
    {
        tracing::info!(mapping_id = %mapping, port = ?port, reason = refusal.code(), "port preview connection refused");
    }
    drop(logged);
    let _ = outgoing.send(
        json!({"type":"preview.refused","ticket":ticket,"mappingId":mapping,"reason":refusal.code()}),
    );
}

pub(crate) fn open(
    state: Arc<Supervisor>,
    message: &Value,
    outgoing: &crate::bounded_channel::Sender<Value>,
) {
    let Some(id) = message["mappingId"].as_str() else {
        return;
    };
    let Some(ticket) = message["ticket"]
        .as_str()
        .filter(|s| Uuid::parse_str(s).is_ok())
        .map(str::to_owned)
    else {
        return;
    };
    if !state.host_capabilities.previews {
        return refuse(outgoing, &ticket, id, None, Refusal::PreviewsDisabled);
    }
    let lease = message["leaseId"].as_str().map(str::to_owned);
    // The mapping first: a stopped mapping has no lease left either, and
    // "stopped" is the answer that tells the user what to do.
    let Some(mapping) = snapshot(&state).into_iter().find(|m| m.id == id) else {
        return refuse(outgoing, &ticket, id, None, Refusal::MappingStopped);
    };
    if !lease_live(&state, id, lease.as_deref()) {
        return refuse(
            outgoing,
            &ticket,
            id,
            Some(mapping.port),
            Refusal::LeaseRequired,
        );
    }
    let id = mapping.id.clone();
    let mut handles = active().lock().unwrap();
    if !snapshot(&state)
        .iter()
        .any(|m| m.id == id && m.port == mapping.port)
    {
        return refuse(
            outgoing,
            &ticket,
            &id,
            Some(mapping.port),
            Refusal::MappingStopped,
        );
    }
    if !lease_live(&state, &id, lease.as_deref()) {
        return refuse(
            outgoing,
            &ticket,
            &id,
            Some(mapping.port),
            Refusal::LeaseRequired,
        );
    }
    let handles = handles
        .entry((state.config.database_url.clone(), id.clone()))
        .or_default();
    handles.retain(|h| !h.handle.is_finished());
    if handles.len() >= PREVIEW_STREAMS_PER_MAPPING {
        return refuse(outgoing, &ticket, &id, Some(mapping.port), Refusal::Busy);
    }
    let active_lease = lease.clone();
    let outgoing = outgoing.clone();
    let task = tokio::spawn(async move {
        if !lease_live(&state, &mapping.id, lease.as_deref()) {
            return refuse(
                &outgoing,
                &ticket,
                &mapping.id,
                Some(mapping.port),
                Refusal::LeaseRequired,
            );
        }
        tokio::select! {
            result = connect_mapping(&state, &mapping, &ticket) => {
                match result {
                    Ok(()) => {}
                    Err(error) => match error.downcast_ref::<Refusal>() {
                        Some(refusal) => refuse(&outgoing, &ticket, &mapping.id, Some(mapping.port), *refusal),
                        None => tracing::debug!(%error, port=mapping.port, "port preview stream ended"),
                    },
                }
            }
            _ = watch_mapping(&state, &mapping, lease.as_deref()) => {}
        }
    });
    handles.push(ActiveConnection {
        handle: task.abort_handle(),
        lease_id: active_lease,
    });
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for Refusal {}

async fn watch_mapping(state: &Supervisor, mapping: &Mapping, lease: Option<&str>) {
    loop {
        if !lease_live(state, &mapping.id, lease) {
            return;
        }
        // Sleep to the exact expiry, while rechecking binding changes and renewed
        // leases regularly. Browser revocations also abort the task immediately.
        let remaining = state
            .db
            .with(|c| {
                Ok(c.query_row(
                    "SELECT expires_at FROM preview_leases WHERE lease_id=?1",
                    [lease.unwrap_or("")],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .map(|expiry| expiry - crate::owner_trust::now())
                .unwrap_or(1000))
            })
            .unwrap_or(0);
        tokio::time::sleep(std::time::Duration::from_millis(
            remaining.clamp(1, 1000) as u64
        ))
        .await;
    }
}

async fn connect_preview_socket(
    state: &Supervisor,
    ticket: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let mut url = url::Url::parse(state.config.relay_server_url.as_deref().unwrap_or(""))?;
    let scheme = if matches!(url.scheme(), "https" | "wss") {
        "wss"
    } else {
        "ws"
    };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("Invalid relay URL"))?;
    url.set_path(&format!("/supervisor/port-stream/{ticket}"));
    url.set_query(None);
    let mut request = url.as_str().into_client_request()?;
    request.headers_mut().insert(
        "authorization",
        format!(
            "Bearer {}",
            state.config.relay_agent_token.as_deref().unwrap_or("")
        )
        .parse()?,
    );
    let (socket, _) = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        tokio_tungstenite::connect_async_with_config(request, None, true),
    )
    .await??;
    Ok(socket)
}

trait PreviewIo: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> PreviewIo for T {}
#[cfg(test)]
async fn connect(state: &Supervisor, port: u16, ticket: &str) -> Result<()> {
    connect_target(state, port, ticket, None, None).await
}
async fn connect_mapping(state: &Supervisor, mapping: &Mapping, ticket: &str) -> Result<()> {
    if mapping.environment_id.is_some() {
        return Err(Refusal::EnvironmentUnavailable.into());
    }
    if let Some(pause) = lifecycle::paused(state, &mapping.id) {
        return Err(pause.refusal().into());
    }
    connect_target(
        state,
        mapping.port,
        ticket,
        upstream_cookie(state, &mapping.id),
        Some(mapping),
    )
    .await
}

async fn connect_target(
    state: &Supervisor,
    port: u16,
    ticket: &str,
    cookie: Option<(String, String)>,
    mapping: Option<&Mapping>,
) -> Result<()> {
    // Before the data channel: a refusal names the reason for the Relay, and a
    // connection that cannot be served never occupies a Relay stream.
    let mut _bridge = None;
    let upstream: Box<dyn PreviewIo> = {
        let socket = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            match tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await {
                Ok(s) => Ok(s),
                Err(_) => {
                    tokio::net::TcpStream::connect((std::net::Ipv6Addr::LOCALHOST, port)).await
                }
            }
        })
        .await
        .map_err(|_| Refusal::ServiceNotRunning)?
        .map_err(|_| Refusal::ServiceNotRunning)?;
        if let Some(mapping) = mapping {
            lifecycle::verify_listener(state, mapping).await?;
        }
        socket.set_nodelay(true)?;
        match cookie {
            // Panel services: the device adds their secret to each request.
            Some(cookie) => {
                let (stream, bridge) = crate::preview_cookie::bridge(socket, port, cookie);
                _bridge = Some(bridge);
                Box::new(stream)
            }
            None => Box::new(socket),
        }
    };
    let socket = connect_preview_socket(state, ticket).await?;
    let (mut sink, mut source) = socket.split();
    let (mut read, mut write) = tokio::io::split(upstream);
    {
        let send = async {
            let mut buffer = vec![0; 64 * 1024];
            let mut ping = tokio::time::interval(std::time::Duration::from_secs(20));
            ping.tick().await;
            loop {
                tokio::select! {
                    count = read.read(&mut buffer) => {
                        let count = count?;
                        if count == 0 { sink.close().await?; break; }
                        sink.send(Message::Binary(buffer[..count].to_vec().into())).await?;
                    }
                    _ = ping.tick() => sink.send(Message::Ping(Vec::new().into())).await?,
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        let receive = async {
            while let Some(message) = source.next().await {
                match message? {
                    Message::Binary(bytes) => write.write_all(&bytes).await?,
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            Ok::<_, anyhow::Error>(())
        };
        tokio::pin!(send, receive);
        tokio::select! {
            result=&mut send => {
                result?;
                // Finish the WS close handshake rather than dropping a TCP socket
                // with unread control frames, which can reset a short HTTP reply.
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), &mut receive).await;
            },
            result=&mut receive => result?,
        }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), sink.close()).await;
    Ok(())
}

#[cfg(test)]
mod owner_mapping_tests {
    use super::*;

    #[tokio::test]
    async fn unbound_environment_preview_never_opens_host_loopback() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mapping = Mapping {
            id: "preview".into(),
            port: listener.local_addr().unwrap().port(),
            thread_id: Some("thread".into()),
            environment_id: Some("environment".into()),
            environment_generation: Some(1),
            ..Mapping::default()
        };
        assert!(
            connect_mapping(&state, &mapping, &Uuid::new_v4().to_string())
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }
    use crate::owner_trust::tests::{decoded, encrypted, live_owner};
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn preview_data_socket_disables_nagle() {
        let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url(&format!(
            "http://{}",
            relay.local_addr().unwrap()
        ));
        let client = tokio::spawn(async move {
            connect_preview_socket(&state, &Uuid::new_v4().to_string())
                .await
                .unwrap()
        });
        let (tcp, _) = relay.accept().await.unwrap();
        let _server = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let socket = client.await.unwrap();
        let tokio_tungstenite::MaybeTlsStream::Plain(tcp) = socket.get_ref() else {
            panic!("fixture uses plain WS")
        };
        assert!(
            tcp.nodelay().unwrap(),
            "interactive preview data socket must disable Nagle"
        );
    }

    #[tokio::test]
    async fn preview_bridge_forwards_small_interactive_chunks_promptly() {
        let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url(&format!(
            "http://{}",
            relay.local_addr().unwrap()
        ));
        let app = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = app.local_addr().unwrap().port();
        let bridge =
            tokio::spawn(async move { connect(&state, port, &Uuid::new_v4().to_string()).await });
        let (mut app, _) = app.accept().await.unwrap();
        app.set_nodelay(true).unwrap();
        let (tcp, _) = relay.accept().await.unwrap();
        tcp.set_nodelay(true).unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let start = std::time::Instant::now();
        for value in 0..24_u8 {
            app.write_all(&[value]).await.unwrap();
            let message = tokio::time::timeout(std::time::Duration::from_secs(1), socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert_eq!(message.into_data().as_ref(), &[value]);
        }
        eprintln!(
            "preview bridge: small_chunks=24 elapsed_ms={}",
            start.elapsed().as_millis()
        );
        bridge.abort();
    }

    #[tokio::test]
    async fn leases_are_mapping_scoped_expire_and_local_and_dsh_leases_survive_owner_revocation() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let owner = live_owner(&state);
        let local = create_local_mapping(&state, 3025, "local", None).unwrap();
        let other = create_local_mapping(&state, 3026, "other", None).unwrap();
        let local_lease = local_lease(&state, &local.id).unwrap().unwrap();
        assert!(lease_live(&state, &local.id, Some(&local_lease.lease_id)));
        assert!(!lease_live(&state, &other.id, Some(&local_lease.lease_id)));
        let console = dsh_console_mapping(
            &state,
            "thread",
            3027,
            MappingAuthority::Tunnel(Some(&owner)),
        )
        .await
        .unwrap();
        let console_lease =
            create_lease(&state, &console.id, MappingAuthority::Tunnel(Some(&owner))).unwrap();
        assert!(lease_live(
            &state,
            &console.id,
            Some(&console_lease.lease_id)
        ));
        crate::owner_trust::apply_revocations(
            &state,
            &[crate::owner_trust::tests::browser_revocation(&owner)],
        )
        .unwrap();
        assert!(!lease_live(
            &state,
            &console.id,
            Some(&console_lease.lease_id)
        ));
        assert!(lease_live(&state, &local.id, Some(&local_lease.lease_id)));
        crate::owner_trust::reset_account_trust(&state.config.database_url).unwrap();
        let v = crate::owner_trust::tests::vectors();
        crate::owner_trust::bind_account(
            &state.config.database_url,
            v["account"]["accountPublicKey"].as_str().unwrap(),
            v["enrollment"]["enrollSecret"].as_str().unwrap(),
            None,
        )
        .unwrap();
        assert!(lease_live(&state, &local.id, Some(&local_lease.lease_id)));
        state
            .db
            .with(|c| {
                c.execute(
                    "UPDATE preview_leases SET expires_at=?1 WHERE lease_id=?2",
                    rusqlite::params![crate::owner_trust::now(), local_lease.lease_id],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(!lease_live(&state, &local.id, Some(&local_lease.lease_id)));
    }
    #[tokio::test]
    async fn revocation_and_stop_close_active_preview_tcp_and_websocket() {
        for action in ["revoke", "stop"] {
            let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (_dir, state) = crate::tunnel::tests::state_with_relay_url(&format!(
                "http://{}",
                relay.local_addr().unwrap()
            ));
            let owner = live_owner(&state);
            let app = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mapping =
                create_local_mapping(&state, app.local_addr().unwrap().port(), "local", None)
                    .unwrap();
            let lease =
                create_lease(&state, &mapping.id, MappingAuthority::Tunnel(Some(&owner))).unwrap();
            open(
                state.clone(),
                &json!({"mappingId":mapping.id,"leaseId":lease.lease_id,"ticket":Uuid::new_v4().to_string()}),
            );
            let (mut upstream, _) = app.accept().await.unwrap();
            let (tcp, _) = relay.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
            upstream.write_all(b"live stream").await.unwrap();
            assert_eq!(
                socket.next().await.unwrap().unwrap().into_data().as_ref(),
                b"live stream"
            );
            if action == "revoke" {
                crate::owner_trust::apply_revocations(
                    &state,
                    &[crate::owner_trust::tests::browser_revocation(&owner)],
                )
                .unwrap();
            } else {
                remove_mapping(&state, &mapping.id).unwrap();
            }
            let count = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                upstream.read(&mut [0; 1]),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                count, 0,
                "revocation/stop must close an already established app connection"
            );
            let ended = tokio::time::timeout(std::time::Duration::from_secs(1), socket.next())
                .await
                .unwrap();
            assert!(
                ended.is_none()
                    || ended
                        .as_ref()
                        .is_some_and(|r| r.is_err() || r.as_ref().unwrap().is_close())
            );
        }
    }

    #[tokio::test]
    async fn active_preview_connection_ends_when_lease_expires_without_a_tunnel_heartbeat() {
        let relay = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url(&format!(
            "http://{}",
            relay.local_addr().unwrap()
        ));
        let owner = live_owner(&state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mapping =
            create_local_mapping(&state, listener.local_addr().unwrap().port(), "local", None)
                .unwrap();
        let lease =
            create_lease(&state, &mapping.id, MappingAuthority::Tunnel(Some(&owner))).unwrap();
        state
            .db
            .with(|c| {
                c.execute(
                    "UPDATE preview_leases SET expires_at=?1 WHERE lease_id=?2",
                    rusqlite::params![crate::owner_trust::now() + 250, lease.lease_id],
                )?;
                Ok(())
            })
            .unwrap();
        open(
            state.clone(),
            &json!({"mappingId":mapping.id,"leaseId":lease.lease_id,"ticket":Uuid::new_v4().to_string()}),
        );
        let (mut upstream, _) =
            tokio::time::timeout(std::time::Duration::from_secs(2), listener.accept())
                .await
                .unwrap()
                .unwrap();
        let (socket, _) = relay.accept().await.unwrap();
        let _relay_socket = tokio_tungstenite::accept_async(socket).await.unwrap();
        let count = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            upstream.read(&mut [0; 1]),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(count, 0);
    }

    /// The existing cases only watch the local service; the frame sink is unused.
    fn open(state: Arc<Supervisor>, message: &Value) {
        let (outgoing, _unread) = crate::bounded_channel::channel();
        super::open(state, message, &outgoing);
    }

    #[tokio::test]
    async fn a_refused_open_tells_the_relay_why_instead_of_staying_silent() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let (outgoing, mut frames) = crate::bounded_channel::channel();
        let refused = |frames: &mut crate::bounded_channel::Receiver<Value>| {
            let frame = frames.try_recv();
            frame.map(|frame| {
                assert_eq!(frame["type"], "preview.refused");
                (
                    frame["ticket"].as_str().unwrap().to_owned(),
                    frame["reason"].as_str().unwrap().to_owned(),
                )
            })
        };
        // A mapping the device does not have (stopped, or never created).
        let ticket = Uuid::new_v4().to_string();
        super::open(
            state.clone(),
            &json!({"mappingId":"f".repeat(32),"ticket":ticket}),
            &outgoing,
        );
        assert_eq!(
            refused(&mut frames),
            Some((ticket, "mappingStopped".into()))
        );
        // The incident: the mapping is fine, the service behind it is gone.
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let mapping = create_local_mapping(&state, port, "docs", None).unwrap();
        let ticket = Uuid::new_v4().to_string();
        let started = std::time::Instant::now();
        super::open(
            state.clone(),
            &json!({"mappingId":mapping.id,"ticket":ticket}),
            &outgoing,
        );
        let frame = tokio::time::timeout(std::time::Duration::from_secs(3), frames.recv())
            .await
            .expect("a dead local port is reported, not left to the relay's deadline")
            .unwrap();
        assert_eq!(frame["type"], "preview.refused");
        assert_eq!(frame["ticket"], ticket);
        assert_eq!(frame["mappingId"], mapping.id);
        assert_eq!(frame["reason"], "serviceNotRunning");
        assert!(started.elapsed() < std::time::Duration::from_secs(3));
        // A bound device without a lease for this mapping.
        live_owner(&state);
        let ticket = Uuid::new_v4().to_string();
        super::open(
            state.clone(),
            &json!({"mappingId":mapping.id,"ticket":ticket}),
            &outgoing,
        );
        assert_eq!(refused(&mut frames), Some((ticket, "leaseRequired".into())));
        // A frame without a usable ticket cannot be answered at all.
        super::open(
            state.clone(),
            &json!({"mappingId":mapping.id,"ticket":"x"}),
            &outgoing,
        );
        assert_eq!(refused(&mut frames), None);
    }

    #[test]
    fn the_close_refusal_names_each_service_and_the_way_forward() {
        let message = serving_previews_refusal(
            "close",
            &[
                json!({"port":4310,"process":"node mint","pid":812}),
                json!({"port":5173,"process":"","pid":900}),
            ],
        );
        assert!(message.starts_with("conflict: "), "{message}");
        assert!(
            message.contains("port 4310 (node mint, pid 812)"),
            "{message}"
        );
        assert!(
            message.contains("port 5173 (process, pid 900)"),
            "{message}"
        );
        assert!(message.contains("--stop-preview-servers"), "{message}");
    }

    #[tokio::test]
    async fn strict_preview_requires_live_mapping_specific_owner_lease() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let owner = live_owner(&state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mapping =
            create_local_mapping(&state, listener.local_addr().unwrap().port(), "local", None)
                .unwrap();
        open(
            state.clone(),
            &json!({"mappingId":mapping.id,"ticket":Uuid::new_v4().to_string()}),
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "unsigned open connected without a lease"
        );
        let (r, key, aad) = encrypted(
            &state,
            "POST",
            &format!("/api/port-mappings/{}/lease", mapping.id),
            Value::Null,
            Some(&owner),
        );
        let (status, lease) = decoded(
            crate::tunnel::forward_local(&state, r, None).await,
            &key,
            &aad,
        );
        assert_eq!(status, 200);
        assert!(lease["expiresAt"].as_i64().unwrap() > crate::owner_trust::now() + 28_700_000);
        let open_message = json!({"mappingId":mapping.id,"ticket":Uuid::new_v4().to_string(),"leaseId":lease["leaseId"]});
        open(state.clone(), &open_message);
        let (socket, _) =
            tokio::time::timeout(std::time::Duration::from_secs(2), listener.accept())
                .await
                .unwrap()
                .unwrap();
        crate::owner_trust::apply_revocations(
            &state,
            &[crate::owner_trust::tests::browser_revocation(&owner)],
        )
        .unwrap();
        // Mapping has local provenance, but this browser's connection and lease end.
        assert_eq!(snapshot(&state).len(), 1);
        open(state.clone(), &open_message);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), listener.accept())
                .await
                .is_err()
        );
        drop(socket);
    }
    #[tokio::test]
    async fn signed_owner_lease_endpoint_exists_and_unsigned_or_grantee_is_refused() {
        let (_dir, state, owner, _grant, _cert, key, grantee) =
            crate::grants::tests::fixture().await;
        // Even a recipient of the thread that created the mapping cannot renew
        // its lease; it opens with the lease in the CLI link.
        let mapping = create_local_mapping(&state, 3023, "local", Some("root")).unwrap();
        assert!(lease_live(
            &state,
            &mapping.id,
            Some(&local_lease(&state, &mapping.id).unwrap().unwrap().lease_id)
        ));
        let path = format!("/api/port-mappings/{}/lease", mapping.id);
        let (r, k, aad) = encrypted(&state, "POST", &path, Value::Null, Some(&owner));
        assert_eq!(
            decoded(
                crate::tunnel::forward_local(&state, r, None).await,
                &k,
                &aad
            )
            .0,
            200
        );
        let (r, k, aad) = encrypted(&state, "POST", &path, Value::Null, None);
        assert_eq!(
            decoded(
                crate::tunnel::forward_local(&state, r, None).await,
                &k,
                &aad
            )
            .0,
            401
        );
        assert_eq!(
            crate::grants::tests::request(&state, Some(&grantee), &key, "POST", &path, Value::Null)
                .await
                .0,
            403
        );
    }

    #[tokio::test]
    async fn strict_local_http_mappings_survive_credential_removal_and_reset_but_tunnel_requires_owner(
    ) {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let owner = live_owner(&state);
        let router = crate::http::router(state.clone());
        let input = json!({"port":3003,"label":"Local service"});
        let request = |token: Option<&str>| {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/api/port-mappings")
                .header("content-type", "application/json");
            if let Some(token) = token {
                builder = builder.header("authorization", format!("Bearer {token}"));
            }
            builder.body(Body::from(input.to_string())).unwrap()
        };
        assert_eq!(
            router
                .clone()
                .oneshot(request(None))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let token = crate::auth::login(&state.config, "admin", "secret123")
            .unwrap()
            .0;
        let response = router.oneshot(request(Some(&token))).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let local: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
        let local_id = local["id"].as_str().unwrap();
        let plain = crate::tunnel::forward_local(
            &state,
            json!({"method":"POST","path":"/api/port-mappings","body":input.to_string()}),
            None,
        )
        .await;
        assert_eq!(plain["statusCode"], 403);
        assert_eq!(
            serde_json::from_str::<Value>(plain["body"].as_str().unwrap()).unwrap()["code"],
            "device_strict_mode"
        );
        let (r, key, aad) = encrypted(
            &state,
            "POST",
            "/api/port-mappings",
            json!({"port":3004}),
            None,
        );
        let (status, body) = decoded(
            crate::tunnel::forward_local(&state, r, None).await,
            &key,
            &aad,
        );
        assert_eq!(status, 401);
        assert_eq!(body["code"], "browser_registration_required");
        assert_eq!(snapshot(&state).len(), 1);

        // Signed tunnel requests can reuse local approvals, but cannot demote them.
        let (r, key, aad) = encrypted(&state, "POST", "/api/port-mappings", input, Some(&owner));
        let (status, reused) = decoded(
            crate::tunnel::forward_local(&state, r, None).await,
            &key,
            &aad,
        );
        assert_eq!(status, 200);
        assert_eq!(reused["id"], local_id);
        let (r, key, aad) = encrypted(
            &state,
            "POST",
            "/api/port-mappings",
            json!({"port":3004}),
            Some(&owner),
        );
        assert_eq!(
            decoded(
                crate::tunnel::forward_local(&state, r, None).await,
                &key,
                &aad
            )
            .0,
            200
        );
        assert_eq!(snapshot(&state).len(), 2);

        crate::owner_trust::apply_revocations(
            &state,
            &[crate::owner_trust::tests::browser_revocation(&owner)],
        )
        .unwrap();
        assert!(crate::owner_trust::strict(&state));
        assert_eq!(snapshot(&state).len(), 1);
        assert_eq!(snapshot(&state)[0].id, local_id);
        crate::owner_trust::reset_account_trust(&state.config.database_url).unwrap();
        assert_eq!(snapshot(&state).len(), 1);
        assert_eq!(snapshot(&state)[0].id, local_id);
        let persisted = rusqlite::Connection::open_with_flags(
            &state.config.database_url,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let local_provenance: String = persisted
            .query_row("SELECT value FROM kv WHERE key=?1", [LOCAL_KEY], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Vec<String>>(&local_provenance).unwrap(),
            vec![local_id]
        );
        remove_mapping(&state, local_id).unwrap();
        assert!(snapshot(&state).is_empty());
        assert!(state.db.with(local_mappings).unwrap().is_empty());
    }

    #[tokio::test]
    async fn strict_local_dsh_and_reapproved_owner_mappings_keep_local_provenance() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let owner = live_owner(&state);
        let remote = create_authorized_mapping(
            &state,
            3005,
            "Remote service",
            MappingAuthority::Tunnel(Some(&owner)),
            None,
        )
        .unwrap();
        let reapproved = create_local_mapping(&state, 3005, "Local service", None).unwrap();
        assert_eq!(remote.id, reapproved.id);
        let console = dsh_console_mapping(&state, "local-thread", 3006, MappingAuthority::Local)
            .await
            .unwrap();
        crate::owner_trust::apply_revocations(
            &state,
            &[crate::owner_trust::tests::browser_revocation(&owner)],
        )
        .unwrap();
        let ids: Vec<String> = snapshot(&state).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![remote.id, console.id]);
        crate::owner_trust::reset_account_trust(&state.config.database_url).unwrap();
        assert_eq!(
            snapshot(&state)
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>(),
            ids
        );
    }

    #[tokio::test]
    async fn older_records_stay_owner_only_and_owner_approvals_keep_the_thread() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        state
            .db
            .set_kv(
                KEY,
                &json!([{"id":"a".repeat(32),"port":3010,"label":"old","createdAt":"then"}])
                    .to_string(),
            )
            .unwrap();
        assert_eq!(snapshot(&state)[0].thread_id, None);
        let shared = create_local_mapping(&state, 3011, "shared", Some("thread")).unwrap();
        assert_eq!(shared.thread_id.as_deref(), Some("thread"));
        let web =
            create_authorized_mapping(&state, 3011, "web", MappingAuthority::Local, None).unwrap();
        assert_eq!(web.id, shared.id);
        assert_eq!(web.thread_id.as_deref(), Some("thread"));
        let machine = create_local_mapping(&state, 3011, "machine", None).unwrap();
        assert_eq!(machine.thread_id.as_deref(), Some("thread"));
        let console = dsh_console_mapping(&state, "thread", 3012, MappingAuthority::Local)
            .await
            .unwrap();
        assert_eq!(console.thread_id, None);
        assert!(console.embed);
    }

    #[tokio::test]
    async fn mappings_require_owner_and_are_removed_on_browser_revocation_or_reset() {
        let (_dir, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let legacy =
            create_authorized_mapping(&state, 3001, "legacy", MappingAuthority::Tunnel(None), None)
                .unwrap();
        assert!(snapshot(&state).iter().any(|m| m.id == legacy.id));
        let owner = crate::owner_trust::tests::live_owner(&state);
        assert!(snapshot(&state).is_empty());
        assert!(create_authorized_mapping(
            &state,
            3002,
            "tunnel unsigned",
            MappingAuthority::Tunnel(None),
            None,
        )
        .is_err());
        let mapping = create_authorized_mapping(
            &state,
            3002,
            "owner",
            MappingAuthority::Tunnel(Some(&owner)),
            None,
        )
        .unwrap();
        assert_eq!(snapshot(&state).len(), 1);
        assert_eq!(snapshot(&state)[0].id, mapping.id);
        crate::owner_trust::apply_revocations(
            &state,
            &[crate::owner_trust::tests::browser_revocation(&owner)],
        )
        .unwrap();
        assert!(snapshot(&state).is_empty());
        crate::owner_trust::reset_account_trust(&state.config.database_url).unwrap();
        assert!(!snapshot(&state).iter().any(|m| m.id == mapping.id));
        assert!(snapshot(&state).iter().any(|m| m.id == legacy.id));
    }
}
