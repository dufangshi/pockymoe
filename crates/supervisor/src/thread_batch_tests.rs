//! `createBatch` (thread_batch.rs).
use crate::{
    isolation_tests::{cli, setup, thread, Fixture},
    peer_link::PeerError,
};
use pockymoe_runtime::{interaction::RemoteSender, service::MAX_OPEN_AGENT_THREADS, Supervisor};
use serde_json::{json, Value};

fn batch(id: &str, extra: Value) -> Value {
    let mut input = json!({
        "operation": "createBatch", "clientRequestId": id, "provider": "codex",
        "model": "ios-e2e-stream",
    });
    input
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    input
}

/// A new invocation of the same command.
fn again(input: &Value, attempt: &str) -> Value {
    let mut input = input.clone();
    input["attempt"] = json!(attempt);
    input
}

fn tasks(names: &[&str]) -> Value {
    json!({"members": names.iter().map(|name| json!({"name": name, "task": format!("Work of {name}")})).collect::<Vec<_>>()})
}

fn count(state: &Supervisor) -> usize {
    state.list_threads(None, true).unwrap().len()
}

fn prompts(state: &Supervisor, thread: &str) -> Vec<String> {
    state
        .db
        .with(|conn| {
            let mut found = conn.prepare(
                "SELECT display_prompt FROM thread_pending_steers WHERE thread_id=?1
                 UNION ALL SELECT display_prompt FROM thread_turns WHERE thread_id=?1",
            )?;
            let found = found
                .query_map([thread], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(found)
        })
        .unwrap()
}

fn sql(f: &Fixture, sql: &str) {
    f.state.db.with(|c| Ok(c.execute_batch(sql)?)).unwrap();
}

fn id(receipt: &Value, index: usize) -> String {
    receipt["members"][index]["threadId"]
        .as_str()
        .unwrap_or_else(|| panic!("no thread {index}: {receipt}"))
        .to_owned()
}

/// The members without what their own work changes meanwhile.
fn steady(receipt: &Value) -> Vec<Value> {
    let mut members = receipt["members"].as_array().unwrap().clone();
    for member in &mut members {
        let member = member.as_object_mut().unwrap();
        member.remove("state");
        member.remove("outcome");
    }
    members
}

/// Rewrites a batch's saved progress, as an interrupted Supervisor left it.
fn edit_ledger(f: &Fixture, caller: &str, request: &str, edit: impl Fn(&mut Value)) {
    let key = format!("thread-batch:thread:{caller}:{request}");
    let mut ledger: Value =
        serde_json::from_str(&f.state.db.get_kv(&key).unwrap().unwrap()).unwrap();
    edit(&mut ledger);
    f.state.db.set_kv(&key, &ledger.to_string()).unwrap();
}

#[tokio::test]
async fn a_batch_creates_each_member_once_however_often_it_is_sent() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    let input = batch("five", tasks(&["r1", "r2", "r3", "r4", "r5"]));
    let first = again(&input, "one");
    // Two invocations at once share one run.
    let (a, b) = tokio::join!(
        cli(&f, Some(&lead), first.clone()),
        cli(&f, Some(&lead), again(&input, "two"))
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a["complete"], true, "{a}");
    assert_eq!(a["reused"], false);
    assert_eq!(b["reused"], true);
    assert_eq!(steady(&a), steady(&b));
    assert_eq!(
        (&a["createdCount"], &a["acceptedCount"], &a["failed"]),
        (&json!(5), &json!(5), &json!([]))
    );
    assert_eq!(count(&f.state), 6);
    for (index, name) in ["r1", "r2", "r3", "r4", "r5"].into_iter().enumerate() {
        let member = &a["members"][index];
        assert_eq!(member["index"], index + 1);
        assert_eq!(member["name"], name);
        assert_eq!(member["createStatus"], "created");
        assert_eq!(member["sendStatus"], "accepted");
        // Accepted, and plainly not finished.
        let state = member["state"].as_str().unwrap();
        assert!(matches!(state, "queued" | "running"), "{state}");
        let created = f.state.get_thread(&id(&a, index)).unwrap();
        assert_eq!(created.parent_thread_id.as_deref(), Some(lead.as_str()));
        assert_eq!(created.agent_name.as_deref(), Some(name));
        let sent = prompts(&f.state, &created.id);
        assert_eq!(sent.len(), 1);
        assert!(sent[0].contains(&format!("Work of {name}")), "{sent:?}");
    }
    // Later: a poll, another invocation, and one without an invocation ID.
    for repeat in [first, again(&input, "three"), input.clone()] {
        let replay = cli(&f, Some(&lead), repeat).await.unwrap();
        assert_eq!(steady(&replay), steady(&a));
    }
    assert_eq!(count(&f.state), 6);
    assert_eq!(prompts(&f.state, &id(&a, 0)).len(), 1);

    let changed = cli(&f, Some(&lead), batch("five", tasks(&["r1"])))
        .await
        .unwrap_err()
        .to_string();
    assert!(changed.starts_with("conflict:"), "{changed}");
    // A request ID belongs to its caller.
    let other = thread(&f.state, &f.open).await;
    let theirs = cli(&f, Some(&other), input).await.unwrap();
    assert_eq!(theirs["reused"], false);
    assert_ne!(id(&theirs, 0), id(&a, 0));
}

#[tokio::test]
async fn idle_members_get_usable_names_and_no_work() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    cli(&f, None, json!({"operation":"templateCreate","template":{"name":"研究者","provider":"codex","agentId":"codex","model":"ios-e2e-stream","reasoningEffort":"high"}})).await.unwrap();
    let input =
        json!({"operation":"createBatch","clientRequestId":"idle","template":"研究者","count":3});
    let receipt = cli(&f, Some(&lead), input).await.unwrap();
    assert_eq!(receipt["createdCount"], 3);
    assert_eq!(receipt["acceptedCount"], 0);
    for index in 0..3 {
        let member = &receipt["members"][index];
        assert_eq!(member["name"], format!("codex-{}", index + 1));
        assert_eq!(member["sendStatus"], "none");
        assert_eq!(member["state"], "idle");
        assert_eq!(member["reasoningEffort"], "high");
        assert!(member["next"].as_str().unwrap().contains("--task"));
        let created = f.state.get_thread(&id(&receipt, index)).unwrap();
        assert_eq!(created.title, format!("codex-{}", index + 1));
        assert_eq!(member["title"], created.title);
        assert!(prompts(&f.state, &created.id).is_empty());
    }
    // The next batch continues past the names in use.
    let more = cli(
        &f,
        Some(&lead),
        batch("more", json!({"agentId":"codex","count":1})),
    )
    .await
    .unwrap();
    assert_eq!(more["members"][0]["name"], "codex-4");
}

#[tokio::test]
async fn bad_entries_and_a_full_lineage_fail_alone() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    let input = batch(
        "mixed",
        json!({"members":[
            {"name":"a","task":"  "},
            {"name":"a","task":"first usable a"},
            {"name":"a","task":"second a"},
            "not an object",
            {"name":"b","task":"b","model":"x"},
            {"name":"Bad Name","task":"c"},
            {"name":"d","task":7},
            {"task":"unnamed"},
        ]}),
    );
    let receipt = cli(&f, Some(&lead), input).await.unwrap();
    assert_eq!(receipt["complete"], true);
    assert_eq!(receipt["createdCount"], 2, "{receipt}");
    let failed: Vec<_> = receipt["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| {
            assert_eq!(failure["stage"], "input");
            (
                failure["index"].as_u64().unwrap(),
                failure["error"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        failed.iter().map(|f| f.0).collect::<Vec<_>>(),
        [1, 3, 4, 5, 6, 7]
    );
    assert!(failed[1].1.contains("earlier entry"));
    assert!(failed[3].1.contains("`model`"));
    assert_eq!(receipt["members"][0]["sendStatus"], "notSent");
    assert_eq!(receipt["failed"][4]["name"], "Bad Name");
    assert_eq!(receipt["members"][1]["name"], "a");
    assert_eq!(receipt["members"][7]["name"], "agent-1");
    assert_eq!(count(&f.state), 3);

    // Two open already; the rest of the slots go in order.
    let free = (MAX_OPEN_AGENT_THREADS - 2) as usize;
    let input = batch("full", json!({"count": MAX_OPEN_AGENT_THREADS}));
    let receipt = cli(&f, Some(&lead), input.clone()).await.unwrap();
    assert_eq!(receipt["createdCount"], free);
    assert_eq!(receipt["failed"][0]["index"], free + 1);
    assert_eq!(receipt["failed"][0]["stage"], "create");
    assert_eq!(receipt["members"][free]["threadId"], Value::Null);
    // A slot frees up: only what failed is tried again, in order.
    f.state
        .close_agent_thread_releasing(Some(&lead), &id(&receipt, 0), false)
        .await
        .unwrap();
    let before = count(&f.state);
    let poll = cli(&f, Some(&lead), input.clone()).await.unwrap();
    assert_eq!(poll["createdCount"], free, "a plain repeat only reads");
    let retried = cli(&f, Some(&lead), again(&input, "retry")).await.unwrap();
    assert_eq!(retried["createdCount"], free + 1);
    assert_eq!(retried["failed"].as_array().unwrap().len(), 1);
    assert_eq!(id(&retried, 0), id(&receipt, 0));
    assert_eq!(retried["members"][0]["state"], "closed");
    assert_eq!(count(&f.state), before + 1);
}

#[tokio::test]
async fn a_failed_delivery_is_sent_again_to_the_thread_it_has() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    sql(&f, "CREATE TRIGGER refuse BEFORE INSERT ON thread_pending_steers WHEN new.display_prompt LIKE '%Work of r2%' OR new.display_prompt LIKE '%Work of r3%' BEGIN SELECT RAISE(ABORT,'no room'); END;");
    let input = batch("partly", tasks(&["r1", "r2", "r3"]));
    let receipt = cli(&f, Some(&lead), again(&input, "one")).await.unwrap();
    assert_eq!(receipt["createdCount"], 3);
    assert_eq!(receipt["acceptedCount"], 1);
    assert_eq!(receipt["members"][1]["createStatus"], "created");
    assert_eq!(receipt["members"][1]["sendStatus"], "failed");
    assert_eq!(receipt["members"][1]["state"], "idle");
    assert_eq!(receipt["failed"][0]["stage"], "send");
    assert_eq!(receipt["failed"][0]["threadId"], id(&receipt, 1));
    assert!(receipt["failed"][0]["error"]
        .as_str()
        .unwrap()
        .contains("no room"));
    sql(&f, "DROP TRIGGER refuse");
    // Someone gave r3 its work by hand meanwhile.
    cli(&f, Some(&lead), json!({"operation":"send","threadId":id(&receipt, 2),"delivery":"queue","kind":"task","text":"by hand"})).await.unwrap();

    let retried = cli(&f, Some(&lead), again(&input, "two")).await.unwrap();
    assert_eq!(retried["members"][1]["sendStatus"], "accepted", "{retried}");
    assert_eq!(retried["members"][2]["sendStatus"], "skipped");
    for index in 0..3 {
        assert_eq!(id(&retried, index), id(&receipt, index));
        assert_eq!(prompts(&f.state, &id(&receipt, index)).len(), 1);
    }
    assert_eq!(count(&f.state), 4);
}

#[tokio::test]
async fn an_interrupted_batch_continues_without_repeating_a_step() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    let input = batch("cut", tasks(&["r1", "r2", "r3", "r4"]));
    let receipt = cli(&f, Some(&lead), input.clone()).await.unwrap();
    assert_eq!(receipt["acceptedCount"], 4);
    let threads: Vec<_> = (0..4).map(|index| id(&receipt, index)).collect();
    // r3 never got as far as a thread, r4 had not started.
    for thread in &threads[2..] {
        sql(&f, &format!("DELETE FROM thread_pending_steers WHERE thread_id='{thread}'; DELETE FROM threads WHERE id='{thread}'; DELETE FROM kv WHERE key GLOB 'cli:request:{thread}:*'"));
    }
    let fresh = uuid::Uuid::new_v4().to_string();
    edit_ledger(&f, &lead, "cut", |ledger| {
        ledger["complete"] = json!(false);
        // r1: its thread was written, the batch did not hear of it.
        ledger["members"][0]["create"] = json!("creating");
        ledger["members"][0]["created"] = Value::Null;
        ledger["members"][0]["send"] = json!("none");
        // r2: stopped while sending.
        ledger["members"][1]["send"] = json!("sending");
        ledger["members"][1]["sent"] = Value::Null;
        ledger["members"][2]["create"] = json!("creating");
        ledger["members"][2]["threadId"] = json!(fresh);
        ledger["members"][2]["send"] = json!("none");
        ledger["members"][3] = json!({"name":null,"generated":false,"threadId":null,"create":"pending","send":"none","interrupted":false,"created":null,"sent":null,"failure":null});
    });
    // r2's delivery record is gone too, as storage cleanup removes it in time.
    sql(
        &f,
        &format!(
            "DELETE FROM kv WHERE key GLOB 'cli:request:{}:*'",
            threads[1]
        ),
    );
    let resumed = cli(&f, Some(&lead), again(&input, "after restart"))
        .await
        .unwrap();
    assert_eq!(resumed["complete"], true);
    // A matching prompt without a matching receipt cannot establish who sent it.
    assert_eq!(resumed["acceptedCount"], 3, "{resumed}");
    assert_eq!(resumed["members"][1]["sendStatus"], "unknown");
    assert_eq!(id(&resumed, 0), threads[0]);
    assert_eq!(id(&resumed, 1), threads[1]);
    assert_eq!(id(&resumed, 2), fresh, "the recorded ID is used");
    for index in 0..4 {
        assert_eq!(prompts(&f.state, &id(&resumed, index)).len(), 1);
    }
    assert_eq!(count(&f.state), 5);

    // Unprovable: the thread has work, and none of it is this task.
    edit_ledger(&f, &lead, "cut", |ledger| {
        ledger["members"][1]["send"] = json!("sending");
    });
    sql(
        &f,
        &format!(
            // The queue may have started it already.
            "UPDATE thread_pending_steers SET display_prompt='other' WHERE thread_id='{0}';
             UPDATE thread_turns SET display_prompt='other' WHERE thread_id='{0}'",
            threads[1]
        ),
    );
    let unsure = cli(&f, Some(&lead), again(&input, "again")).await.unwrap();
    assert_eq!(unsure["members"][1]["sendStatus"], "unknown", "{unsure}");
    assert_eq!(unsure["failed"][0]["index"], 2);
    assert_eq!(prompts(&f.state, &threads[1]), ["other"]);
}

#[tokio::test]
async fn a_shared_problem_refuses_the_batch_and_leaves_its_request_id_free() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    let template = json!({"operation":"createBatch","clientRequestId":"t","template":"research","members":[{"task":"a"},{"task":"b"}]});
    let missing = cli(&f, Some(&lead), again(&template, "one"))
        .await
        .unwrap_err()
        .to_string();
    assert!(missing.contains("`research` not found"), "{missing}");
    for (input, reason) in [
        (json!({"model":"nope","count":2}), "model not available"),
        (json!({"workspaceId":"nope","count":2}), "not found"),
        (json!({"worktree":true,"count":2}), "git repository"),
        (json!({"count":0}), "1 to 20"),
        (json!({"count":21}), "1 to 20"),
        (json!({"members":[]}), "1 to 20"),
        (json!({}), "either count or members"),
        (json!({"count":2,"members":[{"task":"a"}]}), "either count"),
        (json!({"count":2,"detach":true}), "single thread"),
        (json!({"count":2,"worktreeBranch":"x"}), "single thread"),
    ] {
        let error = cli(&f, Some(&lead), batch("x", input.clone()))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(reason), "{input}: {error}");
    }
    let forged = cli(
        &f,
        Some(&lead),
        batch("x", json!({"count":1,"fromThreadId":"someone"})),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(forged.starts_with("forbidden:"), "{forged}");
    sql(
        &f,
        &format!("UPDATE threads SET lineage_depth=3 WHERE id='{lead}'"),
    );
    let deep = cli(&f, Some(&lead), batch("x", json!({"count":2})))
        .await
        .unwrap_err()
        .to_string();
    assert!(deep.contains("nesting is limited"), "{deep}");
    sql(
        &f,
        &format!("UPDATE threads SET lineage_depth=0 WHERE id='{lead}'"),
    );
    assert_eq!(count(&f.state), 1);

    cli(&f, None, json!({"operation":"templateCreate","template":{"name":"research","provider":"codex","agentId":"codex","model":"ios-e2e-stream"}})).await.unwrap();
    let fixed = cli(&f, Some(&lead), again(&template, "two")).await.unwrap();
    assert_eq!(fixed["acceptedCount"], 2, "{fixed}");
    assert_eq!(fixed["reused"], false);
    assert_eq!(fixed["members"][0]["name"], "codex-1");
    // The first member started under a different template revision, then
    // the device stopped before starting the second.
    edit_ledger(&f, &lead, "t", |ledger| {
        assert!(ledger["templateDigest"].is_string());
        ledger["templateDigest"] = json!("earlier-revision");
        ledger["complete"] = json!(false);
        ledger["members"][1] = json!({"name":null,"generated":false,"threadId":null,"create":"pending","send":"none","interrupted":false,"created":null,"sent":null,"failure":null});
    });
    let retry = cli(&f, Some(&lead), again(&template, "three"))
        .await
        .unwrap();
    assert_eq!(id(&retry, 0), id(&fixed, 0));
    assert_eq!(retry["createdCount"], 1);
    assert!(retry["failed"][0]["error"]
        .as_str()
        .unwrap()
        .contains("template changed"));
    assert_eq!(count(&f.state), 3);
}

#[tokio::test]
async fn a_slow_batch_answers_early_and_survives_its_caller() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    let mut input = again(&batch("slow", tasks(&["r1", "r2"])), "one");
    input["waitSeconds"] = json!(0);
    let early = cli(&f, Some(&lead), input.clone()).await.unwrap();
    assert_eq!(early["complete"], false, "{early}");
    assert_eq!(early["failed"], json!([]));
    // The caller goes away mid-wait; the run does not.
    let cut = cli(&f, Some(&lead), input.clone());
    drop(tokio::time::timeout(std::time::Duration::ZERO, cut).await);
    input["waitSeconds"] = json!(20);
    let done = cli(&f, Some(&lead), input).await.unwrap();
    assert_eq!(done["complete"], true);
    assert_eq!(done["acceptedCount"], 2);
    assert_eq!(done["reused"], false, "the same invocation");
    assert_eq!(count(&f.state), 3);
}

#[tokio::test]
async fn worktree_members_get_separate_checkouts() {
    let f = setup().await;
    let lead = thread(&f.state, &f.open).await;
    let root = f.state.get_workspace(&f.open).unwrap().abs_path;
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "root",
        ][..],
    ] {
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let receipt = cli(
        &f,
        Some(&lead),
        batch(
            "trees",
            json!({"worktree":true,"members":[{"name":"ui","task":"a"},{"task":"b"}]}),
        ),
    )
    .await
    .unwrap();
    assert_eq!(receipt["createdCount"], 2, "{receipt}");
    let path = |index: usize| receipt["members"][index]["worktreePath"].as_str().unwrap();
    assert!(path(0).ends_with("open.worktrees/ui"), "{}", path(0));
    assert!(path(1).contains("open.worktrees/agent-1-"), "{}", path(1));
}

#[tokio::test]
async fn another_device_gets_its_own_batch_with_its_identity_on_every_member() {
    let f = setup().await;
    let sender = |device: &str| RemoteSender {
        device_id: device.into(),
        device_name: "Laptop".into(),
        thread_id: Some("remote-lead".into()),
        project: None,
    };
    let input = batch(
        "far",
        json!({"workspaceId":f.open,"fromThreadId":"remote-lead","parentThreadId":"forged","members":[{"name":"r1","task":"Look here"},{"task":"And here"}]}),
    );
    let mut nowhere = input.clone();
    nowhere.as_object_mut().unwrap().remove("workspaceId");
    assert!(
        crate::thread_batch::from_peer(&f.state, nowhere, sender("device-b"))
            .await
            .unwrap_err()
            .to_string()
            .contains("workspaceId")
    );
    let receipt = crate::thread_batch::from_peer(&f.state, input.clone(), sender("device-b"))
        .await
        .unwrap();
    assert_eq!(receipt["acceptedCount"], 2, "{receipt}");
    for (index, text) in ["Look here", "And here"].into_iter().enumerate() {
        let id = id(&receipt, index);
        assert!(receipt["members"][index]["target"]
            .as_str()
            .unwrap()
            .ends_with(&id));
        let created = f.state.get_thread(&id).unwrap();
        assert!(created.parent_thread_id.is_none() && created.agent_name.is_none());
        let origin = f.state.db.get_kv(&format!("peer:origin:{id}")).unwrap();
        assert!(origin.unwrap().contains("device-b"));
        let sent = prompts(&f.state, &id);
        assert!(
            sent[0].contains("device-b/remote-lead") && sent[0].contains(text),
            "{sent:?}"
        );
    }
    let replay = crate::thread_batch::from_peer(
        &f.state,
        again(&input, "retry after a lost answer"),
        sender("device-b"),
    )
    .await
    .unwrap();
    assert_eq!(steady(&replay), steady(&receipt));
    let other = crate::thread_batch::from_peer(&f.state, input, sender("device-c"))
        .await
        .unwrap();
    assert_ne!(id(&other, 0), id(&receipt, 0));
    assert_eq!(count(&f.state), 4);
}

#[test]
fn an_older_device_is_named_as_such_and_other_errors_are_kept() {
    let refused = |code: &str| {
        crate::thread_batch::peer_reply(
            "device-b",
            Err(PeerError::Remote {
                status: 403,
                code: code.into(),
                message: "no".into(),
            }
            .into()),
        )
        .unwrap_err()
        .to_string()
    };
    let old = refused("peer_operation_forbidden");
    assert!(
        old.contains("without batch creation") && old.contains("nothing was created"),
        "{old}"
    );
    assert_eq!(refused("peer_access_disabled"), "peer_access_disabled: no");
}
