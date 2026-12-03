//! In-process Dokploy v0.30.6 for tests: the environments and sandbox tests
//! here, and, with the `test-support` feature, the Supervisor's provisioner
//! tests. It answers the procedures the client uses and records each call.
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

use super::docker::QuiesceTarget;

/// In-process Dokploy v0.30.6. Shared with `crate::sandbox` tests, which use
/// the `supervisor` service shape, named volumes and `composeStatus`.
#[derive(Default)]
pub struct FixtureState {
    pub compose: Option<Value>,
    pub container: Option<Value>,
    pub calls: Vec<(String, Value)>,
    pub ignore_lifecycle: bool,
    pub lose_create_response: bool,
    pub hide_compose: bool,
    pub ignore_quiesce: bool,
    pub daemon_id: Option<String>,
    pub quiesce_calls: Vec<QuiesceTarget>,
    pub hold_next_deploy_response: bool,
    /// Docker named volumes on the fixture's server.
    pub volumes: std::collections::BTreeSet<String>,
    /// Environment of the running `supervisor` service (sandboxes).
    pub sandbox_running: Option<Value>,
    /// The next deployment job ends with `composeStatus: error`.
    pub fail_next_deploy: bool,
}

fn declared_volumes(compose: &Value) -> Vec<String> {
    let yaml: Value = compose["composeFile"]
        .as_str()
        .and_then(|v| serde_yaml::from_str(v).ok())
        .unwrap_or(Value::Null);
    yaml["volumes"]
        .as_object()
        .map(|volumes| {
            volumes
                .values()
                .filter_map(|v| v["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub async fn api_fixture() -> (
    String,
    Arc<Mutex<FixtureState>>,
    tokio::task::JoinHandle<()>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let state = Arc::new(Mutex::new(FixtureState::default()));
    let server_state = state.clone();
    let task = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let state = server_state.clone();
            tokio::spawn(async move {
                let mut data = Vec::new();
                let mut buffer = [0_u8; 8192];
                let (header_len, body_len) = loop {
                    let count = socket.read(&mut buffer).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    data.extend_from_slice(&buffer[..count]);
                    if let Some(end) = data.windows(4).position(|v| v == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&data[..end]);
                        let len = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        break (end + 4, len);
                    }
                };
                while data.len() < header_len + body_len {
                    let count = socket.read(&mut buffer).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    data.extend_from_slice(&buffer[..count]);
                }
                let headers = String::from_utf8_lossy(&data[..header_len]);
                let first = headers.lines().next().unwrap();
                let route = first
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .split('?')
                    .next()
                    .unwrap();
                let payload: Value = if body_len == 0 {
                    json!({})
                } else {
                    serde_json::from_slice(&data[header_len..header_len + body_len]).unwrap()
                };
                let mut hold_response = false;
                let response = {
                    let mut state = state.lock().unwrap();
                    state.calls.push((route.into(), payload.clone()));
                    match route {
                        "/api/project.all" => {
                            json!([{"name":"Default","projectId":"proj-default","environments":[{"environmentId":"fixture-env","isDefault":true}]}])
                        }
                        "/api/project.create" => {
                            json!({
                                "project":{"projectId":"proj-pockymoe","name":payload["name"]},
                                "environment":{"environmentId":"env-pockymoe","name":"production","isDefault":true}
                            })
                        }
                        "/api/environment.create" => {
                            json!({"environmentId":"env-pockymoe-created","name":payload["name"]})
                        }
                        "/api/environment.one" => {
                            let entries = state.compose.iter().filter(|_| !state.hide_compose)
                                .map(|compose| json!({"name":compose["name"],"composeId":compose["composeId"]}))
                                .collect::<Vec<_>>();
                            json!({"environmentId":"fixture-env","compose":entries})
                        }
                        "/api/compose.create" => {
                            let mut compose = payload.clone();
                            compose["composeId"] = json!("fixture-compose");
                            compose["appName"] =
                                json!(format!("{}-rg1o4a", payload["appName"].as_str().unwrap()));
                            state.compose = Some(compose.clone());
                            if std::mem::take(&mut state.lose_create_response) {
                                // The server committed; the client never receives its identity.
                                return;
                            }
                            compose
                        }
                        "/api/compose.one" => state.compose.clone().unwrap_or(Value::Null),
                        "/api/compose.update" => {
                            let compose = state.compose.as_mut().unwrap();
                            for (k, v) in payload.as_object().unwrap() {
                                compose[k] = v.clone();
                            }
                            compose.clone()
                        }
                        "/api/compose.deploy" => {
                            hold_response = std::mem::take(&mut state.hold_next_deploy_response);
                            let failed = std::mem::take(&mut state.fail_next_deploy);
                            let compose = state.compose.as_mut().unwrap();
                            compose["composeStatus"] = json!(if failed { "error" } else { "done" });
                            let command = compose["command"].as_str().unwrap_or("").to_owned();
                            if failed {
                                // A failed job leaves the server as it was.
                            } else if let Some(names) = command.strip_prefix("volume rm -f ") {
                                for name in names.split(' ') {
                                    state.volumes.remove(name);
                                }
                            } else if command.ends_with(" down --remove-orphans") {
                                state.sandbox_running = None;
                                if !state.ignore_lifecycle {
                                    state.container = None;
                                }
                            } else if command.ends_with(" stop") {
                                state.sandbox_running = None;
                                if !state.ignore_lifecycle {
                                    if let Some(container) = &mut state.container {
                                        container["State"]["Running"] = json!(false);
                                    }
                                }
                            } else {
                                let compose = state.compose.clone().unwrap();
                                let yaml: Value =
                                    serde_yaml::from_str(compose["composeFile"].as_str().unwrap())
                                        .unwrap();
                                if yaml["services"]["supervisor"].is_object() {
                                    state.volumes.extend(declared_volumes(&compose));
                                    state.sandbox_running =
                                        Some(yaml["services"]["supervisor"]["environment"].clone());
                                } else {
                                    state.container = Some(container_fixture(&compose));
                                }
                            }
                            json!(true)
                        }
                        "/api/compose.cleanQueues" => json!({"success":true}),
                        "/api/deployment.queueList" => json!([]),
                        "/api/compose.stop" => {
                            if let Some(container) = &mut state.container {
                                container["State"]["Running"] = json!(false);
                            }
                            json!(true)
                        }
                        "/api/compose.delete" => {
                            if payload["deleteVolumes"] == true {
                                for name in state
                                    .compose
                                    .as_ref()
                                    .map(declared_volumes)
                                    .unwrap_or_default()
                                {
                                    state.volumes.remove(&name);
                                }
                            }
                            state.compose = None;
                            state.container = None;
                            json!(true)
                        }
                        _ => json!({"message":"fixture-secret-should-not-escape"}),
                    }
                };
                if hold_response {
                    std::future::pending::<()>().await;
                }
                let body = serde_json::to_vec(&response).unwrap();
                let head=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
                if socket.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let _ = socket.write_all(&body).await;
            });
        }
    });
    (format!("http://{address}"), state, task)
}

fn container_fixture(compose: &Value) -> Value {
    let yaml: Value = serde_yaml::from_str(compose["composeFile"].as_str().unwrap()).unwrap();
    let service = &yaml["services"]["worker"];
    let network = yaml["networks"]["environment"]["name"]
        .as_str()
        .unwrap_or("none");
    json!({
        "Id":"a".repeat(64),"State":{"Running":true},
        "Config":{"User":service["user"],"Image":service["image"],"Labels":service["labels"]},
        "HostConfig":{
            "Privileged":false,"NetworkMode":network,"PidMode":"","IpcMode":"private","Init":true,"ReadonlyRootfs":true,
            "CapDrop":["ALL"],"CapAdd":[],"Devices":[],"DeviceRequests":[],"SecurityOpt":["no-new-privileges:true"],"PortBindings":{},
            "NanoCpus":(service["cpus"].as_f64().unwrap()*1_000_000_000.0) as u64,
            "Memory":service["mem_limit"],"MemorySwap":service["memswap_limit"],"PidsLimit":service["pids_limit"],
            "Ulimits":[{"Name":"nofile","Soft":service["ulimits"]["nofile"]["soft"],"Hard":service["ulimits"]["nofile"]["hard"]}]
        },
        "NetworkSettings":{"Networks":{network:{}}},
        "Mounts":service["volumes"].as_array().unwrap().iter().map(|mount|json!({
            "Type":"bind","Source":mount["source"],"Destination":mount["target"],"RW":!mount["read_only"].as_bool().unwrap(),"Propagation":"rprivate"
        })).collect::<Vec<_>>()
    })
}
