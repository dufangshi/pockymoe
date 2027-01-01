use super::*;
use crate::{
    grants::tests::request,
    isolation_tests::{cli, setup, thread, Fixture},
    model_catalog::tests::{offer, save},
    owner_trust::tests::{bound_peer, live_owner_for_device, session_key},
    tunnel::forward_local,
};

const KEY: &str = "fixture-private-key";

fn op(name: &str, connection: &str) -> Value {
    json!({"operation":name,"connectionId":connection})
}
fn with(mut input: Value, key: &str, value: Value) -> Value {
    input[key] = value;
    input
}
async fn refused(f: &Fixture, caller: &str, input: Value) -> String {
    let error = cli(f, Some(caller), input).await.unwrap_err().to_string();
    assert!(error.starts_with("forbidden: "), "{error}");
    error
}

#[tokio::test]
async fn being_allowed_to_call_never_allows_managing() {
    let f = setup().await;
    let me = thread(&f.state, &f.open).await;
    let c = save(&f, "Gateway", "openai_responses", "m");
    saved::set_agent_access(&dir(&f.state), &c.id, true).unwrap();
    let create = json!({"operation":"modelCreate","fields":{"name":"n","protocol":"openai_chat",
        "baseUrl":"http://127.0.0.1:9","apiKey":"k"}});
    let operations = [
        create.clone(),
        with(op("modelUpdate", &c.id), "fields", json!({"name":"x"})),
        with(op("modelDelete", &c.id), "force", json!(true)),
        with(op("modelAccess", &c.id), "enabled", json!(true)),
        with(op("modelSync", &c.id), "toDevice", json!("elsewhere")),
    ];
    for input in &operations {
        assert!(refused(&f, &me, input.clone()).await.contains("--manage"));
    }
    let manage = json!({"operation":"modelManagement","enabled":true});
    refused(&f, &me, manage.clone()).await;
    cli(&f, None, manage).await.unwrap();
    // Still only the owner hands the permission out.
    refused(
        &f,
        &me,
        json!({"operation":"modelManagement","enabled":true}),
    )
    .await;
    let made = cli(&f, Some(&me), create).await.unwrap();
    assert_eq!(made["connection"]["callable"], false);
    assert!(!made.to_string().contains("\"k\""));
    // A guest turn in the thread ends it, and other devices never have it.
    f.state
        .db
        .with(|conn| {
            conn.execute("INSERT INTO thread_turns(id,thread_id,ordinal,status,started_at,origin) VALUES('g',?1,1,'completed','2026-01-01T00:00:00Z','guest')", [&me])?;
            Ok(())
        })
        .unwrap();
    for input in operations {
        assert!(refused(&f, &me, input.clone()).await.contains("shared"));
        assert!(crate::interaction::run_from_peer(&f.state, input)
            .await
            .is_err());
    }
}

#[tokio::test]
async fn an_update_keeps_private_values_and_never_sends_the_key_elsewhere() {
    let f = setup().await;
    let c = save(&f, "Gateway", "openai_responses", "m");
    let root = dir(&f.state);
    let update = |fields: Value| with(op("modelUpdate", "gateway"), "fields", fields);
    let stale = with(update(json!({"name":"x"})), "revision", json!("old"));
    assert!(cli(&f, None, stale)
        .await
        .unwrap_err()
        .to_string()
        .starts_with("conflict: "));
    for fields in [
        json!({"baseUrl":"http://127.0.0.1:9/v1"}),
        json!({"protocol":"openai_chat"}),
        // The key alone is not enough while private headers are saved.
        json!({"baseUrl":"http://127.0.0.1:9/v1","apiKey":"new"}),
    ] {
        assert!(cli(&f, None, update(fields)).await.is_err());
    }
    let result = cli(&f, None, update(json!({"model":"next","name":"Gateway"})))
        .await
        .unwrap();
    assert!(!result.to_string().contains(KEY) && !result.to_string().contains("private-header"));
    assert_eq!(result["connection"]["headers"], json!(["x-team"]));
    let now = saved::get(&root, &c.id).unwrap();
    assert_eq!((now.model.as_str(), now.api_key.as_str()), ("next", KEY));
    assert_eq!(now.headers["x-team"], "private-header");
    // A value the parser rejects is not repeated in the error.
    let wrong = update(json!({"apiKey":["sk-oops"]}));
    assert!(!cli(&f, None, wrong)
        .await
        .unwrap_err()
        .to_string()
        .contains("sk-oops"));
}

#[tokio::test]
async fn a_used_connection_needs_force_and_an_agreed_impact() {
    let f = setup().await;
    let c = save(&f, "Gateway", "openai_responses", "ios-e2e-stream");
    let root = dir(&f.state);
    offer(&f, "codex", &c);
    saved::apply_at(&root, &c, "codex", "", &f.state.upstream_home("codex")).unwrap();
    let me = thread(&f.state, &f.open).await;
    let pinned = format!("pmthread-{}-ios-e2e-stream", c.id);
    let set = |sql: &str, value: &str| {
        f.state
            .db
            .with(|conn| {
                conn.execute(sql, [value, &me])?;
                Ok(())
            })
            .unwrap()
    };
    set("UPDATE threads SET model=?1 WHERE id=?2", &pinned);
    f.state
        .db
        .set_kv(
            "thread-template:Mine",
            &json!({"name":"Mine","description":"","provider":"codex","agentId":"codex","model":pinned,
                "reasoningEffort":null,"runMode":null})
            .to_string(),
        )
        .unwrap();
    let refused = cli(&f, None, op("modelDelete", "Gateway")).await.unwrap();
    assert_eq!(refused["code"], "connection_in_use");
    let plan = &refused["plan"];
    let kinds: Vec<_> = plan["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["kind"].as_str().unwrap(), d["signInRequired"] == true))
        .collect();
    assert_eq!(kinds, [("default", true), ("threadSource", false)]);
    assert_eq!(plan["threads"][0]["threadId"], me.as_str());
    assert_eq!(plan["templates"], json!(["Mine"]));
    assert!(saved::get(&root, &c.id).is_ok());

    // A running session keeps it, even with force.
    let force = with(op("modelDelete", "Gateway"), "force", json!(true));
    set("UPDATE threads SET status=?1 WHERE id=?2", "running");
    let busy = cli(&f, None, force.clone()).await.unwrap();
    assert_eq!(busy["code"], "harness_busy");
    assert!(saved::binding(&root, "codex").unwrap().is_some());
    set("UPDATE threads SET status=?1 WHERE id=?2", "idle");

    // What was agreed to has to be what happens.
    let agreed = plan["impact"].as_str().unwrap();
    assert!(matches!(
        delete(&f.state, &c.id, true, Some("older"), AgentRequester::Owner)
            .await
            .unwrap(),
        Deletion::Refused(Refusal {
            code: "impact_changed",
            ..
        })
    ));
    let Deletion::Done(done) = delete(&f.state, &c.id, true, Some(agreed), AgentRequester::Owner)
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(done["deleted"], true);
    assert!(saved::get(&root, &c.id).is_err());
    assert!(saved::binding(&root, "codex").unwrap().is_none());
    let config = std::fs::read_to_string(f.state.upstream_home("codex").join("auth.json")).unwrap();
    assert!(!config.contains(KEY));
    // The session and the template still name the source, and fail by name.
    assert_eq!(f.state.get_thread(&me).unwrap().model.unwrap(), pinned);
    let error = cli(
        &f,
        None,
        json!({"operation":"createConfigured","template":"Mine","workspaceId":f.open,"fromThreadId":me}),
    )
    .await
    .unwrap_err();
    assert!(
        error.is::<crate::thread_templates::TemplateUnavailable>(),
        "{error}"
    );
    assert!(error.to_string().contains(&pinned), "{error}");

    // Nothing uses this one, so it simply goes; call permission does not count.
    let free = save(&f, "Free", "openai_chat", "m");
    saved::set_agent_access(&root, &free.id, true).unwrap();
    let done = cli(&f, None, op("modelDelete", "Free")).await.unwrap();
    assert_eq!(done["deleted"], true);
}

#[tokio::test]
async fn git_text_generation_and_plugins_are_named_before_deleting() {
    let f = setup().await;
    let c = save(&f, "Gateway", "openai_chat", "m");
    let setting = json!({"source":"upstream","connectionId":c.id,"instructions":""});
    f.state
        .db
        .set_kv(TEXT_GENERATION, &setting.to_string())
        .unwrap();
    let refused = cli(&f, None, op("modelDelete", &c.id)).await.unwrap();
    assert_eq!(refused["plan"]["dependencies"][0]["kind"], "setting");
    let quality = "pockymoe.content-quality";
    f.state.set_plugin_enabled(quality, true).unwrap();
    let mut settings = f.state.plugin_settings(quality).unwrap();
    settings.values["connectionId"] = json!(c.id);
    f.state.save_plugin_settings(quality, settings).unwrap();
    let force = with(op("modelDelete", &c.id), "force", json!(true));
    let refused = cli(&f, None, force.clone()).await.unwrap();
    assert_eq!(refused["code"], "plugin_connection_in_use");
    f.state.set_plugin_enabled(quality, false).unwrap();
    assert_eq!(cli(&f, None, force).await.unwrap()["deleted"], true);
}

#[tokio::test]
async fn a_test_names_its_stage_and_its_result_belongs_to_one_revision() {
    let f = setup().await;
    let me = thread(&f.state, &f.open).await;
    let c = save(&f, "Gateway", "openai_chat", "m");
    let root = dir(&f.state);
    let mut local = c.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    local.base_url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    saved::upsert(&root, local).unwrap();
    // A thread pays only through connections that are open to it.
    assert!(cli(&f, Some(&me), op("modelTest", &c.id)).await.is_err());
    saved::set_agent_access(&root, &c.id, true).unwrap();
    let report = cli(&f, Some(&me), op("modelTest", &c.id)).await.unwrap();
    assert_eq!(
        (&report["ok"], &report["stage"]),
        (&json!(false), &json!("network"))
    );
    assert!(!report.to_string().contains(KEY));
    let now = saved::get(&root, &c.id).unwrap();
    assert_eq!(health(&f.state, &now)["code"], "connection_failed");
    saved::upsert(&root, now).unwrap();
    assert_eq!(
        health(&f.state, &saved::get(&root, &c.id).unwrap()),
        Value::Null
    );
}

struct Device {
    f: Fixture,
    id: String,
}
async fn device() -> Device {
    let f = setup().await;
    let id = uuid::Uuid::new_v4().to_string();
    live_owner_for_device(&f.state, &id);
    bound_peer(&f.state, &id);
    f.state.set_peer_access(true).unwrap();
    Device { f, id }
}
/// Carries peer requests from one device to another, as the relay would.
fn link(from: &Device, to: &Device) -> tokio::task::JoinHandle<()> {
    let (connection, mut out) = crate::peer_link::tests::connected(&from.f.state, &from.id);
    let (target, caller) = (to.f.state.clone(), from.id.clone());
    let connection = Arc::new(connection);
    tokio::spawn(async move {
        while let Some(frame) = out.recv().await {
            if frame["type"] != "peer.request" {
                continue;
            }
            assert!(!frame.to_string().contains(KEY));
            let connection = connection.clone();
            let (target, caller) = (target.clone(), caller.clone());
            tokio::spawn(async move {
                let response = forward_local(
                    &target,
                    frame["payload"].clone(),
                    Some(PeerCaller {
                        device_id: caller,
                        device_name: "Peer".into(),
                        user_id: "same-owner".into(),
                        shared_control: None,
                    }),
                )
                .await;
                connection.receive(&json!({"type":"peer.response","requestId":frame["requestId"],"payload":response}));
            });
        }
    })
}

#[tokio::test]
async fn sync_needs_the_other_devices_switch_and_an_explicit_replace() {
    let (a, b) = (device().await, device().await);
    let links = [link(&a, &b), link(&b, &a)];
    let c = save(&b.f, "Gateway", "openai_chat", "m");
    saved::set_agent_access(&dir(&b.f.state), &c.id, true).unwrap();
    let pull = with(op("modelSync", "gateway"), "fromDevice", json!(b.id));
    let error = cli(&a.f, None, pull.clone()).await.unwrap_err();
    assert!(error.to_string().contains("has not let"), "{error}");
    set_management(&b.f.state, true).unwrap();
    let result = cli(&a.f, None, pull.clone()).await.unwrap();
    assert_eq!(result["synced"], true, "{result}");
    assert!(!result.to_string().contains(KEY));
    // The copy works, but is neither applied nor open to agents here.
    let copy = saved::get(&dir(&a.f.state), &c.id).unwrap();
    assert_eq!(
        (copy.api_key.as_str(), copy.revision.as_str()),
        (KEY, c.revision.as_str())
    );
    assert_eq!(result["connection"]["callable"], false);
    assert!(saved::binding(&dir(&a.f.state), "codex").unwrap().is_none());
    assert_eq!(
        cli(&a.f, None, pull.clone()).await.unwrap()["upToDate"],
        true
    );

    // Both changed: nothing is overwritten without a word.
    let mut edited = copy.clone();
    edited.name = "Renamed here".into();
    saved::upsert(&dir(&a.f.state), edited).unwrap();
    let pull = with(op("modelSync", &c.id), "fromDevice", json!(b.id));
    let conflict = cli(&a.f, None, pull.clone()).await.unwrap();
    assert_eq!(conflict["code"], "sync_conflict");
    assert_eq!(
        saved::get(&dir(&a.f.state), &c.id).unwrap().name,
        "Renamed here"
    );
    // The other way round, the owner's own CLI offers a copy to the switch over there.
    let push = with(op("modelSync", &c.id), "toDevice", json!(b.id));
    let conflict = cli(&a.f, None, push.clone()).await.unwrap();
    assert_eq!(conflict["code"], "sync_conflict");
    assert_eq!(conflict["remoteRevision"], c.revision.as_str());
    let pushed = cli(&a.f, None, with(push.clone(), "replace", json!(true)))
        .await
        .unwrap();
    assert_eq!(pushed["synced"], true, "{pushed}");
    assert_eq!(
        saved::get(&dir(&b.f.state), &c.id).unwrap().name,
        "Renamed here"
    );
    set_management(&b.f.state, false).unwrap();
    assert!(cli(&a.f, None, push).await.is_err());

    // A grant that rests on the switch dies with it.
    let grant = connections::issue_device_grant(&b.f.state, &c, &a.id, false).unwrap();
    let error = connections::pull(&a.f.state, &b.id, &c.id, &c.revision, &grant, None).await;
    assert!(error.is_err());
    for link in links {
        link.abort();
    }
}

#[tokio::test]
async fn another_devices_catalog_survives_it_going_offline_as_a_snapshot() {
    let (a, b) = (device().await, device().await);
    let forward = link(&a, &b);
    let c = save(&b.f, "Gateway", "openai_responses", "m");
    offer(&b.f, "codex", &c);
    let input = json!({"operation":"modelCatalog","provider":"codex","agentId":"codex","deviceId":b.id,"workspaceId":b.f.open});
    let ask = |input: Value| {
        let state = a.f.state.clone();
        async move { peer_send::intercept(&state, None, &input).await }
    };
    let live = ask(input.clone()).await.unwrap().unwrap();
    assert!(live.get("snapshot").is_none());
    assert!(live.to_string().contains(&format!("pmthread-{}-m", c.id)));
    forward.abort();
    let _ = forward.await;
    let offline = ask(input.clone()).await.unwrap().unwrap();
    assert_eq!(offline["sources"], live["sources"]);
    assert!(offline["snapshot"]["notice"]
        .as_str()
        .unwrap()
        .contains("may have changed"));
    // Nothing was ever read for this harness, so there is nothing to show.
    assert!(ask(with(input, "agentId", json!("claude"))).await.is_err());
}

#[tokio::test]
async fn another_devices_sources_stay_hidden_from_a_profile_and_between_callers() {
    let (a, b) = (device().await, device().await);
    let forward = link(&a, &b);
    let c = save(&b.f, "Owner gateway", "openai_responses", "m");
    offer(&b.f, "codex", &c);
    let own = crate::isolation_tests::thread(&a.f.state, &a.f.open).await;
    let other = crate::isolation_tests::thread(&a.f.state, &a.f.open).await;
    let ask = |caller: Option<String>, operation: &'static str| {
        let state = a.f.state.clone();
        let input = json!({"operation":operation,"provider":"codex","agentId":"codex","deviceId":b.id,"workspaceId":b.f.open});
        async move { peer_send::intercept(&state, caller.as_deref(), &input).await }
    };
    let profile = |thread: &str, user: Option<&str>| {
        a.f.state
            .db
            .with(|conn| {
                conn.execute(
                    "UPDATE threads SET profile_user_id=?2 WHERE id=?1",
                    rusqlite::params![thread, user],
                )?;
                Ok(())
            })
            .unwrap()
    };
    // Reachable: the owner's own callers see it, a profile's thread is refused.
    assert!(ask(None, "modelCatalog").await.is_ok());
    let live = ask(Some(own.clone()), "modelCatalog").await.unwrap();
    assert!(live.unwrap().to_string().contains("Owner gateway"));
    profile(&own, Some("someone"));
    for operation in ["modelCatalog", "models", "capabilities"] {
        let error = ask(Some(own.clone()), operation).await.unwrap_err();
        assert!(!error.to_string().contains("Owner gateway"), "{error}");
        assert!(
            a.f.state
                .ensure_owner_connections_allowed(&own)
                .unwrap_err()
                .to_string()
                == error.to_string(),
            "{operation}: {error}"
        );
    }
    forward.abort();
    let _ = forward.await;
    // Offline: neither its own earlier answer nor anyone else's.
    assert!(ask(Some(own.clone()), "modelCatalog").await.is_err());
    profile(&own, None);
    assert!(ask(Some(own.clone()), "modelCatalog").await.is_ok());
    assert!(ask(Some(other), "modelCatalog").await.is_err());
    // A thread a guest has driven since reads no snapshot either.
    a.f.state
        .db
        .with(|conn| {
            conn.execute(
                "INSERT INTO thread_turns(id,thread_id,ordinal,status,started_at,origin) VALUES('guest',?1,1,'completed','2026-01-01T00:00:00Z','guest')",
                [&own],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(ask(Some(own), "modelCatalog").await.is_err());
}

#[tokio::test]
async fn the_web_previews_and_forces_the_same_deletion() {
    let d = device().await;
    let owner = live_owner_for_device(&d.f.state, &d.id);
    let c = save(&d.f, "Gateway", "openai_responses", "m");
    offer(&d.f, "codex", &c);
    let call = |method: &'static str, path: String, body: Value| {
        let (state, owner) = (d.f.state.clone(), owner.clone());
        async move { request(&state, Some(&owner), &session_key(), method, &path, body).await }
    };
    let base = "/api/management/connections";
    let (status, listed) = call("GET", base.into(), Value::Null).await;
    assert_eq!((status, &listed["agentManagement"]), (200, &json!(false)));
    let (status, _) = call(
        "PUT",
        format!("{base}/agent-management"),
        json!({"enabled":true}),
    )
    .await;
    assert_eq!(status, 200);
    assert!(management_enabled(&d.f.state));
    let (status, plan) = call("GET", format!("{base}/{}/removal", c.id), Value::Null).await;
    assert_eq!((status, &plan["inUse"]), (200, &json!(true)));
    let (status, refused) = call("DELETE", format!("{base}/{}", c.id), Value::Null).await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("connection_in_use"))
    );
    assert_eq!(refused["details"]["plan"]["impact"], plan["impact"]);
    let impact = plan["impact"].as_str().unwrap();
    let forced = format!("{base}/{}?force=true&impact={impact}", c.id);
    let (status, done) = call("DELETE", forced, Value::Null).await;
    assert_eq!(status, 200, "{done}");
    assert!(saved::get(&dir(&d.f.state), &c.id).is_err());
}
