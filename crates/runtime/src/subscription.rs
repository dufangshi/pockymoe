//! Read-only account usage, independent of conversation writers and ACP prompts.
use crate::acp::rpc::{parse_spawn_command, AcpProcess};
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt, sync::Mutex};

const REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MAX_STALE_AGE: Duration = Duration::from_secs(30 * 60);
const MAX_BACKOFF: Duration = Duration::from_secs(30 * 60);
const ANTIGRAVITY_TIMEOUT: Duration = Duration::from_secs(10);

enum RefreshResult {
    Available(Value),
    // No subscription credentials (or rejected credentials): do not retain old account data.
    Unavailable,
    TemporaryFailure(Option<Duration>),
}

struct CacheEntry {
    refresh_at: Instant,
    success: Option<(Instant, Value)>,
    failures: u32,
    unavailable: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionUsageReport {
    pub usage: Option<Value>,
    pub unavailable: bool,
}

impl CacheEntry {
    fn new(now: Instant) -> Self {
        Self {
            refresh_at: now,
            success: None,
            failures: 0,
            unavailable: false,
        }
    }

    fn value(&self, now: Instant) -> Option<Value> {
        let (observed, value) = self.success.as_ref()?;
        if now.duration_since(*observed) >= MAX_STALE_AGE {
            return None;
        }
        let mut value = value.clone();
        value["stale"] = json!(self.failures > 0);
        Some(value)
    }

    fn update(&mut self, result: RefreshResult, now: Instant) -> Option<Value> {
        let delay = match result {
            RefreshResult::Available(value) => {
                self.success = Some((now, value));
                self.failures = 0;
                self.unavailable = false;
                REFRESH_INTERVAL
            }
            RefreshResult::Unavailable => {
                self.success = None;
                self.failures = 0;
                self.unavailable = true;
                REFRESH_INTERVAL
            }
            RefreshResult::TemporaryFailure(retry_after) => {
                self.failures = self.failures.saturating_add(1);
                self.unavailable = false;
                let backoff = (REFRESH_INTERVAL * (1 << self.failures.min(4).saturating_sub(1)))
                    .min(MAX_BACKOFF);
                // Some OAuth usage responses say Retry-After: 0. Never retry immediately.
                backoff.max(retry_after.unwrap_or_default())
            }
        };
        self.refresh_at = now + delay;
        self.value(now)
    }
}

#[derive(Default)]
pub struct SubscriptionUsage {
    cache: Mutex<HashMap<String, CacheEntry>>,
    /// Allowance reported by a running harness itself (Codex app-server
    /// `account/rateLimits/updated`, rollout `token_count.rate_limits`). It is
    /// newer than the periodic account read while a turn runs.
    observed: std::sync::Mutex<HashMap<String, (Instant, Value)>>,
    antigravity_auth:
        std::sync::RwLock<Option<std::sync::Arc<crate::antigravity_auth::AntigravityAuthState>>>,
}

impl SubscriptionUsage {
    pub fn configure_antigravity_auth(
        &self,
        state: std::sync::Arc<crate::antigravity_auth::AntigravityAuthState>,
    ) {
        *self.antigravity_auth.write().unwrap() = Some(state);
    }

    pub async fn invalidate(&self, provider: &str) {
        self.cache.lock().await.remove(provider);
        self.observed.lock().unwrap().remove(provider);
    }

    fn antigravity_extra_env(&self) -> Vec<(&'static str, String)> {
        self.antigravity_auth
            .read()
            .unwrap()
            .as_ref()
            .map(|auth| auth.env_vars())
            .unwrap_or_default()
    }

    pub async fn read(&self, provider: &str) -> SubscriptionUsageReport {
        let agy_env = (provider == "antigravity").then(|| self.antigravity_extra_env());
        self.read_with(provider, async {
            match provider {
                "claude" => claude().await,
                "antigravity" => antigravity(agy_env.as_deref().unwrap_or(&[])).await,
                "codex" => codex()
                    .await
                    .map(RefreshResult::Available)
                    .unwrap_or(RefreshResult::Unavailable),
                "grok" => grok()
                    .await
                    .map(RefreshResult::Available)
                    .unwrap_or(RefreshResult::Unavailable),
                _ => RefreshResult::Unavailable,
            }
        })
        .await
    }

    /// Merges a harness-reported update (sparse: absent windows are unchanged)
    /// into the newest known report. Returns whether anything changed.
    pub fn observe(&self, provider: &str, update: &Value) -> bool {
        let now = Instant::now();
        let previous = self.latest(provider, now);
        let Some(merged) = merge_windows(previous.as_ref(), update) else {
            return false;
        };
        let changed = previous.as_ref().map(|p| &p["windows"]) != Some(&merged["windows"]);
        self.observed
            .lock()
            .unwrap()
            .insert(provider.into(), (now, merged));
        changed
    }

    fn latest(&self, provider: &str, now: Instant) -> Option<Value> {
        let observed = self.observed.lock().unwrap().get(provider).cloned();
        let cached = self
            .cache
            .try_lock()
            .ok()
            .and_then(|cache| cache.get(provider).and_then(|e| e.success.clone()));
        [observed, cached]
            .into_iter()
            .flatten()
            .filter(|(at, _)| now.duration_since(*at) < MAX_STALE_AGE)
            .max_by_key(|(at, _)| *at)
            .map(|(_, value)| value)
    }

    /// When the used-up allowance comes back: every window that is full must
    /// reset before work can go on.
    pub(crate) fn exhausted_until(&self, provider: &str) -> Option<String> {
        let usage = self.latest(provider, Instant::now())?;
        let now = Utc::now();
        usage["windows"]
            .as_array()?
            .iter()
            .filter(|w| w["usedPercent"].as_f64().is_some_and(|used| used >= 99.5))
            .filter_map(|w| DateTime::parse_from_rfc3339(w["resetsAt"].as_str()?).ok())
            .map(|at| at.to_utc())
            .filter(|at| *at > now)
            .max()
            .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
    }

    /// A fresh harness observation wins over an older account read, including
    /// a definitive "unavailable" from the device's own login: the harness
    /// reports the account it actually runs on.
    fn prefer_observed(
        &self,
        provider: &str,
        entry: &CacheEntry,
        report: SubscriptionUsageReport,
        now: Instant,
    ) -> SubscriptionUsageReport {
        let observed = self.observed.lock().unwrap().get(provider).cloned();
        let Some((at, value)) = observed.filter(|(at, _)| now.duration_since(*at) < MAX_STALE_AGE)
        else {
            return report;
        };
        if entry.success.as_ref().is_some_and(|(read, _)| *read >= at) {
            return report;
        }
        let mut value = value;
        value["stale"] = json!(false);
        SubscriptionUsageReport {
            usage: Some(value),
            unavailable: false,
        }
    }

    async fn read_with(
        &self,
        provider: &str,
        fetch: impl std::future::Future<Output = RefreshResult>,
    ) -> SubscriptionUsageReport {
        // All threads in this Supervisor share the provider cache. Serialize misses so
        // concurrent viewers cannot create a burst of upstream OAuth requests.
        let mut cache = self.cache.lock().await;
        let now = Instant::now();
        if let Some(entry) = cache.get(provider) {
            if now < entry.refresh_at {
                let report = SubscriptionUsageReport {
                    usage: entry.value(now),
                    unavailable: entry.unavailable,
                };
                return self.prefer_observed(provider, entry, report, now);
            }
        }
        let result = tokio::time::timeout(Duration::from_secs(12), fetch)
            .await
            .unwrap_or(RefreshResult::TemporaryFailure(None));
        let now = Instant::now();
        let entry = cache
            .entry(provider.into())
            .or_insert_with(|| CacheEntry::new(now));
        let usage = entry.update(result, now);
        let report = SubscriptionUsageReport {
            usage,
            unavailable: entry.unavailable,
        };
        self.prefer_observed(provider, entry, report, now)
    }
}

fn merge_windows(previous: Option<&Value>, update: &Value) -> Option<Value> {
    let fresh = update["windows"].as_array().filter(|w| !w.is_empty())?;
    let mut windows = fresh.clone();
    let now = Utc::now();
    for old in previous
        .and_then(|p| p["windows"].as_array())
        .into_iter()
        .flatten()
    {
        let kept = !windows.iter().any(|w| w["id"] == old["id"])
            && old["resetsAt"]
                .as_str()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .is_some_and(|t| t > now);
        if kept {
            windows.push(old.clone());
        }
    }
    windows.sort_by_key(|w| w["durationMinutes"].as_i64().unwrap_or(i64::MAX));
    let mut merged = update.clone();
    merged["windows"] = json!(windows);
    Some(merged)
}

/// A Codex `RateLimitSnapshot` from app-server `account/rateLimits/updated`.
/// Only the account's own `codex` limit feeds the badge; per-model aliases do not.
pub(crate) fn codex_rate_update(snapshot: &Value) -> Option<Value> {
    if !snapshot["limitId"].is_null() && snapshot["limitId"] != "codex" {
        return None;
    }
    parse_codex(&json!({ "rateLimits": snapshot }))
}

/// The same snapshot as Codex records it in a rollout's `token_count` event.
pub(crate) fn codex_rollout_rate_limits(rate_limits: &Value) -> Option<Value> {
    let window = |w: &Value| {
        (!w.is_null()).then(|| {
            json!({"usedPercent": w["used_percent"], "windowDurationMins": w["window_minutes"], "resetsAt": w["resets_at"]})
        })
    };
    codex_rate_update(&json!({
        "limitId": rate_limits["limit_id"],
        "primary": window(&rate_limits["primary"]),
        "secondary": window(&rate_limits["secondary"]),
    }))
}

/// A Claude Code SDK `rate_limit_event` (`rate_limit_info`), the allowance the
/// running CLI just received from the API. Its utilization is a fraction; the
/// OAuth usage read reports percent. Only the 5h and 7d windows feed the badge.
pub(crate) fn claude_rate_update(info: &Value) -> Option<Value> {
    let windows: Vec<Value> = [("five_hour", 300), ("seven_day", 10080)]
        .into_iter()
        .filter_map(|(id, minutes)| {
            let (used, resets) = match info["unifiedWindows"].get(id) {
                Some(w) => (&w["utilization"], &w["resetsAt"]),
                None if info["rateLimitType"] == id => (&info["utilization"], &info["resetsAt"]),
                None => return None,
            };
            let percent = json!(used.as_f64()? * 100.0);
            window(id, minutes, &percent, resets)
        })
        .collect();
    report("claude", windows)
}

/// One turn's announcements: a harness can report the same allowance through
/// more than one source (app-server push and rollout record).
#[derive(Default)]
pub(crate) struct Announcer {
    last: Option<Value>,
}

impl Announcer {
    pub(crate) fn announce(
        &mut self,
        bus: &crate::actor::EventBus,
        thread_id: &str,
        provider: &str,
        usage: Value,
        hidden: bool,
    ) {
        let windows = usage["windows"].clone();
        if self.last.as_ref() == Some(&windows) {
            return;
        }
        self.last = Some(windows);
        announce(bus, thread_id, provider, usage, hidden);
    }
}

/// Tells the owner's viewers that the harness reported fresher allowance. The
/// event carries no account data: viewers re-read the owner-only usage route.
pub(crate) fn announce(
    bus: &crate::actor::EventBus,
    thread_id: &str,
    provider: &str,
    usage: Value,
    hidden: bool,
) {
    if hidden {
        return;
    }
    bus.emit(pockymoe_protocol::ThreadEventEnvelope {
        event_type: pockymoe_protocol::ThreadEventType::RuntimeSubscriptionUpdated,
        thread_id: thread_id.into(),
        timestamp: pockymoe_protocol::now_rfc3339(),
        payload: json!({ "provider": provider, "usage": usage }),
    });
}

fn report(provider: &str, windows: Vec<Value>) -> Option<Value> {
    if windows.is_empty() {
        return None;
    }
    Some(
        json!({"provider":provider,"authKind":"subscription","observedAt":Utc::now().to_rfc3339(),"stale":false,"windows":windows}),
    )
}
fn reset(value: &Value) -> Option<String> {
    value
        .as_i64()
        .and_then(|s| DateTime::<Utc>::from_timestamp(s, 0))
        .or_else(|| {
            value.as_str().and_then(|s| {
                DateTime::parse_from_rfc3339(s)
                    .ok()
                    .map(|d| d.with_timezone(&Utc))
            })
        })
        .map(|d| d.to_rfc3339())
}
fn window_label(minutes: i64) -> String {
    if minutes % 1440 == 0 {
        format!("{}d", minutes / 1440)
    } else if minutes % 60 == 0 {
        format!("{}h", minutes / 60)
    } else {
        format!("{}m", minutes)
    }
}
fn window(id: &str, minutes: i64, used: &Value, resets: &Value) -> Option<Value> {
    let used = used.as_f64().filter(|v| v.is_finite() && *v >= 0.0)?;
    let resets = reset(resets)?;
    if DateTime::parse_from_rfc3339(&resets).ok()? <= Utc::now() {
        return None;
    }
    let label = window_label(minutes);
    Some(
        json!({"id":id,"durationMinutes":minutes,"label":label,"usedPercent":used.min(100.0),"resetsAt":resets}),
    )
}
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}
fn has_env(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
}

async fn codex() -> Option<Value> {
    let command = format!(
        "{} app-server",
        std::env::var("CODEX_COMMAND").unwrap_or_else(|_| "codex".into())
    );
    let (process, _, _) = AcpProcess::spawn(&command, home()?.to_str()?, &[])
        .await
        .ok()?;
    process
        .request(
            "initialize",
            json!({"clientInfo":{"name":"pockymoe-usage","version":"1"},"capabilities":{}}),
        )
        .await
        .ok()?;
    process.notify("initialized", json!({})).await.ok()?;
    let account = process
        .request("account/read", json!({"refreshToken":false}))
        .await
        .ok()?;
    if account["requiresOpenaiAuth"] == false
        || !matches!(
            account.pointer("/account/type").and_then(Value::as_str),
            Some("chatgpt" | "chatgptAuthTokens")
        )
    {
        return None;
    }
    let data = process
        .request("account/rateLimits/read", json!({}))
        .await
        .ok()?;
    parse_codex(&data)
}
pub(crate) fn parse_codex(data: &Value) -> Option<Value> {
    let rates = data
        .pointer("/rateLimitsByLimitId/codex")
        .or_else(|| data.get("rateLimits"))?;
    let windows = ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let value = &rates[*key];
            let minutes = value["windowDurationMins"].as_i64().filter(|v| *v > 0)?;
            window(key, minutes, &value["usedPercent"], &value["resetsAt"])
        })
        .collect();
    report("codex", windows)
}

async fn grok() -> Option<Value> {
    if has_env("XAI_API_KEY") || has_env("GROK_API_KEY") {
        return None;
    }
    let command = format!(
        "{} agent stdio",
        std::env::var("GROK_COMMAND").unwrap_or_else(|_| "grok".into())
    );
    let (process, _, _) = AcpProcess::spawn(&command, home()?.to_str()?, &[])
        .await
        .ok()?;
    process.request("initialize",json!({"protocolVersion":1,"clientCapabilities":{},"clientInfo":{"name":"pockymoe-usage","version":"1"}})).await.ok()?;
    let data = process.request("_x.ai/billing", json!({})).await.ok()?;
    parse_grok(&data)
}
pub(crate) fn parse_grok(data: &Value) -> Option<Value> {
    let tier = data["subscription_tier"].as_str()?;
    if tier.is_empty() || tier.eq_ignore_ascii_case("none") {
        return None;
    }
    let config = &data["config"];
    let minutes = match config
        .pointer("/currentPeriod/type")
        .and_then(Value::as_str)?
    {
        "USAGE_PERIOD_TYPE_WEEKLY" => 10080,
        "USAGE_PERIOD_TYPE_DAILY" => 1440,
        _ => return None,
    };
    report(
        "grok",
        vec![window(
            "subscription",
            minutes,
            &config["creditUsagePercent"],
            &config["currentPeriod"]["end"],
        )?],
    )
}

async fn claude_token() -> Result<Option<String>, ()> {
    // API-key sessions should not show the local OAuth account's allowance.
    if has_env("ANTHROPIC_API_KEY")
        || has_env("ANTHROPIC_AUTH_TOKEN")
        || has_env("CLAUDE_CODE_USE_BEDROCK")
        || has_env("CLAUDE_CODE_USE_VERTEX")
    {
        return Ok(None);
    }
    let parsed =
        parse_spawn_command(&std::env::var("CLAUDE_COMMAND").unwrap_or_else(|_| "claude".into()))
            .map_err(|_| ())?;
    let mut command = tokio::process::Command::new(parsed.program);
    crate::child_process::hide_tokio(&mut command);
    let status = command
        .args(parsed.args)
        .args(["auth", "status", "--json"])
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| ())?;
    if !status.status.success() {
        return Err(());
    }
    let status: Value = serde_json::from_slice(&status.stdout).map_err(|_| ())?;
    if status["loggedIn"] != true
        || !matches!(status["authMethod"].as_str(), Some("claude.ai" | "oauth"))
    {
        return Ok(None);
    }
    let Some(home) = home() else {
        return Ok(None);
    };
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or(home.join(".claude"));
    let token = if let Ok(token) = std::env::var("CLAUDE_CODE_OAUTH_TOKEN") {
        token
    } else {
        let credentials = tokio::fs::read(config.join(".credentials.json")).await.ok();
        #[cfg(target_os = "macos")]
        let credentials = if credentials.is_none() && !has_env("CLAUDE_CONFIG_DIR") {
            let mut cmd = tokio::process::Command::new("security");
            cmd.args([
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ])
            .kill_on_drop(true)
            .output()
            .await
            .ok()
            .filter(|o| o.status.success())
            .map(|o| o.stdout)
        } else {
            credentials
        };
        let Some(credentials) = credentials else {
            return Ok(None);
        };
        let value: Value = serde_json::from_slice(&credentials).map_err(|_| ())?;
        let Some(token) = value
            .pointer("/claudeAiOauth/accessToken")
            .and_then(Value::as_str)
        else {
            return Ok(None);
        };
        token.to_string()
    };
    if token.is_empty() {
        return Ok(None);
    }
    Ok(Some(token))
}

async fn claude() -> RefreshResult {
    let token = match claude_token().await {
        Ok(Some(token)) => token,
        Ok(None) => return RefreshResult::Unavailable,
        Err(()) => return RefreshResult::TemporaryFailure(None),
    };
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    else {
        return RefreshResult::TemporaryFailure(None);
    };
    let Ok(response) = client
        .get("https://api.anthropic.com/api/oauth/usage")
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
        .await
    else {
        return RefreshResult::TemporaryFailure(None);
    };
    if matches!(response.status().as_u16(), 401 | 403) {
        return RefreshResult::Unavailable;
    }
    if !response.status().is_success() {
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok())
            // Bound an untrusted header to a day; still honor server delays over our backoff.
            .map(|seconds| Duration::from_secs(seconds.min(86400)));
        return RefreshResult::TemporaryFailure(retry_after);
    }
    match response
        .json::<Value>()
        .await
        .ok()
        .as_ref()
        .and_then(parse_claude)
    {
        Some(value) => RefreshResult::Available(value),
        None => RefreshResult::TemporaryFailure(None),
    }
}
pub(crate) fn parse_claude(data: &Value) -> Option<Value> {
    let windows = [("five_hour", 300), ("seven_day", 10080)]
        .into_iter()
        .filter_map(|(id, mins)| {
            window(
                id,
                mins,
                data[id]
                    .get("utilization")
                    .or_else(|| data[id].get("used_percentage"))
                    .unwrap_or(&Value::Null),
                &data[id]["resets_at"],
            )
        })
        .collect();
    report("claude", windows)
}

fn is_antigravity_auth_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("authentication required")
        || lower.contains("waiting for authentication")
        || lower.contains("please visit the url to log in")
        || lower.contains("not signed in")
        || lower.contains("not logged in")
        || lower.contains("login required")
        || lower.contains("authentication failed")
}

async fn antigravity(extra_env: &[(&'static str, String)]) -> RefreshResult {
    let base = crate::acp::builtin_agents(None)
        .into_iter()
        .find(|def| def.id == "antigravity")
        .map(|def| def.base_command)
        .unwrap_or_else(|| "agy".into());
    let Ok(program) = crate::management::resolve(&base) else {
        return RefreshResult::Unavailable;
    };
    let mut args = shell_words::split(&base)
        .ok()
        .map(|parts| parts.into_iter().skip(1).collect::<Vec<_>>())
        .unwrap_or_default();
    args.extend(["-p", "/usage", "--output-format", "json"].map(String::from));
    run_antigravity_command(&program, &args, extra_env, ANTIGRAVITY_TIMEOUT).await
}

async fn run_antigravity_command(
    program: &Path,
    args: &[String],
    extra_env: &[(&'static str, String)],
    timeout: Duration,
) -> RefreshResult {
    let mut command = tokio::process::Command::new(program);
    crate::child_process::hide_tokio(&mut command);
    for key in crate::child_process::supervisor_secret_env() {
        command.env_remove(key);
    }
    command
        .env("PATH", crate::acp::child_path())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in extra_env {
        command.env(key, value);
    }
    if let Some(dir) = home() {
        command.current_dir(dir);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return RefreshResult::Unavailable;
        }
        Err(_) => return RefreshResult::TemporaryFailure(None),
    };
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    enum RunOutcome {
        Exited(std::process::ExitStatus, Vec<u8>, String),
        AuthRequired,
        IoError,
    }

    let outcome = tokio::time::timeout(timeout, async {
        // When signed out, `agy -p /usage` prints an auth URL on stderr and blocks
        // for 60s waiting for OAuth. Watch stderr so we detect that immediately.
        let stderr_task = async {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            if let Some(mut err) = stderr_pipe {
                loop {
                    match err.read(&mut chunk).await {
                        Ok(0) => break,
                        Ok(n) => {
                            let remain = (16 * 1024usize).saturating_sub(buf.len());
                            buf.extend_from_slice(&chunk[..n.min(remain)]);
                            if is_antigravity_auth_error(&String::from_utf8_lossy(&buf)) {
                                return Err(());
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            Ok(String::from_utf8_lossy(&buf).into_owned())
        };
        let wait_all = async {
            let stdout_task = async {
                let mut buf = Vec::new();
                if let Some(out) = stdout_pipe {
                    let _ = out.take(1024 * 1024).read_to_end(&mut buf).await;
                }
                buf
            };
            tokio::join!(stdout_task, child.wait())
        };
        tokio::pin!(stderr_task);
        tokio::pin!(wait_all);
        let mut stderr_done: Option<String> = None;
        let mut exit_done: Option<(Vec<u8>, std::io::Result<std::process::ExitStatus>)> = None;
        loop {
            tokio::select! {
                res = &mut stderr_task, if stderr_done.is_none() => {
                    match res {
                        Ok(text) => stderr_done = Some(text),
                        Err(()) => return RunOutcome::AuthRequired,
                    }
                }
                res = &mut wait_all, if exit_done.is_none() => {
                    exit_done = Some(res);
                }
            }
            if let (Some(stderr_text), Some((stdout, status))) = (&stderr_done, &exit_done) {
                return match status {
                    Ok(exit) => RunOutcome::Exited(*exit, stdout.clone(), stderr_text.clone()),
                    Err(_) => RunOutcome::IoError,
                };
            }
        }
    })
    .await;

    match outcome {
        Ok(RunOutcome::AuthRequired) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            RefreshResult::Unavailable
        }
        Err(_) | Ok(RunOutcome::IoError) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            RefreshResult::TemporaryFailure(None)
        }
        Ok(RunOutcome::Exited(status, stdout, stderr)) => {
            if is_antigravity_auth_error(&stderr) {
                return RefreshResult::Unavailable;
            }
            let Ok(data) = serde_json::from_slice::<Value>(&stdout) else {
                return RefreshResult::TemporaryFailure(None);
            };
            if data["error"]
                .as_str()
                .is_some_and(is_antigravity_auth_error)
            {
                return RefreshResult::Unavailable;
            }
            if !status.success() {
                return RefreshResult::TemporaryFailure(None);
            }
            match data["status"].as_str() {
                Some("SUCCESS") => match parse_antigravity(&data) {
                    Some(report) => RefreshResult::Available(report),
                    None => RefreshResult::Unavailable,
                },
                _ => RefreshResult::TemporaryFailure(None),
            }
        }
    }
}

fn parse_antigravity_window(raw: &str) -> Option<i64> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "weekly" => Some(7 * 1440),
        "daily" => Some(1440),
        _ => {
            if let Some(num) = lower.strip_suffix('h') {
                num.parse::<i64>()
                    .ok()
                    .filter(|v| *v > 0)
                    .and_then(|v| v.checked_mul(60))
            } else if let Some(num) = lower.strip_suffix('d') {
                num.parse::<i64>()
                    .ok()
                    .filter(|v| *v > 0)
                    .and_then(|v| v.checked_mul(1440))
            } else if let Some(num) = lower.strip_suffix('m') {
                num.parse::<i64>().ok().filter(|v| *v > 0)
            } else {
                None
            }
        }
    }
}

fn bucket_group_id(bucket_id: &str) -> &str {
    bucket_id
        .rsplit_once('-')
        .map(|(prefix, _)| prefix)
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or(bucket_id)
}

fn parse_antigravity_group_models(description: &str) -> Vec<String> {
    const PREFIX: &str = "models within this group:";
    let lower = description.to_ascii_lowercase();
    let Some(pos) = lower.find(PREFIX) else {
        return Vec::new();
    };
    let start = pos + PREFIX.len();
    if !description.is_char_boundary(start) {
        return Vec::new();
    }
    let rest = description[start..].lines().next().unwrap_or_default();
    rest.split(',')
        .map(|item| item.trim().trim_end_matches('.').trim())
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn parse_antigravity(data: &Value) -> Option<Value> {
    parse_antigravity_at(data, Utc::now())
}

fn parse_antigravity_at(data: &Value, now: DateTime<Utc>) -> Option<Value> {
    if data["status"].as_str() != Some("SUCCESS") {
        return None;
    }
    if data.pointer("/command/name").and_then(Value::as_str) != Some("usage") {
        return None;
    }
    let raw_groups = data
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .filter(|groups| !groups.is_empty())?;
    let mut windows = Vec::new();
    let mut groups = Vec::new();
    for group in raw_groups {
        let Some(label) = group["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(raw_buckets) = group["buckets"].as_array() else {
            continue;
        };
        let mut group_windows: Vec<Value> = raw_buckets
            .iter()
            .filter_map(|bucket| {
                let id = bucket["id"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())?;
                let minutes = parse_antigravity_window(bucket["window"].as_str()?)?;
                let remaining = bucket["remaining_fraction"]
                    .as_f64()
                    .filter(|v| v.is_finite())?;
                let used = ((1.0 - remaining) * 100.0).clamp(0.0, 100.0);
                let resets_at = reset(&bucket["reset_time"]).filter(|ts| {
                    DateTime::parse_from_rfc3339(ts)
                        .ok()
                        .is_some_and(|dt| dt > now)
                });
                let group_id = bucket_group_id(id);
                Some(json!({
                    "id": id,
                    "durationMinutes": minutes,
                    "label": window_label(minutes),
                    "usedPercent": used,
                    "resetsAt": resets_at,
                    "group": group_id,
                    "groupLabel": label,
                }))
            })
            .collect();
        if group_windows.is_empty() {
            continue;
        }
        // Within a group, short window first (5h, then 7d), like Codex primary/secondary.
        group_windows.sort_by_key(|w| w["durationMinutes"].as_i64().unwrap_or(i64::MAX));
        let group_id = group_windows[0]["group"]
            .as_str()
            .unwrap_or(label)
            .to_string();
        let models =
            parse_antigravity_group_models(group["description"].as_str().unwrap_or_default());
        groups.push(json!({
            "id": group_id,
            "label": label,
            "models": models,
        }));
        windows.extend(group_windows);
    }
    if windows.is_empty() {
        return None;
    }
    Some(json!({
        "provider": "antigravity",
        "authKind": "subscription",
        "observedAt": now.to_rfc3339(),
        "stale": false,
        "windows": windows,
        "groups": groups,
    }))
}

#[cfg(test)]
mod claude_rate_tests {
    use super::*;

    #[test]
    fn sdk_rate_limit_events_become_allowance_windows() {
        let soon = Utc::now().timestamp() + 3600;
        let update = claude_rate_update(
            &json!({"status":"allowed","rateLimitType":"seven_day","resetsAt":soon,
            "unifiedWindows":{"seven_day":{"utilization":0.04,"resetsAt":soon,"status":"allowed"},
                "five_hour":{"utilization":0.5,"resetsAt":soon}}}),
        )
        .unwrap();
        let windows = update["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["id"], "five_hour");
        assert_eq!(windows[0]["usedPercent"], 50.0);
        assert_eq!(windows[1]["usedPercent"], 4.0);
        let single = claude_rate_update(
            &json!({"rateLimitType":"five_hour","utilization":0.2,"resetsAt":soon}),
        )
        .unwrap();
        assert_eq!(single["windows"][0]["label"], "5h");
        assert!(claude_rate_update(&json!({"status":"allowed"})).is_none());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn usage() -> Value {
        json!({"observedAt":"2026-10-02T12:00:00Z","stale":false,"windows":[{"label":"5h"}]})
    }

    #[test]
    fn success_is_cached_for_five_minutes() {
        let now = Instant::now();
        let mut entry = CacheEntry::new(now);
        assert_eq!(
            entry.update(RefreshResult::Available(usage()), now),
            Some(usage())
        );
        assert_eq!(entry.refresh_at, now + REFRESH_INTERVAL);
        assert_eq!(entry.value(now + Duration::from_secs(299)), Some(usage()));
    }

    #[test]
    fn transient_failures_keep_observation_and_back_off_even_with_retry_after_zero() {
        let now = Instant::now();
        let mut entry = CacheEntry::new(now);
        entry.update(RefreshResult::Available(usage()), now);
        let mut at = now + REFRESH_INTERVAL;
        for minutes in [5, 10, 20, 30, 30] {
            let cached = entry.update(RefreshResult::TemporaryFailure(Some(Duration::ZERO)), at);
            if at.duration_since(now) < MAX_STALE_AGE {
                let cached = cached.unwrap();
                assert_eq!(cached["stale"], true);
                assert_eq!(cached["observedAt"], usage()["observedAt"]);
            } else {
                assert!(cached.is_none());
            }
            assert_eq!(entry.refresh_at, at + Duration::from_secs(minutes * 60));
            assert!(!entry.unavailable);
            at = entry.refresh_at;
        }
        assert!(entry.value(now + MAX_STALE_AGE).is_none());
        assert_eq!(
            entry.update(RefreshResult::Available(usage()), at),
            Some(usage())
        );
        assert_eq!(entry.refresh_at, at + REFRESH_INTERVAL);
    }

    #[test]
    fn rejected_or_missing_auth_clears_old_account_data() {
        let now = Instant::now();
        let mut entry = CacheEntry::new(now);
        entry.update(RefreshResult::Available(usage()), now);
        assert!(entry
            .update(RefreshResult::Unavailable, now + REFRESH_INTERVAL)
            .is_none());
        assert!(entry.unavailable);
        assert!(entry.success.is_none());
    }

    #[test]
    fn negative_cache_and_server_retry_after_are_respected() {
        let now = Instant::now();
        let mut entry = CacheEntry::new(now);
        assert!(entry
            .update(
                RefreshResult::TemporaryFailure(Some(Duration::from_secs(1200))),
                now
            )
            .is_none());
        assert_eq!(entry.refresh_at, now + Duration::from_secs(1200));
        assert!(!entry.unavailable);
    }

    fn windows(report: &Value) -> Vec<(String, f64)> {
        report["windows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                (
                    w["id"].as_str().unwrap().into(),
                    w["usedPercent"].as_f64().unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn codex_pushes_and_rollout_records_parse_to_the_account_read_shape() {
        let future = 4102444800i64;
        let read = parse_codex(&json!({"rateLimits":{"primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":future},"secondary":{"usedPercent":40,"windowDurationMins":10080,"resetsAt":future}}})).unwrap();
        let push = codex_rate_update(&json!({"limitId":"codex","primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":future},"secondary":{"usedPercent":40,"windowDurationMins":10080,"resetsAt":future}})).unwrap();
        let rollout = codex_rollout_rate_limits(&json!({"limit_id":"codex","primary":{"used_percent":12.0,"window_minutes":300,"resets_at":future},"secondary":{"used_percent":40.0,"window_minutes":10080,"resets_at":future},"credits":null,"plan_type":"pro"})).unwrap();
        for report in [&push, &rollout] {
            assert_eq!(report["windows"], read["windows"]);
            assert_eq!(report["authKind"], "subscription");
        }
        assert!(codex_rate_update(&json!({"limitId":"codex_bengalfox","primary":{"usedPercent":1,"windowDurationMins":300,"resetsAt":future}})).is_none());
        // An API-key provider records an empty snapshot: nothing to show.
        assert!(codex_rollout_rate_limits(
            &json!({"limit_id":"codex","primary":null,"secondary":null})
        )
        .is_none());
        assert!(codex_rollout_rate_limits(&Value::Null).is_none());
    }

    #[tokio::test]
    async fn harness_observations_merge_sparsely_and_win_over_older_account_reads() {
        let future = 4102444800i64;
        let cache = SubscriptionUsage::default();
        let five = |used: i64| {
            codex_rate_update(
                &json!({"primary":{"usedPercent":used,"windowDurationMins":300,"resetsAt":future}}),
            )
            .unwrap()
        };
        let week = |used: i64| {
            codex_rate_update(&json!({"secondary":{"usedPercent":used,"windowDurationMins":10080,"resetsAt":future}})).unwrap()
        };
        // The device's own login is an API key: the account read is unavailable.
        let report = cache
            .read_with("codex", async { RefreshResult::Unavailable })
            .await;
        assert!(report.unavailable && report.usage.is_none());
        assert!(cache.observe("codex", &five(10)));
        assert!(cache.observe("codex", &week(30)));
        assert!(!cache.observe("codex", &week(30)));
        let report = cache.read_with("codex", async { unreachable!() }).await;
        assert!(!report.unavailable);
        assert_eq!(
            windows(report.usage.as_ref().unwrap()),
            vec![("primary".into(), 10.0), ("secondary".into(), 30.0)]
        );
        assert_eq!(report.usage.unwrap()["stale"], false);
        assert!(!cache.observe("claude", &json!({"windows":[]})));
        // A later account read replaces an older observation.
        let fresh = SubscriptionUsage::default();
        fresh.observe("codex", &five(10));
        let read = fresh
            .read_with("codex", async { RefreshResult::Available(five(55)) })
            .await;
        assert_eq!(
            windows(read.usage.as_ref().unwrap()),
            vec![("primary".into(), 55.0)]
        );
        fresh.observe("codex", &week(20));
        let merged = fresh.read_with("codex", async { unreachable!() }).await;
        assert_eq!(
            windows(merged.usage.as_ref().unwrap()),
            vec![("primary".into(), 55.0), ("secondary".into(), 20.0)]
        );
    }

    #[tokio::test]
    async fn concurrent_threads_share_one_upstream_request_and_providers_are_isolated() {
        let cache = SubscriptionUsage::default();
        let calls = AtomicUsize::new(0);
        let fetch = || async {
            calls.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            RefreshResult::Available(usage())
        };
        let (first, second) = tokio::join!(
            cache.read_with("claude", fetch()),
            cache.read_with("claude", fetch())
        );
        assert_eq!(first.usage, second.usage);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        cache.read_with("codex", fetch()).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

#[cfg(test)]
mod antigravity_tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"Gemini Models\tWeekly Limit Remaining\t100%\t2026-12-06T22:42:26Z\nGemini Models\tFive Hour Limit Remaining\t99%\t2026-11-30T03:42:26Z\nClaude and GPT models\tWeekly Limit Remaining\t100%\t1970-01-01T00:00:00Z\nClaude and GPT models\tFive Hour Limit Remaining\t100%\t1970-01-01T00:00:00Z\n","duration_seconds":0,"num_turns":0,"usage":{"input_tokens":0,"output_tokens":0,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":0},"command":{"name":"usage","data":{"description":"Within each group, models share a weekly limit and a 5-hour limit.","groups":[{"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Argon, Gemini 4 Hydrogen, Orchestrator (Neon), Orchestrator (Carbon), Orchestrator (Argon), Gemini 3.8 Flash","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","description":"You have used some of your weekly limit, it will fully refresh in 6 days, 23 hours.","window":"weekly","remaining_fraction":0.9969037771224976,"reset_time":"2026-12-06T22:42:26Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","description":"You have used some of your 5-hour limit, it will fully refresh in 4 hours, 46 minutes.","window":"5h","remaining_fraction":0.9883599877357483,"reset_time":"2026-11-30T03:42:26Z"}]},{"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5, GPT-OSS 120B","buckets":[{"id":"3p-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},{"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;

    #[test]
    fn parses_real_antigravity_sample_with_groups_order_and_unused_buckets() {
        let sample: Value = serde_json::from_str(SAMPLE_JSON).unwrap();
        let now = DateTime::parse_from_rfc3339("2026-11-29T23:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let parsed = parse_antigravity_at(&sample, now).unwrap();
        assert_eq!(parsed["provider"], "antigravity");
        assert_eq!(parsed["authKind"], "subscription");
        assert_eq!(parsed["stale"], false);
        assert_eq!(parsed["observedAt"], "2026-11-29T23:00:00+00:00");

        let groups = parsed["groups"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["id"], "gemini");
        assert_eq!(groups[0]["label"], "Gemini Models");
        assert_eq!(
            groups[0]["models"],
            json!([
                "Gemini 4 Neon",
                "Gemini 4 Carbon",
                "Gemini 4 Argon",
                "Gemini 4 Hydrogen",
                "Orchestrator (Neon)",
                "Orchestrator (Carbon)",
                "Orchestrator (Argon)",
                "Gemini 3.8 Flash"
            ])
        );
        assert_eq!(groups[1]["id"], "3p");
        assert_eq!(groups[1]["label"], "Claude and GPT models");
        assert_eq!(
            groups[1]["models"],
            json!(["Claude Opus 5.5", "Claude Sonnet 5.5", "GPT-OSS 120B"])
        );

        let windows = parsed["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 4);
        // Short window first within each group.
        assert_eq!(windows[0]["id"], "gemini-5h");
        assert_eq!(windows[0]["durationMinutes"], 300);
        assert_eq!(windows[0]["label"], "5h");
        assert_eq!(windows[0]["group"], "gemini");
        assert_eq!(windows[0]["groupLabel"], "Gemini Models");
        assert!((windows[0]["usedPercent"].as_f64().unwrap() - 1.16400122642517).abs() < 1e-6);
        assert_eq!(windows[0]["resetsAt"], "2026-11-30T03:42:26+00:00");

        assert_eq!(windows[1]["id"], "gemini-weekly");
        assert_eq!(windows[1]["durationMinutes"], 10080);
        assert_eq!(windows[1]["label"], "7d");
        assert_eq!(windows[1]["resetsAt"], "2026-12-06T22:42:26+00:00");

        // Unused buckets (epoch reset) are kept with resetsAt: null and usedPercent: 0.
        assert_eq!(windows[2]["id"], "3p-5h");
        assert_eq!(windows[2]["group"], "3p");
        assert_eq!(windows[2]["groupLabel"], "Claude and GPT models");
        assert_eq!(windows[2]["usedPercent"], 0.0);
        assert_eq!(windows[2]["resetsAt"], Value::Null);

        assert_eq!(windows[3]["id"], "3p-weekly");
        assert_eq!(windows[3]["usedPercent"], 0.0);
        assert_eq!(windows[3]["resetsAt"], Value::Null);
    }

    #[test]
    fn parse_antigravity_handles_edge_cases() {
        let future = (Utc::now() + chrono::Duration::hours(3)).to_rfc3339();
        let data = json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Custom",
                            "description": "No model list sentence here.",
                            "buckets": [
                                {"id": "custom-daily", "window": "daily", "remaining_fraction": 0.0, "reset_time": future},
                                {"id": "custom-90m", "window": "90m", "remaining_fraction": -0.2, "reset_time": future},
                                {"id": "custom-2d", "window": "2d", "remaining_fraction": 1.5, "reset_time": "1970-01-01T00:00:00Z"},
                                {"id": "custom-unknown", "window": "monthly", "remaining_fraction": 0.5, "reset_time": future},
                                {"id": "custom-utf8", "window": "5小", "remaining_fraction": 0.5, "reset_time": future}
                            ]
                        }
                    ]
                }
            }
        });
        let parsed = parse_antigravity(&data).unwrap();
        let windows = parsed["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0]["id"], "custom-90m");
        assert_eq!(windows[0]["durationMinutes"], 90);
        assert_eq!(windows[0]["label"], "90m");
        assert_eq!(windows[0]["usedPercent"], 100.0);

        assert_eq!(windows[1]["id"], "custom-daily");
        assert_eq!(windows[1]["durationMinutes"], 1440);
        assert_eq!(windows[1]["label"], "1d");
        assert_eq!(windows[1]["usedPercent"], 100.0);

        assert_eq!(windows[2]["id"], "custom-2d");
        assert_eq!(windows[2]["durationMinutes"], 2880);
        assert_eq!(windows[2]["label"], "2d");
        assert_eq!(windows[2]["usedPercent"], 0.0);
        assert_eq!(windows[2]["resetsAt"], Value::Null);

        assert_eq!(parsed["groups"][0]["models"], json!([]));

        // Non-SUCCESS, wrong command name, or empty groups return None.
        assert!(parse_antigravity(&json!({
            "status": "ERROR",
            "command": {"name": "usage", "data": {"groups": [{"name": "G", "buckets": [{"id": "g-5h", "window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"}]}]}}
        }))
        .is_none());
        assert!(parse_antigravity(&json!({
            "status": "SUCCESS",
            "command": {"name": "status", "data": {"groups": []}}
        }))
        .is_none());
        assert!(parse_antigravity(&json!({
            "status": "SUCCESS",
            "command": {"name": "usage", "data": {"groups": []}}
        }))
        .is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn run_antigravity_command_classifies_auth_empty_crash_invalid_and_timeout() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let make_script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };

        // Signed-out CLI prints auth prompt on stderr and waits 60s; we detect and kill quickly.
        let signed_out = make_script(
            "signed_out.sh",
            "echo 'Authentication required. Please visit the URL to log in:' >&2\nsleep 30",
        );
        let started = Instant::now();
        assert!(matches!(
            run_antigravity_command(&signed_out, &[], &[], Duration::from_secs(5)).await,
            RefreshResult::Unavailable
        ));
        assert!(started.elapsed() < Duration::from_secs(2));

        // Empty groups -> Unavailable.
        let empty = make_script(
            "empty.sh",
            r#"printf '%s' '{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[]}}}'"#,
        );
        assert!(matches!(
            run_antigravity_command(&empty, &[], &[], Duration::from_secs(5)).await,
            RefreshResult::Unavailable
        ));

        // Unparseable output -> TemporaryFailure.
        let bad_json = make_script("bad.sh", "echo 'not json'");
        assert!(matches!(
            run_antigravity_command(&bad_json, &[], &[], Duration::from_secs(5)).await,
            RefreshResult::TemporaryFailure(None)
        ));

        // Crash -> TemporaryFailure.
        let crash = make_script("crash.sh", "echo 'boom' >&2; exit 2");
        assert!(matches!(
            run_antigravity_command(&crash, &[], &[], Duration::from_secs(5)).await,
            RefreshResult::TemporaryFailure(None)
        ));

        // Timeout -> TemporaryFailure.
        let slow = make_script("slow.sh", "sleep 5");
        assert!(matches!(
            run_antigravity_command(&slow, &[], &[], Duration::from_millis(150)).await,
            RefreshResult::TemporaryFailure(None)
        ));

        // File-storage env var reaches the `agy -p /usage` command when enabled.
        let env_check = make_script(
            "env_check.sh",
            &format!(
                "if [ \"$AGY_CLI_FORCE_FILE_TOKEN_STORAGE\" = \"true\" ]; then\n  printf '%s' '{}'\nelse\n  echo 'Authentication required.' >&2\n  exit 1\nfi",
                SAMPLE_JSON
            ),
        );
        assert!(matches!(
            run_antigravity_command(&env_check, &[], &[], Duration::from_secs(5)).await,
            RefreshResult::Unavailable
        ));
        assert!(matches!(
            run_antigravity_command(
                &env_check,
                &[],
                &[(
                    crate::antigravity_auth::FORCE_FILE_STORAGE_ENV,
                    "true".into()
                )],
                Duration::from_secs(5)
            )
            .await,
            RefreshResult::Available(_)
        ));
    }

    #[tokio::test]
    #[ignore = "live check: runs local agy CLI with the real HOME and prints sanitized report"]
    async fn live_antigravity_subscription_usage() {
        match antigravity(&[]).await {
            RefreshResult::Available(value) => {
                println!("{}", serde_json::to_string_pretty(&value).unwrap());
                assert_eq!(value["provider"], "antigravity");
                assert_eq!(value["authKind"], "subscription");
                assert!(!value["windows"].as_array().unwrap().is_empty());
                assert!(!value["groups"].as_array().unwrap().is_empty());
            }
            RefreshResult::Unavailable => panic!("antigravity usage returned Unavailable"),
            RefreshResult::TemporaryFailure(_) => {
                panic!("antigravity usage returned TemporaryFailure")
            }
        }
    }
}
