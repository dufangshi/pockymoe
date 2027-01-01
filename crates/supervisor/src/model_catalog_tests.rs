use super::*;
use crate::isolation_tests::{cli, setup, thread, Fixture};

const KEY: &str = "fixture-private-key";
const HOST: &str = "upstream.invalid";

pub(crate) fn save(f: &Fixture, name: &str, protocol: &str, model: &str) -> Connection {
    let input = json!({"name":name,"protocol":protocol,"baseUrl":format!("https://{HOST}/v1"),
        "apiKey":KEY,"model":model,"headers":{"x-team":"private-header"}});
    let root = dir(&f.state);
    let saved = saved::upsert(&root, serde_json::from_value(input).unwrap()).unwrap();
    saved::get(&root, saved["id"].as_str().unwrap()).unwrap()
}
pub(crate) fn offer(f: &Fixture, harness: &str, c: &Connection) {
    saved::set_thread_sources(
        &dir(&f.state),
        harness,
        &BTreeMap::new(),
        BTreeMap::from([(c.id.clone(), c.revision.clone())]),
    )
    .unwrap();
}
fn list(extra: Value) -> Value {
    let mut input = json!({"operation":"modelCatalog","provider":"codex"});
    for (key, value) in extra.as_object().unwrap() {
        input[key] = value.clone();
    }
    input
}
fn source<'a>(catalog: &'a Value, name: &str) -> Option<&'a Value> {
    catalog["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["name"] == name)
}
fn selections(catalog: &Value, agent: &str) -> BTreeSet<String> {
    catalog["sources"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|source| source["models"].as_array().unwrap())
        .flat_map(|model| model["selectableBy"].as_array().unwrap())
        .filter(|row| row["agent"] == agent)
        .map(|row| row["selectionId"].as_str().unwrap().to_owned())
        .collect()
}
fn codes(source: &Value) -> Vec<&str> {
    source["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reason| reason["code"].as_str().unwrap())
        .collect()
}
fn assert_private(value: &Value) {
    let text = value.to_string();
    for secret in [KEY, HOST, "private-header", "pmk_", "127.0.0.1"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
}

#[tokio::test]
async fn one_agents_list_matches_what_thread_create_accepts() {
    let f = setup().await;
    let me = thread(&f.state, &f.open).await;
    let extra = save(&f, "Extra", "openai_responses", "ios-e2e-stream");
    save(&f, "Other format", "anthropic", "claude-x");
    offer(&f, "codex", &extra);
    let catalog = cli(&f, None, list(json!({"agentId":"codex"})))
        .await
        .unwrap();
    assert_private(&catalog);
    let models = f
        .state
        .list_models(Provider::Codex, Some("codex"), None)
        .await
        .unwrap();
    let accepted: BTreeSet<String> = models
        .iter()
        .filter(|option| !option.hidden)
        .map(|option| option.model.clone())
        .collect();
    assert_eq!(selections(&catalog, "codex"), accepted);
    // One upstream name from two sources stays two choices.
    let extra_id = format!("pmthread-{}-ios-e2e-stream", extra.id);
    assert!(accepted.contains(&extra_id) && accepted.contains("ios-e2e-stream"));
    let row = source(&catalog, "Extra").unwrap();
    assert_eq!(row["models"][0]["modelId"], "ios-e2e-stream");
    assert_eq!(codes(row), ["not_open_to_agents"]);
    assert_eq!(row["health"], Value::Null);
    assert_eq!(catalog["harnesses"][0]["status"], "live");
    let other = source(&catalog, "Other format").unwrap();
    assert_eq!(
        codes(other),
        ["not_open_to_agents", "protocol_incompatible"]
    );

    for model in [extra_id.as_str(), "ios-e2e-stream"] {
        cli(
            &f,
            None,
            json!({"operation":"create","provider":"codex","agentId":"codex","workspaceId":f.open,
                "model":model,"fromThreadId":me}),
        )
        .await
        .unwrap();
    }
    let error = cli(
        &f,
        None,
        json!({"operation":"create","provider":"codex","agentId":"codex","workspaceId":f.open,
            "model":"gone","fromThreadId":me}),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("pockymoe model list --agent"));
}

#[tokio::test]
async fn a_thread_sees_only_what_it_can_call_or_select() {
    let f = setup().await;
    let me = thread(&f.state, &f.open).await;
    let hidden = save(&f, "Hidden", "openai_chat", "hidden-model");
    let offered = save(&f, "Offered", "openai_responses", "offered-model");
    let open = save(&f, "Open", "anthropic", "open-model");
    offer(&f, "codex", &offered);
    saved::set_agent_access(&dir(&f.state), &open.id, true).unwrap();
    let catalog = cli(&f, Some(&me), list(json!({"agentId":"codex"})))
        .await
        .unwrap();
    assert_private(&catalog);
    assert!(!catalog.to_string().contains(&hidden.id) && source(&catalog, "Hidden").is_none());
    let offered = source(&catalog, "Offered").unwrap();
    assert_eq!(offered["callable"], false);
    for detail in [
        "protocols",
        "revision",
        "health",
        "defaultModel",
        "checkedAt",
    ] {
        assert!(offered.get(detail).is_none(), "{detail}");
    }
    let open = source(&catalog, "Open").unwrap();
    assert_eq!(open["callable"], true);
    assert_eq!(codes(open), ["protocol_incompatible"]);

    // Another device selects, and never calls.
    let catalog = crate::interaction::run_from_peer(&f.state, list(json!({"agentId":"codex"})))
        .await
        .unwrap();
    assert_private(&catalog);
    assert!(source(&catalog, "Open").is_none());
    assert_eq!(
        codes(source(&catalog, "Offered").unwrap()),
        ["other_device"]
    );
    f.state.set_workspace_isolation(&f.isolated, true).unwrap();
    let input = list(json!({"agentId":"codex","workspaceId":f.isolated}));
    assert!(crate::interaction::run_from_peer(&f.state, input.clone())
        .await
        .is_err());
    assert!(cli(&f, Some(&me), input).await.is_err());

    // A thread on a person's own profile never learns of the owner's sources.
    f.state
        .db
        .with(|conn| {
            conn.execute(
                "UPDATE threads SET profile_user_id='someone' WHERE id=?1",
                [&me],
            )?;
            Ok(())
        })
        .unwrap();
    if let Ok(catalog) = cli(&f, Some(&me), list(json!({"agentId":"codex"}))).await {
        assert!(!catalog.to_string().contains("Offered"));
    }
}

#[tokio::test]
async fn the_device_list_starts_nothing_and_says_what_is_unknown() {
    let f = setup().await;
    let extra = save(&f, "Extra", "openai_responses", "m");
    let empty = save(&f, "Empty", "openai_chat", "");
    let catalog = cli(&f, None, list(json!({}))).await.unwrap();
    let status = |catalog: &Value, agent: &str| {
        catalog["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["agent"] == agent)
            .unwrap()["status"]
            .clone()
    };
    assert_eq!(status(&catalog, "codex"), "notProbed");
    let row = source(&catalog, "Empty").unwrap();
    assert_eq!(row["modelsKnown"], false);
    assert_eq!(codes(row), ["not_open_to_agents", "no_models"]);

    // Once a harness answered, its list is shown with its age.
    cli(&f, None, list(json!({"agentId":"codex"})))
        .await
        .unwrap();
    let catalog = cli(&f, None, list(json!({}))).await.unwrap();
    assert_eq!(status(&catalog, "codex"), "remembered");
    assert!(selections(&catalog, "codex").contains("ios-e2e-stream"));
    // A changed source makes it outdated; only the configured ids are certain.
    offer(&f, "codex", &extra);
    let catalog = cli(&f, None, list(json!({}))).await.unwrap();
    assert_eq!(status(&catalog, "codex"), "outdated");
    assert_eq!(
        selections(&catalog, "codex"),
        BTreeSet::from([format!("pmthread-{}-m", extra.id)])
    );
    drop(empty);
}

#[tokio::test]
async fn only_an_explicit_request_hands_out_the_sdk_key() {
    let f = setup().await;
    let me = thread(&f.state, &f.open).await;
    let c = save(&f, "Gateway", "anthropic", "m");
    let env = json!({"operation":"modelEnv","connectionId":"gateway"});
    assert!(cli(&f, Some(&me), env.clone()).await.is_err());
    saved::set_agent_access(&dir(&f.state), &c.id, true).unwrap();
    for input in [env, json!({"operation":"modelEnv","connectionId":null})] {
        let answer = cli(&f, Some(&me), input).await.unwrap();
        assert!(answer["apiKey"].as_str().unwrap().starts_with("pmk_"));
        assert!(!answer.to_string().contains(KEY));
    }
    // Older CLIs still read the list they know.
    let old = cli(&f, Some(&me), json!({"operation":"modelList"}))
        .await
        .unwrap();
    assert_eq!(old["connections"][0]["name"], "Gateway");
}

#[test]
fn peer_snapshots_belong_to_the_caller_and_workspace() {
    use super::snapshot_key;
    let a = json!({"workspaceId":"a","agentId":"codex"});
    let b = json!({"workspaceId":"b","agentId":"codex"});
    let key = snapshot_key("device", &a, Some("sender"));
    assert_ne!(key, snapshot_key("device", &a, None));
    assert_ne!(key, snapshot_key("device", &a, Some("other")));
    assert_ne!(key, snapshot_key("device", &b, Some("sender")));
}
