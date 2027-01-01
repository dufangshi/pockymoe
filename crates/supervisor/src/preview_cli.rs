//! Local CLI preview provisioning. Never returns account sessions or launch tickets.
use anyhow::{bail, Context, Result};
use pockymoe_runtime::Supervisor;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::time::Duration;
use url::Url;

fn origin(value: &str) -> Result<Url> {
    let url = Url::parse(value)?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        bail!("Relay advertised an invalid preview origin");
    }
    Ok(url)
}

fn path(value: Option<&str>) -> Result<&str> {
    let value = value.unwrap_or("/");
    if !value.starts_with('/')
        || value.starts_with("//")
        || value.contains('\\')
        || value.chars().any(char::is_control)
        || value.len() > 8192
    {
        bail!("Preview path must be a local absolute path, for example /app?tab=1");
    }
    Ok(value)
}

fn describe(
    state: &Supervisor,
    mapping: &crate::ports::Mapping,
    requested_path: &str,
) -> Result<Value> {
    let identity = crate::peer_link::relay_identity(state)
        .context("Connect this Supervisor to a Relay first")?;
    let mut url = origin(identity.port_preview_base_url.as_deref().context(
        "Port previews are unavailable. Enable POCKYMOE_PORT_PREVIEW_BASE_URL on the Relay and reconnect this Supervisor; upgrade an older Relay if needed."
    )?)?;
    url.set_host(Some(&format!(
        "p-{}.{}",
        mapping.id,
        url.host_str().unwrap()
    )))?;
    let hostname = url.host_str().unwrap().to_owned();
    let preview_origin = url.origin().ascii_serialization();
    let url = url.join(requested_path)?;
    let mut control = if let Some(base) = identity.public_base_url.as_deref() {
        origin(base)?
    } else {
        let mut base = Url::parse(
            state
                .config
                .relay_server_url
                .as_deref()
                .context("Relay URL missing")?,
        )?;
        let scheme = if matches!(base.scheme(), "https" | "wss") {
            "https"
        } else {
            "http"
        };
        base.set_scheme(scheme)
            .map_err(|_| anyhow::anyhow!("Invalid Relay URL"))?;
        base.set_path("/");
        base.set_query(None);
        base.set_fragment(None);
        origin(base.as_str())?
    };
    control.set_path(&format!(
        "/devices/{}/ports/{}",
        identity.device_id, mapping.id
    ));
    control
        .query_pairs_mut()
        .append_pair("path", requested_path);
    let lease = crate::ports::local_lease(state, &mapping.id)?;
    if let Some(lease) = &lease {
        control
            .query_pairs_mut()
            .append_pair("lease", &lease.lease_id)
            .append_pair("leaseExpiresAt", &lease.expires_at.to_string());
    }
    let status = crate::ports::view(state, mapping);
    let open_step = if mapping.thread_id.is_some() {
        "Run preview check after starting the service. Share openUrl: the device owner and people this conversation is shared with can open it after signing in; no account token is needed in CLI output."
    } else {
        "Run preview check after starting the service. Share openUrl for the device owner's browser login and access; no account token is needed in CLI output."
    };
    let mut next_steps = vec![
        "This reserves an address; it does not start the service. Bind an HTTP service to this port on loopback.",
        "If the framework requires an allowlist, add only hostname (or origin for origin-based settings); never allow all hosts.",
        open_step,
    ];
    if let Some(reason) = status["paused"]["reason"].as_str() {
        next_steps = vec![paused_step(reason)];
    } else if mapping.persistent {
        next_steps.push("The address is kept; the application must be kept running separately, outside this thread's process tree (see `pockymoe preview create --help`).");
    }
    Ok(
        json!({"leaseId":lease.as_ref().map(|l| &l.lease_id),"expiresAt":lease.as_ref().map(|l|l.expires_at),"id":mapping.id,"port":mapping.port,"label":mapping.label,"createdAt":mapping.created_at,
        "url":url.as_str(),"origin":preview_origin,"hostname":hostname,"openUrl":control.as_str(),
        "relayConnected":state.relay_connected.load(Ordering::SeqCst),
        "access":if mapping.thread_id.is_some() { "thread" } else { "deviceOwner" },
        "sharing":status["sharing"],"health":status["health"],"checkedAt":status["checkedAt"],
        "threadId":mapping.thread_id,
        "originMode":if mapping.preserve_origin { "preserve" } else { "loopback" },
        "embed":mapping.embed,
        "persistent":mapping.persistent,"keptUntil":status["keptUntil"],"source":mapping.source,
        "forwarding":status["forwarding"],"paused":status["paused"],"active":status["active"],
        "nextSteps":next_steps}),
    )
}

/// What brings a paused mapping back.
fn paused_step(reason: &str) -> &'static str {
    match reason {
        "serviceStopped" => "Paused: the service stopped. Start it again, then run `pockymoe preview rebind ID` and confirm it; the address and its access stay the same.",
        "identityUnknown" => "Paused: this system does not say which process listens on the port, so the service cannot be confirmed.",
        _ => "Paused: nobody confirmed the service now on this port. Run `pockymoe preview rebind ID` to see it and the access that would return, then confirm.",
    }
}

/// The mapping with this ID, or the one on this port. A device panel can share
/// a port number with a long-term mapping; the port then means the latter.
fn find(state: &Supervisor, target: &str) -> Result<crate::ports::Mapping> {
    let mut mappings = crate::ports::snapshot(state);
    let port = target.parse::<u16>().ok();
    let index = mappings
        .iter()
        .position(|m| m.id == target)
        .or_else(|| {
            mappings
                .iter()
                .position(|m| Some(m.port) == port && !m.managed)
        })
        .or_else(|| mappings.iter().position(|m| Some(m.port) == port))
        .context("Port mapping not found; use preview create first")?;
    Ok(mappings.swap_remove(index))
}

/// `caller` is the thread whose own CLI credential made the request (`None` for
/// the machine credential or a peer device); creation records it on the mapping.
pub(crate) async fn run(state: &Supervisor, input: &Value, caller: Option<&str>) -> Result<Value> {
    let requested_path = path(input["path"].as_str())?;
    match input["operation"].as_str().unwrap_or("") {
        "previewList" => {
            let mappings = crate::ports::snapshot(state)
                .iter()
                .filter(|mapping| {
                    caller.is_none_or(|thread| mapping.thread_id.as_deref() == Some(thread))
                })
                // Without a Relay there is no address to give, but still a list.
                .map(|m| {
                    describe(state, m, requested_path)
                        .unwrap_or_else(|_| crate::ports::view(state, m))
                })
                .collect::<Vec<_>>();
            Ok(
                json!({"activeCount":crate::ports::active_count(state, &mappings),
                    "scope":if caller.is_some() { "thread" } else { "device" },"mappings":mappings,"relayConnected":state.relay_connected.load(Ordering::SeqCst),"available":crate::peer_link::relay_identity(state).and_then(|i| i.port_preview_base_url).is_some()}),
            )
        }
        // Its own name: a Supervisor without long-term mappings refuses it
        // instead of making a temporary one.
        create @ ("previewCreate" | "previewCreateLongTerm") => {
            let persistent = create == "previewCreateLongTerm";
            if !state.relay_connected.load(Ordering::SeqCst) {
                bail!("Relay is disconnected; reconnect before allocating a preview address");
            }
            let port = input["port"]
                .as_u64()
                .filter(|p| (1..=65535).contains(p))
                .context("HTTP port must be between 1 and 65535")? as u16;
            // Validate advertised configuration before persisting a mapping.
            let placeholder = crate::ports::Mapping {
                id: "0".repeat(32),
                port,
                ..Default::default()
            };
            let preserve_origin = match input["originMode"].as_str() {
                None => None,
                Some("loopback") => Some(false),
                Some("preserve") => Some(true),
                Some(_) => bail!("Origin mode must be loopback or preserve"),
            };
            let embed = match &input["embed"] {
                Value::Null => None,
                Value::Bool(embed) => Some(*embed),
                _ => bail!("embed must be true or false"),
            };
            describe(state, &placeholder, requested_path)?;
            let mapping = crate::ports::create_local_mapping_with(
                state,
                port,
                input["label"].as_str().unwrap_or(""),
                caller,
                crate::ports::MappingOptions {
                    managed: false,
                    preserve_origin,
                    embed,
                    persistent,
                    source: Some("cli"),
                },
            )?;
            let mut mapping = crate::ports::pin_if_running(state, &mapping).await?;
            if persistent && !mapping.persistent {
                crate::ports::promote(state, &mapping, crate::ports::MappingAuthority::Local)
                    .await?;
                mapping = find(state, &mapping.id)?;
            }
            describe(state, &mapping, requested_path)
        }
        operation => {
            let target = input["target"]
                .as_str()
                .context("Mapping ID or port required")?;
            let mapping = find(state, target)?;
            // A thread checks and stops the mappings it holds. Say whose it is
            // instead of "not found": the port is mapped, and `create` moves it.
            if caller.is_some_and(|thread| mapping.thread_id.as_deref() != Some(thread)) {
                let holder = match mapping.thread_id.as_deref() {
                    Some(holder) => format!("thread {holder}"),
                    None => "the device owner".into(),
                };
                if mapping.persistent || mapping.guest.is_some() {
                    bail!(
                        "conflict: port {} has a long-term or shared mapping held by {holder}. Only its holder or the device owner can check, change or stop it.",
                        mapping.port
                    );
                }
                bail!(
                    "conflict: port {port} is mapped by {holder}, so this thread cannot check or stop it. \
                     Run `pockymoe preview create --port {port}` to move the mapping to this thread (its address stays the same), then repeat the command.",
                    port = mapping.port
                );
            }
            if operation == "previewStop" {
                crate::ports::remove_mapping(state, &mapping.id)?;
                return Ok(json!({"id":mapping.id,"port":mapping.port,"stopped":true}));
            }
            if operation == "previewPromote" {
                let promoted =
                    crate::ports::promote(state, &mapping, crate::ports::MappingAuthority::Local)
                        .await?;
                let mut result = describe(state, &find(state, &mapping.id)?, requested_path)?;
                result["promoted"] = json!(promoted);
                return Ok(result);
            }
            if operation == "previewRebind" {
                return crate::ports::rebind(
                    state,
                    &mapping,
                    input["confirm"].as_str(),
                    crate::ports::MappingAuthority::Local,
                )
                .await;
            }
            if matches!(operation, "previewShare" | "previewGrant") {
                let terms = if operation == "previewShare" {
                    crate::ports::Terms::Legacy
                } else {
                    crate::ports::Terms::declared(input)?
                };
                anyhow::ensure!(
                    input["mode"] == "private" || state.relay_connected.load(Ordering::SeqCst),
                    "Relay disconnected"
                );
                return crate::ports::share(
                    state,
                    &mapping,
                    input,
                    terms,
                    crate::ports::MappingAuthority::Local,
                )
                .await;
            }
            let mut result = describe(state, &mapping, requested_path)?;
            if operation == "previewShow" {
                anyhow::ensure!(
                    caller.is_some() && mapping.embed,
                    "Use this thread's preview create --embed mapping"
                );
                anyhow::ensure!(
                    !requested_path.contains(['?', '#']),
                    "Use a path without query or fragment for shared history"
                );
            }
            let ws_path = input["websocketPath"]
                .as_str()
                .map(|p| path(Some(p)))
                .transpose()?;
            crate::ports::pin_if_running(state, &mapping).await?;
            result["check"] = check(
                mapping.port,
                result["origin"].as_str().unwrap(),
                requested_path,
                ws_path,
            )
            .await?;
            let alive = result["check"]["httpStatus"].is_number();
            let checked = crate::ports::record_probe(state, &mapping, alive)
                .await?
                .context("Service changed or stopped; create a new mapping")?;
            let status = crate::ports::view(state, &checked);
            for field in ["health", "checkedAt", "forwarding", "paused", "active"] {
                result[field] = status[field].clone();
            }
            if let Some(reason) = status["paused"]["reason"].as_str() {
                result["nextSteps"] = json!([paused_step(reason)]);
            }
            if operation == "previewShow" {
                let thread = caller.context("Thread required")?;
                anyhow::ensure!(
                    status["forwarding"] == "online",
                    "This mapping is paused; see `pockymoe preview rebind --help`"
                );
                anyhow::ensure!(
                    result["check"]["status"] == "httpReady"
                        && result["check"]["httpStatus"]
                            .as_u64()
                            .is_some_and(|code| (200..300).contains(&code)),
                    "Preview is not ready; run preview check first"
                );
                anyhow::ensure!(
                    crate::ports::snapshot(state)
                        .iter()
                        .any(|current| current.id == mapping.id
                            && current.port == mapping.port
                            && current.embed
                            && current.thread_id.as_deref() == Some(thread)),
                    "Mapping changed during check"
                );
                result["delivery"] =
                    state.deliver_site(thread, &mapping.id, requested_path, mapping.port)?;
            }
            Ok(result)
        }
    }
}

fn classify(status: u16, body: &str) -> &'static str {
    let body = body.to_ascii_lowercase();
    if matches!(status, 400 | 403 | 421)
        && [
            "blocked request",
            "host is not allowed",
            "invalid host header",
            "disallowedhost",
            "allowedhosts",
            "alloweddevorigins",
            "origin is not allowed",
        ]
        .iter()
        .any(|s| body.contains(s))
    {
        "hostRejected"
    } else if status >= 400 {
        "httpError"
    } else {
        "httpReady"
    }
}

async fn check(
    port: u16,
    preview_origin: &str,
    requested_path: &str,
    websocket_path: Option<&str>,
) -> Result<Value> {
    check_host(port, preview_origin, requested_path, websocket_path).await
}

async fn check_host(
    port: u16,
    preview_origin: &str,
    requested_path: &str,
    websocket_path: Option<&str>,
) -> Result<Value> {
    let public = origin(preview_origin)?;
    let authority = &public[url::Position::BeforeHost..url::Position::AfterPort];
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut last_error = String::new();
    let mut reply = None;
    // Match the gateway's IPv4/IPv6 fallback and forwarded Host semantics.
    for host in ["127.0.0.1", "[::1]"] {
        let local = format!("http://{host}:{port}{requested_path}");
        match client
            .get(local)
            .header("host", format!("127.0.0.1:{port}"))
            .header("x-forwarded-host", authority)
            .header("x-forwarded-proto", public.scheme())
            .send()
            .await
        {
            Ok(response) => {
                reply = Some((host, response));
                break;
            }
            Err(error) => {
                last_error = if error.is_connect() {
                    "serviceNotRunning"
                } else if error.is_timeout() {
                    "serviceTimeout"
                } else {
                    "httpProbeFailed"
                }
                .into()
            }
        }
    }
    let Some((host, mut response)) = reply else {
        return Ok(
            json!({"status":last_error,"scope":"localUpstream","websocket":"notChecked",
            "advice":"Confirm the process is running on the exact mapped port and serves HTTP on loopback. This probe does not test public DNS, TLS or browser login."}),
        );
    };
    let code = response.status().as_u16();
    let mut body = Vec::new();
    // Bound both body size and total read time, including streaming responses.
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        while body.len() < 65536 {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    body.extend_from_slice(&chunk[..chunk.len().min(65536 - body.len())])
                }
                _ => break,
            }
        }
    })
    .await;
    let status = classify(code, &String::from_utf8_lossy(&body));
    let mut ws = "notChecked";
    if let Some(ws_path) = websocket_path {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = format!("ws://{host}:{port}{ws_path}").into_client_request()?;
        request
            .headers_mut()
            .insert("host", format!("127.0.0.1:{port}").parse()?);
        request
            .headers_mut()
            .insert("x-forwarded-host", authority.parse()?);
        request
            .headers_mut()
            .insert("x-forwarded-proto", public.scheme().parse()?);
        request
            .headers_mut()
            .insert("origin", format!("http://127.0.0.1:{port}").parse()?);
        ws = match tokio::time::timeout(
            Duration::from_secs(5),
            tokio_tungstenite::connect_async(request),
        )
        .await
        {
            Ok(Ok((mut socket, _))) => {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
                "handshakeAccepted"
            }
            _ => "handshakeFailed",
        };
    }
    let advice = match status {
        "hostRejected" => {
            "Inspect the rejection and framework version. Add only the assigned hostname to Vite server.allowedHosts, webpack devServer.allowedHosts or Django ALLOWED_HOSTS; Next.js origin restrictions use allowedDevOrigins. Preserve existing entries and restart the dev server. Do not disable host checks."
        }
        "httpError" => {
            "The service responded with an HTTP error. Inspect its response/logs; an arbitrary 403 is not proof of an allowlist problem."
        }
        _ if ws == "handshakeFailed" => {
            "HTTP responds but this WebSocket handshake failed. Check the framework's actual HMR path, token/subprotocol requirements and proxy WebSocket support. For a confirmed Vite public-address problem, use server.ws (older Vite: server.hmr) with the assigned hostname, wss and public clientPort; do not broadly allow origins."
        }
        _ => {
            "Local HTTP responds. Verify openUrl in the user's browser for public DNS/TLS/authentication and actual hot reload. A local probe cannot certify the entire Relay/browser path."
        }
    };
    Ok(
        json!({"status":status,"httpStatus":code,"scope":"localUpstream","websocket":ws,"advice":advice}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn strict_local_machine_and_thread_cli_previews_survive_session_expiry_and_owner_removal()
    {
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        crate::owner_trust::tests::live_owner(&state);
        let machine_token = state.configure_cli("http://127.0.0.1:0".into()).token;
        let thread_token = state.cli_thread_token("local-thread");
        let router = crate::http::router(state.clone());
        for (port, token) in [(4014, machine_token), (4015, thread_token)] {
            let input = json!({"operation":"previewCreate","port":port,"label":"Local CLI"});
            let request = Request::builder()
                .method("POST")
                .uri("/api/cli")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(input.to_string()))
                .unwrap();
            assert_eq!(
                router.clone().oneshot(request).await.unwrap().status(),
                StatusCode::OK
            );
        }
        assert_eq!(crate::ports::snapshot(&state).len(), 2);
        let v = crate::owner_trust::tests::vectors();
        let revocation = serde_json::from_value(v["revocations"]["browser"].clone()).unwrap();
        crate::owner_trust::apply_revocations(&state, &[revocation]).unwrap();
        assert!(crate::owner_trust::strict(&state));
        assert_eq!(crate::ports::snapshot(&state).len(), 2);
    }

    #[tokio::test]
    async fn cli_create_records_only_the_authenticated_thread_and_the_latest_thread_decides() {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        let machine = state.configure_cli("http://127.0.0.1:0".into()).token;
        let router = crate::http::router(state.clone());
        let create = |token: String, port: u16| {
            let router = router.clone();
            async move {
                // A claimed caller identity must never stand in for the credential.
                let input =
                    json!({"operation":"previewCreate","port":port,"fromThreadId":"claimed"});
                let request = Request::builder()
                    .method("POST")
                    .uri("/api/cli")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(input.to_string()))
                    .unwrap();
                let response = router.oneshot(request).await.unwrap();
                assert_eq!(response.status(), axum::http::StatusCode::OK);
                let body = axum::body::to_bytes(response.into_body(), 65536)
                    .await
                    .unwrap();
                serde_json::from_slice::<Value>(&body).unwrap()
            }
        };
        let owner = create(machine.clone(), 4016).await;
        assert_eq!(owner["access"], "deviceOwner");
        assert!(owner["threadId"].is_null());
        let shared = create(state.cli_thread_token("thread-a"), 4017).await;
        assert_eq!(shared["access"], "thread");
        assert_eq!(shared["threadId"], "thread-a");
        let thread_of = |id: &Value| {
            crate::ports::snapshot(&state)
                .into_iter()
                .find(|m| m.id == id.as_str().unwrap())
                .unwrap()
                .thread_id
        };
        assert_eq!(thread_of(&owner["id"]), None);
        assert_eq!(thread_of(&shared["id"]).as_deref(), Some("thread-a"));
        // The heartbeat names the thread only for thread mappings.
        let wire = serde_json::to_value(crate::ports::snapshot(&state)).unwrap();
        assert!(wire
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["threadId"] == "thread-a"));
        assert!(wire
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == owner["id"] && m.get("threadId").is_none()));
        // The same port keeps its address; the latest thread decides who opens it,
        // and the machine credential (an owner renewing the link) keeps it.
        let moved = create(state.cli_thread_token("thread-b"), 4017).await;
        assert_eq!(moved["id"], shared["id"]);
        assert_eq!(thread_of(&shared["id"]).as_deref(), Some("thread-b"));
        let renewed = create(machine, 4017).await;
        assert_eq!(renewed["access"], "thread");
        assert_eq!(renewed["threadId"], "thread-b");
        assert_eq!(thread_of(&shared["id"]).as_deref(), Some("thread-b"));
    }

    #[tokio::test]
    async fn another_threads_mapping_is_named_as_such_not_reported_missing() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        let create = json!({"operation":"previewCreate","port":4020});
        run(&state, &create, Some("thread-a")).await.unwrap();
        for operation in ["previewCheck", "previewShow", "previewStop"] {
            let error = run(
                &state,
                &json!({"operation":operation,"target":"4020"}),
                Some("thread-b"),
            )
            .await
            .unwrap_err()
            .to_string();
            assert!(
                error.starts_with("conflict: port 4020 is mapped by thread thread-a"),
                "{error}"
            );
            assert!(error.contains("preview create --port 4020"), "{error}");
            assert!(!error.contains("not found"), "{error}");
        }
        assert_eq!(
            crate::ports::snapshot(&state).len(),
            1,
            "nothing was stopped"
        );
        // A port nobody mapped is still simply missing.
        let missing = run(
            &state,
            &json!({"operation":"previewCheck","target":"4999"}),
            Some("thread-b"),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(missing.contains("Port mapping not found"), "{missing}");
        // Taking the port over, as the message says, makes it this thread's.
        run(&state, &create, Some("thread-b")).await.unwrap();
        let stopped = run(
            &state,
            &json!({"operation":"previewStop","target":"4020"}),
            Some("thread-b"),
        )
        .await
        .unwrap();
        assert_eq!(stopped["stopped"], true);
    }

    #[test]
    fn validates_paths_and_distinguishes_host_rejection_from_application_errors() {
        for invalid in [
            "//evil.test",
            "https://evil.test",
            "/\\evil",
            "/\r\nHost:evil",
        ] {
            assert!(path(Some(invalid)).is_err());
        }
        assert_eq!(
            path(Some("/app?tab=1#section")).unwrap(),
            "/app?tab=1#section"
        );
        assert_eq!(
            classify(403, "Blocked request. This host is not allowed."),
            "hostRejected"
        );
        assert_eq!(classify(403, "Forbidden: login required"), "httpError");
        assert_eq!(classify(200, "Documentation for allowedHosts"), "httpReady");
    }
    #[tokio::test]
    async fn origin_mode_is_chosen_at_create_kept_when_omitted_and_reported_to_the_relay() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        let create =
            |mode: Option<&str>| json!({"operation":"previewCreate","port":4019,"originMode":mode});
        let wire = || serde_json::to_value(crate::ports::snapshot(&state)).unwrap()[0].clone();
        let default = run(&state, &create(None), None).await.unwrap();
        assert_eq!(default["originMode"], "loopback");
        assert!(wire().get("preserveOrigin").is_none());
        let preserved = run(&state, &create(Some("preserve")), None).await.unwrap();
        assert_eq!(preserved["id"], default["id"]);
        assert_eq!(preserved["originMode"], "preserve");
        assert_eq!(wire()["preserveOrigin"], true);
        // Renewing without a mode keeps it; an explicit loopback turns it off.
        assert_eq!(
            run(&state, &create(None), None).await.unwrap()["originMode"],
            "preserve"
        );
        assert_eq!(
            run(&state, &create(Some("loopback")), None).await.unwrap()["originMode"],
            "loopback"
        );
        assert!(wire().get("preserveOrigin").is_none());
        assert!(run(&state, &create(Some("other")), None).await.is_err());
    }
    #[tokio::test]
    async fn embed_is_chosen_at_create_kept_when_omitted_and_reported_to_the_relay() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        let create = |embed: Value| json!({"operation":"previewCreate","port":4021,"embed":embed});
        let wire = || serde_json::to_value(crate::ports::snapshot(&state)).unwrap()[0].clone();
        let plain = run(&state, &create(Value::Null), None).await.unwrap();
        assert_eq!(plain["embed"], false);
        assert!(wire().get("embed").is_none());
        let embedded = run(&state, &create(json!(true)), None).await.unwrap();
        assert_eq!(embedded["id"], plain["id"]);
        assert_eq!(embedded["embed"], true);
        // The heartbeat carries `portMappings` as this snapshot.
        assert_eq!(wire()["embed"], true);
        // Renewing without the flag keeps it; an explicit false turns it off.
        assert_eq!(
            run(&state, &create(Value::Null), None).await.unwrap()["embed"],
            true
        );
        assert_eq!(
            run(&state, &create(json!(false)), None).await.unwrap()["embed"],
            false
        );
        assert!(wire().get("embed").is_none());
        assert!(run(&state, &create(json!("yes")), None).await.is_err());
        // The Origin mode is independent of it.
        run(&state, &create(json!(true)), None).await.unwrap();
        let origin = json!({"operation":"previewCreate","port":4021,"originMode":"preserve"});
        let both = run(&state, &origin, None).await.unwrap();
        assert_eq!(
            (both["embed"].clone(), both["originMode"].clone()),
            (json!(true), json!("preserve"))
        );
    }
    #[tokio::test]
    async fn showing_requires_a_ready_embeddable_mapping_and_only_persists_its_local_target() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        let workspace = state
            .create_workspace(pockymoe_protocol::CreateWorkspaceInput {
                abs_path: Some(state.config.workspace_root.to_string_lossy().into()),
                git_url: None,
                label: Some("Delivery".into()),
            })
            .unwrap();
        state.db.with(|conn| {
            conn.execute("INSERT INTO threads(id,workspace_id,provider,title,source,status,created_at,updated_at) VALUES('demo',?1,'codex','Test','web','running','now','now')",[&workspace.id])?;
            conn.execute("INSERT INTO thread_turns(id,thread_id,status,ordinal) VALUES('turn','demo','inProgress',1)",[])?;
            Ok(())
        }).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                axum::Router::new().route("/dashboard", axum::routing::get(|| async { "ready" })),
            )
            .await
            .unwrap();
        });
        let create = |embed| json!({"operation":"previewCreate","port":port,"embed":embed});
        let show =
            |path: &str| json!({"operation":"previewShow","target":port.to_string(),"path":path});
        run(&state, &create(false), Some("demo")).await.unwrap();
        assert!(run(&state, &show("/dashboard"), Some("demo"))
            .await
            .is_err());
        let mapping = run(&state, &create(true), Some("demo")).await.unwrap();
        for path in [
            "/missing",
            "//other",
            "/dashboard?q=private",
            "/dashboard#private",
        ] {
            assert!(run(&state, &show(path), Some("demo")).await.is_err());
        }
        assert_eq!(
            state.thread_deliveries("demo").unwrap()["deliveries"],
            json!([])
        );
        run(&state, &show("/dashboard"), Some("demo"))
            .await
            .unwrap();
        server.abort();
        let index = state.thread_deliveries("demo").unwrap();
        let item = &index["deliveries"][0];
        assert_eq!(item["turnId"], "turn");
        assert_eq!(item["mappingId"], mapping["id"]);
        assert_eq!(item["path"], "/dashboard");
        assert!(item.get("openUrl").is_none() && item.get("leaseId").is_none());
        assert!(state.dock_link("demo", "schedules", "missing").is_err());
        assert!(state.dock_link("demo", "git", "../secret").is_err());
        for index in 0..34 {
            state
                .dock_link("demo", "git", &format!("src/{index}.rs"))
                .unwrap();
        }
        let history = state.thread_deliveries("demo").unwrap();
        assert_eq!(history["deliveries"].as_array().unwrap().len(), 32);
        assert_eq!(history["deliveries"][0]["path"], "src/33.rs");
        state
            .db
            .with(|conn| {
                conn.execute("DELETE FROM thread_turns WHERE id='turn'", [])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            state.thread_deliveries("demo").unwrap()["deliveries"],
            json!([])
        );
    }

    #[tokio::test]
    async fn reserves_stable_address_before_starting_service_without_account_secrets() {
        let (_dir, state) =
            crate::tunnel::tests::state_with_relay_url("https://remote.example.test");
        let (connection, _outbound) = crate::peer_link::tests::connected(&state, "device");
        connection.connected(Some(crate::peer_link::RelayIdentity {
            device_id: "device".into(),
            device_name: "Device".into(),
            port_preview_base_url: Some("https://example.test".into()),
            preview_sharing: true,
            preview_grants: true,
            public_base_url: Some("https://remote.example.test".into()),
            owner_name: None,
        }));
        state.relay_connected.store(true, Ordering::SeqCst);
        let create =
            json!({"operation":"previewCreate","port":4013,"label":"Demo","path":"/app?q=1"});
        let first = run(&state, &create, None).await.unwrap();
        let second = run(&state, &create, None).await.unwrap();
        assert_eq!(first["id"], second["id"]);
        assert_eq!(
            first["hostname"],
            format!("p-{}.example.test", first["id"].as_str().unwrap())
        );
        assert!(first["leaseId"].as_str().is_some_and(|id| id.len() == 43));
        assert!(first["expiresAt"].as_i64().unwrap() > crate::owner_trust::now());
        for preview in [&first, &second] {
            let query: std::collections::HashMap<String, String> =
                Url::parse(preview["openUrl"].as_str().unwrap())
                    .unwrap()
                    .query_pairs()
                    .into_owned()
                    .collect();
            assert_eq!(query["lease"], preview["leaseId"].as_str().unwrap());
            assert_eq!(
                query["leaseExpiresAt"],
                preview["expiresAt"].as_i64().unwrap().to_string()
            );
            assert_eq!(query["path"], "/app?q=1");
        }
        assert!(first["openUrl"]
            .as_str()
            .unwrap()
            .starts_with("https://remote.example.test/devices/device/ports/"));
        assert_eq!(crate::ports::snapshot(&state).len(), 1);
        assert!(!first.to_string().contains("__rc_launch"));
        assert!(
            run(&state, &json!({"operation":"previewCreate","port":0}), None)
                .await
                .is_err()
        );
        assert!(run(
            &state,
            &json!({"operation":"previewCreate","port":state.config.port}),
            None
        )
        .await
        .is_err());
        run(
            &state,
            &json!({"operation":"previewStop","target":"4013"}),
            None,
        )
        .await
        .unwrap();
        assert!(crate::ports::snapshot(&state).is_empty());
        state.relay_connected.store(false, Ordering::SeqCst);
        assert!(run(&state, &create, None).await.is_err());
    }
}
