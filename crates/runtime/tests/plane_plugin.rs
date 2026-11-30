//! The Plane plugin against a real Supervisor: a fake Plane REST API, a fake
//! bridge feed, delivery to inbox and queue, and the migration from the
//! external `matterlab.plane-issues` plugin.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pockymoe_protocol::{CreateThreadInput, CreateWorkspaceInput, Provider};
use pockymoe_runtime::{
    fake::FakeRuntime,
    plugins::{
        plane::{self, poll, PLANE_PLUGIN_ID},
        PluginSettings,
    },
    upstreams, Database, RuntimeConfig, Supervisor,
};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TOKEN: &str = "feed-test-token-0123456789";
const KEY: &str = "plane_api_0123456789abcdef";

fn setup(dir: &Path) -> Arc<Supervisor> {
    let config = RuntimeConfig {
        treer_enabled: false,
        host_mode: Default::default(),
        mode: pockymoe_protocol::Mode::Local,
        host: "127.0.0.1".into(),
        port: 0,
        workspace_root: dir.into(),
        database_url: dir.join("test.sqlite"),
        app_name: "test".into(),
        app_version: "test".into(),
        environment: "test".into(),
        auth_required: false,
        admin_username: None,
        admin_password: None,
        session_secret: None,
        relay_server_url: None,
        web_origin: None,
        relay_agent_token: None,
        enabled_providers: vec![Provider::Codex],
        acp_command: None,
        acp_startup_timeout_ms: 1000,
        fake_runtime: true,
        supervisor_restart_strategy: Default::default(),
    };
    Arc::new(Supervisor::new(
        config.clone(),
        Database::open(&config.database_url).unwrap(),
        vec![Arc::new(FakeRuntime::new(Provider::Codex))],
    ))
}

async fn thread(s: &Supervisor) -> String {
    let ws = s
        .list_workspaces()
        .unwrap()
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            s.create_workspace(CreateWorkspaceInput {
                abs_path: Some(s.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("test".into()),
            })
            .unwrap()
        });
    s.create_thread(CreateThreadInput {
        workspace_id: ws.id,
        title: None,
        provider: Some(Provider::Codex),
        agent_id: Some("codex".into()),
        model: "ios-e2e-stream".into(),
        reasoning_effort: None,
        approval_mode: "yolo".into(),
        parent_thread_id: None,
    })
    .await
    .unwrap()
    .id
}

// ---- a tiny HTTP server ----------------------------------------------------------

#[derive(Clone, Debug)]
struct Request {
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
}
type Reply = (u16, Value, Vec<(String, String)>);
type Handler = Arc<dyn Fn(&Request) -> Reply + Send + Sync>;

async fn serve(handler: Handler, log: Arc<Mutex<Vec<Request>>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let (handler, log) = (handler.clone(), log.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let mut lines = text.split("\r\n");
                let target = lines
                    .next()
                    .unwrap_or("")
                    .split(' ')
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let url = url::Url::parse(&format!("http://x{path}?{query}")).unwrap();
                let request = Request {
                    path: path.to_string(),
                    query: url
                        .query_pairs()
                        .map(|(k, v)| (k.into_owned(), v.into_owned()))
                        .collect(),
                    headers: lines
                        .filter_map(|l| l.split_once(": "))
                        .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
                        .collect(),
                };
                log.lock().unwrap().push(request.clone());
                let (status, body, headers) = handler(&request);
                let body = body.to_string();
                let mut head = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n",
                    body.len()
                );
                for (k, v) in headers {
                    head.push_str(&format!("{k}: {v}\r\n"));
                }
                head.push_str("\r\n");
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body.as_bytes()).await;
            });
        }
    });
    format!("http://127.0.0.1:{}", address.port())
}

fn save_connection(s: &Supervisor, protocol: &str, url: &str, key: &str) -> String {
    let dir = upstreams::directory(&s.config.database_url);
    let saved = upstreams::connections::upsert(
        &dir,
        serde_json::from_value(
            json!({"name": "Plane", "protocol": protocol, "baseUrl": url, "apiKey": key}),
        )
        .unwrap(),
    )
    .unwrap();
    saved["id"].as_str().unwrap().to_string()
}

fn save_settings(s: &Supervisor, values: Value) {
    let current = s.plugin_settings(PLANE_PLUGIN_ID).unwrap();
    let mut merged = plane::default_settings();
    for (k, v) in values.as_object().unwrap() {
        merged[k] = v.clone();
    }
    s.save_plugin_settings(
        PLANE_PLUGIN_ID,
        PluginSettings {
            revision: current.revision,
            values: merged,
        },
    )
    .unwrap();
}

async fn action(s: &Arc<Supervisor>, name: &str, input: Value) -> anyhow::Result<Value> {
    s.run_builtin_device_action(PLANE_PLUGIN_ID, name, input)
        .await
}

/// Run the background loop until `done` holds (or fail after 20 s).
async fn until(s: &Arc<Supervisor>, what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        s.builtin_plugin_background_tick();
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let status = action(s, "status", json!({})).await;
    panic!("timed out waiting for {what}: {status:?}");
}

fn inbox(s: &Supervisor, thread: &str) -> Vec<Value> {
    s.inbox_list(thread, &json!({"all": true})).unwrap()["messages"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn queued(s: &Supervisor, thread: &str) -> Vec<String> {
    s.db.with(|c| {
        let mut q =
            c.prepare("SELECT submitted_prompt FROM thread_pending_steers WHERE thread_id=?1")?;
        let rows = q
            .query_map([thread], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })
    .unwrap()
}

fn rule(name: &str, thread: &str, extra: Value) -> Value {
    let mut r = json!({"name": name, "events": ["created", "updated", "commented"], "match": {}, "deliver": {"thread": thread}});
    for (k, v) in extra.as_object().unwrap() {
        r[k] = v.clone();
    }
    r
}

// ---- the bridge feed -----------------------------------------------------------------

fn feed_event(id: i64, key: &str, ident: &str, item: &str) -> Value {
    json!({
        "id": id, "key": key, "type": "work_item.created", "occurredAt": "2026-11-29T18:03:12Z",
        "actor": {"id": "u1", "name": "Ada", "email": "ada@example.com"}, "origin": "plane", "enrichment": "full",
        "workItem": {"id": item, "identifier": ident, "url": format!("https://plane.example.com/acme/browse/{ident}/"),
            "title": "Crash when saving", "description": "Steps", "priority": "high",
            "state": {"name": "Todo", "group": "unstarted"}, "labels": [{"name": "bug"}], "assignees": [],
            "project": {"identifier": "PROJ", "name": "Project"}},
        "changes": [], "comment": null,
    })
}

struct Bridge {
    url: String,
    events: Arc<Mutex<Vec<Value>>>,
    token: Arc<Mutex<String>>,
}

async fn bridge(events: Vec<Value>) -> Bridge {
    let events = Arc::new(Mutex::new(events));
    let token = Arc::new(Mutex::new(TOKEN.to_string()));
    let (e, t) = (events.clone(), token.clone());
    let handler: Handler = Arc::new(move |r: &Request| {
        if r.headers.get("authorization") != Some(&format!("Bearer {}", t.lock().unwrap())) {
            return (401, json!({"error": "unauthorized"}), vec![]);
        }
        let events = e.lock().unwrap();
        let head = events.last().map_or(0, |e| e["id"].as_i64().unwrap());
        let oldest = events
            .first()
            .map_or(head + 1, |e| e["id"].as_i64().unwrap());
        if r.path == "/pockymoe/feed/latest" {
            let ident = r
                .query
                .get("identifier")
                .cloned()
                .unwrap_or_default()
                .to_uppercase();
            return match events
                .iter()
                .rev()
                .find(|e| e["workItem"]["identifier"] == ident)
            {
                Some(ev) => (200, json!({"event": ev}), vec![]),
                None => (404, json!({"error": "not_found"}), vec![]),
            };
        }
        let after: i64 = r.query["after"].parse().unwrap();
        let limit: usize = r.query["limit"].parse().unwrap();
        if limit > 0 && after > head {
            return (
                409,
                json!({"error": "cursor_ahead", "oldest": oldest, "head": head, "epoch": "e1"}),
                vec![],
            );
        }
        let newer: Vec<Value> = if limit == 0 {
            vec![]
        } else {
            events
                .iter()
                .filter(|e| e["id"].as_i64().unwrap() > after)
                .cloned()
                .collect()
        };
        let page: Vec<Value> = newer.iter().take(limit).cloned().collect();
        (
            200,
            json!({"events": page, "cursor": page.last().map_or(after, |e| e["id"].as_i64().unwrap()),
            "head": head, "oldest": oldest, "epoch": "e1", "more": newer.len() > page.len()}),
            vec![],
        )
    });
    Bridge {
        url: serve(handler, Arc::default()).await,
        events,
        token,
    }
}

#[tokio::test]
async fn bridge_source_delivers_to_inbox_and_queue_without_resending() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(dir.path());
    let mail = thread(&s).await;
    let work = thread(&s).await;
    let feed = bridge(vec![feed_event(1, "plane:old", "PROJ-1", "item-1")]).await;
    let id = save_connection(&s, "plane_feed", &feed.url, TOKEN);
    save_settings(
        &s,
        json!({"source": "bridge", "connectionId": id, "pollWaitSeconds": 1, "rules": [
            rule("mail", &mail, json!({})),
            rule("work", &work, json!({"deliver": {"thread": work, "mode": "task", "subject": "Work on {identifier}"}})),
        ]}),
    );
    // Connect starts at "now": the event already in the feed is not sent.
    let connected = action(&s, "connect", json!({})).await.unwrap();
    assert_eq!(connected["startFrom"], "now");
    s.set_plugin_enabled(PLANE_PLUGIN_ID, true).unwrap();
    feed.events
        .lock()
        .unwrap()
        .push(feed_event(2, "plane:new", "PROJ-2", "item-2"));
    until(&s, "inbox mail and a queued task", || {
        !inbox(&s, &mail).is_empty() && !queued(&s, &work).is_empty()
    })
    .await;

    let mail_rows = inbox(&s, &mail);
    assert_eq!(mail_rows.len(), 1);
    let message = &mail_rows[0];
    assert_eq!(message["subject"], "Plane PROJ-2: Crash when saving");
    assert_eq!(message["kind"], "status");
    assert_eq!(
        message["fromPlugin"], PLANE_PLUGIN_ID,
        "attributed to the plugin"
    );
    assert!(message["fromThreadId"].is_null(), "not to a thread");
    let read = s
        .inbox_read(&mail, &json!({"messageId": message["id"]}))
        .unwrap();
    let text = read["message"]["text"]
        .as_str()
        .or(read["text"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(
        text.starts_with("[Plane issue-push, rule \"mail\"]"),
        "{read}"
    );
    let prompts = queued(&s, &work);
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0].starts_with("[Plane issue-push, rule \"work\"]"),
        "no [Pockymoe … from …] header: {}",
        prompts[0]
    );

    // Status shows the counts.
    let status = action(&s, "status", json!({})).await.unwrap();
    let rules = status["rules"].as_array().unwrap();
    assert_eq!(rules[0]["delivered"], 1);
    assert_eq!(rules[1]["delivered"], 1);
    assert_eq!(status["feed"]["cursor"], 2);
    assert!(!status.to_string().contains(TOKEN));

    // A restart (fresh plugin state in memory) does not send again.
    s.set_plugin_enabled(PLANE_PLUGIN_ID, false).unwrap();
    s.builtin_plugin_background_tick();
    let mut state: Value =
        serde_json::from_slice(&std::fs::read(plane::data_dir(&s).join("state.json")).unwrap())
            .unwrap();
    state["cursor"] = json!(1);
    state["highWater"] = json!(1);
    std::fs::write(plane::data_dir(&s).join("state.json"), state.to_string()).unwrap();
    s.set_plugin_enabled(PLANE_PLUGIN_ID, true).unwrap();
    until(&s, "the cursor to pass event 2 again", || {
        serde_json::from_slice::<Value>(
            &std::fs::read(plane::data_dir(&s).join("state.json")).unwrap(),
        )
        .unwrap()["cursor"]
            == 2
    })
    .await;
    assert_eq!(inbox(&s, &mail).len(), 1, "the journal prevents a resend");
    assert_eq!(queued(&s, &work).len(), 1);

    // A rotated token: needs_reauth, then a new token in the connection resumes.
    *feed.token.lock().unwrap() = "rotated-token-abcdefghijkl".into();
    feed.events
        .lock()
        .unwrap()
        .push(feed_event(3, "plane:three", "PROJ-3", "item-3"));
    until(&s, "needs_reauth", || {
        serde_json::from_slice::<Value>(
            &std::fs::read(plane::data_dir(&s).join("state.json")).unwrap(),
        )
        .unwrap()["lastFeedStatus"]
            == "needs_reauth"
    })
    .await;
    let dir_up = upstreams::directory(&s.config.database_url);
    let c = upstreams::connections::get(&dir_up, &id).unwrap();
    upstreams::connections::upsert(
        &dir_up,
        serde_json::from_value(json!({"id": id, "revision": c.revision, "name": "Plane",
        "protocol": "plane_feed", "baseUrl": feed.url, "apiKey": "rotated-token-abcdefghijkl"}))
        .unwrap(),
    )
    .unwrap();
    until(&s, "event 3 after the new token", || {
        inbox(&s, &mail).len() == 2
    })
    .await;
    s.set_plugin_enabled(PLANE_PLUGIN_ID, false).unwrap();
    s.builtin_plugin_background_tick();
}

#[tokio::test]
async fn dry_run_shows_the_exact_message_without_sending() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(dir.path());
    let mail = thread(&s).await;
    let feed = bridge(vec![feed_event(7, "plane:seven", "ZZ-1", "item-z")]).await;
    let id = save_connection(&s, "plane_feed", &feed.url, TOKEN);
    save_settings(
        &s,
        json!({"source": "bridge", "connectionId": id, "rules": [rule("mail", &mail, json!({}))]}),
    );
    let out = action(&s, "test", json!({"identifier": "zz-1", "rules": [
        rule("mail", &mail, json!({})), rule("low", &mail, json!({"match": {"priorities": ["low"]}})), {"name": "x", "events": []}
    ]})).await.unwrap();
    assert_eq!(out["source"], "bridge");
    assert_eq!(out["results"][0]["matched"], true);
    assert_eq!(out["results"][0]["wouldSend"], true);
    assert!(out["results"][0]["send"]["text"]
        .as_str()
        .unwrap()
        .contains("<<<PLANE-DATA "));
    assert_eq!(out["results"][1]["matched"], false);
    assert!(out["results"][1]["reason"]
        .as_str()
        .unwrap()
        .contains("priority"));
    assert_eq!(out["invalidRules"][0]["name"], "x");
    assert!(inbox(&s, &mail).is_empty(), "the dry run sends nothing");
    let error = action(&s, "test", json!({})).await.unwrap_err().to_string();
    assert!(error.contains("identifier"), "{error}");
}

// ---- the Plane REST API ----------------------------------------------------------

#[derive(Default)]
struct PlaneData {
    items: Vec<Value>,
    activities: HashMap<String, Vec<Value>>,
    comments: HashMap<String, Vec<Value>>,
    limited: usize,
    key: String,
}

const PROJECT: &str = "11111111-0000-0000-0000-00000000000a";
const ITEM: &str = "22222222-0000-0000-0000-000000000001";

fn plane_item(id: &str, seq: i64, updated: &str, labels: &[&str]) -> Value {
    json!({"id": id, "sequence_id": seq, "name": format!("Item {seq}"), "description_html": "<p>Fix <b>it</b></p>",
        "priority": "high", "updated_at": updated, "created_at": "2026-11-28T09:00:00Z",
        "state": {"id": "s1", "name": "Todo", "group": "unstarted"},
        "labels": labels.iter().map(|l| json!({"id": l, "name": l})).collect::<Vec<_>>(),
        "assignees": [{"id": "u2", "display_name": "grace", "email": "grace@example.com"}],
        "project": {"id": PROJECT, "identifier": "PROJ", "name": "Project"},
        "created_by": {"id": "u1", "display_name": "ada", "email": "ada@example.com"}})
}

async fn plane_api(data: Arc<Mutex<PlaneData>>, log: Arc<Mutex<Vec<Request>>>) -> String {
    let handler: Handler = Arc::new(move |r: &Request| {
        let mut d = data.lock().unwrap();
        if r.headers.get("x-api-key") != Some(&d.key) {
            return (401, json!({"error": "Invalid API key"}), vec![]);
        }
        if d.limited > 0 {
            d.limited -= 1;
            return (
                429,
                json!({"error": "throttled"}),
                vec![("retry-after".into(), "1".into())],
            );
        }
        let ws = "/api/v1/workspaces/acme";
        let path = r.path.strip_prefix(ws).unwrap_or(&r.path).to_string();
        let page = |rows: Vec<Value>| -> Value {
            let per: usize = r
                .query
                .get("per_page")
                .and_then(|p| p.parse().ok())
                .unwrap_or(100);
            let n: usize = r
                .query
                .get("cursor")
                .and_then(|c| c.split(':').nth(1))
                .and_then(|p| p.parse().ok())
                .unwrap_or(0);
            let slice: Vec<Value> = rows.iter().skip(n * per).take(per).cloned().collect();
            json!({"results": slice, "next_cursor": format!("{per}:{}:0", n + 1), "next_page_results": rows.len() > (n + 1) * per})
        };
        match path.as_str() {
            "/api/v1/users/me/" => (200, json!({"id": "u1"}), vec![]),
            "/projects/" => (
                200,
                page(vec![
                    json!({"id": PROJECT, "identifier": "PROJ", "name": "Project"}),
                ]),
                vec![],
            ),
            "/members/" => (
                200,
                json!([{"id": "u1", "display_name": "ada", "email": "ada@example.com"},
                {"id": "u3", "display_name": "bot", "email": "bot@example.com"}]),
                vec![],
            ),
            p if p == format!("/projects/{PROJECT}/work-items/") => {
                assert_eq!(
                    r.query.get("order_by").map(String::as_str),
                    Some("-updated_at")
                );
                let mut items = d.items.clone();
                items.sort_by(|a, b| b["updated_at"].as_str().cmp(&a["updated_at"].as_str()));
                (200, page(items), vec![])
            }
            p if p.ends_with("/activities/") || p.ends_with("/comments/") => {
                let item = p.split('/').nth(4).unwrap_or("").to_string();
                let map = if p.ends_with("/activities/") {
                    &d.activities
                } else {
                    &d.comments
                };
                let mut rows = map.get(&item).cloned().unwrap_or_default();
                rows.sort_by(|a, b| b["created_at"].as_str().cmp(&a["created_at"].as_str()));
                (200, page(rows), vec![])
            }
            p if p.starts_with("/work-items/PROJ-") => match d
                .items
                .iter()
                .find(|i| format!("/work-items/PROJ-{}/", i["sequence_id"]) == p)
            {
                Some(item) => (200, item.clone(), vec![]),
                None => (404, json!({"error": "not found"}), vec![]),
            },
            _ => (404, json!({"error": "not found"}), vec![]),
        }
    });
    serve(handler, log).await
}

fn state(s: &Supervisor) -> Value {
    std::fs::read(plane::data_dir(s).join("state.json"))
        .ok()
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

#[tokio::test]
async fn plane_api_source_turns_activities_and_comments_into_deliveries() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(dir.path());
    let mail = thread(&s).await;
    let work = thread(&s).await;
    let data = Arc::new(Mutex::new(PlaneData {
        key: KEY.into(),
        ..Default::default()
    }));
    // 60 old items: the first poll pages through none of them (it starts at now).
    for i in 0..60 {
        data.lock().unwrap().items.push(plane_item(
            &format!("33333333-0000-0000-0000-{i:012}"),
            100 + i,
            "2026-11-28T10:00:00Z",
            &["bug"],
        ));
    }
    let log = Arc::new(Mutex::new(Vec::new()));
    let url = plane_api(data.clone(), log.clone()).await;
    let id = save_connection(&s, "plane_api", &url, KEY);
    save_settings(
        &s,
        json!({"source": "api", "connectionId": id, "workspace": "acme", "projects": [PROJECT],
            "apiPollSeconds": 10, "apiRequestsPerMinute": 600, "pollWaitSeconds": 1, "rules": [
            rule("mail", &mail, json!({"events": ["created", "commented"]})),
            rule("agent", &work, json!({"events": ["updated"], "updated": {"labelsAdded": ["agent"], "assigneesAdded": ["bot@example.com"]},
                "match": {"excludeActors": ["bot@example.com"]},
                "deliver": {"thread": work, "mode": "task", "once": true, "subject": "Work on {identifier}: {title}"}})),
        ]}),
    );
    let projects = action(&s, "projects", json!({})).await.unwrap();
    assert_eq!(projects["projects"][0]["identifier"], "PROJ");
    action(&s, "connect", json!({"startFrom": "now"}))
        .await
        .unwrap();
    s.set_plugin_enabled(PLANE_PLUGIN_ID, true).unwrap();
    until(&s, "the first poll", || {
        log.lock()
            .unwrap()
            .iter()
            .any(|r| r.path.ends_with("/work-items/"))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let requests = log
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.path.ends_with("/activities/"))
        .count();
    assert_eq!(requests, 0, "the first poll only sets the watermark");
    assert!(inbox(&s, &mail).is_empty(), "no backlog on first connect");

    // A new item, a comment on it, and an old item gets the agent label and the bot assigned.
    let now = chrono::Utc::now();
    let at = |secs: i64| (now + chrono::Duration::seconds(secs)).to_rfc3339();
    {
        let mut d = data.lock().unwrap();
        d.items.push(plane_item(ITEM, 1, &at(5), &["bug"]));
        d.activities.insert(ITEM.into(), vec![json!({"id": "a-created", "verb": "created", "field": null, "created_at": at(1), "epoch": 1.0,
            "actor": {"id": "u1", "display_name": "ada", "email": "ada@example.com"}})]);
        d.comments.insert(ITEM.into(), vec![json!({"id": "c1", "comment_html": "<p>please look &amp; fix</p>", "created_at": at(4), "updated_at": at(4),
            "created_by": {"id": "u1", "display_name": "ada", "email": "ada@example.com"}})]);
        let old = "33333333-0000-0000-0000-000000000005".to_string();
        let item = d.items.iter_mut().find(|i| i["id"] == old).unwrap();
        *item = plane_item(&old, 105, &at(6), &["bug", "agent"]);
        d.activities.insert(old.clone(), vec![
            json!({"id": "a-label", "verb": "updated", "field": "labels", "old_value": "", "new_value": "agent", "new_identifier": "agent", "created_at": at(6), "epoch": 7.0,
                "actor": {"id": "u1", "display_name": "ada", "email": "ada@example.com"}}),
            json!({"id": "a-assign", "verb": "updated", "field": "assignees", "old_value": "", "new_value": "bot", "new_identifier": "u3", "created_at": at(6), "epoch": 7.0,
                "actor": {"id": "u1", "display_name": "ada", "email": "ada@example.com"}}),
        ]);
        d.limited = 1; // one 429 with Retry-After: 1
    }
    until(&s, "mail and a task from the Plane API", || {
        inbox(&s, &mail).len() >= 2 && !queued(&s, &work).is_empty()
    })
    .await;
    let subjects: Vec<String> = inbox(&s, &mail)
        .iter()
        .map(|m| m["subject"].as_str().unwrap().to_string())
        .collect();
    assert!(
        subjects.iter().all(|s| s == "Plane PROJ-1: Item 1"),
        "{subjects:?}"
    );
    let prompts = queued(&s, &work);
    assert_eq!(
        prompts.len(),
        1,
        "label and assignee rows of one save are one event"
    );
    assert!(
        prompts[0].contains("- labels: bug -> bug, agent (added: agent)"),
        "{}",
        prompts[0]
    );
    assert!(prompts[0].contains("url: "), "{}", prompts[0]);
    let comment = inbox(&s, &mail).into_iter().find(|m| {
        s.inbox_read(&mail, &json!({"messageId": m["id"]}))
            .unwrap()
            .to_string()
            .contains("please look & fix")
    });
    assert!(
        comment.is_some(),
        "the comment text arrives inside the data block"
    );

    // Later polls re-read the overlap window: nothing is sent twice.
    let before = log.lock().unwrap().len();
    until(&s, "another poll", || {
        log.lock()
            .unwrap()
            .iter()
            .skip(before)
            .any(|r| r.path.ends_with("/work-items/"))
    })
    .await;
    assert_eq!(inbox(&s, &mail).len(), 2);
    assert_eq!(queued(&s, &work).len(), 1);
    let status = action(&s, "status", json!({})).await.unwrap();
    assert_eq!(status["source"], "api");
    assert!(
        status.to_string().find(KEY).is_none(),
        "the key never appears in status"
    );

    // A revoked key: needs_reauth, and polling stops.
    data.lock().unwrap().key = "another".into();
    data.lock().unwrap().items[0]["updated_at"] = json!(at(30));
    until(&s, "needs_reauth", || {
        state(&s)["lastFeedStatus"] == "needs_reauth"
    })
    .await;
    s.set_plugin_enabled(PLANE_PLUGIN_ID, false).unwrap();
    s.builtin_plugin_background_tick();
}

// ---- migration from matterlab.plane-issues ------------------------------------------

#[tokio::test]
async fn import_takes_over_the_external_plugin_without_resending() {
    let dir = tempfile::tempdir().unwrap();
    let s = setup(dir.path());
    let mail = thread(&s).await;
    let feed = bridge(vec![
        feed_event(1, "plane:one", "PROJ-1", "item-1"),
        feed_event(2, "plane:two", "PROJ-2", "item-2"),
        feed_event(3, "plane:three", "PROJ-3", "item-3"),
        feed_event(4, "plane:four", "PROJ-1", "item-1"),
    ])
    .await;
    // A fixture of the old plugin's data directory: it delivered events 1 and 2
    // (journal, `once` for item-1) but crashed before saving its cursor past 1.
    let legacy = pockymoe_runtime::plugins::external::data_dir(
        &s.config.database_url,
        plane::LEGACY_PLUGIN_ID,
    );
    std::fs::create_dir_all(&legacy).unwrap();
    let rules = json!([
        rule("mail", &mail, json!({"deliver": {"thread": mail, "once": true}})),
        {"name": "broken", "events": ["nope"], "deliver": {"thread": mail}},
    ]);
    let journal: Vec<String> = [
        json!({"k": poll::delivery_key("mail", "plane:one", &mail), "t": "delivered", "rule": "mail", "eventId": 1, "eventKey": "plane:one", "ts": 1.0}),
        json!({"k": poll::once_key("mail", "item-1", &mail), "t": "once", "rule": "mail", "ts": 1.0}),
        json!({"k": poll::delivery_key("mail", "plane:two", &mail), "t": "delivered", "rule": "mail", "eventId": 2, "eventKey": "plane:two", "ts": 1.0}),
        json!({"k": poll::once_key("mail", "item-2", &mail), "t": "once", "rule": "mail", "ts": 1.0}),
    ]
    .iter()
    .map(Value::to_string)
    .collect();
    std::fs::write(legacy.join("journal.jsonl"), journal.join("\n") + "\n").unwrap();
    std::fs::write(
        legacy.join("state.json"),
        json!({"cursor": 1, "epoch": "e1", "highWater": 2,
        "rules": {"mail": {"matched": 2, "delivered": 2}}, "pending": {}, "errors": []})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        legacy.join("connection.json"),
        json!({"feedUrl": feed.url, "token": TOKEN, "generation": "g1"}).to_string(),
    )
    .unwrap();
    std::fs::write(legacy.join("salt"), [7u8; 32]).unwrap();
    std::fs::write(
        legacy.join("settings.json"),
        json!({"rules": rules, "pollWaitSeconds": 1}).to_string(),
    )
    .unwrap();
    s.db.set_kv(
        &format!("plugin:{}:settings", plane::LEGACY_PLUGIN_ID),
        &json!({"revision": 1, "values": {"maxAttempts": 4}}).to_string(),
    )
    .unwrap();

    let status = action(&s, "status", json!({})).await.unwrap();
    assert_eq!(status["migration"]["dataFound"], true);
    let out = action(&s, "import", json!({})).await.unwrap();
    assert_eq!(out["rules"], 1);
    assert_eq!(out["skippedRules"][0]["name"], "broken");
    assert_eq!(out["journalLines"], 4);
    let settings = s.plugin_settings(PLANE_PLUGIN_ID).unwrap().values;
    assert_eq!(settings["source"], "bridge");
    assert_eq!(settings["pollWaitSeconds"], 1);
    assert_eq!(settings["maxAttempts"], 4);
    assert!(
        !settings.to_string().contains(TOKEN),
        "the token went to a saved connection"
    );
    let c = upstreams::connections::get(
        &upstreams::directory(&s.config.database_url),
        settings["connectionId"].as_str().unwrap(),
    )
    .unwrap();
    assert_eq!(
        (c.protocol.as_str(), c.api_key.as_str()),
        ("plane_feed", TOKEN)
    );
    assert_eq!(
        std::fs::read(plane::data_dir(&s).join("salt")).unwrap(),
        vec![7u8; 32]
    );

    s.set_plugin_enabled(PLANE_PLUGIN_ID, true).unwrap();
    until(&s, "the cursor to reach 4", || state(&s)["cursor"] == 4).await;
    let rows = inbox(&s, &mail);
    assert_eq!(
        rows.len(),
        1,
        "only event 3: 2 is journaled, 4 is the same item as 1 (once)"
    );
    assert_eq!(rows[0]["subject"], "Plane PROJ-3: Crash when saving");
    assert_eq!(
        state(&s)["rules"]["mail"]["delivered"],
        3,
        "counts continue"
    );
    s.set_plugin_enabled(PLANE_PLUGIN_ID, false).unwrap();
    s.builtin_plugin_background_tick();
}
