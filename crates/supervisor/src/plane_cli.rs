//! `planeQuery` and `planeShow` of the local CLI (`pockymoe plane`): agents
//! read Plane work items from the Plane plugin's local index
//! (docs/plane.md#querying-work-items). The Plane key stays in the plugin's
//! saved connection; the answer is read-only Plane data.
//!
//! `planeCreate` and `planeComment` write to Plane with the plugin's API
//! connection (docs/plane.md#creating-work-items), behind their own owner
//! switch and an hourly limit the plugin keeps.
use std::sync::Arc;

use anyhow::{bail, ensure, Result};
use pockymoe_runtime::{interaction::AgentRequester, plugins::plane::PLANE_PLUGIN_ID, Supervisor};
use serde_json::Value;

/// What decides whether a caller may read or write Plane data.
#[derive(Debug, Default, Clone, Copy)]
struct Caller {
    owner: bool,
    thread: bool,
    /// A share, a grant or a guest turn reaches the thread's lineage.
    external: bool,
    /// The owner turned on "Let agents on this device query Plane".
    allowed: bool,
    /// The owner turned on "Let agents create Plane work items".
    create_allowed: bool,
    /// The thread runs on a person's profile (docs/device-profiles.md).
    profile: bool,
    /// This device is an org sandbox.
    sandbox: bool,
}

/// Who may create work items and comment: the owner, or a thread of this
/// device that nobody else can drive, on the owner's own login, on a device
/// that is not an org sandbox, once the owner turned writes on.
fn decide_write(c: Caller) -> Result<()> {
    if c.owner {
        return Ok(());
    }
    ensure!(
        c.thread,
        "forbidden: creating Plane work items is only available to this device's own agents"
    );
    ensure!(
        !c.external,
        "forbidden: Plane writes are not available to shared threads, guest turns or threads others can control"
    );
    ensure!(
        !c.profile,
        "forbidden: a thread running on a person's profile cannot use the owner's Plane connection"
    );
    ensure!(
        !c.sandbox,
        "forbidden: Plane writes are not available on an org sandbox"
    );
    ensure!(
        c.create_allowed,
        "forbidden: the owner has not let agents create Plane work items (Settings > Plugins > Plane: Let agents create Plane work items)"
    );
    Ok(())
}

fn decide(c: Caller) -> Result<()> {
    if c.owner {
        return Ok(());
    }
    ensure!(
        c.thread,
        "forbidden: Plane queries are only available to this device's own agents"
    );
    ensure!(
        !c.external,
        "forbidden: Plane queries are not available to shared threads, guest turns or threads others can control"
    );
    ensure!(
        c.allowed,
        "forbidden: the owner has not let agents on this device query Plane (Settings > Plugins > Plane: Let agents on this device query Plane)"
    );
    Ok(())
}

fn caller(state: &Supervisor, requester: AgentRequester<'_>) -> Result<Caller> {
    Ok(match requester {
        AgentRequester::Owner => Caller {
            owner: true,
            ..Caller::default()
        },
        AgentRequester::Thread(thread) => {
            let settings = state.plugin_settings(PLANE_PLUGIN_ID)?.values;
            Caller {
                owner: false,
                thread: true,
                external: crate::grants::lineage_has_external_control(state, thread)?,
                allowed: settings["agentQuery"] == true,
                create_allowed: settings["agentCreate"] == true,
                // Refused for a profile thread (and when that cannot be read).
                profile: state.ensure_owner_connections_allowed(thread).is_err(),
                sandbox: crate::sandboxes::sandbox_mode(state),
            }
        }
        _ => Caller::default(),
    })
}

/// The thread and its ancestors, nearest first.
fn thread_lineage(state: &Supervisor, thread: &str) -> Result<Vec<String>> {
    state.db.with(|c| {
        let mut out = vec![thread.to_string()];
        out.extend(
            c.prepare("WITH RECURSIVE ancestors(id,depth) AS (SELECT parent_thread_id,1 FROM threads WHERE id=?1 UNION ALL SELECT t.parent_thread_id,a.depth+1 FROM threads t JOIN ancestors a ON t.id=a.id WHERE a.depth<16) SELECT id FROM ancestors WHERE id IS NOT NULL ORDER BY depth")?
                .query_map([thread], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        Ok(out)
    })
}

/// The footer's facts, from the credential: the calling thread, a link to its
/// page when a Web origin is known, the owner's relay name and the device.
fn footer(state: &Supervisor, requester: AgentRequester<'_>) -> Value {
    let identity = crate::peer_link::relay_identity(state);
    let mut footer = serde_json::json!({
        "owner": identity.as_ref().and_then(|i| i.owner_name.clone()),
        "device": identity.as_ref().map(|i| i.device_name.clone()).filter(|n| !n.is_empty()),
    });
    if let AgentRequester::Thread(thread) = requester {
        if let Ok(t) = state.get_thread(thread) {
            footer["threadTitle"] = serde_json::json!(t
                .agent_name
                .clone()
                .filter(|n| !n.is_empty())
                .unwrap_or(t.title));
        }
        let origin = state.config.web_origin.clone().or_else(|| {
            crate::owner_trust::binding_status(&state.config.database_url)
                .ok()
                .and_then(|b| b["webOrigin"].as_str().map(str::to_owned))
        });
        if let Some(origin) =
            origin.filter(|o| o.starts_with("https://") || o.starts_with("http://"))
        {
            let origin = origin.trim_end_matches('/');
            footer["threadUrl"] = serde_json::json!(match &identity {
                Some(i) => format!("{origin}/devices/{}/threads/{thread}", i.device_id),
                None => format!("{origin}/threads/{thread}"),
            });
        }
    }
    footer
}

pub(crate) async fn cli(
    state: &Arc<Supervisor>,
    input: &Value,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    let action = match input["operation"].as_str() {
        Some("planeQuery") => "query",
        Some("planeShow") => "show",
        Some("planeCreate") => "create",
        Some("planeComment") => "comment",
        _ => bail!("unknown Plane operation"),
    };
    let write = matches!(action, "create" | "comment");
    let who = caller(state, requester)?;
    if write {
        decide_write(who)?;
    } else {
        decide(who)?;
    }
    let query = action_input(state, input, who, requester, write)?;
    state
        .run_builtin_device_action(PLANE_PLUGIN_ID, action, query)
        .await
}

/// The device action's input: the caller's, without what only the credential
/// may say, plus the footer and (for a thread) its lineage.
fn action_input(
    state: &Supervisor,
    input: &Value,
    who: Caller,
    requester: AgentRequester<'_>,
    write: bool,
) -> Result<Value> {
    let mut query = input.clone();
    if let Some(object) = query.as_object_mut() {
        for key in [
            "operation",
            "threadId",
            "fromThreadId",
            "footer",
            "callerLineage",
        ] {
            object.remove(key);
        }
        if !who.owner {
            object.remove("allowUnknownRef");
        }
    }
    if write {
        // Only the credential says who asked, never the input.
        query["footer"] = footer(state, requester);
        if let AgentRequester::Thread(thread) = requester {
            // A thread may name only Slack reports its lineage received.
            query["callerLineage"] = serde_json::json!(thread_lineage(state, thread)?);
        }
    }
    Ok(query)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::isolation_tests::{cli, setup, thread};
    use serde_json::json;

    #[test]
    fn only_the_owner_and_permitted_local_threads() {
        let ok = |c: Caller| decide(c).is_ok();
        let thread = Caller {
            thread: true,
            allowed: true,
            ..Caller::default()
        };
        assert!(ok(Caller {
            owner: true,
            ..Caller::default()
        }));
        assert!(ok(thread));
        assert!(!ok(Caller {
            allowed: false,
            ..thread
        }));
        assert!(!ok(Caller {
            external: true,
            ..thread
        }));
        assert!(!ok(Caller::default()), "peers and outsiders");
    }

    #[test]
    fn writes_need_their_own_switch_and_refuse_every_borrowed_thread() {
        let ok = |c: Caller| decide_write(c).is_ok();
        let thread = Caller {
            thread: true,
            create_allowed: true,
            ..Caller::default()
        };
        assert!(ok(Caller {
            owner: true,
            ..Caller::default()
        }));
        assert!(ok(thread));
        assert!(
            !ok(Caller {
                create_allowed: false,
                allowed: true,
                ..thread
            }),
            "the query switch does not allow writes"
        );
        for refused in [
            Caller {
                external: true,
                ..thread
            },
            Caller {
                profile: true,
                ..thread
            },
            Caller {
                sandbox: true,
                ..thread
            },
            Caller::default(),
        ] {
            assert!(!ok(refused), "{refused:?}");
        }
    }

    fn set_agent_query(state: &Supervisor, on: bool) {
        let current = state.plugin_settings(PLANE_PLUGIN_ID).unwrap();
        let mut values = current.values.clone();
        values["agentQuery"] = json!(on);
        state
            .save_plugin_settings(
                PLANE_PLUGIN_ID,
                pockymoe_runtime::plugins::PluginSettings {
                    revision: current.revision,
                    values,
                },
            )
            .unwrap();
    }

    #[tokio::test]
    async fn threads_need_the_owners_switch_and_peers_never_reach_plane() {
        let f = setup().await;
        let s = &f.state;
        let own = thread(s, &f.open).await;
        let query = json!({"operation": "planeQuery", "labels": ["bug"]});
        // Allowed callers reach the plugin, which is off here.
        let reached = |e: anyhow::Error| e.to_string().contains("Plane plugin is off");
        assert!(reached(cli(&f, None, query.clone()).await.unwrap_err()));
        let refused = cli(&f, Some(&own), query.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.starts_with("forbidden: the owner has not let agents"),
            "{refused}"
        );
        set_agent_query(s, true);
        assert!(reached(
            cli(&f, Some(&own), query.clone()).await.unwrap_err()
        ));
        assert!(reached(
            cli(
                &f,
                Some(&own),
                json!({"operation": "planeShow", "identifier": "PROJ-1"})
            )
            .await
            .unwrap_err()
        ));
        // Another device.
        let peer = crate::interaction::run_from_peer(s, query.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            peer.starts_with("forbidden: Plane queries are only"),
            "{peer}"
        );
        // A thread someone else drove (a guest turn) stays out.
        let guest = thread(s, &f.open).await;
        s.db.with(|c| {
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,ordinal,display_prompt,origin) VALUES('g1',?1,'completed',1,'hi','guest')",
                [&guest],
            )?;
            Ok(())
        })
        .unwrap();
        let shared = cli(&f, Some(&guest), query).await.unwrap_err().to_string();
        assert!(
            shared.starts_with("forbidden: Plane queries are not available to shared"),
            "{shared}"
        );
    }

    fn set(state: &Supervisor, key: &str, on: bool) {
        let current = state.plugin_settings(PLANE_PLUGIN_ID).unwrap();
        let mut values = current.values.clone();
        values[key] = json!(on);
        state
            .save_plugin_settings(
                PLANE_PLUGIN_ID,
                pockymoe_runtime::plugins::PluginSettings {
                    revision: current.revision,
                    values,
                },
            )
            .unwrap();
    }

    #[tokio::test]
    async fn creating_work_items_has_its_own_switch() {
        let f = setup().await;
        let s = &f.state;
        let own = thread(s, &f.open).await;
        let create = json!({"operation": "planeCreate", "project": "CLOUD", "title": "Crash",
            "footer": {"threadTitle": "forged", "owner": "someone else"}});
        let reached = |e: anyhow::Error| e.to_string().contains("Plane plugin is off");
        // The owner reaches the plugin (off here); a thread needs the switch.
        assert!(reached(cli(&f, None, create.clone()).await.unwrap_err()));
        set(s, "agentQuery", true);
        let refused = cli(&f, Some(&own), create.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            refused.starts_with("forbidden: the owner has not let agents create Plane work items"),
            "{refused}"
        );
        set(s, "agentCreate", true);
        assert!(reached(
            cli(&f, Some(&own), create.clone()).await.unwrap_err()
        ));
        assert!(reached(
            cli(
                &f,
                Some(&own),
                json!({"operation": "planeComment", "identifier": "CLOUD-1", "body": "hi"})
            )
            .await
            .unwrap_err()
        ));
        let peer = crate::interaction::run_from_peer(s, create.clone())
            .await
            .unwrap_err()
            .to_string();
        assert!(
            peer.starts_with("forbidden: creating Plane work items is only"),
            "{peer}"
        );
        let guest = thread(s, &f.open).await;
        s.db.with(|c| {
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,ordinal,display_prompt,origin) VALUES('g2',?1,'completed',1,'hi','guest')",
                [&guest],
            )?;
            Ok(())
        })
        .unwrap();
        let shared = cli(&f, Some(&guest), create).await.unwrap_err().to_string();
        assert!(
            shared.starts_with("forbidden: Plane writes are not available to shared"),
            "{shared}"
        );
    }

    #[tokio::test]
    async fn only_the_credential_names_the_lineage_and_only_the_owner_skips_the_ref_check() {
        let f = setup().await;
        let s = &f.state;
        let own = thread(s, &f.open).await;
        let input = json!({"operation": "planeCreate", "slackRef": "slack:T1:C2:1764800000.000001",
            "allowUnknownRef": true, "callerLineage": ["forged"]});
        let t = AgentRequester::Thread(&own);
        let shaped = action_input(s, &input, caller(s, t).unwrap(), t, true).unwrap();
        assert_eq!(shaped["callerLineage"], json!([own]));
        assert!(shaped.get("allowUnknownRef").is_none(), "{shaped}");
        let o = AgentRequester::Owner;
        let shaped = action_input(s, &input, caller(s, o).unwrap(), o, true).unwrap();
        assert!(shaped.get("callerLineage").is_none(), "{shaped}");
        assert_eq!(shaped["allowUnknownRef"], true);
    }

    #[tokio::test]
    async fn the_footer_comes_from_the_credential() {
        let f = setup().await;
        let own = thread(&f.state, &f.open).await;
        let footer = footer(&f.state, AgentRequester::Thread(&own));
        assert!(footer["threadTitle"].is_string(), "{footer}");
        assert!(
            footer.get("threadUrl").is_none(),
            "no Web origin known: {footer}"
        );
        let owner = super::footer(&f.state, AgentRequester::Owner);
        assert!(owner.get("threadTitle").is_none(), "{owner}");
    }
}
