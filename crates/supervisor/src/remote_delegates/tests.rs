//! Two (or three) Supervisors of one owner in one process, joined by
//! `peer_link::loopback`: the real target handler, with the caller identity the
//! relay would prove. The same paths over a real relay run in
//! `scripts/remote-delegates-live.mjs`.
use crate::{
    isolation_tests::{setup_with, thread, Fixture},
    peer_link::loopback::{join, set_line, Line},
    peer_send::intercept,
};
use pockymoe_protocol::Provider;
use pockymoe_runtime::{fake::FakeRuntime, Supervisor};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

struct Device {
    f: Fixture,
    id: String,
}

async fn device(name: &str) -> Device {
    let slow = Duration::from_secs(2);
    let f = setup_with(FakeRuntime::new(Provider::Codex).with_slow_turn(slow)).await;
    let id = Uuid::new_v4().to_string();
    join(&f.state, &id, name);
    f.state.set_peer_access(true).unwrap();
    Device { f, id }
}

impl Device {
    fn state(&self) -> &Arc<Supervisor> {
        &self.f.state
    }

    /// One CLI request with `thread`'s own credential.
    async fn cli(&self, thread: &str, mut input: Value) -> anyhow::Result<Value> {
        input["fromThreadId"] = json!(thread);
        match Box::pin(intercept(self.state(), Some(thread), &input)).await? {
            Some(reply) => Ok(reply),
            None => {
                Box::pin(crate::interaction::run(
                    self.state(),
                    input,
                    Some(thread.to_owned()),
                ))
                .await
            }
        }
    }
    async fn ok(&self, thread: &str, input: Value) -> Value {
        let shown = input.to_string();
        self.cli(thread, input)
            .await
            .unwrap_or_else(|e| panic!("{shown}: {e:#}"))
    }
    async fn refused(&self, thread: &str, input: Value) -> String {
        match self.cli(thread, input.clone()).await {
            Ok(reply) => panic!("{input} was accepted: {reply}"),
            Err(error) => format!("{error:#}"),
        }
    }

    /// Creates a delegate of `parent` on `on` and returns its thread ID.
    async fn delegate(&self, parent: &str, on: &Device, name: &str) -> String {
        let created = self.ok(parent, on.request(name)).await;
        assert_eq!(created["deviceId"], on.id.as_str(), "{created}");
        assert_eq!(created["name"], name);
        assert_eq!(created["parentThreadId"], parent);
        created["threadId"].as_str().unwrap().to_owned()
    }
    fn request(&self, name: &str) -> Value {
        json!({"operation":"createConfigured","deviceId":self.id,"workspaceId":self.f.open,
            "provider":"codex","model":"default","approvalMode":"guarded","name":name})
    }
    /// Work that takes the fake harness a while.
    async fn busy(&self, parent: &str, child: &str) {
        let sent = self
            .ok(
                parent,
                json!({"operation":"send","threadId":child,"kind":"task","delivery":"queue",
                    "text":"Please inspect this repository"}),
            )
            .await;
        assert_eq!(sent["delivery"], "queued", "{sent}");
    }
    /// Slots threads below `root` hold, on every device.
    fn slots(&self, root: &str) -> i64 {
        let local = self.state().list_threads(None, true).unwrap();
        let local = local
            .iter()
            .filter(|t| t.root_thread_id.as_deref() == Some(root));
        let remote = self.state().remote_members().unwrap();
        let remote = remote
            .iter()
            .filter(|m| m.open && m.root_here.as_deref() == Some(root));
        local.count() as i64 + remote.map(|m| m.slots).sum::<i64>()
    }
    fn mail(&self, thread: &str) -> Vec<Value> {
        self.state()
            .inbox_list(thread, &json!({"all":true}))
            .unwrap()["messages"]
            .as_array()
            .unwrap()
            .clone()
    }
}

async fn eventually<T>(what: &str, mut check: impl AsyncFnMut() -> Option<T>) -> T {
    for _ in 0..200 {
        if let Some(found) = check().await {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out: {what}");
}

fn names(tree: &Value) -> Vec<String> {
    tree["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap_or("-").to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delegate_on_another_device_has_a_parent_a_name_and_the_local_commands() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;

    // Both devices recorded who is whose.
    let lineage = b.state().remote_lineage(&worker).unwrap().unwrap();
    assert!(lineage.parent().unwrap().is(&a.id, &lead));
    assert!(lineage.root().unwrap().is(&a.id, &lead));
    assert_eq!(b.state().get_thread(&worker).unwrap().lineage_depth, 1);
    let status = b
        .ok(&worker, json!({"operation":"status","threadId":worker}))
        .await;
    assert_eq!(status["remoteParent"]["threadId"], lead.as_str());

    // The name means the same as a local one, for the parent...
    let found = a
        .ok(&lead, json!({"operation":"resolve","name":"worker"}))
        .await;
    assert_eq!(
        (found["threadId"].as_str(), found["deviceId"].as_str()),
        (Some(worker.as_str()), Some(b.id.as_str()))
    );
    // ...and `parent`/`root` for the delegate.
    for name in ["parent", "root"] {
        let found = b
            .ok(&worker, json!({"operation":"resolve","name":name}))
            .await;
        assert_eq!(
            (found["threadId"].as_str(), found["deviceId"].as_str()),
            (Some(lead.as_str()), Some(a.id.as_str())),
            "{name}"
        );
    }
    let taken = a.refused(&lead, b.request("worker")).await;
    assert!(taken.contains("already named `worker`"), "{taken}");

    // First task: the contract, no need for an interrupt reason, a result.
    let sent = a
        .ok(
            &lead,
            json!({"operation":"send","threadId":worker,"kind":"task","delivery":"direct","text":"Say hi"}),
        )
        .await;
    assert_eq!(sent["delivery"], "queued", "{sent}");
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":20}),
        )
        .await;
    assert_eq!(waited["done"], true, "{waited}");
    let done = &waited["threads"][0];
    assert_eq!(
        (done["state"].as_str(), done["deviceId"].as_str()),
        (Some("idle"), Some(b.id.as_str()))
    );
    assert_eq!(done["outcome"]["kind"], "completed", "{done}");
    assert!(done["lastTurn"]["closingMessage"].is_string());

    // The tree shows it under its parent, from both ends.
    let tree = a.ok(&lead, json!({"operation":"tree"})).await;
    assert_eq!(names(&tree), ["-", "worker"], "{tree}");
    let tree = b.ok(&worker, json!({"operation":"tree"})).await;
    assert_eq!(names(&tree), ["-", "worker"], "{tree}");
    assert!(tree["threads"][1]["deviceId"].is_null(), "its own device");
    assert_eq!(tree["threads"][0]["deviceId"], a.id.as_str());

    // Close frees the name; new work reopens; delete is the parent's.
    let closed = a
        .ok(&lead, json!({"operation":"close","threadId":worker}))
        .await;
    assert!(closed["closedAt"].is_string(), "{closed}");
    assert!(b.state().get_thread(&worker).unwrap().closed_at.is_some());
    assert!(a
        .cli(&lead, json!({"operation":"resolve","name":"worker"}))
        .await
        .is_err());
    let second = a.delegate(&lead, &b, "worker").await;
    let deleted = a
        .ok(&lead, json!({"operation":"delete","threadId":second}))
        .await;
    assert_eq!(deleted["deleted"], true);
    assert!(b.state().get_thread(&second).is_err());
    assert!(b.state().remote_lineage(&second).unwrap().is_none());
    let gone = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[second],"timeoutSeconds":5}),
        )
        .await;
    assert_eq!(gone["threads"][0]["state"], "deleted", "{gone}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn control_follows_the_recorded_lineage_and_not_what_a_request_claims() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let other = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    let stranger = thread(b.state(), &b.f.open).await;

    for (who, target) in [(&other, &worker), (&lead, &stranger)] {
        for operation in ["stop", "close", "delete", "queueList", "queueRemove"] {
            let error = a
                .refused(
                    who,
                    json!({"operation":operation,"deviceId":b.id,"threadId":target,
                        "reason":"r","all":true}),
                )
                .await;
            assert!(error.starts_with("forbidden: only your own"), "{error}");
        }
        let error = a
            .refused(
                who,
                json!({"operation":"wait","threadIds":[format!("{}/{target}", b.id)]}),
            )
            .await;
        assert!(error.contains("your own delegates"), "{error}");
        // An interrupt needs a reason, as between strangers on one device.
        let error = a
            .refused(
                who,
                json!({"operation":"send","deviceId":b.id,"threadId":target,"kind":"task",
                    "delivery":"direct","text":"now"}),
            )
            .await;
        assert!(error.contains("interrupt"), "{error}");
    }
    // A third device of the owner naming the real parent proves nothing.
    let c = device("Laptop").await;
    let mine = thread(c.state(), &c.f.open).await;
    let body = json!({"operation":"delegateControl","action":"close","threadId":worker,"fromThreadId":lead});
    let error = super::call(c.state(), &b.id, &body).await.unwrap_err();
    assert!(error.to_string().contains("only your own"), "{error}");
    let body = json!({"operation":"delegateWatch","threads":[{"threadId":worker}]});
    let seen = super::call(c.state(), &b.id, &body).await.unwrap();
    assert_eq!(seen["threads"][0]["status"], "refused", "{seen}");
    // Nor can it create under a thread of another device.
    let body = json!({"operation":"delegateCreate","fromThreadId":mine,"delegationId":"0".repeat(32),
        "ancestors":[{"deviceId":a.id,"threadId":lead}],"slots":1,
        "request":{"operation":"create","workspaceId":b.f.open,"model":"default"}});
    let error = super::call(c.state(), &b.id, &body).await.unwrap_err();
    assert!(error.to_string().contains("parent thread"), "{error}");
    // Deletion is for the direct parent's own credential.
    let input = json!({"operation":"delete","threadId":worker,"fromThreadId":lead});
    let error = intercept(a.state(), None, &input).await.unwrap_err();
    assert!(error.to_string().contains("credential"), "{error}");
    assert!(b.state().get_thread(&worker).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_delegate_is_protected_and_can_be_stopped_with_its_queue() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    a.busy(&lead, &worker).await;
    eventually("the turn starts", async || {
        (b.state().get_thread(&worker).unwrap().status == "running").then_some(())
    })
    .await;
    let queued = a
        .ok(
            &lead,
            json!({"operation":"send","threadId":worker,"kind":"task","delivery":"queue","text":"Then this"}),
        )
        .await;
    for operation in ["close", "delete"] {
        let error = a
            .refused(&lead, json!({"operation":operation,"threadId":worker}))
            .await;
        assert!(error.contains("running"), "{error}");
    }
    let listed = a
        .ok(&lead, json!({"operation":"queueList","threadId":worker}))
        .await;
    let mine = listed["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["messageId"] == queued["messageId"])
        .unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(mine["mine"], true);
    let error = a
        .refused(&lead, json!({"operation":"stop","threadId":worker}))
        .await;
    assert!(error.contains("reason"), "{error}");
    let stopped = a
        .ok(
            &lead,
            json!({"operation":"stop","threadId":worker,"reason":"wrong branch","clearQueue":true}),
        )
        .await;
    assert_eq!(stopped["deviceId"], b.id.as_str());
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":20}),
        )
        .await;
    let outcome = &waited["threads"][0]["outcome"];
    assert_eq!(outcome["kind"], "interrupted", "{waited}");
    assert_eq!(outcome["reason"], "wrong branch");
    assert_eq!(outcome["byThreadId"], format!("{}/{lead}", a.id));
    let left = a
        .ok(&lead, json!({"operation":"queueList","threadId":worker}))
        .await;
    assert_eq!(left["queuedCount"], 0, "{left}");
    // A stopped delegate gives its slot back and keeps its name, like one here.
    let member = a.state().remote_member(&worker).unwrap().unwrap();
    assert_eq!((member.open, member.slots), (true, 0));
    let found = a
        .ok(&lead, json!({"operation":"resolve","name":"worker"}))
        .await;
    assert_eq!(found["threadId"], worker.as_str());
    let taken = a.refused(&lead, b.request("worker")).await;
    assert!(taken.contains("already named"), "{taken}");
    a.ok(
        &lead,
        json!({"operation":"send","threadId":worker,"kind":"task","delivery":"queue","text":"Say hi"}),
    )
    .await;
    a.ok(
        &lead,
        json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":20}),
    )
    .await;
    assert_eq!(a.state().remote_member(&worker).unwrap().unwrap().slots, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_to_the_parent_is_answered_only_by_the_parent() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let other = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    // The parent's device takes no requests, and still hears its delegate.
    a.state().set_peer_access(false).unwrap();
    let asking = {
        let (state, worker, input) = (
            b.state().clone(),
            worker.clone(),
            json!({"operation":"ask","threadId":lead,"deviceId":a.id,"subject":"Port?",
                "text":"Which port?","timeoutSeconds":30}),
        );
        tokio::spawn(async move { intercept(&state, Some(&worker), &input).await })
    };
    let question = eventually("the question arrives", async || {
        a.mail(&lead).into_iter().find(|m| m["kind"] == "question")
    })
    .await;
    let id = question["id"].as_str().unwrap();
    assert!(question["askExpiresAt"].is_string(), "{question}");
    assert_eq!(question["replyTo"], format!("{}/{worker}", b.id));
    // It starts a turn on the idle parent, as a local delegate's does.
    eventually("the parent is prompted", async || {
        a.mail(&lead)
            .iter()
            .find(|m| m["id"] == id && !m["promptedAt"].is_null())
            .map(|_| ())
    })
    .await;
    // Another thread of the same device does not answer for the parent.
    a.ok(
        &other,
        json!({"operation":"send","deviceId":b.id,"threadId":worker,"kind":"result",
            "delivery":"inbox","inReplyTo":id,"text":"9999"}),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!asking.is_finished(), "an impostor's reply ended the wait");
    // Nor does the parent's reply reach a thread that did not ask.
    let stranger = thread(b.state(), &b.f.open).await;
    let error = a
        .refused(
            &lead,
            json!({"operation":"send","deviceId":b.id,"threadId":stranger,"kind":"result",
                "delivery":"inbox","inReplyTo":id,"text":"8080"}),
        )
        .await;
    assert!(error.contains("did not come from"), "{error}");
    a.ok(
        &lead,
        json!({"operation":"send","threadId":worker,"kind":"result","delivery":"inbox",
            "inReplyTo":id,"text":"8080"}),
    )
    .await;
    let answered = asking.await.unwrap().unwrap().unwrap();
    assert_eq!(answered["answered"], true, "{answered}");
    assert_eq!(answered["questionId"], id);
    assert_eq!(answered["reply"]["text"], "8080");
    assert_eq!(answered["promptDelivery"], "prompt");
    // The parent's side knows it is done with it.
    let question = a.mail(&lead).into_iter().find(|m| m["id"] == id).unwrap();
    assert_eq!(question["askOutcome"], "answered", "{question}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silence_refusal_and_no_delivery_are_different_results() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    let ask = |key: &str, seconds: u64| {
        json!({"operation":"ask","threadId":lead,"deviceId":a.id,"subject":"Port?",
            "text":"Which port?","timeoutSeconds":seconds,"clientRequestId":key})
    };
    // Delivered, not answered.
    let silent = b.ok(&worker, ask("one", 1)).await;
    assert_eq!(
        (silent["answered"].as_bool(), silent["timedOut"].as_bool()),
        (Some(false), Some(true)),
        "{silent}"
    );
    assert!(silent["message"]
        .as_str()
        .unwrap()
        .contains("did not reply in time"));
    assert!(silent["deliveryUnconfirmed"].is_null());
    let id = silent["questionId"].as_str().unwrap();
    // The same request neither asks twice nor extends the deadline.
    let again = b.ok(&worker, ask("one", 30)).await;
    assert_eq!(
        (again["questionId"].as_str(), again["timedOut"].as_bool()),
        (Some(id), Some(true))
    );
    // Late: additional information, and the parent is told.
    let late = a
        .ok(
            &lead,
            json!({"operation":"send","threadId":worker,"kind":"result","delivery":"inbox",
                "inReplyTo":id,"text":"8080"}),
        )
        .await;
    assert_eq!(late["lateReply"], true, "{late}");
    assert!(b.mail(&worker).iter().any(|m| m["lateReply"] == true));

    // Not delivered: the device is gone.
    set_line(&a.id, Line::Offline);
    let lost = b.ok(&worker, ask("two", 1)).await;
    assert_eq!(lost["timedOut"], true);
    assert_eq!(lost["deliveryUnconfirmed"], true, "{lost}");
    assert!(lost["questionId"].is_null());
    // It arrives once the device is back, and wakes nobody.
    set_line(&a.id, Line::Up);
    let arrived = eventually("the saved question arrives", async || {
        a.mail(&lead)
            .into_iter()
            .filter(|m| m["kind"] == "question")
            .nth(1)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(arrived["remindAfter"].is_null(), "{arrived}");
    let arrived = a
        .mail(&lead)
        .into_iter()
        .find(|m| m["id"] == arrived["id"])
        .unwrap();
    assert!(arrived["promptedAt"].is_null(), "{arrived}");

    // Refused: nobody there takes the question.
    let solo = thread(a.state(), &a.f.open).await;
    a.state().set_peer_access(false).unwrap();
    let mut question = ask("three", 5);
    question["threadId"] = json!(solo);
    let refused = b.ok(&worker, question).await;
    assert_eq!(refused["refused"], true, "{refused}");
    assert!(refused["timedOut"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreachable_delegate_is_unverified_and_nothing_is_replayed() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    a.busy(&lead, &worker).await;
    let waking = a
        .ok(&lead, json!({"operation":"wake","threadIds":[worker]}))
        .await;
    assert_eq!(waking["registered"], true, "{waking}");

    set_line(&b.id, Line::Offline);
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":20}),
        )
        .await;
    assert_eq!(waited["done"], false, "{waited}");
    assert_eq!(waited["unreachable"], true);
    assert_eq!(waited["timedOut"], false);
    assert_eq!(waited["threads"][0]["state"], "unverified");
    assert!(waited["threads"][0]["lastConfirmedAt"].is_string());
    let status = a
        .ok(&lead, json!({"operation":"status","threadId":worker}))
        .await;
    assert_eq!(
        (status["state"].as_str(), status["unreachable"].as_bool()),
        (Some("unverified"), Some(true))
    );
    for operation in ["stop", "close", "delete"] {
        let error = a
            .refused(
                &lead,
                json!({"operation":operation,"threadId":worker,"reason":"r"}),
            )
            .await;
        assert!(
            error.contains("offline") && error.contains("not saved"),
            "{error}"
        );
    }
    let error = a
        .refused(
            &lead,
            json!({"operation":"send","threadId":worker,"kind":"task","delivery":"steer","text":"stop that"}),
        )
        .await;
    assert!(error.contains("offline"), "{error}");
    assert!(a
        .refused(&lead, b.request("second"))
        .await
        .contains("nothing was created"));
    eventually("the silence is reported once", async || {
        let told = a
            .mail(&lead)
            .iter()
            .filter(|m| m["subject"] == "A delegate's device does not answer")
            .count();
        (told == 1).then_some(())
    })
    .await;

    // Back: the work went on, nothing else happened, and the wake fires.
    set_line(&b.id, Line::Up);
    eventually("the wake fires", async || {
        a.state()
            .pending_wakes(&lead)
            .unwrap()
            .is_empty()
            .then_some(())
    })
    .await;
    let after = b.state().get_thread(&worker).unwrap();
    assert!(after.closed_at.is_none());
    let last = a
        .ok(&lead, json!({"operation":"status","threadId":worker}))
        .await;
    assert_eq!(last["outcome"]["kind"], "completed", "{last}");
    assert!(
        a.mail(&lead)
            .iter()
            .filter(|m| m["subject"] == "A delegate's device does not answer")
            .count()
            == 1
    );
    assert_eq!(b.state().list_threads(None, true).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_reply_is_reconciled_by_its_delegation_and_not_repeated() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    set_line(&b.id, Line::RepliesLost);
    let error = a.refused(&lead, b.request("worker")).await;
    assert!(error.contains("did not confirm"), "{error}");
    let tree = a.ok(&lead, json!({"operation":"tree"})).await;
    assert_eq!(tree["threads"][1]["state"], "creating", "{tree}");
    assert!(a
        .refused(&lead, b.request("worker"))
        .await
        .contains("already named"));
    set_line(&b.id, Line::Up);
    let worker = eventually("the creation is found", async || {
        let found = a
            .cli(&lead, json!({"operation":"resolve","name":"worker"}))
            .await
            .ok()?;
        found["threadId"].as_str().map(str::to_owned)
    })
    .await;
    assert!(b.state().get_thread(&worker).is_ok());
    assert_eq!(b.state().list_threads(None, true).unwrap().len(), 1);
    eventually("the parent is told", async || {
        a.mail(&lead)
            .iter()
            .find(|m| {
                m["preview"]
                    .as_str()
                    .is_some_and(|t| t.contains("was created"))
            })
            .map(|_| ())
    })
    .await;

    // A control whose reply is lost is unknown, and stays one request.
    set_line(&b.id, Line::RepliesLost);
    let error = a
        .refused(&lead, json!({"operation":"close","threadId":worker}))
        .await;
    assert!(error.contains("may or may not"), "{error}");
    set_line(&b.id, Line::Up);
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":10}),
        )
        .await;
    assert_eq!(waited["threads"][0]["state"], "closed", "{waited}");
    assert!(waited["threads"][0]["unconfirmedRequest"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_access_ends_control_and_is_not_taken_for_done() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    a.busy(&lead, &worker).await;
    b.state().set_peer_access(false).unwrap();
    for operation in ["stop", "close", "delete", "queueList"] {
        let error = a
            .refused(
                &lead,
                json!({"operation":operation,"threadId":worker,"reason":"r"}),
            )
            .await;
        assert!(error.contains("peer_access_disabled"), "{error}");
    }
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":10}),
        )
        .await;
    assert_eq!(
        (waited["done"].as_bool(), waited["refused"].as_bool()),
        (Some(false), Some(true)),
        "{waited}"
    );
    assert_eq!(
        waited["threads"][0]["refused"]["code"],
        "peer_access_disabled"
    );
    // Back on: seen again without anything being repeated.
    b.state().set_peer_access(true).unwrap();
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[worker],"timeoutSeconds":20}),
        )
        .await;
    assert_eq!(waited["done"], true, "{waited}");
    // Isolating its workspace withdraws it as well.
    b.state().set_workspace_isolation(&b.f.open, true).unwrap();
    let error = a
        .refused(&lead, json!({"operation":"close","threadId":worker}))
        .await;
    assert!(error.contains("isolated"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_device_gets_an_update_hint_and_never_an_orphan() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    set_line(&b.id, Line::Old);
    let error = a.refused(&lead, b.request("worker")).await;
    assert!(error.contains("Update that device"), "{error}");
    assert!(b.state().list_threads(None, true).unwrap().is_empty());
    // Its name and slot are free again.
    set_line(&b.id, Line::Up);
    a.delegate(&lead, &b, "worker").await;

    // --detach asks for an independent thread, which an older device has too.
    set_line(&b.id, Line::Old);
    let mut request = b.request("x");
    request["name"] = Value::Null;
    request["detach"] = json!(true);
    let detached = a.ok(&lead, request.clone()).await;
    assert_eq!(detached["detached"], true, "{detached}");
    let id = detached["threadId"].as_str().unwrap();
    assert!(b.state().remote_lineage(id).unwrap().is_none());
    set_line(&b.id, Line::Up);
    let error = a
        .refused(
            &lead,
            json!({"operation":"close","deviceId":b.id,"threadId":id}),
        )
        .await;
    assert!(error.contains("only your own"), "{error}");
    // Detached threads elsewhere share the hourly budget, and do not detach on.
    // One that was not created costs nothing.
    set_line(&b.id, Line::Offline);
    a.refused(&lead, request.clone()).await;
    set_line(&b.id, Line::Up);
    for _ in 0..9 {
        a.ok(&lead, request.clone()).await;
    }
    assert!(a.refused(&lead, request).await.contains("last hour"));
    let error = b
        .refused(
            id,
            json!({"operation":"create","workspaceId":b.f.open,"model":"default","provider":"codex","detach":true}),
        )
        .await;
    assert!(error.contains("cannot detach"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn depth_slots_and_names_are_one_lineage_over_three_devices() {
    let (a, b, c) = (
        device("Desk").await,
        device("Server").await,
        device("Laptop").await,
    );
    let lead = thread(a.state(), &a.f.open).await;
    let first = a.delegate(&lead, &b, "first").await;
    let second = b.delegate(&first, &c, "second").await;
    // Back on the root's device, one level further down.
    let third = c.delegate(&second, &a, "third").await;
    let too_deep = a.refused(&third, b.request("fourth")).await;
    assert!(too_deep.contains("nesting is limited"), "{too_deep}");
    let too_deep = a
        .refused(
            &third,
            json!({"operation":"create","workspaceId":a.f.open,"model":"default","provider":"codex","name":"fourth"}),
        )
        .await;
    assert!(too_deep.contains("nesting is limited"), "{too_deep}");

    // Every thread finds every name, and the root controls them all.
    for (device, from) in [(&a, &lead), (&b, &first), (&c, &second), (&a, &third)] {
        for (name, thread) in [("first", &first), ("second", &second), ("third", &third)] {
            let found = device
                .ok(from, json!({"operation":"resolve","name":name}))
                .await;
            assert_eq!(found["threadId"], thread.as_str(), "{name}: {found}");
        }
    }
    let tree = c.ok(&second, json!({"operation":"tree"})).await;
    let mut listed = names(&tree);
    listed.sort();
    assert_eq!(listed, ["-", "first", "second", "third"], "{tree}");
    // A sibling or child has no say over those above it.
    let error = c
        .refused(
            &second,
            json!({"operation":"close","deviceId":b.id,"threadId":first}),
        )
        .await;
    assert!(error.contains("only your own"), "{error}");
    // A child cannot be deleted from under its own delegates.
    let error = b
        .refused(&first, json!({"operation":"delete","threadId":second}))
        .await;
    assert!(error.contains("still owns child threads"), "{error}");
    // The root waits on a grandchild like on a child.
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":[second, third],"timeoutSeconds":10}),
        )
        .await;
    assert_eq!(waited["done"], true, "{waited}");

    // A thread created on B by B's delegate counts at the root on A too.
    let local = b
        .ok(
            &first,
            json!({"operation":"create","workspaceId":b.f.open,"model":"default","provider":"codex","name":"local"}),
        )
        .await;
    let local = local["threadId"].as_str().unwrap();
    assert_eq!(b.state().get_thread(local).unwrap().lineage_depth, 2);
    let found = a
        .ok(&lead, json!({"operation":"resolve","name":"local"}))
        .await;
    assert_eq!(found["threadId"], local);
    for n in 0..16 {
        a.delegate(&lead, if n % 2 == 0 { &b } else { &c }, &format!("w{n}"))
            .await;
    }
    for (device, from, on) in [(&a, &lead, &b), (&b, &first, &c)] {
        let full = device.refused(from, on.request("extra")).await;
        assert!(full.contains("limit of 20"), "{full}");
    }
    let full = a
        .refused(
            &lead,
            json!({"operation":"create","workspaceId":a.f.open,"model":"default","provider":"codex"}),
        )
        .await;
    assert!(full.contains("limit of 20"), "{full}");
    // Closing one anywhere frees its slot, also when its own parent closed it.
    b.ok(&first, json!({"operation":"close","threadId":local}))
        .await;
    a.delegate(&lead, &c, "local").await;

    // Without the root's device nothing new joins its lineage.
    set_line(&a.id, Line::Offline);
    let alone = b.refused(&first, c.request("late")).await;
    assert!(alone.contains("root thread"), "{alone}");
    let tree = b.ok(&first, json!({"operation":"tree"})).await;
    assert_eq!(tree["partial"], true, "{tree}");
    set_line(&a.id, Line::Up);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_request_finds_the_same_thread_and_a_batch_is_checked_first() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let mut request = b.request("worker");
    request["clientRequestId"] = json!("create-1");
    let first = a.ok(&lead, request.clone()).await;
    let again = a.ok(&lead, request.clone()).await;
    assert_eq!(first["threadId"], again["threadId"]);
    request["model"] = json!("ios-e2e-stream");
    let error = a.refused(&lead, request).await;
    assert!(error.contains("different thread"), "{error}");

    let batch = |fields: Value| {
        let mut batch = json!({"operation":"createBatch","deviceId":b.id,"workspaceId":b.f.open});
        batch
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        batch
    };
    for (fields, expected) in [
        (json!({"count":2}), "clientRequestId"),
        (json!({"clientRequestId":"b"}), "either count or members"),
        (json!({"clientRequestId":"b","count":21}), "1 to 20"),
        (
            json!({"clientRequestId":"b","count":1,"workspaceId":null}),
            "requires workspaceId",
        ),
    ] {
        let error = a.refused(&lead, batch(fields)).await;
        assert!(error.contains(expected), "{error}");
    }
    set_line(&b.id, Line::Old);
    let error = a
        .refused(&lead, batch(json!({"clientRequestId":"b","count":2})))
        .await;
    assert!(error.contains("Update that device"), "{error}");
    set_line(&b.id, Line::Up);
    // Nothing was left behind by any of them.
    let tree = a.ok(&lead, json!({"operation":"tree"})).await;
    assert_eq!(names(&tree), ["-", "worker"], "{tree}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_on_another_device_makes_delegates_once() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    a.delegate(&lead, &b, "taken").await;
    let request = json!({"operation":"createBatch","deviceId":b.id,"workspaceId":b.f.open,
        "provider":"codex","model":"default","approvalMode":"guarded","clientRequestId":"team",
        "members":[{"name":"one","task":"Say hi"},{"name":"taken","task":"Say hi"},{"task":"Say hi"}]});
    let receipt = a.ok(&lead, request.clone()).await;
    assert_eq!(
        (
            receipt["complete"].as_bool(),
            receipt["createdCount"].as_i64()
        ),
        (Some(true), Some(2)),
        "{receipt}"
    );
    assert_eq!(receipt["failed"][0]["index"], 2, "{receipt}");
    assert_eq!(receipt["deviceId"], b.id.as_str());
    // Each member is a delegate with a parent, a name and its task.
    let tree = a.ok(&lead, json!({"operation":"tree"})).await;
    let mut listed = names(&tree);
    listed.sort();
    assert_eq!(listed, ["-", "agent-1", "one", "taken"], "{tree}");
    assert_eq!(a.slots(&lead), 3, "the failed one's slot is free");
    let mut ids = vec![];
    for name in ["one", "agent-1"] {
        let found = a
            .ok(&lead, json!({"operation":"resolve","name":name}))
            .await;
        let id = found["threadId"].as_str().unwrap().to_owned();
        assert!(b
            .state()
            .remote_lineage(&id)
            .unwrap()
            .unwrap()
            .parent()
            .unwrap()
            .is(&a.id, &lead));
        ids.push(id);
    }
    let waited = a
        .ok(
            &lead,
            json!({"operation":"wait","threadIds":ids,"timeoutSeconds":20}),
        )
        .await;
    assert_eq!(waited["done"], true, "{waited}");
    assert!(
        waited["threads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["outcome"]["kind"] == "completed"),
        "{waited}"
    );
    // Repeated, it creates nothing; once the name is free, only what failed.
    let again = a.ok(&lead, request.clone()).await;
    assert_eq!(again["reused"], true, "{again}");
    assert_eq!(b.state().list_threads(None, true).unwrap().len(), 3);
    a.ok(&lead, json!({"operation":"close","threadId":a.ok(&lead, json!({"operation":"resolve","name":"taken"})).await["threadId"]})).await;
    let mut retry = request;
    retry["attempt"] = json!("second");
    let receipt = a.ok(&lead, retry).await;
    assert_eq!(receipt["createdCount"], 3, "{receipt}");
    assert_eq!(b.state().list_threads(None, true).unwrap().len(), 4);
    assert_eq!(a.slots(&lead), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_nobody_follows_is_reconciled_when_it_ends() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    let request = json!({"operation":"createBatch","deviceId":b.id,"workspaceId":b.f.open,
        "provider":"codex","model":"default","approvalMode":"guarded","clientRequestId":"idle",
        "count":4,"waitSeconds":0});
    let first = a.ok(&lead, request.clone()).await;
    assert_eq!(first["complete"], false, "{first}");
    assert_eq!(a.slots(&lead), 4, "its slots are held");
    eventually("the batch is recorded", async || {
        let tree = a.ok(&lead, json!({"operation":"tree"})).await;
        (names(&tree).len() == 5 && !tree.to_string().contains("creating")).then_some(())
    })
    .await;
    assert_eq!(b.state().list_threads(None, true).unwrap().len(), 4);

    // Lost on the way back, the same request finds what it made.
    let mut lost = request;
    lost["clientRequestId"] = json!("lost");
    lost["count"] = json!(2);
    lost["waitSeconds"] = json!(20);
    set_line(&b.id, Line::RepliesLost);
    a.refused(&lead, lost.clone()).await;
    set_line(&b.id, Line::Up);
    let receipt = a.ok(&lead, lost).await;
    assert_eq!(receipt["createdCount"], 2, "{receipt}");
    assert_eq!(b.state().list_threads(None, true).unwrap().len(), 6);
    assert_eq!(a.slots(&lead), 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_batch_of_a_remote_delegate_joins_the_root_elsewhere() {
    let (a, b) = (device("Desk").await, device("Server").await);
    let lead = thread(a.state(), &a.f.open).await;
    // The name a batch would generate first is in use on the root's device.
    a.ok(&lead, json!({"operation":"create","workspaceId":a.f.open,"provider":"codex","model":"default","approvalMode":"guarded","name":"agent-1"})).await;
    let worker = a.delegate(&lead, &b, "worker").await;
    let receipt = b
        .ok(
            &worker,
            json!({"operation":"createBatch","workspaceId":b.f.open,"provider":"codex",
            "model":"default","approvalMode":"guarded","clientRequestId":"local","count":2}),
        )
        .await;
    assert_eq!(receipt["createdCount"], 2, "{receipt}");
    let tree = a.ok(&lead, json!({"operation":"tree"})).await;
    let mut listed = names(&tree);
    let count = listed.len();
    listed.sort();
    listed.dedup();
    assert_eq!((count, listed.len()), (5, 5), "{tree}");
    assert_eq!(a.slots(&lead), 4);
    let error = b
        .refused(
            &worker,
            json!({"operation":"createBatch","workspaceId":b.f.open,"provider":"codex",
            "model":"default","clientRequestId":"many","count":17}),
        )
        .await;
    assert!(error.contains("limit of 20"), "{error}");
}
