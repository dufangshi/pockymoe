//! `planeQuery` and `planeShow` of the local CLI (`pockymoe plane`): agents
//! read Plane work items from the Plane plugin's local index
//! (docs/plane.md#querying-work-items). The Plane key stays in the plugin's
//! saved connection; the answer is read-only Plane data.
use std::sync::Arc;

use anyhow::{bail, ensure, Result};
use pockymoe_runtime::{interaction::AgentRequester, plugins::plane::PLANE_PLUGIN_ID, Supervisor};
use serde_json::Value;

/// What decides whether a caller may read Plane data.
#[derive(Debug, Default, Clone, Copy)]
struct Caller {
    owner: bool,
    thread: bool,
    /// The thread runs in an isolated environment.
    isolated: bool,
    /// A share, a grant or a guest turn reaches the thread's lineage.
    external: bool,
    /// The owner turned on "Let agents on this device query Plane".
    allowed: bool,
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
        !c.isolated,
        "forbidden: Plane queries are not available inside an isolated environment"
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
    let allowed = || -> Result<bool> {
        Ok(state.plugin_settings(PLANE_PLUGIN_ID)?.values["agentQuery"] == true)
    };
    Ok(match requester {
        AgentRequester::Owner => Caller {
            owner: true,
            ..Caller::default()
        },
        AgentRequester::Thread(thread) => Caller {
            thread: true,
            isolated: pockymoe_runtime::execution::current().is_some()
                || state.environments.for_thread(thread)?.is_some(),
            external: crate::grants::lineage_has_external_control(state, thread)?,
            allowed: allowed()?,
            ..Caller::default()
        },
        _ => Caller::default(),
    })
}

pub(crate) async fn cli(
    state: &Arc<Supervisor>,
    input: &Value,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    decide(caller(state, requester)?)?;
    let action = match input["operation"].as_str() {
        Some("planeQuery") => "query",
        Some("planeShow") => "show",
        _ => bail!("unknown Plane operation"),
    };
    let mut query = input.clone();
    if let Some(object) = query.as_object_mut() {
        for key in ["operation", "threadId", "fromThreadId"] {
            object.remove(key);
        }
    }
    state
        .run_builtin_device_action(PLANE_PLUGIN_ID, action, query)
        .await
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
            isolated: true,
            ..thread
        }));
        assert!(!ok(Caller {
            external: true,
            ..thread
        }));
        assert!(!ok(Caller::default()), "peers and outsiders");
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
}
