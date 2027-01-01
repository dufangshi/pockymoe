//! Agents call models through the owner's saved connections
//! (docs/upstream-connections.md, "Agent access"). The agent authenticates with
//! its own CLI credential; the upstream key never leaves the Supervisor.
use crate::auth::CliCaller;
use anyhow::{bail, ensure, Context, Result};
use axum::{
    body::{Body, Bytes},
    extract::{Path, RawQuery, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use pockymoe_runtime::{
    interaction::AgentRequester,
    upstreams::{
        self,
        agent_proxy::{self, KeyScan},
        connections::{self as saved, Connection},
    },
    Supervisor,
};
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};

/// A request body is a prompt with its attachments, not a file upload.
pub(crate) const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
/// Long enough for a slow reasoning model to finish one answer.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(900);

fn dir(state: &Supervisor) -> std::path::PathBuf {
    upstreams::directory(&state.config.database_url)
}

/// Model API keys begin with this, so a script that holds one says what it is.
const TOKEN_PREFIX: &str = "pmk_";
/// The subject of the owner's own model key; thread ids are UUIDs.
const OWNER: &str = "owner";
type HmacSha256 = hmac::Hmac<sha2::Sha256>;

/// The device's private signing key for model API keys, made on first use.
fn token_key(state: &Supervisor) -> Result<Vec<u8>> {
    let path = state.config.database_url.with_extension("model-proxy.key");
    match std::fs::read(&path) {
        Ok(key) if key.len() == 32 => Ok(key),
        Ok(_) => bail!(
            "the model key store is damaged; remove {} to make a new one",
            path.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let key: [u8; 32] = rand::random();
            upstreams::private_write(&path, &key)?;
            Ok(key.to_vec())
        }
        Err(error) => Err(error.into()),
    }
}

fn signature(state: &Supervisor, subject: &str) -> Result<HmacSha256> {
    use hmac::Mac;
    let mut mac = HmacSha256::new_from_slice(&token_key(state)?)?;
    mac.update(b"pockymoe-model-proxy\n");
    mac.update(subject.as_bytes());
    Ok(mac)
}

/// A key that opens only the model proxy, for one thread (or the owner). Unlike
/// the thread's CLI credential it can sit in a script or a config file: it
/// cannot send messages, create threads or read files. It stays the same
/// across restarts and stops working when its thread is deleted.
fn model_token(state: &Supervisor, requester: AgentRequester<'_>) -> Result<String> {
    use hmac::Mac;
    let subject = match requester {
        AgentRequester::Owner => OWNER,
        AgentRequester::Thread(thread) => thread,
        _ => bail!("forbidden: model keys are only for this device's own agents"),
    };
    let mac = signature(state, subject)?.finalize().into_bytes();
    Ok(format!("{TOKEN_PREFIX}{subject}_{}", hex::encode(mac)))
}

/// Whom a model key was made for: `Some(None)` for the owner, `Some(Some(id))`
/// for a thread that still exists, `None` for anything else.
pub(crate) fn token_caller(state: &Supervisor, token: &str) -> Option<Option<String>> {
    use hmac::Mac;
    let (subject, mac) = token.strip_prefix(TOKEN_PREFIX)?.rsplit_once('_')?;
    let mac = hex::decode(mac).ok()?;
    signature(state, subject).ok()?.verify_slice(&mac).ok()?;
    if subject == OWNER {
        return Some(None);
    }
    state.get_thread(subject).ok()?;
    Some(Some(subject.to_owned()))
}

/// Threads of this device and the owner may call models; other devices may not.
fn ensure_may_call(state: &Supervisor, requester: AgentRequester<'_>) -> Result<()> {
    match requester {
        AgentRequester::Owner => Ok(()),
        // The owner's keys would pay for a person's profile.
        AgentRequester::Thread(thread) => state.ensure_owner_connections_allowed(thread),
        _ => bail!("forbidden: saved connections are only available to this device's own agents"),
    }
}

/// The connection named by id or exact name, if this caller may use it.
pub(crate) async fn connection(
    state: &Supervisor,
    requester: AgentRequester<'_>,
    wanted: &str,
) -> Result<Connection> {
    ensure_may_call(state, requester)?;
    let all = {
        let _gate = state.upstream_gate.lock().await;
        saved::migrate(&dir(state))?;
        saved::with_agent_access(&dir(state))?
    };
    let owner = requester == AgentRequester::Owner;
    let (found, access) = crate::model_admin::pick(all, wanted)?;
    ensure!(
        owner || access,
        "forbidden: the owner has not let agents call this connection (Settings > Upstreams, or `pockymoe model allow`)"
    );
    Ok(found)
}

/// This device's address and the caller's model key, for its own programs.
fn sdk_access(state: &Supervisor, requester: AgentRequester<'_>) -> Result<(String, String)> {
    let root = state
        .interaction
        .context
        .read()
        .unwrap()
        .as_ref()
        .map(|context| context.url.clone())
        .context("the local CLI is not configured")?;
    Ok((root, model_token(state, requester)?))
}

/// The model operations of the local CLI that reach an upstream or hand out a
/// key. `modelList` carries that key and stays only for older CLIs: the
/// catalog (`model_catalog`) and `modelEnv` replaced it.
pub(crate) async fn cli(
    state: &Arc<Supervisor>,
    input: &Value,
    requester: AgentRequester<'_>,
) -> Result<Value> {
    match input["operation"].as_str().unwrap_or("") {
        "modelList" => {
            ensure_may_call(state, requester)?;
            let (root, key) = sdk_access(state, requester)?;
            let owner = requester == AgentRequester::Owner;
            let all = {
                let _gate = state.upstream_gate.lock().await;
                saved::migrate(&dir(state))?;
                saved::with_agent_access(&dir(state))?
            };
            let closed = all.iter().filter(|(_, access)| !access).count();
            let connections: Vec<Value> = all
                .iter()
                .filter(|(_, access)| owner || *access)
                .map(|(c, access)| agent_proxy::agent_view(c, *access, &root))
                .collect();
            let mut result = json!({
                "connections": connections,
                // Every base URL above takes this key, in each SDK's usual place.
                "apiKey": key,
                "guide": "pockymoe model --help",
            });
            if !owner && closed > 0 {
                result["notOpenToAgents"] = json!(closed);
            }
            Ok(result)
        }
        // The one answer that contains a key, so a caller has to ask for it.
        "modelEnv" => {
            ensure_may_call(state, requester)?;
            let (c, access) = match input["connectionId"].as_str() {
                Some(wanted) => (connection(state, requester, wanted).await?, true),
                None => {
                    let _gate = state.upstream_gate.lock().await;
                    saved::migrate(&dir(state))?;
                    let mut open: Vec<_> = saved::with_agent_access(&dir(state))?
                        .into_iter()
                        .filter(|(_, access)| requester == AgentRequester::Owner || *access)
                        .collect();
                    ensure!(
                        open.len() == 1,
                        "{} connections are open to you; name one (see `pockymoe model list`)",
                        open.len()
                    );
                    open.remove(0)
                }
            };
            let (root, key) = sdk_access(state, requester)?;
            Ok(json!({"connection": agent_proxy::agent_view(&c, access, &root), "apiKey": key}))
        }
        "modelComplete" => {
            let wanted = input["connectionId"]
                .as_str()
                .context("connectionId required")?;
            let user = input["user"].as_str().context("user prompt required")?;
            let system = input["system"].as_str().unwrap_or("");
            ensure!(
                system.len() + user.len() <= 262144,
                "prompt exceeds 256 KiB"
            );
            let max_tokens = input["maxTokens"].as_u64().unwrap_or(1024).clamp(1, 16384) as usize;
            let found = connection(state, requester, wanted).await?;
            let images: Vec<saved::CompletionImage> = match input.get("images") {
                None | Some(Value::Null) => vec![],
                Some(value) => serde_json::from_value(value.clone()).context("invalid images")?,
            };
            let model = input["model"].as_str().unwrap_or("");
            let text =
                saved::complete_with_images(&found, model, system, user, &images, max_tokens)
                    .await?;
            log(requester, &found, "complete", StatusCode::OK);
            Ok(json!({"text": text, "model": if model.is_empty() { &found.model } else { model }}))
        }
        _ => bail!("unknown model operation"),
    }
}

fn log(requester: AgentRequester<'_>, c: &Connection, route: &str, status: StatusCode) {
    let caller = match requester {
        AgentRequester::Thread(thread) => thread,
        _ => "owner",
    };
    tracing::info!(caller, connection = %c.id, route, status = status.as_u16(), "model request through a saved connection");
}

/// Errors in the shape the SDKs print: `{"error":{"message":…}}`.
fn refuse(error: &anyhow::Error) -> Response {
    let message = error.to_string();
    if let Some(refusal) = error.downcast_ref::<pockymoe_runtime::profiles::ProfileRefusal>() {
        let status = StatusCode::from_u16(refusal.status).unwrap_or(StatusCode::CONFLICT);
        return (
            status,
            Json(json!({"error": {"message": refusal.message, "type": "pockymoe_model_proxy", "code": refusal.code}})),
        )
            .into_response();
    }
    let (status, code) = if message.starts_with("forbidden:") {
        (StatusCode::FORBIDDEN, "forbidden")
    } else if message.starts_with("not_found:") || message == "Unsupported model route" {
        (StatusCode::NOT_FOUND, "not_found")
    } else if message.starts_with("conflict:") {
        (StatusCode::CONFLICT, "conflict")
    } else {
        (StatusCode::BAD_GATEWAY, "upstream_unavailable")
    };
    (
        status,
        Json(json!({"error": {"message": message, "type": "pockymoe_model_proxy", "code": code}})),
    )
        .into_response()
}

/// `ANY /api/agent-models/{connection}/{*path}`: one request to the upstream,
/// its answer streamed back as it arrives.
pub(crate) async fn forward(
    State(state): State<Arc<Supervisor>>,
    Extension(caller): Extension<CliCaller>,
    Path((wanted, path)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let requester = crate::interaction::requester(caller.0.as_deref(), false);
    let prepared = async {
        let found = connection(&state, requester, &wanted).await?;
        let target = agent_proxy::target(&found, method.as_str(), &path, query.as_deref())?;
        Ok::<_, anyhow::Error>((found, target))
    }
    .await;
    let (found, target) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return refuse(&error),
    };
    relay(found, target, headers, method, body, None, Some(requester)).await
}

pub(crate) fn usage(state: &Supervisor) -> Value {
    state
        .db
        .get_kv("harness_route_usage")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| json!({}))
}

#[derive(Default)]
struct Meter {
    buffer: Vec<u8>,
    skip: bool,
    input: u64,
    cached: u64,
    writes: u64,
    output: u64,
}

impl Meter {
    fn consume(&mut self, chunk: &[u8]) {
        for piece in chunk.split_inclusive(|byte| *byte == b'\n') {
            if !self.skip && self.buffer.len() + piece.len() <= 2 * 1024 * 1024 {
                self.buffer.extend_from_slice(piece)
            } else {
                self.skip = true;
            }
            if piece.ends_with(b"\n") {
                if !self.skip {
                    self.parse();
                }
                self.buffer.clear();
                self.skip = false;
            }
        }
    }
    fn parse(&mut self) {
        let line = self.buffer.strip_prefix(b"data:").unwrap_or(&self.buffer);
        let Ok(event) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(tokens) = event
            .pointer("/response/usage")
            .or_else(|| event.pointer("/message/usage"))
            .or_else(|| event.get("usage"))
        else {
            return;
        };
        if let Some(value) = tokens["input_tokens"].as_u64() {
            self.input = value;
        }
        if let Some(value) = tokens["output_tokens"].as_u64() {
            self.output = value;
        }
        if let Some(value) = tokens["input_tokens_details"]["cached_tokens"]
            .as_u64()
            .or_else(|| tokens["cache_read_input_tokens"].as_u64())
        {
            self.cached = value;
        }
        if let Some(value) = tokens["cache_creation_input_tokens"].as_u64() {
            self.writes = value;
        }
    }
}

struct RouteUsage {
    state: Arc<Supervisor>,
    connection: String,
    model: String,
    anthropic: bool,
    fast: bool,
    meter: Meter,
}

impl RouteUsage {
    async fn finish(mut self) {
        self.meter.consume(b"\n");
        let meter = self.meter;
        let input = if self.anthropic {
            meter
                .input
                .saturating_add(meter.cached)
                .saturating_add(meter.writes)
        } else {
            meter.input
        };
        let total = json!({"inputTokens":input,"cachedInputTokens":meter.cached,"cacheWriteInputTokens":meter.writes,"outputTokens":meter.output,"totalTokens":input.saturating_add(meter.output)});
        let cost = upstreams::policy::request_price(
            &self.state.model_pricing(),
            &self.model,
            &total,
            self.fast.then_some("fast"),
        );
        let _gate = self.state.upstream_gate.lock().await;
        let mut summary = usage(&self.state);
        let row = &mut summary[&self.connection][&self.model];
        for (name, amount) in [
            ("requests", 1),
            ("inputTokens", input),
            ("outputTokens", meter.output),
            (
                "unpriced",
                u64::from(cost.is_none() || (input == 0 && meter.output == 0)),
            ),
        ] {
            row[name] = json!(row[name].as_u64().unwrap_or(0).saturating_add(amount));
        }
        row["costUsd"] =
            json!(row["costUsd"].as_f64().unwrap_or_default() + cost.unwrap_or_default());
        if self
            .state
            .db
            .set_kv("harness_route_usage", &summary.to_string())
            .is_err()
        {
            tracing::warn!("Unable to store aggregated model usage");
        }
    }
}

pub(crate) async fn harness(
    State(state): State<Arc<Supervisor>>,
    Path((harness, path)): Path<(String, String)>,
    forwarded: Option<Extension<crate::auth::TrustedRelayForward>>,
    RawQuery(query): RawQuery,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    use subtle::ConstantTimeEq;
    let denied = || StatusCode::FORBIDDEN.into_response();
    if forwarded.is_some() || !matches!(harness.as_str(), "codex" | "claude") {
        return denied();
    }
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .or_else(|| {
            headers
                .get("x-api-key")
                .and_then(|value| value.to_str().ok())
        })
        .unwrap_or("");
    if !(token.starts_with("pmg_") || token.starts_with("pmt_")) || token.len() != 68 {
        return denied();
    }
    let root = dir(&state);
    let gate = state.upstream_gate.lock().await;
    let (profile, source) = if token.starts_with("pmt_") {
        let Ok((connection, models)) = state
            .interaction
            .model_routes
            .authorized(&root, &harness, token)
        else {
            return denied();
        };
        if method == Method::GET && path == "v1/models" {
            return Json(json!({"object":"list","data":models.iter().map(|id|json!({"id":id,"display_name":id,"object":"model"})).collect::<Vec<_>>() })).into_response();
        }
        (None, Some((connection, models)))
    } else {
        let Ok(Some(profile)) = upstreams::active_profile(&root, &harness) else {
            return denied();
        };
        if !bool::from(profile.api_key.as_bytes().ct_eq(token.as_bytes())) {
            return denied();
        }
        if method == Method::GET && path == "v1/models" {
            return Json(json!({"object":"list","data":profile.models.iter().map(|model|json!({"id":model.id,"display_name":model.name,"object":"model","context_window":model.context_window})).collect::<Vec<_>>() })).into_response();
        }
        (Some(profile), None)
    };
    if method != Method::POST
        || !matches!(
            (harness.as_str(), path.as_str()),
            ("codex", "v1/responses") | ("claude", "v1/messages" | "v1/messages/count_tokens")
        )
    {
        return denied();
    }
    let body = match headers
        .get(header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
    {
        None | Some("identity") => body,
        Some("zstd") => match upstreams::policy::decode_body(&body, MAX_REQUEST_BYTES) {
            Ok(bytes) => Bytes::from(bytes),
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        },
        _ => return StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response(),
    };
    let Ok(mut payload) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Some(model) = payload["model"].as_str() else {
        return denied();
    };
    let found = match (profile, source) {
        (_, Some((connection, models))) if models.iter().any(|name| name == model) => connection,
        (Some(profile), _) => match saved::applied_route(&root, &profile, model) {
            Ok(found) => found,
            Err(_) => return denied(),
        },
        _ => return denied(),
    };
    drop(gate);
    let wire = upstreams::policy::wire_id(model).to_owned();
    payload["model"] = json!(wire);
    let Ok(target) = agent_proxy::target(&found, "POST", &path, query.as_deref()) else {
        return denied();
    };
    let meter = (!path.ends_with("count_tokens")).then(|| RouteUsage {
        state,
        connection: found.id.clone(),
        model: wire,
        anthropic: harness == "claude",
        fast: payload["service_tier"] == "priority",
        meter: Meter::default(),
    });
    relay(
        found,
        target,
        headers,
        method,
        Bytes::from(payload.to_string()),
        meter,
        None,
    )
    .await
}

async fn relay(
    found: Connection,
    target: agent_proxy::Target,
    headers: HeaderMap,
    method: Method,
    body: Bytes,
    meter: Option<RouteUsage>,
    requester: Option<AgentRequester<'_>>,
) -> Response {
    let sent: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        })
        .collect();
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(client) => client,
        Err(_) => return refuse(&anyhow::anyhow!("Cannot initialize upstream client")),
    };
    let mut request = client.request(method.clone(), target.url.clone());
    for (name, value) in agent_proxy::upstream_headers(&found, target.protocol, &sent) {
        request = request.header(name, value);
    }
    if method != Method::GET {
        request = request.body(body);
    }
    let upstream = match request.send().await {
        Ok(upstream) => upstream,
        // The error's text could name the upstream URL; the agent gets a plain reason.
        Err(error) => {
            let reason = if error.is_timeout() {
                "timed out"
            } else {
                "could not be reached"
            };
            return refuse(&anyhow::anyhow!("The connection's upstream {reason}"));
        }
    };
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    if let Some(requester) = requester {
        log(requester, &found, target.protocol, status);
    }
    let mut response = Response::builder().status(status);
    for (name, value) in upstream.headers() {
        if agent_proxy::returns_response_header(name.as_str()) {
            if let (Ok(name), Ok(value)) = (
                HeaderName::from_bytes(name.as_str().as_bytes()),
                HeaderValue::from_bytes(value.as_bytes()),
            ) {
                response = response.header(name, value);
            }
        }
    }
    // Events reach the agent as they are produced, not when a buffer fills.
    response = response
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-accel-buffering", "no");
    let scan = KeyScan::new(&found);
    let meter = meter.filter(|_| status.is_success());
    let stream = futures_util::stream::unfold(Some((upstream, scan, meter)), |state| async move {
        let (mut upstream, mut scan, mut meter) = state?;
        match upstream.chunk().await {
            Ok(Some(chunk)) if scan.leaks(&chunk) => Some((
                Err(std::io::Error::other(
                    "the upstream response contained the connection's credential",
                )),
                None,
            )),
            Ok(Some(chunk)) => {
                if let Some(current) = meter.as_mut() {
                    current.meter.consume(&chunk);
                }
                Some((Ok(chunk), Some((upstream, scan, meter))))
            }
            Ok(None) => {
                if let Some(current) = meter {
                    current.finish().await;
                }
                None
            }
            Err(_) => Some((
                Err(std::io::Error::other("the upstream response ended early")),
                None,
            )),
        }
    });
    // Fused: a kept-alive connection polls the body once more after its end,
    // which an unfused stream answers with a panic that drops the connection.
    response
        .body(Body::from_stream(futures_util::StreamExt::fuse(stream)))
        .unwrap_or_else(|_| refuse(&anyhow::anyhow!("Invalid upstream response")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_handles_partial_events_and_cumulative_token_counts() {
        let mut meter = Meter::default();
        for part in b"data: {\"message\":{\"usage\":{\"input_tokens\":18,\"cache_creation_input_tokens\":3,\"cache_read_input_tokens\":5}}}\r\n\ndata: {\"usage\":{\"output_tokens\":1}}\n\ndata: {\"usage\":{\"output_tokens\":7}}\n".chunks(7) {
            meter.consume(part);
        }
        assert_eq!(
            (meter.input, meter.cached, meter.writes, meter.output),
            (18, 5, 3, 7)
        );
        let mut meter = Meter::default();
        meter.consume(b"event: response.completed\ndata: {\"response\":{\"usage\":{\"input_tokens\":42,\"output_tokens\":2,\"input_tokens_details\":{\"cached_tokens\":15}}}}\n");
        assert_eq!((meter.input, meter.cached, meter.output), (42, 15, 2));
    }

    #[tokio::test]
    async fn model_keys_name_their_thread_survive_restarts_and_end_with_the_thread() {
        let dir = tempfile::tempdir().unwrap();
        let (_relay, state) = crate::tunnel::tests::state_with_relay_url("http://127.0.0.1:1");
        let mut config = state.config.clone();
        drop(state);
        config.database_url = dir.path().join("supervisor.sqlite");
        let open = |config: &pockymoe_runtime::RuntimeConfig| {
            let db = pockymoe_runtime::Database::open(&config.database_url).unwrap();
            Arc::new(Supervisor::new(config.clone(), db, vec![]))
        };
        let state = open(&config);
        let owner = model_token(&state, AgentRequester::Owner).unwrap();
        assert!(owner.starts_with("pmk_owner_"));
        assert_eq!(token_caller(&state, &owner), Some(None));
        // A thread's key is only valid while the thread exists.
        let ghost = model_token(&state, AgentRequester::Thread("not-a-thread")).unwrap();
        assert_eq!(token_caller(&state, &ghost), None);
        assert!(model_token(&state, AgentRequester::Peer).is_err());
        // Tampering with either half fails.
        let swapped = owner.replacen("owner", "admin", 1);
        assert_eq!(token_caller(&state, &swapped), None);
        let mut flipped = owner.clone();
        let last = flipped.pop().unwrap();
        flipped.push(if last == '0' { '1' } else { '0' });
        assert_eq!(token_caller(&state, &flipped), None);
        for junk in ["", "pmk_", "pmk_owner", "pmk_owner_zz", "owner_00"] {
            assert_eq!(token_caller(&state, junk), None, "{junk}");
        }
        // The signing key is private and outlives the process.
        let key = config.database_url.with_extension("model-proxy.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        drop(state);
        let state = open(&config);
        assert_eq!(model_token(&state, AgentRequester::Owner).unwrap(), owner);
        // A new signing key retires every model key.
        std::fs::remove_file(&key).unwrap();
        assert_eq!(token_caller(&state, &owner), None);
    }
}
