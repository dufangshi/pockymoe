use super::*;

const PATH: &str = "/relay/account/workbench/tabs";

struct Fixture {
    state: Arc<AppState>,
    dir: PathBuf,
    base: String,
    client: reqwest::Client,
    tokens: HashMap<&'static str, String>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fixture {
    async fn new(name: &str) -> Self {
        let (state, dir) = crate::tests::test_app_state(name);
        let mut tokens = HashMap::new();
        {
            let conn = state.store.conn.lock().await;
            for user in ["alice", "bob"] {
                conn.execute(
                    "INSERT INTO relay_users VALUES (?1,?1||'@test',?1,'user',1,NULL,'now','salt','hash')",
                    [user],
                )
                .unwrap();
                let token = create_session(&conn, &state.store.session_secret, user).unwrap();
                tokens.insert(user, token);
            }
        }
        let app = routes().with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            state,
            dir,
            base,
            client: reqwest::Client::new(),
            tokens,
            server,
        }
    }

    async fn get(&self, user: &str, path: &str) -> Value {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.tokens[user])
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        response.json().await.unwrap()
    }

    async fn put(&self, user: &str, body: &Value) -> (StatusCode, Value) {
        let response = self
            .client
            .put(format!("{}{PATH}", self.base))
            .bearer_auth(&self.tokens[user])
            .json(body)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap())
    }

    /// A change that must be applied; answers the new document.
    async fn ok(&self, user: &str, body: Value) -> Value {
        let (status, document) = self.put(user, &body).await;
        assert_eq!(status, StatusCode::OK, "{document}");
        document
    }
}

fn key(n: u128) -> String {
    format!("mac:{}", Uuid::from_u128(n))
}
fn tab(n: u128) -> Value {
    json!({"key": key(n), "title": format!("Thread {n}"), "subtitle": "project", "agent": "acp:codex"})
}
fn folder(id: &str, tabs: &[u128]) -> Value {
    json!({"folder": id, "name": "Work", "tabs": tabs.iter().map(|n| tab(*n)).collect::<Vec<_>>()})
}
fn change(user: &str, revision: i64, items: &[Value]) -> Value {
    json!({"userId": user, "expectedRevision": revision, "operationId": Uuid::new_v4(), "items": items, "deleted": []})
}
fn with(mut body: Value, field: &str, value: Value) -> Value {
    body[field] = value;
    body
}
fn parsed(body: Value) -> Change {
    let change: Change = serde_json::from_value(body).unwrap();
    change.check().unwrap();
    change
}
fn store() -> RelayStore {
    let store = RelayStore::open(PathBuf::from(":memory:"), "tabs".into()).unwrap();
    store
        .conn
        .try_lock()
        .unwrap()
        .execute_batch("INSERT INTO relay_users VALUES ('alice','a@test','alice','user',1,NULL,'now','salt','hash')")
        .unwrap();
    store
}
fn current(saved: Saved) -> Document {
    match saved {
        Saved::Current(document) => document,
        Saved::Conflict(document) => panic!("conflict with {}", document.revision),
        Saved::Refused(refusal) => panic!("{refusal:?}"),
    }
}

#[tokio::test]
async fn each_account_has_its_own_document_and_needs_its_own_session() {
    let f = Fixture::new("tabs-accounts").await;
    for path in [PATH.to_string(), format!("{PATH}/history")] {
        let anonymous = f.client.get(format!("{}{path}", f.base)).send().await;
        assert_eq!(anonymous.unwrap().status(), StatusCode::UNAUTHORIZED);
    }
    let anonymous = f
        .client
        .put(format!("{}{PATH}", f.base))
        .json(&change("alice", 0, &[tab(1)]))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

    let empty = json!({"userId":"alice","revision":0,"items":[],"deleted":[],"browsers":{}});
    assert_eq!(f.get("alice", PATH).await, empty);
    assert_eq!(
        f.get("alice", &format!("{PATH}/history")).await,
        json!({"userId":"alice","history":[]})
    );

    let items = [folder("f1", &[1, 2]), tab(3)];
    let saved = f.ok("alice", change("alice", 0, &items)).await;
    assert_eq!(
        saved,
        json!({"userId":"alice","revision":1,"items":items,"deleted":[],"browsers":{}})
    );
    assert_eq!(f.get("alice", PATH).await, saved);
    assert_eq!(f.get("bob", PATH).await["revision"], 0);
    let history = f.get("alice", &format!("{PATH}/history")).await;
    assert_eq!(history["userId"], "alice");
    assert_eq!(history["history"][0]["items"], json!(items));
    assert_eq!(
        f.get("bob", &format!("{PATH}/history")).await,
        json!({"userId":"bob","history":[]})
    );

    // Alice's tabs sent after the browser switched to Bob's account.
    let (status, refused) = f.put("bob", &change("alice", 0, &items)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(refused["code"], "account_changed");
    assert_eq!(f.get("bob", PATH).await["revision"], 0);

    // The same operation ID in another account is another operation.
    let shared_id = with(
        change("alice", 1, &[tab(1)]),
        "operationId",
        json!("same-operation"),
    );
    f.ok("alice", shared_id.clone()).await;
    let bobs = with(
        with(shared_id, "userId", json!("bob")),
        "expectedRevision",
        json!(0),
    );
    assert_eq!(f.ok("bob", bobs).await["items"], json!([tab(1)]));
}

#[tokio::test]
async fn a_change_from_an_older_revision_gets_the_newest_document() {
    let f = Fixture::new("tabs-conflict").await;
    f.ok("alice", change("alice", 0, &[tab(1)])).await;
    let newest = f.ok("alice", change("alice", 1, &[tab(1), tab(2)])).await;
    for stale in [0, 1, 7] {
        let body = with(
            change("alice", stale, &[tab(3)]),
            "deleted",
            json!([key(1)]),
        );
        let (status, document) = f.put("alice", &body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(document, newest, "nothing of a refused change is applied");
    }
    assert_eq!(f.get("alice", PATH).await, newest);
}

#[tokio::test]
async fn a_browser_that_has_the_document_is_told_so_without_it() {
    let f = Fixture::new("tabs-known").await;
    let known = |revision: &str| format!("{PATH}?knownRevision={revision}");
    let unchanged =
        |user: &str, revision: i64| json!({"userId":user,"revision":revision,"unchanged":true});
    assert_eq!(f.get("alice", &known("0")).await, unchanged("alice", 0));
    let browser = Uuid::new_v4().to_string();
    let own = |revision: i64, tabs: Value| {
        let body = with(
            change("alice", revision, &[tab(1)]),
            "browserId",
            json!(browser),
        );
        with(body, "browserTabs", tabs)
    };
    // Every kind of change is a new revision, so none is missed.
    let mut saved = json!(null);
    for (revision, body) in [
        change("alice", 0, &[tab(1)]),
        own(1, json!([tab(2)])),
        own(2, json!([])),
        with(change("alice", 3, &[tab(1)]), "deleted", json!([key(9)])),
    ]
    .into_iter()
    .enumerate()
    {
        saved = f.ok("alice", body).await;
        assert_eq!(f.get("alice", &known(&revision.to_string())).await, saved);
        let now = revision as i64 + 1;
        assert_eq!(
            f.get("alice", &known(&now.to_string())).await,
            unchanged("alice", now)
        );
    }
    // A browser ahead of the relay (restored from a backup), and no number.
    for other in ["5", "-1", "", "x", "99999999999999999999"] {
        assert_eq!(f.get("alice", &known(other)).await, saved, "{other}");
    }
    assert_eq!(f.get("alice", PATH).await, saved);
    // Each account has its own revisions, and it still takes a session.
    assert_eq!(f.get("bob", &known("4")).await["items"], json!([]));
    let anonymous = f.client.get(format!("{}{}", f.base, known("4"))).send();
    assert_eq!(anonymous.await.unwrap().status(), StatusCode::UNAUTHORIZED);
}

#[test]
fn pruning_drops_what_was_replaced_30_days_ago_in_every_account() {
    let store = store();
    let conn = store.conn.try_lock().unwrap();
    conn.execute_batch(
        "INSERT INTO relay_users SELECT id,id||'@test',id,'user',1,NULL,'now','salt','hash'
         FROM (SELECT 'bob' AS id UNION ALL SELECT 'carol')",
    )
    .unwrap();
    let now = 400 * DAY_MS;
    for (user, revision, age) in [
        ("alice", 1, 90),
        ("alice", 2, 40),
        ("alice", 3, 35),
        ("alice", 4, 1),
        // In use for 90 days, replaced yesterday.
        ("bob", 1, 90),
        ("bob", 2, 1),
        // Never replaced.
        ("carol", 7, 90),
    ] {
        conn.execute(
            "INSERT INTO relay_workbench_tab_history VALUES(?1,?2,?3,'[]','{}')",
            params![user, revision, now - age * DAY_MS],
        )
        .unwrap();
    }
    prune_at(&conn, now).unwrap();
    let kept: Vec<(String, i64)> = conn
        .prepare("SELECT user_id,revision FROM relay_workbench_tab_history ORDER BY 1,2")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let expected = [
        ("alice", 3),
        ("alice", 4),
        ("bob", 1),
        ("bob", 2),
        ("carol", 7),
    ];
    assert_eq!(kept, expected.map(|(user, n)| (user.to_string(), n)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_simultaneous_changes_exactly_one_applies_per_revision() {
    let f = Arc::new(Fixture::new("tabs-race").await);
    let tasks: Vec<_> = (1..=12)
        .map(|n| {
            let f = f.clone();
            tokio::spawn(async move { f.put("alice", &change("alice", 0, &[tab(n)])).await.0 })
        })
        .collect();
    let mut applied = 0;
    for task in tasks {
        match task.await.unwrap() {
            StatusCode::OK => applied += 1,
            status => assert_eq!(status, StatusCode::CONFLICT),
        }
    }
    assert_eq!(applied, 1);

    // Browsers that merge and try again all get their tab in.
    let tasks: Vec<_> = (21..=28)
        .map(|n| {
            let f = f.clone();
            tokio::spawn(async move {
                let mut document = f.get("alice", PATH).await;
                loop {
                    let mut items = document["items"].as_array().unwrap().clone();
                    items.push(tab(n));
                    let revision = document["revision"].as_i64().unwrap();
                    let (status, next) = f.put("alice", &change("alice", revision, &items)).await;
                    if status == StatusCode::OK {
                        break;
                    }
                    document = next;
                }
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
    let document = f.get("alice", PATH).await;
    assert_eq!(document["revision"], 9);
    assert_eq!(document["items"].as_array().unwrap().len(), 9);
}

#[tokio::test]
async fn a_repeated_operation_is_applied_once() {
    let f = Fixture::new("tabs-replay").await;
    let first = change("alice", 0, &[tab(1)]);
    f.ok("alice", first.clone()).await;
    let newest = f.ok("alice", change("alice", 1, &[tab(1), tab(2)])).await;
    // The answer was lost; the browser sends it again, later even rebased.
    assert_eq!(f.ok("alice", first.clone()).await, newest);
    let rebased = with(first.clone(), "expectedRevision", json!(2));
    assert_eq!(f.ok("alice", rebased).await, newest);
    // Other content under the same ID is not silently taken for done.
    let other = with(first, "items", json!([tab(1), tab(2), tab(3)]));
    assert_eq!(f.put("alice", &other).await.0, StatusCode::CONFLICT);
    let saved = f
        .ok("alice", with(other, "expectedRevision", json!(2)))
        .await;
    assert_eq!(saved["items"], json!([tab(1), tab(2), tab(3)]));
    // The same layout again is no new revision.
    let same = f
        .ok("alice", change("alice", 3, &[tab(1), tab(2), tab(3)]))
        .await;
    assert_eq!(same["revision"], 3);
}

#[tokio::test]
async fn closing_is_not_deleting_and_a_deleted_thread_never_returns() {
    let f = Fixture::new("tabs-deleted").await;
    let (own, other) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let body = with(
        with(
            change("alice", 0, &[folder("f", &[1, 2]), tab(3)]),
            "browserId",
            json!(other),
        ),
        "browserTabs",
        json!([tab(2), tab(4)]),
    );
    f.ok("alice", body).await;
    // Closed everywhere, then opened again.
    f.ok("alice", change("alice", 1, &[folder("f", &[2]), tab(3)]))
        .await;
    let reopened = f
        .ok("alice", change("alice", 2, &[folder("f", &[2, 1]), tab(3)]))
        .await;
    assert_eq!(reopened["deleted"], json!([]));

    let body = with(
        change("alice", 3, &[folder("f", &[2, 1]), tab(3)]),
        "deleted",
        json!([key(2), key(2)]),
    );
    let deleted = f.ok("alice", body).await;
    assert_eq!(deleted["items"], json!([folder("f", &[1]), tab(3)]));
    assert_eq!(deleted["deleted"], json!([key(2)]));
    assert_eq!(
        deleted["browsers"][&other],
        json!([tab(4)]),
        "another browser's own tabs"
    );

    // An offline browser that merges its old list, and one with its own tabs.
    let body = with(
        with(
            change("alice", 4, &[folder("f", &[1, 2]), tab(2), tab(3)]),
            "browserId",
            json!(own),
        ),
        "browserTabs",
        json!([tab(2), tab(5)]),
    );
    let late = f.ok("alice", body).await;
    assert_eq!(late["items"], json!([folder("f", &[1]), tab(3)]));
    assert_eq!(late["browsers"][&own], json!([tab(5)]));
    assert_eq!(late["deleted"], json!([key(2)]), "each change adds to them");

    // No saved layout holds it either.
    let history = f.get("alice", &format!("{PATH}/history")).await;
    let revisions: Vec<_> = history["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|layout| layout["revision"].as_i64().unwrap())
        .collect();
    assert_eq!(revisions, [5, 4, 3, 2, 1]);
    assert!(!history.to_string().contains(&key(2)), "{history}");
    assert!(chrono::DateTime::parse_from_rfc3339(
        history["history"][0]["savedAt"].as_str().unwrap()
    )
    .is_ok());
    // Restoring one is an ordinary change.
    let oldest = history["history"][4]["items"].as_array().unwrap().clone();
    let restored = f.ok("alice", change("alice", 5, &oldest)).await;
    assert_eq!(restored["items"], json!([folder("f", &[1]), tab(3)]));
    assert_eq!(
        f.get("bob", PATH).await["deleted"],
        json!([]),
        "another account's deletions stay its own"
    );
}

#[tokio::test]
async fn losing_access_or_the_device_removes_no_tab() {
    let f = Fixture::new("tabs-access").await;
    f.state.store.conn.lock().await.execute_batch(
        "INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at) VALUES ('mac','bob','Mac','hash','p','now');
         INSERT INTO relay_access_grants(id,owner_user_id,target_user_id,device_id,scope,created_at) VALUES ('grant','bob','alice','mac','device','now');",
    ).unwrap();
    f.ok("alice", change("alice", 0, &[tab(1)])).await;
    for sql in [
        "UPDATE relay_access_grants SET revoked_at='now'",
        "DELETE FROM relay_devices WHERE id='mac'",
    ] {
        f.state.store.conn.lock().await.execute_batch(sql).unwrap();
        let document = f.get("alice", PATH).await;
        assert_eq!(document["items"], json!([tab(1)]));
        assert_eq!(document["deleted"], json!([]));
        let revision = document["revision"].as_i64().unwrap();
        // The tab also stays when the browser saves something else.
        let n = revision as u128 + 10;
        let items = f
            .ok("alice", change("alice", revision, &[tab(1), tab(n)]))
            .await;
        assert_eq!(items["items"], json!([tab(1), tab(n)]));
        f.ok("alice", change("alice", revision + 1, &[tab(1)]))
            .await;
    }
}

#[tokio::test]
async fn a_change_that_is_not_well_formed_is_refused_whole() {
    let f = Fixture::new("tabs-invalid").await;
    let base = || change("alice", 0, &[tab(1)]);
    let items = |item: Value| with(base(), "items", json!([item]));
    let bad_key = |key: &str| items(with(tab(1), "key", json!(key)));
    let thread = Uuid::from_u128(1).to_string();
    let own = |id: &str| {
        with(
            with(base(), "browserId", json!(id)),
            "browserTabs",
            json!([]),
        )
    };
    for body in [
        items(with(tab(1), "href", json!("/devices/mac"))),
        items(with(tab(1), "files", json!([]))),
        items(json!({"folder":"f","name":"Work","tabs":[with(tab(1), "href", json!("/x"))]})),
        items(json!({"folder":"f","name":"Work","tabs":[folder("g", &[])]})),
        items(json!({"folder":"a/b","name":"Work","tabs":[]})),
        items(with(tab(1), "title", json!("x".repeat(MAX_TEXT_BYTES + 1)))),
        items(with(tab(1), "agent", json!("<b>"))),
        bad_key(&thread),
        bad_key("mac:thread"),
        bad_key(&format!("local:{thread}")),
        bad_key(&format!(":{thread}")),
        bad_key(&format!("a/b:{thread}")),
        bad_key(&format!(
            "mac:{}",
            Uuid::from_u128(0xabc).to_string().to_uppercase()
        )),
        with(base(), "deleted", json!(["mac"])),
        with(base(), "operationId", json!("")),
        with(base(), "expectedRevision", json!(-1)),
        with(base(), "extra", json!(true)),
        with(base(), "browserId", json!(Uuid::new_v4())),
        with(base(), "browserTabs", json!([])),
        own("laptop"),
        json!({"items":[]}),
        json!([]),
    ] {
        let (status, error) = f.put("alice", &body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(error["code"], "invalid_tabs");
    }
    let many = |count: usize| (1..=count as u128).map(tab).collect::<Vec<_>>();
    let folders: Vec<_> = (0..=MAX_FOLDERS)
        .map(|n| folder(&n.to_string(), &[]))
        .collect();
    let deleted: Vec<_> = (0..=MAX_DELETED as u128).map(key).collect();
    for body in [
        change("alice", 0, &many(MAX_TABS + 1)),
        with(
            own(&Uuid::new_v4().to_string()),
            "browserTabs",
            json!(many(MAX_TABS + 1)),
        ),
        change("alice", 0, &folders),
        with(base(), "deleted", json!(deleted)),
    ] {
        let (status, error) = f.put("alice", &body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error["code"], "too_many_tabs");
    }
    let huge = f
        .client
        .put(format!("{}{PATH}", f.base))
        .bearer_auth(&f.tokens["alice"])
        .body(" ".repeat(MAX_BODY_BYTES + 1))
        .send()
        .await
        .unwrap();
    assert_eq!(huge.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(f.get("alice", PATH).await["revision"], 0);
    // The limit itself is accepted.
    f.ok("alice", change("alice", 0, &many(MAX_TABS))).await;
}

#[test]
fn a_thread_has_one_tab_and_a_folder_id_one_folder() {
    let store = store();
    let conn = store.conn.try_lock().unwrap();
    let browser = Uuid::new_v4().to_string();
    let body = change(
        "alice",
        0,
        &[
            folder("f", &[1, 1, 2]),
            tab(1),
            folder("f", &[2, 3]),
            tab(4),
            tab(4),
        ],
    );
    let body = with(
        with(body, "browserId", json!(browser)),
        "browserTabs",
        json!([tab(1), tab(9), tab(9)]),
    );
    let saved = current(apply(&conn, "alice", parsed(body), 1).unwrap());
    assert_eq!(
        json!(saved.items),
        json!([folder("f", &[1, 2]), tab(3), tab(4)])
    );
    // A browser's own list is apart from the shared one.
    assert_eq!(json!(saved.browsers[&browser]), json!([tab(1), tab(9)]));
}

#[test]
fn browsers_operations_and_deletions_are_bounded() {
    let store = store();
    let conn = store.conn.try_lock().unwrap();
    let ids: Vec<String> = (0..MAX_BROWSERS as u128 + 3)
        .map(|n| Uuid::from_u128(n).to_string())
        .collect();
    let mut revision = 0;
    let mut own = |id: &str, now: i64| {
        let body = with(
            with(change("alice", revision, &[]), "browserId", json!(id)),
            "browserTabs",
            json!([tab(now as u128)]),
        );
        let saved = current(apply(&conn, "alice", parsed(body), now).unwrap());
        revision = saved.revision;
        saved
    };
    for (at, id) in ids[..MAX_BROWSERS].iter().enumerate() {
        own(id, at as i64 + 1);
    }
    own(&ids[0], 100);
    let saved = own(&ids[MAX_BROWSERS], 101);
    assert_eq!(saved.browsers.len(), MAX_BROWSERS);
    assert!(
        saved.browsers.contains_key(&ids[0]),
        "changed since, so kept"
    );
    assert!(!saved.browsers.contains_key(&ids[1]), "unchanged longest");

    conn.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)
         INSERT INTO relay_workbench_tab_operations(user_id,operation_id,digest) SELECT 'alice','old:'||i,'' FROM n",
        [OPERATIONS_KEPT],
    )
    .unwrap();
    // One deletion short of the limit, all older than the thread deleted next.
    let fill = |from: i64, to: i64| {
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT ?1 UNION ALL SELECT i+1 FROM n WHERE i<?2)
             INSERT INTO relay_workbench_tab_deletions SELECT 'alice','old:'||i,i FROM n",
            [from, to],
        )
        .unwrap();
    };
    conn.execute(
        "INSERT INTO relay_workbench_tab_deletions VALUES('alice',?1,0)",
        [key(70)],
    )
    .unwrap();
    fill(1, DELETIONS_KEPT - 2);
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    let delete = |revision: i64, items: &[Value], n: u128| {
        let body = with(change("alice", revision, items), "deleted", json!([key(n)]));
        apply(&conn, "alice", parsed(body), now_ms()).unwrap()
    };
    let saved = current(delete(saved.revision, &[tab(71), tab(72)], 73));
    assert_eq!(saved.deleted.len(), DELETIONS_LISTED as usize);
    assert_eq!(saved.deleted[0], key(73));
    assert_eq!(count("relay_workbench_tab_deletions"), DELETIONS_KEPT);
    assert_eq!(count("relay_workbench_tab_operations"), OPERATIONS_KEPT);
    // At the limit another is refused and nothing of that change applies, but
    // the others stay deleted: even the oldest, no longer listed by itself, is
    // filtered and named to the browser that still had it.
    assert!(matches!(
        delete(saved.revision, &[tab(72)], 71),
        Saved::Refused(Refusal::TooMany(_))
    ));
    assert_eq!(count("relay_workbench_tab_deletions"), DELETIONS_KEPT);
    let stale = |revision: i64| {
        let body = change("alice", revision, &[tab(70), tab(71), tab(72)]);
        apply(&conn, "alice", parsed(body), now_ms()).unwrap()
    };
    let Saved::Conflict(conflict) = stale(saved.revision - 1) else {
        panic!("applied")
    };
    for document in [conflict, current(stale(saved.revision))] {
        assert_eq!(json!(document.items), json!([tab(71), tab(72)]));
        assert_eq!(document.deleted.len(), DELETIONS_LISTED as usize + 1);
        assert_eq!(document.deleted.last(), Some(&key(70)));
    }
    // Naming a known one again needs no room.
    current(delete(saved.revision, &[tab(72)], 70));

    // Everything goes with the account.
    conn.execute("DELETE FROM relay_users WHERE id='alice'", [])
        .unwrap();
    for table in [
        "relay_workbench_tabs",
        "relay_workbench_tab_browsers",
        "relay_workbench_tab_deletions",
        "relay_workbench_tab_history",
        "relay_workbench_tab_operations",
    ] {
        assert_eq!(count(table), 0, "{table}");
    }
}

#[tokio::test]
async fn the_whole_document_is_bounded_and_a_change_past_it_keeps_what_was_saved() {
    let f = Fixture::new("tabs-size").await;
    let long = |n: u128| with(tab(n), "title", json!("x".repeat(MAX_TEXT_BYTES)));
    let own = |revision: i64, browser: u128, tabs: Vec<Value>| {
        with(
            with(
                change("alice", revision, &[tab(1)]),
                "browserId",
                json!(Uuid::from_u128(browser)),
            ),
            "browserTabs",
            json!(tabs),
        )
    };
    // Each list is well within its own limit; together they are not.
    let mut saved = json!({"revision": 0});
    let mut refused = None;
    for browser in 1..=MAX_BROWSERS as u128 {
        let body = own(
            saved["revision"].as_i64().unwrap(),
            browser,
            (1..=20).map(long).collect(),
        );
        let (status, answer) = f.put("alice", &body).await;
        if status != StatusCode::OK {
            refused = Some((browser, status, answer));
            break;
        }
        saved = answer;
    }
    let (browser, status, error) = refused.expect("the document is bounded");
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error["code"], "too_many_tabs");
    assert!(saved.to_string().len() <= MAX_DOCUMENT_BYTES + 1024);
    assert_eq!(f.get("alice", PATH).await, saved, "what was saved stays");
    // A deletion inside a refused change is not half applied either.
    let revision = saved["revision"].as_i64().unwrap();
    let body = with(
        own(revision, browser, (1..=100).map(long).collect()),
        "deleted",
        json!([key(1)]),
    );
    assert_eq!(
        f.put("alice", &body).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(f.get("alice", PATH).await, saved);
    // Making room works at once.
    let smaller = f.ok("alice", own(revision, 1, vec![])).await;
    let revision = smaller["revision"].as_i64().unwrap();
    f.ok(
        "alice",
        own(revision, browser, (1..=20).map(long).collect()),
    )
    .await;
}

#[test]
fn saved_layouts_thin_out_and_end_30_days_after_they_were_replaced() {
    let now = 400 * DAY_MS;
    // A change every ten minutes for 60 days, newest first.
    let minutes = 10 * 60 * 1000;
    let mut rows: Vec<(i64, i64, i64)> = Vec::new();
    let steps = 60 * DAY_MS / minutes;
    for step in 0..=steps {
        // As on every save: add one, drop what is surplus then.
        let at = now - (steps - step) * minutes;
        rows.insert(0, (step, at, 100));
        let drop = surplus(&rows, at);
        rows.retain(|(revision, ..)| !drop.contains(revision));
    }
    assert!(rows.len() <= HISTORY_RECENT + 48 + 32, "{}", rows.len());
    assert!(rows[..HISTORY_RECENT]
        .windows(2)
        .all(|pair| pair[0].0 == pair[1].0 + 1));
    for day in 1..=29 {
        let at = now - day * DAY_MS;
        assert!(
            rows.iter()
                .any(|(_, saved, _)| (saved - at).abs() <= DAY_MS),
            "day {day}"
        );
    }
    assert!(rows.last().unwrap().1 >= now - 32 * DAY_MS);

    // The layout in use for 90 days, replaced yesterday, can be restored.
    let long = [(2, now - DAY_MS, 1), (1, now - 90 * DAY_MS, 1)];
    assert!(surplus(&long, now).is_empty());
    assert_eq!(surplus(&long, now + 30 * DAY_MS), [1]);
    // Large layouts share a byte budget; the one in use always stays.
    let big = HISTORY_BYTES / 2;
    assert_eq!(
        surplus(&[(3, now, big), (2, now, big), (1, now, big)], now),
        [1]
    );
    assert!(surplus(&[(1, now, HISTORY_BYTES + 1)], now).is_empty());

    // The same rule when reading, and for an account that stopped changing.
    let store = store();
    let conn = store.conn.try_lock().unwrap();
    for (revision, at) in [
        (0, now - 90 * DAY_MS),
        (1, now - 40 * DAY_MS),
        (2, now - DAY_MS),
    ] {
        let body = change("alice", revision, &[tab(revision as u128 + 1)]);
        current(apply(&conn, "alice", parsed(body), at).unwrap());
    }
    let revisions = |now: i64| -> Vec<i64> {
        layouts(&conn, "alice", now)
            .unwrap()
            .iter()
            .map(|layout| layout.revision)
            .collect()
    };
    assert_eq!(revisions(now), [3, 2]);
    assert_eq!(revisions(now + 30 * DAY_MS), [3]);
    prune_at(&conn, now + 30 * DAY_MS).unwrap();
    assert_eq!(revisions(now), [3]);
}

#[tokio::test]
async fn tabs_survive_a_restart_and_leave_cached_access_alone() {
    let f = Fixture::new("tabs-restart").await;
    let epoch = f.state.store.access.epoch.current();
    let body = with(
        change("alice", 0, &[folder("f", &[1]), tab(2)]),
        "deleted",
        json!([key(2)]),
    );
    let saved = f.ok("alice", body.clone()).await;
    assert_eq!(f.state.store.access.epoch.current(), epoch);
    let reopened =
        RelayStore::open(f.dir.join("relay-store.sqlite"), "test-secret".into()).unwrap();
    let conn = reopened.conn.lock().await;
    assert_eq!(
        json!(document(&conn, "alice", &BTreeSet::new()).unwrap()),
        saved
    );
    let again = current(apply(&conn, "alice", parsed(body), 1).unwrap());
    assert_eq!(json!(again), saved, "the operation is still known");
}
