//! In-memory Dokploy REST API fixture shared by runtime and supervisor sandbox tests.
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct FixtureState {
    pub calls: Vec<(String, Value)>,
    pub compose: Option<Value>,
    pub sandbox_running: Option<Value>,
    pub volumes: BTreeSet<String>,
    pub lose_create_response: bool,
    pub hide_compose: bool,
    pub fail_next_deploy: bool,
    pub projects: Vec<Value>,
}

pub async fn api_fixture() -> (
    String,
    Arc<Mutex<FixtureState>>,
    tokio::task::JoinHandle<()>,
) {
    let state = Arc::new(Mutex::new(FixtureState::default()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shared = state.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let shared = shared.clone();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt, AsyncWriteExt};
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let Ok(n) = stream.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]);
                            for line in head.lines().skip(1) {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(end) = header_end {
                        if buf.len() >= end + content_len {
                            break;
                        }
                    }
                }
                let Some(end) = header_end else { return };
                let head = String::from_utf8_lossy(&buf[..end]);
                let first = head.lines().next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let _method = parts.next().unwrap_or("GET");
                let raw_path = parts.next().unwrap_or("/");
                let (route, query) = raw_path.split_once('?').unwrap_or((raw_path, ""));
                let body_bytes = &buf[end..(end + content_len).min(buf.len())];
                let payload: Value = if body_bytes.is_empty() {
                    let mut map = serde_json::Map::new();
                    for pair in query.split('&').filter(|p| !p.is_empty()) {
                        if let Some((k, v)) = pair.split_once('=') {
                            map.insert(k.to_string(), Value::String(v.to_string()));
                        }
                    }
                    Value::Object(map)
                } else {
                    serde_json::from_slice(body_bytes).unwrap_or(Value::Null)
                };

                let (status, response) = handle_fixture(&shared, route, payload);
                let json = serde_json::to_vec(&response).unwrap();
                let reply = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    json.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.write_all(&json).await;
            });
        }
    });
    (format!("http://{addr}"), state, task)
}

fn handle_fixture(shared: &Arc<Mutex<FixtureState>>, route: &str, payload: Value) -> (u16, Value) {
    let mut state = shared.lock().unwrap();
    state.calls.push((route.to_string(), payload.clone()));
    match route {
        "/api/project.all" => (200, Value::Array(state.projects.clone())),
        "/api/project.create" => {
            let project_id = "proj-pockymoe".to_string();
            let env_id = "env-pockymoe".to_string();
            let project = json!({
                "projectId": project_id,
                "name": payload["name"].as_str().unwrap_or("Pockymoe"),
                "environments": [{"environmentId": env_id, "name": "production", "isDefault": true}]
            });
            state.projects.push(project.clone());
            (
                200,
                json!({
                    "project": { "projectId": project_id },
                    "environment": { "environmentId": env_id }
                }),
            )
        }
        "/api/environment.create" => (200, json!({"environmentId": "env-pockymoe"})),
        "/api/environment.one" => {
            let env_id = payload["environmentId"]
                .as_str()
                .unwrap_or("fixture-env")
                .to_string();
            let list = if state.hide_compose {
                Vec::new()
            } else {
                state
                    .compose
                    .iter()
                    .map(|c| {
                        json!({
                            "composeId": c["composeId"],
                            "name": c["name"],
                        })
                    })
                    .collect()
            };
            (200, json!({"environmentId": env_id, "compose": list}))
        }
        "/api/deployment.queueList" => (200, json!([])),
        "/api/compose.one" => {
            if state.hide_compose {
                return (404, json!({"error": "not found"}));
            }
            match &state.compose {
                Some(c) if c["composeId"] == payload["composeId"] => (200, c.clone()),
                _ => (404, json!({"error": "not found"})),
            }
        }
        "/api/compose.create" => {
            let name = payload["name"].as_str().unwrap_or("pmsbx").to_string();
            let app_name = format!("{name}-rg1o4a");
            let record = json!({
                "composeId": "fixture-compose",
                "name": name,
                "appName": app_name,
                "environmentId": payload["environmentId"],
                "sourceType": "raw",
                "composeType": "docker-compose",
                "composeStatus": "idle",
                "composeFile": payload["composeFile"],
                "serverId": payload["serverId"],
                "command": "",
            });
            state.compose = Some(record);
            if state.lose_create_response {
                state.lose_create_response = false;
                return (200, json!({}));
            }
            (200, json!({"composeId": "fixture-compose"}))
        }
        "/api/compose.update" => {
            let Some(compose) = state.compose.as_mut() else {
                return (404, json!({"error": "not found"}));
            };
            if let Some(file) = payload.get("composeFile") {
                compose["composeFile"] = file.clone();
            }
            if let Some(command) = payload.get("command") {
                compose["command"] = command.clone();
            }
            (200, json!({"ok": true}))
        }
        "/api/compose.deploy" => {
            if state.fail_next_deploy {
                state.fail_next_deploy = false;
                if let Some(compose) = state.compose.as_mut() {
                    compose["composeStatus"] = json!("error");
                }
                return (200, json!({"ok": true}));
            }
            let Some(compose) = state.compose.clone() else {
                return (404, json!({"error": "not found"}));
            };
            if let Some(record) = state.compose.as_mut() {
                record["composeStatus"] = json!("done");
            }
            let cmd = compose["command"].as_str().unwrap_or("");
            if cmd.is_empty() {
                if let Some(yaml) = compose["composeFile"].as_str() {
                    if let Ok(parsed) = serde_yaml::from_str::<Value>(yaml) {
                        state.sandbox_running =
                            Some(parsed["services"]["supervisor"]["environment"].clone());
                        if let Some(vols) = parsed["volumes"].as_object() {
                            for (_, cfg) in vols {
                                if let Some(name) = cfg["name"].as_str() {
                                    state.volumes.insert(name.to_string());
                                }
                            }
                        }
                    }
                }
            } else if cmd.ends_with(" stop") || cmd.ends_with(" down --remove-orphans") {
                state.sandbox_running = None;
            } else if let Some(rest) = cmd.strip_prefix("volume rm -f ") {
                for vol in rest.split_whitespace() {
                    state.volumes.remove(vol);
                }
            }
            (200, json!({"ok": true}))
        }
        "/api/compose.delete" => {
            state.compose = None;
            state.sandbox_running = None;
            (200, json!({"ok": true}))
        }
        "/api/compose.cleanQueues" => (200, json!({"ok": true})),
        _ => (404, json!({"error": "unknown route"})),
    }
}
