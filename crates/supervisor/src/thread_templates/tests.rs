use super::{check::mode_problem, *};
use crate::isolation_tests::{cli, setup, thread, Fixture};
use pockymoe_runtime::fake::model_prompts;

fn example() -> Value {
    json!({"name":"研究者", "description":"Compare sources", "agentId":"codex", "provider":"codex", "model":"ios-e2e-stream", "reasoningEffort":"high", "runMode":null})
}

async fn save_new(fixture: &Fixture, template: Value) -> Value {
    cli(
        fixture,
        None,
        json!({"operation":"templateCreate","template":template}),
    )
    .await
    .unwrap()
}

async fn update(fixture: &Fixture, name: &str, changes: Value) -> Result<Value> {
    cli(
        fixture,
        None,
        json!({"operation":"templateUpdate","name":name,"changes":changes}),
    )
    .await
}

fn names(state: &Supervisor) -> Vec<String> {
    list(state).unwrap()["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|template| template["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn template_shared_between_cli_and_settings_never_names_threads_or_copies_tasks() {
    let fixture = setup().await;
    let state = &fixture.state;
    let parent = thread(state, &fixture.open).await;
    let create = json!({"operation":"templateCreate", "template":example()});
    let saved = cli(&fixture, Some(&parent), create.clone()).await.unwrap();
    assert_eq!(saved["runnable"], true, "{saved}");
    assert!(cli(&fixture, None, create).await.is_err());
    let listed = index(State(state.clone())).await.ok().unwrap().0;
    assert_eq!(listed["schemaVersion"], 2);
    for (field, value) in example().as_object().unwrap() {
        assert_eq!(listed["templates"][0][field], *value, "{field}");
    }
    assert_eq!(listed["templates"][0]["revision"], 1);
    for number in 1..=5 {
        let name = format!("research-{number}");
        let result = cli(
            &fixture,
            Some(&parent),
            json!({"operation":"createConfigured", "template":"研究者", "templateRevision":1, "name":name}),
        )
        .await
        .unwrap();
        assert_eq!(result["name"], name);
        assert_eq!(result["template"], "研究者");
        assert_eq!(result["templateRevision"], 1);
        let child = state
            .get_thread(result["threadId"].as_str().unwrap())
            .unwrap();
        assert_ne!(child.title, "研究者");
        assert_eq!(child.model.as_deref(), Some("ios-e2e-stream"));
        assert_eq!(child.reasoning_effort.as_deref(), Some("high"));
        assert_eq!(child.approval_mode, "yolo");
        assert!(child.agent_role.is_none());
        assert_eq!(child.status, "idle");
    }
    cli(
        &fixture,
        Some(&parent),
        json!({"operation":"templateDelete", "name":"研究者"}),
    )
    .await
    .unwrap();
    assert!(names(state).is_empty());
}

#[tokio::test]
async fn an_edit_changes_only_its_fields_and_a_stale_revision_is_refused() {
    let fixture = setup().await;
    let state = &fixture.state;
    save_new(&fixture, example()).await;
    let edited = update(
        &fixture,
        "研究者",
        json!({"prompt":"Cite sources.\r\nBe brief.\n"}),
    )
    .await
    .unwrap();
    assert_eq!(edited["template"]["prompt"], "Cite sources.\nBe brief.");
    assert_eq!(edited["template"]["description"], "Compare sources");
    assert_eq!(edited["template"]["reasoningEffort"], "high");
    assert_eq!(edited["template"]["revision"], 2);
    // The same content again is no change.
    let same = update(
        &fixture,
        "研究者",
        json!({"prompt":"Cite sources.\nBe brief."}),
    )
    .await
    .unwrap();
    assert_eq!(same["template"]["revision"], 2);
    let cleared = update(
        &fixture,
        "研究者",
        json!({"reasoningEffort":null,"model":null,"name":"research"}),
    )
    .await
    .unwrap();
    assert!(cleared["template"]["reasoningEffort"].is_null());
    assert_eq!(cleared["template"]["model"], "default");
    assert_eq!(cleared["template"]["revision"], 3);
    assert_eq!(names(state), ["research"]);

    let stale = json!({"operation":"templateUpdate","name":"research","revision":2,"changes":{"description":"x"}});
    let error = cli(&fixture, None, stale).await.unwrap_err().to_string();
    assert!(error.starts_with("conflict:"), "{error}");
    let pinned = json!({"operation":"createConfigured","template":"research","templateRevision":2,"workspaceId":fixture.open});
    let error = cli(&fixture, None, pinned).await.unwrap_err().to_string();
    assert!(error.starts_with("conflict:"), "{error}");
    for changes in [
        json!({"name":null}),
        json!({"approvalMode":"yolo"}),
        json!({"runMode":"plugin:notes"}),
        json!({"description":"a\nb"}),
        json!({"prompt":"a\u{0}b"}),
        json!({"prompt":"x".repeat(PROMPT_LIMIT + 1)}),
        json!({"reasoningEffort":"high;"}),
    ] {
        assert!(
            update(&fixture, "research", changes.clone()).await.is_err(),
            "{changes}"
        );
    }
}

#[tokio::test]
async fn a_page_from_before_the_update_still_edits_what_it_read() {
    let fixture = setup().await;
    let state = &fixture.state;
    save_new(&fixture, example()).await;
    let read = list(state).unwrap()["templates"][0].clone();
    let post = |previous: &Value, template: &Value| {
        serde_json::from_value::<Change>(
            json!({"action":"update","previous":previous,"template":template}),
        )
        .unwrap()
    };
    // Changing the harness in the old editor drops every field it does not know.
    let next = json!({"name":"renamed","description":"","provider":"acp","agentId":"claude","model":"default","reasoningEffort":null,"runMode":null});
    update(&fixture, "研究者", json!({"prompt":"Keep me"}))
        .await
        .unwrap();
    assert!(change(state, post(&read, &next)).is_err(), "edited since");
    let read = list(state).unwrap()["templates"][0].clone();
    let saved = change(state, post(&read, &next)).unwrap();
    assert_eq!(saved["template"]["prompt"], "Keep me");
    assert_eq!(saved["template"]["name"], "renamed");
    assert_eq!(saved["template"]["id"], read["id"]);
    let delete = json!({"action":"delete","previous":saved["template"]});
    change(state, serde_json::from_value(delete).unwrap()).unwrap();
    assert!(names(state).is_empty());
}

#[tokio::test]
async fn templates_of_earlier_versions_move_once_and_stay_readable_there() {
    let fixture = setup().await;
    let state = &fixture.state;
    let old = json!({"name":"研究者","description":"","provider":"acp","agentId":"deepseek","model":"default","reasoningEffort":null,"runMode":"plugin:notes"}).to_string();
    state.db.set_kv("thread-template:研究者", &old).unwrap();
    state.db.set_kv("thread-template:broken", "{").unwrap();
    assert_eq!(names(state), ["研究者"]);
    assert_eq!(
        resolve(state, "研究者", None).unwrap().id,
        legacy_id("研究者")
    );
    cli(
        &fixture,
        None,
        json!({"operation":"templateDelete","name":"研究者"}),
    )
    .await
    .unwrap();
    assert!(names(state).is_empty(), "a deleted template stays deleted");
    assert_eq!(
        state.db.get_kv("thread-template:研究者").unwrap(),
        Some(old)
    );
}

#[tokio::test]
async fn template_rejects_invalid_fields_and_conflicting_renames() {
    let fixture = setup().await;
    let state = &fixture.state;
    for (field, value) in [
        ("name", " "),
        ("description", "a\nb"),
        ("reasoningEffort", "high;"),
        ("runMode", "plugin:notes"),
        ("approvalMode", "guarded"),
    ] {
        let mut invalid = example();
        invalid[field] = json!(value);
        let create = json!({"operation":"templateCreate","template":invalid});
        assert!(cli(&fixture, None, create).await.is_err(), "{field}");
    }
    save_new(&fixture, example()).await;
    let other =
        json!({"name":"notes", "agentId":"deepseek", "provider":"acp", "runMode":"plugin:notes"});
    // Kept although this device cannot run it, and says so.
    let saved = save_new(&fixture, other).await;
    assert_eq!(saved["runnable"], false);
    assert_eq!(saved["problems"][0]["field"], "agentId");
    assert!(update(&fixture, "研究者", json!({"name":"notes"}))
        .await
        .is_err());
    assert_eq!(names(state), ["notes", "研究者"]);
    let missing =
        json!({"operation":"createConfigured","template":"missing","workspaceId":fixture.open});
    let error = cli(&fixture, None, missing).await.unwrap_err().to_string();
    assert!(error.contains("available: notes, 研究者"), "{error}");
}

#[tokio::test]
async fn an_unusable_template_creates_nothing_until_it_is_corrected_and_then_runs_once() {
    let fixture = setup().await;
    let state = &fixture.state;
    let mut template = example();
    template["model"] = json!("gone");
    template["prompt"] = json!("Cite sources.");
    assert_eq!(save_new(&fixture, template).await["runnable"], false);
    let before = state.list_threads(None, true).unwrap().len();
    let create = json!({"operation":"createConfigured","template":"研究者","workspaceId":fixture.open,"worktree":true});
    let error = cli(&fixture, None, create).await.unwrap_err();
    let message = error.to_string();
    for part in [
        "研究者",
        "`gone`",
        "ios-e2e-stream",
        "thread template update",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    let refusal = axum::response::IntoResponse::into_response(map_err(error));
    assert_eq!(refusal.status(), axum::http::StatusCode::BAD_REQUEST);
    let body = axum::body::to_bytes(refusal.into_body(), 1 << 20)
        .await
        .unwrap();
    let refusal: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(refusal["code"], "template_unavailable");
    let details = &refusal["details"];
    assert_eq!(details["problems"][0]["field"], "model");
    assert_eq!(details["problems"][0]["value"], "gone");
    assert_eq!(state.list_threads(None, true).unwrap().len(), before);

    let fixed = update(&fixture, "研究者", json!({"model":"ios-e2e-stream"}))
        .await
        .unwrap();
    assert_eq!(fixed["runnable"], true);
    let create =
        json!({"operation":"createConfigured","template":"研究者","workspaceId":fixture.open});
    let made = cli(&fixture, None, create).await.unwrap();
    let id = made["threadId"].as_str().unwrap();
    assert!(
        model_prompts(id).is_empty(),
        "an idle thread infers nothing"
    );
    state.start_interaction_worker();
    for text in ["first task", "second task"] {
        cli(&fixture, None, json!({"operation":"send","threadId":id,"delivery":"queue","kind":"task","subject":text,"text":text}))
            .await
            .unwrap();
    }
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while model_prompts(id).len() < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("both tasks ran");
    let prompts = model_prompts(id);
    assert_eq!(prompts.len(), 2);
    assert!(
        prompts[0].contains("研究者]\nCite sources.\n"),
        "{prompts:?}"
    );
    assert!(prompts[0].contains("first task"));
    assert!(!prompts[0].contains("Compare sources"), "{prompts:?}");
    assert!(!prompts[1].contains("Cite sources."), "{prompts:?}");
}

#[test]
fn a_run_mode_of_a_plugin_that_is_not_installed_or_broken_is_named() {
    let modes = [
        json!({"id":"code","broken":null}),
        json!({"id":"plugin:notes","broken":"plugin failed to load"}),
    ];
    assert!(mode_problem("code", &modes).is_none());
    let missing = json!(mode_problem("plugin:research", &modes).unwrap());
    assert_eq!(missing["state"], "missing");
    assert_eq!(missing["available"], json!(["code"]));
    let broken = json!(mode_problem("plugin:notes", &modes).unwrap());
    assert_eq!(broken["state"], "unavailable");
    assert_eq!(broken["detail"], "plugin failed to load");
}

/// Another device's listing, as the peer channel returns it.
fn listing(id: &str, name: &str, templates: Value) -> Value {
    json!({"deviceId":id,"deviceName":name,"templates":templates})
}

async fn sync_from(state: &Supervisor, listed: &Value, name: &str, resolve: Option<&str>) -> Value {
    let device = serde_json::from_value(
        json!({"deviceId":listed["deviceId"],"deviceName":listed["deviceName"]}),
    )
    .unwrap();
    let resolve = serde_json::from_value(json!(resolve)).unwrap();
    sync::pull_from(
        state,
        device,
        listed,
        &json!({"names":[name]}),
        resolve,
        None,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_copy_keeps_unrelated_templates_and_follows_its_source() {
    let fixture = setup().await;
    let state = &fixture.state;
    let remote = |id: &str, description: &str| {
        let mut template = example();
        template["id"] = json!(id);
        template["revision"] = json!(7);
        template["description"] = json!(description);
        template
    };
    save_new(&fixture, example()).await;
    // An unrelated template has the name: both stay.
    let desk = listing("desk-id", "工作站", json!([remote("t1", "From desk")]));
    let first = sync_from(state, &desk, "研究者", None).await;
    assert_eq!(first["synced"][0]["status"], "created");
    assert_eq!(names(state), ["研究者", "研究者（工作站）"]);
    // Again: the same copy, not another one.
    let again = sync_from(state, &desk, "研究者", None).await;
    assert_eq!(again["synced"][0]["status"], "unchanged");
    assert_eq!(again["synced"][0]["template"]["revision"], 1);
    let desk = listing("desk-id", "工作站", json!([remote("t1", "Edited there")]));
    let changed = sync_from(state, &desk, "研究者", None).await;
    assert_eq!(changed["synced"][0]["status"], "updated");
    assert_eq!(
        changed["synced"][0]["template"]["description"],
        "Edited there"
    );
    assert_eq!(changed["synced"][0]["template"]["name"], "研究者（工作站）");
    assert_eq!(names(state).len(), 2);
    // A different template from a device of the same name gets a number, and a
    // copy of a copy does not collect device names.
    let twin = listing("other-id", "工作站", json!([remote("t1", "Another desk")]));
    sync_from(state, &twin, "研究者", None).await;
    assert!(names(state).contains(&"研究者（工作站 2）".into()));
    let mut second_hand = remote("t9", "Second hand");
    second_hand["name"] = json!("研究者（工作站）");
    second_hand["source"] = json!({"deviceId":"x","deviceName":"工作站","templateId":"y","hash":"","name":"研究者","copiedAs":"研究者（工作站）"});
    let laptop = listing("laptop-id", "笔记本", json!([second_hand]));
    sync_from(state, &laptop, "研究者（工作站）", None).await;
    assert!(
        names(state).contains(&"研究者（笔记本）".into()),
        "{:?}",
        names(state)
    );
    let missing = sync_from(state, &laptop, "nothing", None).await;
    assert_eq!(missing["failed"][0]["status"], "missing");
}

#[tokio::test]
async fn edits_on_both_devices_are_shown_and_resolved_by_choice() {
    let fixture = setup().await;
    let state = &fixture.state;
    let remote = |prompt: &str, name: &str| {
        let mut template = example();
        template["id"] = json!("t1");
        template["prompt"] = json!(prompt);
        template["name"] = json!(name);
        listing("desk-id", "工作站", json!([template]))
    };
    sync_from(state, &remote("v1", "研究者"), "研究者", None).await;
    assert_eq!(names(state), ["研究者"]);
    update(&fixture, "研究者", json!({"prompt":"mine"}))
        .await
        .unwrap();
    // Only this side changed: the edit stays.
    let kept = sync_from(state, &remote("v1", "研究者"), "研究者", None).await;
    assert_eq!(kept["synced"][0]["status"], "keptLocal");
    // Both changed: nothing is written, and the difference is shown.
    let conflict = sync_from(state, &remote("v2", "研究者"), "研究者", None).await;
    assert_eq!(conflict["synced"], json!([]));
    assert_eq!(
        conflict["failed"][0]["differences"],
        json!([{"field":"prompt","local":"mine","source":"v2"}])
    );
    assert_eq!(resolve(state, "研究者", None).unwrap().prompt, "mine");
    let local = sync_from(state, &remote("v2", "研究者"), "研究者", Some("local")).await;
    assert_eq!(local["synced"][0]["status"], "keptLocal");
    // v2 was answered; only a later edit there asks again.
    let kept = sync_from(state, &remote("v2", "研究者"), "研究者", None).await;
    assert_eq!(kept["synced"][0]["status"], "keptLocal");
    let asks = sync_from(state, &remote("v3", "研究者"), "研究者", None).await;
    assert_eq!(asks["failed"][0]["status"], "conflict");
    let taken = sync_from(state, &remote("v3", "研究者"), "研究者", Some("source")).await;
    assert_eq!(taken["synced"][0]["template"]["prompt"], "v3");
    // A rename there follows, unless the copy was renamed here.
    let renamed = sync_from(state, &remote("v3", "资料"), "资料", None).await;
    assert_eq!(renamed["synced"][0]["status"], "updated");
    assert_eq!(names(state), ["资料"]);
    update(&fixture, "资料", json!({"name":"mine"}))
        .await
        .unwrap();
    sync_from(state, &remote("v4", "again"), "again", None).await;
    assert_eq!(names(state), ["mine"]);
    assert_eq!(resolve(state, "mine", None).unwrap().prompt, "v4");
}

#[tokio::test]
async fn a_copy_syncs_back_into_its_original_and_old_copies_are_adopted() {
    let here = setup().await;
    let there = setup().await;
    save_new(&here, example()).await;
    let listed = |fixture: &Fixture, name: &str| {
        let mut listed = list(&fixture.state).unwrap();
        listed["deviceName"] = json!(name);
        listed
    };
    // Copied before copies remembered their source: linked, not doubled.
    save_new(&there, example()).await;
    let adopted = sync_from(&there.state, &listed(&here, "Here"), "研究者", None).await;
    assert_eq!(adopted["synced"][0]["status"], "unchanged");
    update(&there, "研究者", json!({"prompt":"better"}))
        .await
        .unwrap();
    let back = sync_from(&here.state, &listed(&there, "There"), "研究者", None).await;
    assert_eq!(back["synced"][0]["status"], "updated");
    assert_eq!(names(&here.state), ["研究者"]);
    assert_eq!(
        resolve(&here.state, "研究者", None).unwrap().prompt,
        "better"
    );
    // A device never copies from itself, and another device never edits here.
    let itself = json!({"action":"sync","source":{"deviceId":here.state.db.host_id,"deviceName":"Here"},"template":example()});
    assert!(change(&here.state, serde_json::from_value(itself).unwrap()).is_err());
    for operation in ["templateUpdate", "templateSync"] {
        let input = json!({"operation":operation,"name":"研究者","changes":{"prompt":"x"},"sourceDeviceId":"desk"});
        let error = crate::interaction::run_from_peer(&here.state, input)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.starts_with("forbidden:"), "{operation}: {error}");
    }
}
