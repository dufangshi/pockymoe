//! The records behind delegation between devices, without a second device: who
//! is above whom, what a lineage holds, and when a question is over. The
//! requests between devices are tested in the Supervisor's `remote_delegates`.
use super::*;
use crate::{config::RuntimeConfig, db::Database, fake::FakeRuntime};
use pockymoe_protocol::{Mode, Provider};

const OWN: &str = "00000000-0000-4000-8000-00000000000a";
const OTHER: &str = "00000000-0000-4000-8000-00000000000b";

struct Lab {
    _dir: tempfile::TempDir,
    state: Arc<Supervisor>,
    workspace: String,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let config = RuntimeConfig {
            treer_enabled: false,
            host_mode: Default::default(),
            web_origin: None,
            supervisor_restart_strategy: Default::default(),
            mode: Mode::Local,
            host: "127.0.0.1".into(),
            port: 0,
            workspace_root: dir.path().into(),
            database_url: dir.path().join("remote.sqlite"),
            app_name: "test".into(),
            app_version: "test".into(),
            environment: "test".into(),
            auth_required: false,
            admin_username: None,
            admin_password: None,
            session_secret: None,
            relay_server_url: None,
            relay_agent_token: None,
            enabled_providers: vec![Provider::Codex],
            acp_command: None,
            acp_startup_timeout_ms: 1000,
            fake_runtime: true,
        };
        let db = Database::open(&config.database_url).unwrap();
        let state = Arc::new(Supervisor::new(
            config,
            db,
            vec![Arc::new(FakeRuntime::new(Provider::Codex))],
        ));
        let workspace = state
            .create_workspace(
                serde_json::from_value(json!({"absPath":dir.path(),"label":"lab"})).unwrap(),
            )
            .unwrap()
            .id;
        Self {
            _dir: dir,
            state,
            workspace,
        }
    }

    async fn thread(&self) -> String {
        let input = json!({"workspaceId":self.workspace,"model":"default"});
        self.state
            .create_thread(serde_json::from_value(input).unwrap())
            .await
            .unwrap()
            .id
    }

    fn reserve(
        &self,
        root: &str,
        id: &str,
        names: &[&str],
        count: i64,
        batch: bool,
    ) -> Result<(i64, Vec<String>)> {
        self.state.reserve_remote(Reservation {
            delegation_id: id.into(),
            device_id: OTHER.into(),
            device_name: "Server".into(),
            ancestors: vec![here(root)],
            names: names.iter().map(|n| n.to_string()).collect(),
            count,
            batch,
            root: Some(root.into()),
        })
    }

    fn open(&self, root: &str) -> i64 {
        self.state.open_agent_threads(root).unwrap()
    }
}

fn here(thread: &str) -> ThreadRef {
    ThreadRef {
        device_id: OWN.into(),
        thread_id: thread.into(),
        here: true,
    }
}

fn there(thread: &str) -> ThreadRef {
    ThreadRef {
        device_id: OTHER.into(),
        thread_id: thread.into(),
        here: false,
    }
}

fn created(root: &str, thread: &str, name: &str) -> CreatedMember {
    CreatedMember {
        thread_id: thread.into(),
        name: Some(name.into()),
        title: None,
        ancestors: vec![here(root)],
        open: true,
    }
}

fn sender(device: &str, thread: &str) -> RemoteSender {
    RemoteSender {
        device_id: device.into(),
        device_name: "Server".into(),
        thread_id: Some(thread.into()),
        project: None,
    }
}

fn from(ancestors: Vec<ThreadRef>) -> RemoteLineage {
    RemoteLineage {
        delegation_id: "d1".into(),
        device_name: "Server".into(),
        parent_name: None,
        ancestors,
        name: None,
        created_at: now_rfc3339(),
    }
}

#[test]
fn a_failed_creation_returns_its_slot_and_name() {
    let delegation = Delegation::new(from(vec![there("p")]), 1, vec!["taken".into()]);
    let error = delegation.admit(Some("taken")).err().unwrap();
    assert!(error.to_string().contains("already named `taken`"));
    let admitted = delegation.admit(Some("worker")).unwrap();
    assert!(!delegation.name_free("worker"));
    assert!(delegation.admit(None).is_err(), "one slot was granted");
    drop(admitted);
    assert!(delegation.name_free("worker"));
    delegation.admit(Some("worker")).unwrap().keep();
    assert!(!delegation.name_free("worker"));
    assert!(delegation.admit(None).is_err());
}

#[tokio::test]
async fn remote_delegates_share_the_slots_and_names_of_the_local_root() {
    let lab = Lab::new();
    let root = lab.thread().await;
    assert_eq!(
        lab.reserve(&root, "one", &["worker"], 1, false).unwrap().0,
        1
    );
    // The same request again holds the same slot, not a second one.
    assert_eq!(
        lab.reserve(&root, "one", &["worker"], 1, false).unwrap().0,
        1
    );
    assert_eq!(lab.open(&root), 1);
    let error = lab
        .reserve(&root, "two", &["worker"], 1, false)
        .unwrap_err();
    assert!(error.to_string().contains("already named"), "{error}");

    lab.state
        .settle_remote("one", &[created(&root, "t1", "worker")])
        .unwrap();
    assert!(lab.state.remote_reservation("one").unwrap().is_none());
    assert_eq!(lab.open(&root), 1);
    // A batch is granted what is left; a single creation is not.
    let (granted, taken) = lab
        .reserve(&root, "batch", &["worker", "b"], 20, true)
        .unwrap();
    assert_eq!((granted, taken), (19, vec!["worker".to_owned()]));
    let error = lab.reserve(&root, "more", &[], 1, false).unwrap_err();
    assert!(error.to_string().contains("limit of 20"), "{error}");
    // What the batch did not create is free again.
    lab.state
        .settle_remote("batch", &[created(&root, "t2", "b")])
        .unwrap();
    assert_eq!(lab.open(&root), 2);

    // An interrupted delegate holds its name but no slot, a closed one neither.
    let report = |open: bool, slots: i64, digest: &str| json!({"threadId":"t1","status":"ok","open":open,"slots":slots,"digest":digest,"member":{"state":"idle"}});
    lab.state
        .save_remote_reports(OTHER, &[report(true, 0, "a")])
        .unwrap();
    assert_eq!(lab.open(&root), 1);
    assert!(lab.state.remote_named(&root, "worker").unwrap().is_some());
    lab.state
        .save_remote_reports(OTHER, &[report(false, 0, "b")])
        .unwrap();
    assert!(lab.state.remote_named(&root, "worker").unwrap().is_none());
    // Reopened, its name was given away meanwhile.
    lab.reserve(&root, "new", &["worker"], 1, false).unwrap();
    assert!(lab.state.reopen_remote("t1").unwrap());
    let again = lab.state.remote_member("t1").unwrap().unwrap();
    assert_eq!((again.open, again.slots, again.name), (true, 1, None));
    // Another device cannot report on this one's delegate.
    lab.state
        .save_remote_reports(OWN, &[report(false, 0, "c")])
        .unwrap();
    assert!(lab.state.remote_member("t1").unwrap().unwrap().open);
}

#[tokio::test]
async fn only_the_recorded_device_and_thread_are_above_a_delegate() {
    let lab = Lab::new();
    let scope = Delegation::new(from(vec![there("parent"), here("root")]), 1, vec![]);
    let child = with_delegation(scope, Arc::new(()), lab.thread()).await;
    let plain = lab.thread().await;
    let controls = |device: &str, thread: &str, id: &str| {
        lab.state
            .controlled_by_peer(&sender(device, thread), id)
            .unwrap()
    };
    assert!(controls(OTHER, "parent", &child));
    assert!(controls(OWN, "root", &child));
    assert!(
        !controls(OWN, "parent", &child),
        "the same ID on another device"
    );
    assert!(!controls(OTHER, "sibling", &child));
    assert!(!controls(OTHER, "parent", &plain));
    let mut unnamed = sender(OTHER, "parent");
    unnamed.thread_id = None;
    assert!(!lab.state.controlled_by_peer(&unnamed, &child).unwrap());
    // Its own delegates here are below the same ancestors.
    let input = json!({"workspaceId":lab.workspace,"model":"default","parentThreadId":child});
    let grandchild = lab
        .state
        .create_thread(serde_json::from_value(input).unwrap())
        .await
        .unwrap();
    assert!(controls(OTHER, "parent", &grandchild.id));
    assert!(lab.state.is_thread_descendant("root", &child).unwrap());
}

#[tokio::test]
async fn a_pending_remote_question_tracks_the_child_even_without_a_registered_wait() {
    let lab = Lab::new();
    let root = lab.thread().await;
    lab.reserve(&root, "one", &["worker"], 1, false).unwrap();
    lab.state
        .settle_remote("one", &[created(&root, "t1", "worker")])
        .unwrap();
    let watches = || lab.state.remote_wake_members().unwrap();
    assert!(watches().is_empty());
    let ask = |device| {
        let body = serde_json::from_value(json!({
            "kind":"question","subject":"Region","text":"Europe?","delivery":"inbox"
        }))
        .unwrap();
        lab.state
            .ask_from_peer(
                &root,
                body,
                sender(device, "t1"),
                Some("2099-01-01T00:00:00Z"),
            )
            .unwrap()
    };
    assert_eq!(ask(OWN)["promptDelivery"], "passive");
    assert!(watches().is_empty());
    let question = ask(OTHER);
    assert_eq!(question["promptDelivery"], "prompt");
    assert_eq!(watches(), BTreeSet::from(["t1".to_owned()]));
    let message = question["messageId"].as_str().unwrap();
    lab.state
        .record_remote_reply(&root, message, "t1", "answer", "result")
        .unwrap();
    assert!(watches().is_empty());
}

#[tokio::test]
async fn silence_is_not_a_state_and_recovery_clears_it() {
    let lab = Lab::new();
    let root = lab.thread().await;
    lab.reserve(&root, "one", &["worker"], 1, false).unwrap();
    lab.state
        .settle_remote("one", &[created(&root, "t1", "worker")])
        .unwrap();
    let report = json!({"threadId":"t1","status":"ok","open":true,"slots":1,"digest":"a",
        "member":{"state":"idle","settled":true}});
    lab.state
        .save_remote_reports(OTHER, std::slice::from_ref(&report))
        .unwrap();
    let view = || {
        let member = lab.state.remote_member("t1").unwrap().unwrap();
        lab.state.db.with(|c| member_view(c, &member)).unwrap()
    };
    assert_eq!(view()["state"], "idle");
    lab.state
        .save_remote_failure(OTHER, &["t1".into()], None)
        .unwrap();
    let unknown = view();
    assert_eq!(
        (unknown["state"].as_str(), unknown["settled"].as_bool()),
        (Some("unverified"), Some(false)),
        "{unknown}"
    );
    assert!(unknown["lastConfirmedAt"].is_string());
    let refused = json!({"code":"peer_access_disabled","message":"off"});
    lab.state
        .save_remote_failure(OTHER, &["t1".into()], Some(refused))
        .unwrap();
    assert_eq!(view()["refused"]["code"], "peer_access_disabled");
    assert_ne!(view()["settled"], true);
    lab.state.save_remote_reports(OTHER, &[report]).unwrap();
    assert_eq!(view()["state"], "idle");
    assert!(view()["refused"].is_null());
}

#[tokio::test]
async fn a_question_to_the_parent_ends_once_and_others_stay_open() {
    let lab = Lab::new();
    let asker = lab.thread().await;
    let ask = |request: &str, thread: &str, parent: bool, ms: u64| {
        lab.state.begin_remote_ask(
            &asker,
            request,
            OTHER,
            thread,
            parent,
            Duration::from_millis(ms),
        )
    };
    let answer = |question: &str, from: &str| {
        let receipt = lab
            .state
            .send_to_thread_from_peer(
                &asker,
                serde_json::from_value(json!({"text":"yes","delivery":"inbox","kind":"result",
                    "inReplyTo":question,"clientRequestId":format!("{question}-{from}")}))
                .unwrap(),
                sender(OTHER, from),
            )
            .unwrap();
        lab.state
            .remote_reply_arrived(
                &asker,
                question,
                receipt["messageId"].as_str().unwrap(),
                &sender(OTHER, from),
            )
            .unwrap()
    };
    let first = ask("r1", "parent", true, 30).unwrap();
    assert_eq!(
        ask("r1", "parent", true, 60_000).unwrap().expires_at,
        first.expires_at,
        "asking again extends nothing"
    );
    assert!(ask("r1", "someone", true, 30)
        .unwrap_err()
        .to_string()
        .contains("another thread"));
    lab.state
        .remote_ask_delivered(&asker, "r1", &json!({"messageId":"q1"}))
        .unwrap();
    let over = lab.state.wait_remote_ask(&asker, "r1").await.unwrap();
    assert_eq!(over.outcome.as_deref(), Some("expired"));
    assert_eq!(answer("q1", "parent").unwrap()["lateReply"], true);
    assert_eq!(
        lab.state
            .wait_remote_ask(&asker, "r1")
            .await
            .unwrap()
            .outcome
            .as_deref(),
        Some("expired")
    );

    // Nobody but the thread that was asked answers.
    ask("r2", "parent", true, 60_000).unwrap();
    lab.state
        .remote_ask_delivered(&asker, "r2", &json!({"messageId":"q2"}))
        .unwrap();
    assert!(answer("q2", "sibling").unwrap()["lateReply"].is_null());
    assert!(answer("q2", "parent").is_none());
    let answered = lab.state.wait_remote_ask(&asker, "r2").await.unwrap();
    assert_eq!(answered.outcome.as_deref(), Some("answered"));
    assert!(answered.reply_id.is_some());

    // A question to any other thread outlives its wait.
    ask("r3", "peer", false, 1).unwrap();
    lab.state
        .remote_ask_delivered(&asker, "r3", &json!({"messageId":"q3"}))
        .unwrap();
    assert!(lab
        .state
        .wait_remote_ask(&asker, "r3")
        .await
        .unwrap()
        .outcome
        .is_none());
    assert!(answer("q3", "peer").is_none());
    assert_eq!(
        ask("r3", "peer", false, 1).unwrap().outcome.as_deref(),
        Some("answered")
    );
}

#[tokio::test]
async fn the_tree_lists_each_delegate_below_its_parent() {
    let lab = Lab::new();
    let root = lab.thread().await;
    let add = |id: &str, name: &str, ancestors: Vec<ThreadRef>| {
        let reservation = Reservation {
            delegation_id: id.into(),
            device_id: OTHER.into(),
            device_name: "Server".into(),
            ancestors,
            names: vec![name.into()],
            count: 1,
            batch: false,
            root: Some(root.clone()),
        };
        lab.state.reserve_remote(reservation).unwrap();
        let mut member = created(&root, name, name);
        member.title = Some(format!("Check {name}"));
        lab.state.settle_remote(id, &[member]).unwrap();
        std::thread::sleep(Duration::from_millis(2));
    };
    // The IDs sort against the order the delegates were made in.
    add("d9", "first", vec![here(&root)]);
    add("d5", "first-child", vec![there("first"), here(&root)]);
    add("d1", "second", vec![here(&root)]);
    add("d0", "second-child", vec![there("second"), here(&root)]);
    let tree = lab.state.agent_tree(&root, false).await.unwrap();
    assert_eq!(tree["threads"][1]["title"], "Check first");
    let rows: Vec<_> = tree["threads"]
        .as_array()
        .unwrap()
        .iter()
        .skip(1)
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(rows, ["first", "first-child", "second", "second-child"]);
}

#[tokio::test]
async fn a_background_creation_keeps_its_delegation_until_it_ends() {
    let lab = Arc::new(Lab::new());
    let running = Arc::new(());
    let watch = Arc::downgrade(&running);
    let scope = Delegation::new(from(vec![there("parent")]), 1, vec![]);
    let (go, wait) = tokio::sync::oneshot::channel::<()>();
    let task = with_delegation(scope, running, async {
        let lab = lab.clone();
        tokio::spawn(inherit_delegation(async move {
            wait.await.unwrap();
            lab.thread().await
        }))
    })
    .await;
    assert!(watch.upgrade().is_some(), "the task goes on");
    go.send(()).unwrap();
    let thread = task.await.unwrap();
    assert!(watch.upgrade().is_none());
    assert_eq!(lab.state.delegated_threads("d1").unwrap(), [thread]);

    // For a local parent the thread has no lineage of its own to show it.
    let local = LocalDelegation {
        id: "d2".into(),
        taken: vec!["elsewhere".into()],
    };
    let made = with_local_delegation(local, Arc::new(()), async {
        assert!(name_taken_elsewhere("elsewhere"));
        assert!(!name_taken_elsewhere("free"));
        lab.thread().await
    })
    .await;
    assert!(!name_taken_elsewhere("elsewhere"));
    let plain = inherit_delegation(lab.thread()).await;
    assert!(lab.state.remote_lineage(&made).unwrap().is_none());
    assert_eq!(lab.state.delegated_threads("d2").unwrap(), [made]);
    assert_ne!(lab.state.delegated_threads("d1").unwrap(), [plain]);
}
