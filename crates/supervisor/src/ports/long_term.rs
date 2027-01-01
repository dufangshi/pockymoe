//! Keeping a mapping's address: making it long-term, and binding it again when
//! its service was replaced (docs/port-previews.md#long-term-mappings).
use super::lifecycle::{answer, current, identity, kept, protected, same_listener};
use super::*;
use anyhow::ensure;
use pockymoe_runtime::ListenerIdentity;
use sha2::{Digest, Sha256};

/// Local callers hold the device's own credential. Through the Relay it takes
/// the owner; `guests` also asks for a registered browser on a device without
/// protection, as sharing does.
fn authorize(state: &Supervisor, authority: MappingAuthority<'_>, guests: bool) -> Result<()> {
    match authority {
        MappingAuthority::Local => Ok(()),
        MappingAuthority::Tunnel(Some(owner)) => {
            ensure!(
                state.db.with(|conn| owner_in(conn, owner))?,
                "Owner required"
            );
            Ok(())
        }
        MappingAuthority::Tunnel(None) => {
            ensure!(
                !guests && !crate::owner_trust::strict(state),
                "Enable device protection and register this browser first"
            );
            Ok(())
        }
    }
}

fn relay_device(state: &Supervisor) -> Option<String> {
    crate::peer_link::relay_identity(state).map(|relay| relay.device_id)
}

/// The systemd unit behind the port now, if there is one.
pub(super) async fn service(port: u16) -> Option<Service> {
    let found = tokio::task::spawn_blocking(move || pockymoe_runtime::managed_service(port))
        .await
        .ok()??;
    Some(Service {
        unit: found.unit,
        fingerprint: found.fingerprint,
    })
}

/// Notes which unit serves a bound mapping, so that a restart of that unit can
/// be recognized. Best effort: without one, a person confirms the restart.
pub(super) async fn remember_service(state: &Supervisor, id: &str) {
    let result = async {
        let mapping = current(state, id)?;
        let unit = service(mapping.port).await;
        // The unit was read for the port; it counts only for this listener.
        if !same_listener(&mapping, &identity(mapping.port).await?) {
            return Ok(());
        }
        if unit == mapping.service {
            return Ok(());
        }
        edit(state, id, |_, entry| {
            if entry.listener == mapping.listener && entry.listener_epoch == mapping.listener_epoch
            {
                entry.service = unit;
            }
            Ok(())
        })
    };
    let result: Result<()> = result.await;
    if let Err(error) = result {
        tracing::debug!(%error, mapping_id = %id, "could not read a preview's service unit");
    }
}

/// Makes a mapping long-term in place: same ID, address, holder and access.
/// False when it already was.
pub(crate) async fn promote(
    state: &Supervisor,
    mapping: &Mapping,
    authority: MappingAuthority<'_>,
) -> Result<bool> {
    authorize(state, authority, false)?;
    ensure!(
        !protected(state, mapping),
        "Device panels have their own addresses and cannot be kept"
    );
    if current(state, &mapping.id)?.persistent {
        return Ok(false);
    }
    let checked = pin_if_running(state, mapping).await?;
    ensure!(
        checked.listener.is_none()
            || (checked.listener_epoch.is_some()
                && checked.listener.as_ref().is_some_and(|ids| !ids.is_empty())),
        "This device cannot verify which service listens on port {}, so its address cannot be kept",
        mapping.port
    );
    let device = relay_device(state);
    edit(state, &mapping.id, |_, entry| {
        ensure!(
            entry.thread_id == mapping.thread_id
                && entry.listener == checked.listener
                && !lifecycle::internal(entry),
            "The mapping changed meanwhile. Try again"
        );
        entry.persistent = true;
        entry.home_device = device;
        entry.reserved_at = entry.listener.is_none().then(crate::owner_trust::now);
        Ok(())
    })?;
    if checked.listener.is_some() {
        remember_service(state, &mapping.id).await;
    }
    changed(state);
    Ok(true)
}

/// Binds the mapping to `found`, provided nothing about it changed since
/// `seen` was read.
pub(super) fn bind_to(
    state: &Supervisor,
    seen: &Mapping,
    found: &ListenerIdentity,
    confirmed: Option<Option<Service>>,
) -> Result<()> {
    let device = relay_device(state);
    edit(state, &seen.id, |_, entry| {
        ensure!(
            entry.listener == seen.listener
                && entry.listener_epoch == seen.listener_epoch
                && entry.guest == seen.guest
                && entry.thread_id == seen.thread_id
                && entry.persistent == seen.persistent
                && entry.home_device == seen.home_device,
            "The mapping changed meanwhile. Try again"
        );
        entry.listener = Some(found.ids.clone());
        entry.listener_epoch = found.epoch.clone();
        entry.reserved_at = None;
        if let Some(service) = confirmed {
            entry.service = service;
            if device.is_some() {
                entry.home_device = device;
            }
        }
        Ok(())
    })
}

/// What a confirmation covers: this listener, and exactly the access that
/// comes back with it. Anything else needs a new look.
fn confirmation(seen: &Mapping, found: &ListenerIdentity, device: Option<&str>) -> Result<String> {
    let scope = serde_json::to_vec(&json!([
        seen.id,
        seen.port,
        seen.thread_id,
        seen.persistent,
        seen.listener,
        seen.listener_epoch,
        seen.guest,
        found.ids,
        found.epoch,
        device
    ]))?;
    Ok(hex::encode(&Sha256::digest(&scope)[..16]))
}

/// Points a paused mapping at the service that listens now. Without `confirm`
/// it changes nothing and says which service that is and what access would
/// return, with the value that confirms exactly this.
pub(crate) async fn rebind(
    state: &Supervisor,
    mapping: &Mapping,
    confirm: Option<&str>,
    authority: MappingAuthority<'_>,
) -> Result<Value> {
    let seen = current(state, &mapping.id)?;
    authorize(state, authority, seen.guest.is_some())?;
    ensure!(
        kept(&seen) && !protected(state, &seen),
        "Only a long-term or shared mapping can be bound again. Create a new mapping instead"
    );
    let found = identity(seen.port).await?;
    ensure!(
        !found.ids.is_empty() && found.epoch.is_some(),
        "No verifiable HTTP service listens on 127.0.0.1:{}. Start it first, then bind again",
        seen.port
    );
    let device = relay_device(state);
    let moved = matches!((&seen.home_device, &device), (Some(home), Some(now)) if home != now);
    if !moved && same_listener(&seen, &found) {
        lifecycle::probe(state, &seen).await?;
        let mut result = view(state, &current(state, &seen.id)?);
        result["rebound"] = json!(false);
        return Ok(result);
    }
    let port = seen.port;
    let processes =
        tokio::task::spawn_blocking(move || pockymoe_runtime::listener_processes(port)).await?;
    let unit = service(port).await;
    ensure!(
        lifecycle::reachable(port).await,
        "The service on 127.0.0.1:{port} does not answer HTTP. Check it, then bind again"
    );
    ensure!(
        identity(port).await? == found,
        "The service on port {port} changed during the check. Try again"
    );
    let expected = confirmation(&seen, &found, device.as_deref())?;
    let Some(confirm) = confirm else {
        let shown = view(state, &seen);
        return Ok(json!({
            "confirmationRequired":true,"confirm":expected,"id":seen.id,"port":port,
            "label":seen.label,
            "service":{"port":port,"unit":unit.map(|unit| unit.unit),
                "processes":processes.iter().map(|process| json!({"pid":process.pid,"name":process.name})).collect::<Vec<_>>()},
            "previousUnit":seen.service.as_ref().map(|unit| &unit.unit),
            "restores":{"threadId":seen.thread_id,"persistent":seen.persistent,"sharing":shown["sharing"]},
            "paused":shown["paused"],
        }));
    };
    ensure!(
        confirm == expected,
        "The service or the access of this mapping changed since you checked. Look at it again"
    );
    // Connections to the previous service, if any are left, end first.
    close_connections(state, &seen.id, false);
    bind_to(state, &seen, &found, Some(unit))?;
    lifecycle::forget(state, &seen.id);
    guests::drop_ended(state);
    lifecycle::probe(state, &current(state, &seen.id)?).await?;
    changed(state);
    let mut result = view(state, &current(state, &seen.id)?);
    result["rebound"] = json!(true);
    Ok(result)
}

/// `POST /api/port-mappings/{id}/promote`
pub(crate) async fn promote_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
) -> Response {
    let Ok(mapping) = current(&state, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let authority = MappingAuthority::for_request(
        forwarded.as_ref().map(|value| &value.0),
        owner.as_ref().map(|value| &value.0),
    );
    let result = async {
        promote(&state, &mapping, authority).await?;
        Ok(view(&state, &current(&state, &id)?))
    };
    answer(result.await)
}

/// `POST /api/port-mappings/{id}/rebind`: `{confirm?}`
pub(crate) async fn rebind_endpoint(
    State(state): State<Arc<Supervisor>>,
    Path(id): Path<String>,
    owner: Option<Extension<crate::owner_trust::BrowserPrincipal>>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    Json(input): Json<Value>,
) -> Response {
    let Ok(mapping) = current(&state, &id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let authority = MappingAuthority::for_request(
        forwarded.as_ref().map(|value| &value.0),
        owner.as_ref().map(|value| &value.0),
    );
    answer(rebind(&state, &mapping, input["confirm"].as_str(), authority).await)
}
