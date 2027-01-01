//! One minimal paid request that says where a connection fails. The report
//! carries stages, a status code and advice; never upstream text, which can
//! repeat a credential.
use super::connections::{self, Connection};
use serde::Serialize;
use serde_json::Value;
use std::time::{Duration, Instant};

/// In the order a request passes them.
pub const STAGES: [&str; 8] = [
    "configuration",
    "network",
    "tls",
    "authentication",
    "protocol",
    "model",
    "limits",
    "response",
];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    pub ok: bool,
    /// The stage that failed; absent when the test passed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<&'static str>,
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub latency_ms: u64,
    pub checked_at: String,
    pub model: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<&'static str>,
}

struct Failure {
    stage: &'static str,
    code: &'static str,
    status: Option<u16>,
    message: String,
    suggestion: &'static str,
}

fn fail(
    stage: &'static str,
    code: &'static str,
    message: impl Into<String>,
    suggestion: &'static str,
) -> Failure {
    Failure {
        stage,
        code,
        status: None,
        message: message.into(),
        suggestion,
    }
}

const CHECK_PROTOCOL: &str = "Check the base URL and the API format.";
const CHECK_KEY: &str = "Check the API key and how it is sent (authentication type).";
const TIMEOUT: Duration = Duration::from_secs(90);
/// Enough of an error body to recognize its kind.
const ERROR_BYTES: usize = 16 * 1024;
const RESPONSE_BYTES: usize = 512 * 1024;

/// Sends one fixed short prompt to `model` (the connection's own when empty).
/// The upstream may bill it, so nothing calls this without being asked to.
pub async fn diagnose(c: &Connection, model: &str) -> Diagnosis {
    let model = if model.trim().is_empty() {
        c.model.as_str()
    } else {
        model.trim()
    };
    let start = Instant::now();
    let result = probe(c, model).await;
    let base = Diagnosis {
        ok: true,
        stage: None,
        code: "ok",
        status: None,
        latency_ms: start.elapsed().as_millis() as u64,
        checked_at: chrono::Utc::now().to_rfc3339(),
        model: model.to_owned(),
        message: "The upstream answered. Other models of this connection were not tested.".into(),
        suggestion: None,
    };
    match result {
        Ok(()) => base,
        Err(failure) => Diagnosis {
            ok: false,
            stage: Some(failure.stage),
            code: failure.code,
            status: failure.status,
            message: failure.message,
            suggestion: Some(failure.suggestion),
            ..base
        },
    }
}

async fn probe(c: &Connection, model: &str) -> Result<(), Failure> {
    c.validate().map_err(|error| {
        fail(
            "configuration",
            "invalid_configuration",
            error.to_string(),
            "Edit the connection.",
        )
    })?;
    if model.is_empty() || model.len() > 200 || model.chars().any(char::is_control) {
        return Err(fail(
            "configuration",
            "model_not_configured",
            "No valid model is set.",
            "Set a default model on the connection, or name one for the test.",
        ));
    }
    let configuration = |_| {
        fail(
            "configuration",
            "invalid_configuration",
            "The test request could not be prepared.",
            "Edit the connection.",
        )
    };
    let body = connections::completion_body(
        &c.protocol,
        model,
        "Reply briefly.",
        "Reply OK",
        &[],
        connections::CONNECTION_PROBE_MAX_TOKENS,
    )
    .map_err(configuration)?;
    let url = connections::endpoint(&c.base_url, &c.protocol, model).map_err(configuration)?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| configuration(error.into()))?;
    let mut response = connections::authorize(client.post(url).json(&body), c, &c.protocol)
        .send()
        .await
        .map_err(|error| transport(&error))?;
    let status = response.status().as_u16();
    let limit = if response.status().is_success() {
        RESPONSE_BYTES
    } else {
        ERROR_BYTES
    };
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                bytes.extend_from_slice(&chunk);
                if bytes.len() > limit {
                    if (200..300).contains(&status) {
                        return Err(Failure {
                            status: Some(status),
                            ..fail(
                                "response",
                                "response_too_large",
                                "The answer to a one-word prompt was too large.",
                                CHECK_PROTOCOL,
                            )
                        });
                    }
                    bytes.truncate(limit);
                    break;
                }
            }
            Ok(None) => break,
            Err(error) if (200..300).contains(&status) => return Err(transport(&error)),
            // The status already says what failed.
            Err(_) => break,
        }
    }
    let answer = if (200..300).contains(&status) {
        read_answer(c, &bytes)
    } else {
        Err(rejected(status, status, &String::from_utf8_lossy(&bytes)))
    };
    answer.map_err(|failure| Failure {
        status: Some(status),
        ..failure
    })
}

/// Reads the error chain for its kind; the chain itself names the URL only.
fn transport(error: &reqwest::Error) -> Failure {
    let mut text = String::new();
    let mut source: Option<&dyn std::error::Error> = Some(error);
    while let Some(current) = source {
        text.push_str(&current.to_string().to_ascii_lowercase());
        text.push('\n');
        source = current.source();
    }
    let has = |needles: &[&str]| needles.iter().any(|needle| text.contains(needle));
    if has(&[
        "certificate",
        "tls",
        "ssl",
        "handshake",
        "corrupt message",
        "fatal alert",
    ]) {
        return fail(
            "tls",
            "tls_failed",
            "A secure connection could not be established.",
            "Check the upstream's certificate, this device's clock and any proxy that intercepts HTTPS.",
        );
    }
    if has(&["dns", "lookup address", "name or service", "nodename"]) {
        return fail(
            "network",
            "dns_failed",
            "The upstream's host name could not be resolved.",
            "Check the host in the base URL and this device's DNS.",
        );
    }
    if error.is_timeout() {
        return fail(
            "network",
            "timeout",
            "The upstream did not answer in time.",
            "Check this device's network or try again later.",
        );
    }
    if error.is_connect() {
        return fail(
            "network",
            "connection_failed",
            "The upstream could not be reached.",
            "Check the base URL, its port and this device's network or proxy.",
        );
    }
    fail(
        "network",
        "connection_interrupted",
        "The connection ended before the answer was complete.",
        "Try again; check this device's network or proxy if it repeats.",
    )
}

/// `status` is how the error reads; `sent` is the code the upstream answered with.
fn rejected(sent: u16, status: u16, body: &str) -> Failure {
    let body = body.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| body.contains(needle));
    let quota = has(&[
        "insufficient_quota",
        "insufficient balance",
        "insufficient_balance",
        "exceeded your current quota",
        "billing",
        "credit balance",
        "余额",
        "欠费",
    ]);
    let http = |text: &str| format!("{text} (HTTP {sent}).");
    if status == 402 || (quota && matches!(status, 400 | 403 | 429)) {
        return fail(
            "limits",
            "quota_exhausted",
            http("The upstream account has no quota left"),
            "Top up the account or use another connection.",
        );
    }
    // An unknown model often answers with a status meant for something else.
    let model = has(&[
        "model_not_found",
        "model not found",
        "no such model",
        "unknown model",
        "invalid model",
        "model_not_available",
        "not_found_error\",\"message\":\"model",
    ]) || (body.contains("model")
        && has(&["does not exist", "is not supported", "not available"]));
    if model && matches!(status, 400 | 403 | 404 | 422 | 503) {
        return fail(
            "model",
            "model_unavailable",
            http("The upstream does not serve this model"),
            "Refresh the connection's models and choose one it lists.",
        );
    }
    match status {
        401 => fail(
            "authentication",
            "credentials_rejected",
            http("The upstream rejected the credentials"),
            CHECK_KEY,
        ),
        403 => fail(
            "authentication",
            "access_denied",
            http("The upstream refused this key"),
            "Check what the key may use, and whether the upstream serves this region.",
        ),
        // Some gateways report a bad key as a bad request.
        400 if has(&["api key not valid", "invalid api key", "invalid_api_key"]) => fail(
            "authentication",
            "credentials_rejected",
            http("The upstream rejected the credentials"),
            CHECK_KEY,
        ),
        429 => fail(
            "limits",
            "rate_limited",
            http("The upstream is limiting requests"),
            "Wait and try again, or use another connection.",
        ),
        300..=399 => fail(
            "protocol",
            "redirected",
            http("The upstream redirected the request"),
            "Use the final address as the base URL; keys are never sent to a redirect.",
        ),
        404 | 405 => fail(
            "protocol",
            "route_not_found",
            http("The upstream has no such API route"),
            CHECK_PROTOCOL,
        ),
        400..=499 => fail(
            "protocol",
            "request_rejected",
            http("The upstream rejected the request"),
            "Check the API format, custom headers and that the model accepts text requests.",
        ),
        _ => fail(
            "response",
            "upstream_error",
            http("The upstream failed"),
            "Try again later or contact the upstream.",
        ),
    }
}

fn read_answer(c: &Connection, bytes: &[u8]) -> Result<(), Failure> {
    let mismatch = || {
        fail(
            "protocol",
            "unexpected_response",
            "The answer is not in the selected API format.",
            CHECK_PROTOCOL,
        )
    };
    let value: Value = serde_json::from_slice(bytes).map_err(|_| mismatch())?;
    if value.get("error").is_some_and(|error| !error.is_null()) {
        // Some gateways answer 200 with an error inside.
        return Err(rejected(200, 400, &value["error"].to_string()));
    }
    let expected = match c.protocol.as_str() {
        "openai_chat" => "choices",
        "openai_responses" => "output",
        "anthropic" => "content",
        _ => "candidates",
    };
    if !value[expected].is_array() {
        return Err(mismatch());
    }
    let text = connections::response_text(&c.protocol, &value).map_err(|_| {
        fail(
            "response",
            "incomplete_response",
            "The model stopped before finishing a one-word answer.",
            "Try again, or test another model of this connection.",
        )
    })?;
    if text.trim().is_empty() {
        return Err(fail(
            "response",
            "empty_response",
            "The model answered without text.",
            "Try again, or test another model of this connection.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const KEY: &str = "fixture-secret-never-echoed";

    fn connection(base_url: &str, protocol: &str) -> Connection {
        serde_json::from_value(
            json!({"name":"Fixture","protocol":protocol,"baseUrl":base_url,
            "apiKey":KEY,"model":"fixture-model"}),
        )
        .unwrap()
    }

    /// One canned HTTP answer; its body repeats the key like a careless gateway.
    async fn answering(status: &str, body: &str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = vec![0; 16384];
            let _ = socket.read(&mut buffer).await;
            socket.write_all(reply.as_bytes()).await.unwrap();
        });
        url
    }

    #[tokio::test]
    async fn names_the_stage_that_failed_without_upstream_text() {
        for (status, body, stage, code) in [
            (
                "401 Unauthorized",
                format!(r#"{{"error":"bad key {KEY}"}}"#),
                "authentication",
                "credentials_rejected",
            ),
            (
                "403 Forbidden",
                format!("denied {KEY}"),
                "authentication",
                "access_denied",
            ),
            (
                "404 Not Found",
                "<html>nothing here</html>".into(),
                "protocol",
                "route_not_found",
            ),
            (
                "404 Not Found",
                r#"{"error":{"code":"model_not_found"}}"#.into(),
                "model",
                "model_unavailable",
            ),
            (
                "429 Too Many Requests",
                r#"{"error":"slow down"}"#.into(),
                "limits",
                "rate_limited",
            ),
            (
                "429 Too Many Requests",
                r#"{"error":{"code":"insufficient_quota"}}"#.into(),
                "limits",
                "quota_exhausted",
            ),
            (
                "402 Payment Required",
                "".into(),
                "limits",
                "quota_exhausted",
            ),
            ("302 Found", "".into(), "protocol", "redirected"),
            (
                "500 Internal Server Error",
                "".into(),
                "response",
                "upstream_error",
            ),
            (
                "200 OK",
                r#"{"error":{"message":"The model x does not exist"}}"#.into(),
                "model",
                "model_unavailable",
            ),
            (
                "200 OK",
                "<html>login</html>".into(),
                "protocol",
                "unexpected_response",
            ),
            (
                "200 OK",
                r#"{"choices":[{"finish_reason":"length","message":{"content":""}}]}"#.into(),
                "response",
                "incomplete_response",
            ),
        ] {
            let url = answering(status, &body).await;
            let report = diagnose(&connection(&url, "openai_chat"), "").await;
            assert!(!report.ok);
            assert_eq!((report.stage, report.code), (Some(stage), code), "{status}");
            assert!(STAGES.contains(&report.stage.unwrap()));
            assert!(report.suggestion.is_some());
            assert!(!serde_json::to_string(&report).unwrap().contains(KEY));
        }
    }

    #[tokio::test]
    async fn passes_on_a_real_answer_and_reports_local_and_network_failures() {
        let url = answering(
            "200 OK",
            r#"{"choices":[{"finish_reason":"stop","message":{"content":"OK"}}]}"#,
        )
        .await;
        let report = diagnose(&connection(&url, "openai_chat"), "other-model").await;
        assert!(report.ok && report.stage.is_none());
        assert_eq!(report.model, "other-model");

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let report = diagnose(&connection(&closed, "anthropic"), "").await;
        assert_eq!(
            (report.stage, report.code),
            (Some("network"), "connection_failed")
        );

        // A plain HTTP server behind an https:// address.
        let plain = answering("200 OK", "{}")
            .await
            .replace("http://", "https://");
        let report = diagnose(&connection(&plain, "anthropic"), "").await;
        assert_eq!(report.stage, Some("tls"), "{report:?}");

        let mut missing = connection("http://127.0.0.1:9", "anthropic");
        missing.model.clear();
        let report = diagnose(&missing, "").await;
        assert_eq!(report.code, "model_not_configured");
    }
}
