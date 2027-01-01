//! Manual copies of templates between one owner's devices. A copy remembers the
//! device and template it came from, so syncing again updates it; an unrelated
//! template of the same name is never overwritten.
use super::{ensure_name_free, incoming, legacy_id, line, write, Template, EDITABLE, NAME_LIMIT};
use crate::peer_link;
use anyhow::{ensure, Context, Result};
use pockymoe_protocol::now_rfc3339;
use pockymoe_runtime::Supervisor;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Where a copy came from, and both sides as they were at the last sync.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Source {
    device_id: String,
    device_name: String,
    template_id: String,
    /// The source's content then; a side that still has it was not edited.
    hash: String,
    /// The source's name then, and the one the copy was given. A copy the owner
    /// renamed keeps its name.
    name: String,
    copied_as: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Device {
    device_id: String,
    device_name: String,
}

/// Which side wins when both were edited.
#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Resolve {
    Source,
    Local,
}

fn differences(local: &Template, remote: &Template) -> Result<Vec<Value>> {
    let (local, remote) = (serde_json::to_value(local)?, serde_json::to_value(remote)?);
    Ok(EDITABLE
        .iter()
        .filter(|field| **field != "name" && local[**field] != remote[**field])
        .map(|field| json!({"field":field, "local":local[*field], "source":remote[*field]}))
        .collect())
}

/// `NAME（DEVICE）`, in the brackets the name's script uses.
fn suffixed(name: &str, device: &str, number: usize) -> String {
    let device: String = device.chars().take(40).collect();
    let label = if number > 1 {
        format!("{} {number}", device.trim_end())
    } else {
        device.trim_end().to_owned()
    };
    let suffix = if name.is_ascii() {
        format!(" ({label})")
    } else {
        format!("（{label}）")
    };
    let room = NAME_LIMIT - suffix.chars().count();
    let name: String = name.chars().take(room).collect();
    format!("{}{suffix}", name.trim_end())
}

/// The source's name while it is free; else with the source device's name, and
/// a number when that is taken as well.
fn free_name(
    templates: &[Template],
    except: Option<&str>,
    remote: &Template,
    device: &str,
) -> String {
    let free = |name: &str| ensure_name_free(templates, name, except).is_ok();
    if free(&remote.name) {
        return remote.name.clone();
    }
    // A copy that already carries a device's name starts from the original one,
    // so names do not collect devices.
    let base = match &remote.source {
        Some(source) if source.copied_as == remote.name => source.name.as_str(),
        _ => remote.name.as_str(),
    };
    let base = [suffixed("", device, 1), format!("（{device}）")]
        .iter()
        .find_map(|suffix| base.strip_suffix(suffix.as_str()))
        .unwrap_or(base);
    (1..)
        .map(|number| suffixed(base, device, number))
        .find(|name| free(name))
        .expect("numbers do not run out")
}

/// Copies `remote` from `device` into this device's templates. `local` are this
/// device's own IDs: a copy of one of its templates syncs back into the original.
pub(super) fn apply(
    conn: &Connection,
    templates: &[Template],
    local: &[Option<String>],
    device: Device,
    remote: &Value,
    resolve: Option<Resolve>,
) -> Result<Value> {
    ensure!(!device.device_id.is_empty(), "source device required");
    line(&device.device_name, "device name", 200)?;
    ensure!(
        !local.iter().flatten().any(|id| *id == device.device_id),
        "choose another device to sync from"
    );
    // A newer device may send fields this version does not know; they are not
    // settings it could apply.
    let origin = serde_json::from_value::<Option<Source>>(remote["source"].clone())
        .ok()
        .flatten();
    let fields: serde_json::Map<_, _> = remote
        .as_object()
        .context("template required")?
        .iter()
        .filter(|(field, _)| EDITABLE.contains(&field.as_str()) || *field == "id")
        .map(|(field, value)| (field.clone(), value.clone()))
        .collect();
    let mut remote = incoming(&Value::Object(fields))?;
    remote.source = origin;
    if remote.id.is_empty() {
        remote.id = legacy_id(&remote.name);
    }
    let link = |base: &str, copied_as: &str| Source {
        device_id: device.device_id.clone(),
        device_name: device.device_name.clone(),
        template_id: remote.id.clone(),
        hash: base.to_owned(),
        name: remote.name.clone(),
        copied_as: copied_as.to_owned(),
    };
    let hash = remote.hash();

    let copy = templates.iter().find(|template| {
        template.source.as_ref().is_some_and(|source| {
            source.device_id == device.device_id && source.template_id == remote.id
        })
    });
    let original = || {
        let source = remote.source.as_ref()?;
        local.iter().flatten().find(|id| **id == source.device_id)?;
        templates
            .iter()
            .find(|template| template.id == source.template_id)
            .map(|template| (template, source.hash.clone()))
    };
    let target = copy
        .map(|template| {
            let base = template.source.as_ref().map(|source| source.hash.clone());
            (template, base.unwrap_or_default())
        })
        .or_else(original)
        // The same template under the same name, for example copied before
        // copies remembered their source: adopt it instead of adding a twin.
        .or_else(|| {
            templates
                .iter()
                .find(|template| template.name == remote.name && template.hash() == hash)
                .map(|template| (template, hash.clone()))
        });

    let Some((stored, base)) = target else {
        let name = free_name(templates, None, &remote, &device.device_name);
        let template = Template {
            id: uuid::Uuid::new_v4().to_string(),
            revision: 1,
            updated_at: Some(now_rfc3339()),
            source: Some(link(&hash, &name)),
            name,
            ..remote.clone()
        };
        write(conn, &template)?;
        return Ok(json!({"status":"created", "template":template, "differences":[]}));
    };

    let edited_here = stored.hash() != base;
    let edited_there = hash != base;
    let differences = differences(stored, &remote)?;
    let take = differences.is_empty() || resolve == Some(Resolve::Source) || !edited_here;
    if !take && resolve.is_none() && edited_there {
        return Ok(json!({"status":"conflict", "template":stored, "differences":differences}));
    }

    let mut next = stored.clone();
    if take {
        next = Template {
            id: stored.id.clone(),
            revision: stored.revision,
            name: stored.name.clone(),
            updated_at: stored.updated_at.clone(),
            source: stored.source.clone(),
            ..remote.clone()
        };
    }
    // The source was renamed and the copy still has the name it was given.
    let renamed = copy.is_some()
        && stored
            .source
            .as_ref()
            .is_some_and(|s| s.copied_as == stored.name && s.name != remote.name);
    if renamed {
        next.name = free_name(templates, Some(&stored.id), &remote, &device.device_name);
    }
    if copy.is_some() || stored.source.is_none() {
        let copied_as = match &stored.source {
            Some(source) if !renamed => source.copied_as.clone(),
            _ => next.name.clone(),
        };
        next.source = Some(link(&hash, &copied_as));
    }
    let changed = renamed || next.hash() != stored.hash();
    if changed {
        next.revision += 1;
        next.updated_at = Some(now_rfc3339());
    }
    if changed || next.source != stored.source {
        write(conn, &next)?;
    }
    let status = match (changed, take) {
        (true, _) => "updated",
        (false, true) => "unchanged",
        (false, false) => "keptLocal",
    };
    Ok(json!({
        "status": status,
        "template": next,
        "differences": if take { Vec::new() } else { differences },
    }))
}

/// `templateSync`: reads the other device's templates over the peer channel and
/// applies the named ones here. Each succeeds or fails on its own.
pub(super) async fn pull(state: &Supervisor, input: &Value, viewer: Option<&str>) -> Result<Value> {
    let target = input["sourceDeviceId"]
        .as_str()
        .context("template sync needs the device to copy from (--device)")?;
    let resolve = serde_json::from_value::<Option<Resolve>>(input["resolve"].clone())?;
    let (id, name) = crate::peer_send::source_device(state, target).await?;
    let listed = peer_link::request_json(
        state,
        &id,
        "/api/peer/cli",
        &json!({"operation":"templates"}),
    )
    .await?;
    let device = Device {
        // The device's own ID outlives its registration at the relay.
        device_id: listed["deviceId"].as_str().unwrap_or(&id).to_owned(),
        device_name: listed["deviceName"]
            .as_str()
            .map(str::to_owned)
            .or(name)
            .unwrap_or_else(|| target.to_owned()),
    };
    pull_from(state, device, &listed, input, resolve, viewer).await
}

pub(super) async fn pull_from(
    state: &Supervisor,
    device: Device,
    listed: &Value,
    input: &Value,
    resolve: Option<Resolve>,
    viewer: Option<&str>,
) -> Result<Value> {
    let listed = listed["templates"]
        .as_array()
        .context("the source device sent no template list")?;
    let names: Vec<&str> = match input["names"].as_array() {
        Some(names) if input["all"] != true => names.iter().filter_map(Value::as_str).collect(),
        _ => listed.iter().filter_map(|t| t["name"].as_str()).collect(),
    };
    let (mut synced, mut failed) = (Vec::new(), Vec::new());
    for name in names {
        let found = listed
            .iter()
            .find(|t| t["name"] == name)
            .or_else(|| listed.iter().find(|t| t["id"] == name));
        let Some(template) = found else {
            failed.push(json!({"template":name, "status":"missing", "error":format!("template `{name}` not found on {}; list it with thread template list --device", device.device_name)}));
            continue;
        };
        let change = super::Change::Sync {
            source: device.clone(),
            template: template.clone(),
            resolve,
        };
        match super::change_checked(state, change, viewer).await {
            Ok(mut reply) if reply["status"] == "conflict" => {
                let local = reply["template"]["name"].clone();
                failed.push(json!({
                    "template": name,
                    "status": "conflict",
                    "localName": local,
                    "differences": reply["differences"].take(),
                    "error": format!("conflict: template `{name}` was edited on both devices; compare the differences, then repeat with --resolve source or --resolve local"),
                }));
            }
            Ok(mut reply) => {
                reply["sourceName"] = json!(name);
                synced.push(reply);
            }
            Err(error) => failed
                .push(json!({"template":name, "status":"failed", "error":format!("{error:#}")})),
        }
    }
    Ok(json!({
        "source": {"deviceId":device.device_id, "deviceName":device.device_name},
        "synced": synced,
        "failed": failed,
    }))
}
