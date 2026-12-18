//! Relay-owned reference prices. Only model names leave a device; usage stays local.
use super::*;
use pockymoe_protocol::pricing::{apply_overrides, match_model, update_override};

const SOURCE: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const REFRESH_SECS: i64 = 6 * 60 * 60;

pub(super) fn ensure_schema(c: &Connection) -> Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS relay_model_pricing (
        id INTEGER PRIMARY KEY CHECK(id=1), catalog TEXT NOT NULL, fetched_at TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS relay_model_price_overrides (
        user_id TEXT PRIMARY KEY REFERENCES relay_users(id) ON DELETE CASCADE, rates TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS relay_unpriced_models (
        user_id TEXT NOT NULL REFERENCES relay_users(id) ON DELETE CASCADE,
        model TEXT NOT NULL, PRIMARY KEY(user_id,model));",
    )?;
    Ok(())
}

fn bundled() -> Value {
    serde_json::from_str(include_str!("../../../config/codex-model-pricing.json"))
        .expect("bundled prices")
}

fn overrides(c: &Connection, user: &str) -> Result<Value> {
    let raw: Option<String> = c
        .query_row(
            "SELECT rates FROM relay_model_price_overrides WHERE user_id=?1",
            [user],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({})))
}

fn snapshot(c: &Connection, user: &str) -> Result<Value> {
    let row: Option<(String, String)> = c
        .query_row(
            "SELECT catalog,fetched_at FROM relay_model_pricing WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let mut catalog = bundled();
    if let Some((raw, at)) = row {
        let live: Value = serde_json::from_str(&raw)?;
        for (id, rates) in live["models"].as_object().into_iter().flatten() {
            let lowercase = id.to_ascii_lowercase();
            let id = if catalog["models"].get(id).is_none()
                && catalog["models"].get(&lowercase).is_some()
            {
                &lowercase
            } else {
                id
            };
            let mut rates = rates.clone();
            if let Some(aliases) = catalog["models"][id]["aliases"].as_array() {
                let imported = rates["aliases"].as_array_mut().expect("imported aliases");
                for alias in aliases {
                    if !imported.contains(alias) {
                        imported.push(alias.clone());
                    }
                }
            }
            if rates.get("input").is_none() {
                if let Some(input) = catalog["models"][id].get("input") {
                    rates["input"] = input.clone();
                }
            }
            catalog["models"][id] = rates;
        }
        catalog["syncedAt"] = json!(at);
        catalog["source"] = json!("litellm");
    }
    apply_overrides(&mut catalog, &overrides(c, user)?);
    let mut stmt =
        c.prepare("SELECT model FROM relay_unpriced_models WHERE user_id=?1 ORDER BY model")?;
    for name in stmt.query_map([user], |r| r.get::<_, String>(0))? {
        let name = name?;
        if match_model(&catalog, &name).is_none() {
            catalog["models"][&name] = json!({"unpriced":true});
        }
    }
    let mut content = catalog.clone();
    content.as_object_mut().unwrap().remove("syncedAt");
    let version = hex_digest(&content.to_string());
    catalog["version"] = json!(version);
    catalog["scope"] = json!("account");
    Ok(catalog)
}

fn hex_digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}

fn display_name(id: &str) -> String {
    let mut words = id
        .trim()
        .trim_start_matches("claude-")
        .replace(['_', '/'], "-")
        .split('-')
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if words.is_empty() {
        return id.to_owned();
    }
    let mut rendered = Vec::with_capacity(words.len());
    let mut index = 0;
    while index < words.len() {
        if index + 1 < words.len()
            && words[index].chars().all(|c| c.is_ascii_digit())
            && words[index + 1].chars().all(|c| c.is_ascii_digit())
        {
            rendered.push(format!("{}.{}", words[index], words[index + 1]));
            index += 2;
            continue;
        }
        let word = &mut words[index];
        if word.eq_ignore_ascii_case("gpt") {
            *word = "GPT".into();
        } else if word.len() > 1 {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                *word = first.to_uppercase().collect::<String>() + chars.as_str();
            }
        }
        rendered.push(word.clone());
        index += 1;
    }
    rendered.join(" ")
}

fn reasoning_efforts(entry: &Value) -> Option<Value> {
    let mut values = Vec::new();
    if let Some(levels) = entry["reasoning_effort_levels"].as_array() {
        for level in levels.iter().filter_map(Value::as_str) {
            let level = level.trim().to_ascii_lowercase();
            if matches!(
                level.as_str(),
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            ) && !values.iter().any(|known: &String| known == &level)
            {
                values.push(level);
            }
        }
    } else if entry["supports_reasoning"] == true {
        if entry["supports_none_reasoning_effort"] == true {
            values.push("none".into());
        }
        if entry["supports_minimal_reasoning_effort"] == true {
            values.push("minimal".into());
        }
        values.extend(["low", "medium", "high"].map(String::from));
        if entry["supports_xhigh_reasoning_effort"] == true {
            values.push("xhigh".into());
        }
        if entry["supports_max_reasoning_effort"] == true {
            values.push("max".into());
        }
    }
    (!values.is_empty()).then(|| {
        json!(values
            .into_iter()
            .map(|value| json!({"reasoningEffort":value,"description":value}))
            .collect::<Vec<_>>())
    })
}

fn input_modalities(entry: &Value) -> Option<Value> {
    let vision = entry["supports_vision"].as_bool();
    let audio = entry["supports_audio_input"].as_bool();
    let pdf = entry["supports_pdf_input"].as_bool();
    let mut modalities = Vec::new();
    if vision == Some(true) || audio == Some(true) || pdf == Some(true) {
        modalities.push("text");
        if vision == Some(true) {
            modalities.push("image");
        }
        if audio == Some(true) {
            modalities.push("audio");
        }
        if pdf == Some(true) {
            modalities.push("pdf");
        }
    } else if vision == Some(false) {
        modalities.push("text");
    }
    (!modalities.is_empty()).then(|| json!(modalities))
}

/// Convert only first-party text prices, never a reseller's price for that model.
fn import_litellm(raw: &Value) -> Result<Value> {
    let mut models = serde_json::Map::new();
    for (key, entry) in raw.as_object().context("Invalid LiteLLM catalog")? {
        let provider = entry["litellm_provider"].as_str().unwrap_or("");
        if ![
            "openai",
            "anthropic",
            "gemini",
            "xai",
            "deepseek",
            "zai",
            "bigmodel",
            "moonshot",
            "minimax",
            "mistral",
            "codestral",
            "cohere",
            "cohere_chat",
            "ai21",
            "perplexity",
            "dashscope",
            "qwen_ai_platform",
            "xiaomi_mimo",
            "inception",
            "morph",
            "meta",
        ]
        .contains(&provider)
        {
            continue;
        }
        if !matches!(entry["mode"].as_str(), Some("chat" | "completion")) {
            continue;
        }
        let id = key.strip_prefix(&format!("{provider}/")).unwrap_or(key);
        if ["dashscope", "qwen_ai_platform"].contains(&provider)
            && !["qwen", "qwq", "qvq"]
                .iter()
                .any(|prefix| id.to_lowercase().starts_with(prefix))
        {
            continue;
        }
        if id.contains('/') || id.is_empty() || id.len() > 160 {
            continue;
        }
        let convert = |field: &str| {
            entry[field]
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0)
                .map(|v| json!((v * 1e6 * 1e12).round() / 1e12))
        };
        let (Some(input), Some(output)) = (
            convert("input_cost_per_token"),
            convert("output_cost_per_token"),
        ) else {
            continue;
        };
        let mut rates = json!({"inputUsdPerMillion":input,"outputUsdPerMillion":output,
            "cachedInputUsdPerMillion":convert("cache_read_input_token_cost").unwrap_or(input.clone()),
            "aliases":[key],"sourceUrl":SOURCE,
            "displayName":display_name(id)});
        if let Some(efforts) = reasoning_efforts(entry) {
            rates["reasoningEfforts"] = efforts;
            rates["defaultReasoningEffort"] = json!("medium");
        }
        if let Some(modalities) = input_modalities(entry) {
            rates["input"] = modalities;
        }
        let fields = [
            ("input_cost_per_token", "inputUsdPerMillion"),
            ("output_cost_per_token", "outputUsdPerMillion"),
            ("cache_read_input_token_cost", "cachedInputUsdPerMillion"),
            (
                "cache_creation_input_token_cost",
                "cacheWriteInputUsdPerMillion",
            ),
            (
                "cache_creation_input_token_cost_above_1hr",
                "cacheWriteOneHourInputUsdPerMillion",
            ),
        ];
        for (source, target) in fields {
            if let Some(v) = convert(source) {
                rates[target] = v;
            }
        }
        let mut tiers = std::collections::BTreeMap::<u64, Value>::new();
        for (field, _) in entry.as_object().into_iter().flatten() {
            for (source, target) in fields {
                if let Some(n) = field
                    .strip_prefix(&format!("{source}_above_"))
                    .and_then(|v| v.strip_suffix("_tokens"))
                {
                    let threshold = n
                        .strip_suffix('k')
                        .and_then(|n| n.parse::<u64>().ok())
                        .map(|n| n * 1000)
                        .or_else(|| n.parse().ok());
                    if let (Some(threshold), Some(price)) = (threshold, convert(field)) {
                        tiers
                            .entry(threshold)
                            .or_insert_with(|| json!({"aboveTokens":threshold}))[target] = price;
                    }
                }
            }
        }
        if !tiers.is_empty() {
            rates["contextTiers"] = json!(tiers.into_values().collect::<Vec<_>>());
        }
        let mut fast = json!({});
        for (source, target) in fields {
            if let Some(v) = convert(&format!("{source}_priority")) {
                fast[target] = v;
            }
        }
        if !fast.as_object().unwrap().is_empty() {
            rates["serviceTiers"] = json!({"fast":fast});
        }
        // Prefer the direct unprefixed official entry if the source duplicates it.
        if key == id || !models.contains_key(id) {
            models.insert(id.into(), rates);
        }
    }
    anyhow::ensure!(
        !models.is_empty(),
        "LiteLLM returned no usable first-party prices"
    );
    Ok(json!({"currency":"USD","schemaVersion":CATALOG_SCHEMA_VERSION,"models":models}))
}

/// Bumped whenever `import_litellm` starts extracting new model metadata fields
/// so an upgraded Relay refreshes its cached DB snapshot immediately.
const CATALOG_SCHEMA_VERSION: u64 = 2;

pub(super) fn start(state: &Arc<AppState>) {
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let Some(state) = weak.upgrade() else { break };
            if let Err(error) = refresh(&state).await {
                tracing::warn!(%error,"model price refresh failed; keeping previous prices");
            }
        }
    });
}

async fn refresh(state: &AppState) -> Result<()> {
    let last: Option<(String, String)> = state
        .store
        .conn
        .lock()
        .await
        .query_row(
            "SELECT catalog,fetched_at FROM relay_model_pricing WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((raw, at)) = last {
        let current_schema = serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v["schemaVersion"].as_u64())
            == Some(CATALOG_SCHEMA_VERSION);
        if current_schema
            && chrono::DateTime::parse_from_rfc3339(&at)
                .ok()
                .is_some_and(|at| {
                    (chrono::Utc::now() - at.with_timezone(&chrono::Utc)).num_seconds()
                        < REFRESH_SECS
                })
        {
            return Ok(());
        }
    }
    let source = std::env::var("POCKYMOE_MODEL_PRICING_URL").unwrap_or_else(|_| SOURCE.into());
    refresh_from(state, &source).await
}

async fn refresh_from(state: &AppState, source: &str) -> Result<()> {
    let mut response = state
        .oauth_client
        .get(source)
        .send()
        .await?
        .error_for_status()?;
    anyhow::ensure!(
        response.content_length().unwrap_or(0) <= 32 * 1024 * 1024,
        "Pricing source is too large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= 32 * 1024 * 1024 - bytes.len(),
            "Pricing source is too large"
        );
        bytes.extend_from_slice(&chunk);
    }
    let catalog = import_litellm(&serde_json::from_slice(&bytes)?)?;
    state.store.conn.lock().await.execute("INSERT INTO relay_model_pricing VALUES(1,?1,?2) ON CONFLICT(id) DO UPDATE SET catalog=excluded.catalog,fetched_at=excluded.fetched_at",params![catalog.to_string(),now_rfc3339()])?;
    notify(state, None).await;
    Ok(())
}

async fn notify(state: &AppState, user: Option<&str>) {
    let ids: Vec<String> = {
        let c = state.store.conn.lock().await;
        let Ok(mut stmt) =
            c.prepare("SELECT id FROM relay_devices WHERE ?1 IS NULL OR owner_user_id=?1")
        else {
            return;
        };
        let rows = stmt.query_map([user], |r| r.get(0));
        rows.map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    };
    let sockets = state.sockets.read().await;
    for id in ids {
        if let Some(s) = sockets.get(&id) {
            let _ = s.tx.try_send(json!({"type":"pricing.changed"}).to_string());
        }
    }
}

pub(super) async fn sync(state: &AppState, device: &str, connection: Uuid, frame: &Value) {
    let result = {
        let c = state.store.conn.lock().await;
        (|| -> Result<Option<Value>> {
            // A sandbox does not share its assignee's pricing (docs/sandboxes.md).
            let owner:String=c.query_row("SELECT d.owner_user_id FROM relay_devices d JOIN relay_users u ON u.id=d.owner_user_id WHERE d.id=?1 AND u.enabled=1
              AND NOT EXISTS (SELECT 1 FROM relay_org_sandboxes s WHERE s.allocated_device_id=d.id)",[device],|r|r.get(0))?;
            if let Some(names) = frame["models"].as_array() {
                anyhow::ensure!(names.len() <= 10000, "Too many model names");
                for name in names {
                    let name = name
                        .as_str()
                        .filter(|n| {
                            !n.is_empty() && n.len() <= 160 && !n.chars().any(char::is_control)
                        })
                        .context("Invalid model name")?;
                    c.execute(
                        "INSERT OR IGNORE INTO relay_unpriced_models VALUES(?1,?2)",
                        params![owner, name],
                    )?;
                }
            }
            let catalog = snapshot(&c, &owner)?;
            Ok((catalog["version"] != frame["version"]).then_some(catalog))
        })()
    };
    if let Ok(Some(catalog)) = result {
        let sockets = state.sockets.read().await;
        if let Some(s) = sockets
            .get(device)
            .filter(|s| s.connection_id == connection)
        {
            let _ =
                s.tx.try_send(json!({"type":"pricing.snapshot","catalog":catalog}).to_string());
        }
    }
}

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new().route("/relay/account/model-pricing", get(load).patch(save))
}
async fn load(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    let c = state.store.conn.lock().await;
    let Some(user) = authenticated_user(&c, &state.store.session_secret, &headers, &query) else {
        return unauthorized();
    };
    match snapshot(&c, &user.id) {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}
async fn save(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(input): Json<Value>,
) -> Response {
    let user_id;
    let catalog = {
        let c = state.store.conn.lock().await;
        let Some(user) = authenticated_user(&c, &state.store.session_secret, &headers, &query)
        else {
            return unauthorized();
        };
        user_id = user.id;
        (|| -> Result<Value> {
            let mut rates = overrides(&c, &user_id)?;
            let mut catalog = snapshot(&c, &user_id)?;
            if let Some(import) = input.get("import") {
                let import = import.as_object().context("Invalid device prices")?;
                anyhow::ensure!(import.len() <= 1000, "Too many device prices");
                for (id, value) in import {
                    // Account choices always survive importing another device.
                    if rates.get(id).is_some() {
                        continue;
                    }
                    update_override(&catalog, &mut rates, &json!({"id":id,"rates":value}))
                        .map_err(anyhow::Error::msg)?;
                    apply_overrides(&mut catalog, &rates);
                }
            } else {
                update_override(&catalog, &mut rates, &input).map_err(anyhow::Error::msg)?;
            }
            c.execute("INSERT INTO relay_model_price_overrides VALUES(?1,?2) ON CONFLICT(user_id) DO UPDATE SET rates=excluded.rates",params![user_id,rates.to_string()])?;
            snapshot(&c, &user_id)
        })()
    };
    match catalog {
        Ok(v) => {
            notify(&state, Some(&user_id)).await;
            ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"code":"invalid_model_pricing","message":e.to_string()})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_pricing_uses_verified_fallbacks_until_first_party_rates_arrive() {
        let conn = Connection::open_in_memory().unwrap();
        ensure_schema(&conn).unwrap();
        let install = |source: Value| {
            let imported = import_litellm(&source).unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO relay_model_pricing VALUES(1, ?1, '2026-12-18T00:00:00Z')",
                [imported.to_string()],
            )
            .unwrap();
            snapshot(&conn, "owner").unwrap()
        };
        conn.execute_batch(
            "CREATE TABLE relay_users (id TEXT PRIMARY KEY);
             INSERT INTO relay_users VALUES ('owner');
             INSERT INTO relay_unpriced_models VALUES ('owner','minimax-m4'),('owner','deepseek-v4.1-flash-1214');",
        ).unwrap();
        let catalog = install(json!({
            "deepseek-flash":{"litellm_provider":"deepseek","mode":"chat","input_cost_per_token":3e-7,"output_cost_per_token":1.2e-6},
            "tencent/minimax-m4":{"litellm_provider":"tencent","mode":"chat","input_cost_per_token":9e-6,"output_cost_per_token":9e-6}
        }));
        let models = &catalog["models"];
        let flash = match_model(&catalog, r#"["dsh","deepseek-v4-1-flash-1214"]"#).unwrap();
        assert_eq!(models[&flash]["cachedInputUsdPerMillion"], 0.006);
        assert_eq!(models[&flash]["offPeakMultiplier"], 0.5);
        assert_eq!(models["minimax-m4"]["inputUsdPerMillion"], 0.8);
        assert_eq!(models["minimax-m4-highspeed"]["outputUsdPerMillion"], 6.2);
        let refreshed = install(json!({
            "minimax/MiniMax-M4":{"litellm_provider":"minimax","mode":"chat","input_cost_per_token":1e-6,"output_cost_per_token":4e-6}
        }));
        let key = match_model(&refreshed, "minimax/MiniMax-M4").unwrap();
        assert_eq!(key, "minimax-m4");
        assert_eq!(refreshed["models"][&key]["inputUsdPerMillion"], 1.0);
        assert_ne!(catalog["version"], refreshed["version"]);
    }

    #[test]
    fn model_pricing_import_uses_official_rates_and_preserves_context_and_cache_rules() {
        let source = json!({
            "future-model":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":0.000002,"output_cost_per_token":0.000008,"cache_read_input_token_cost":0.0000002,
                "input_cost_per_token_above_200k_tokens":0.000004,"output_cost_per_token_above_200k_tokens":0.000012,
                "input_cost_per_token_priority":0.000003},
            "anthropic/claude-opus-5-5":{"litellm_provider":"anthropic","mode":"chat","input_cost_per_token":0.000003,"output_cost_per_token":0.000015,
                "supports_reasoning":true,"supports_xhigh_reasoning_effort":true,"supports_max_reasoning_effort":true,"max_input_tokens":1000000,
                "cache_creation_input_token_cost":0.00000375,"cache_creation_input_token_cost_above_1hr":0.000006},
            "deepinfra/future-model":{"litellm_provider":"deepinfra","mode":"chat","input_cost_per_token":0.00000001,"output_cost_per_token":0.00000001},
            "openai/missing":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":0.001},
            "invalid":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":-0.1,"output_cost_per_token":0.1},
            "image":{"litellm_provider":"openai","mode":"image_generation","input_cost_per_token":0.001,"output_cost_per_token":0.01}
        });
        let catalog = import_litellm(&source).unwrap();
        assert_eq!(catalog["models"].as_object().unwrap().len(), 2);
        let rates = &catalog["models"]["future-model"];
        assert_eq!(rates["inputUsdPerMillion"], 2.0);
        assert_eq!(rates["cachedInputUsdPerMillion"], 0.2);
        assert_eq!(rates["contextTiers"][0]["aboveTokens"], 200000);
        assert_eq!(rates["contextTiers"][0]["outputUsdPerMillion"], 12.0);
        assert_eq!(rates["serviceTiers"]["fast"]["inputUsdPerMillion"], 3.0);
        assert_eq!(
            catalog["models"]["claude-opus-5-5"]["cacheWriteOneHourInputUsdPerMillion"],
            6.0
        );
        assert_eq!(
            catalog["models"]["claude-opus-5-5"]["displayName"],
            "Opus 5.5"
        );
        assert!(catalog["models"]["claude-opus-5-5"]["contextWindowTokens"].is_null());
        assert_eq!(
            catalog["models"]["claude-opus-5-5"]["reasoningEfforts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["reasoningEffort"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["low", "medium", "high", "xhigh", "max"]
        );
        assert!(import_litellm(&json!({"error":"unavailable"})).is_err());
    }

    #[tokio::test]
    async fn model_pricing_refresh_persists_valid_feeds_and_keeps_last_good_prices_on_failure() {
        let (state, dir) = crate::tests::test_app_state("model-pricing-refresh");
        let body = Arc::new(std::sync::Mutex::new(
            json!({"future-model":{"litellm_provider":"openai","mode":"chat","input_cost_per_token":0.000002,"output_cost_per_token":0.000008}}),
        ));
        let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/prices", listener.local_addr().unwrap());
        let app = Router::new().route(
            "/prices",
            get({
                let body = body.clone();
                let requests = requests.clone();
                move || {
                    let body = body.lock().unwrap().clone();
                    requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    async move { Json(body) }
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        refresh_from(&state, &url).await.unwrap();
        let saved: String = state
            .store
            .conn
            .lock()
            .await
            .query_row("SELECT catalog FROM relay_model_pricing", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&saved).unwrap()["models"]["future-model"]
                ["inputUsdPerMillion"],
            2.0
        );
        // A fresh persisted feed also suppresses a startup refresh after restart.
        refresh(&state).await.unwrap();
        assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 1);
        *body.lock().unwrap() = json!({"error":"temporarily unavailable"});
        assert!(refresh_from(&state, &url).await.is_err());
        let retained: String = state
            .store
            .conn
            .lock()
            .await
            .query_row("SELECT catalog FROM relay_model_pricing", [], |r| r.get(0))
            .unwrap();
        assert_eq!(retained, saved);
        server.abort();
        let _ = server.await;
        assert!(refresh_from(&state, &url).await.is_err());
        drop(state);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn model_pricing_accounts_sync_unknown_names_override_reset_and_import_without_clobber() {
        let (state, dir) = crate::tests::test_app_state("model-pricing");
        let (owner, other) = {
            let c = state.store.conn.lock().await;
            c.execute_batch("INSERT INTO relay_users VALUES ('owner','o@test','owner','user',1,NULL,'now','salt','hash'),('other','b@test','other','user',1,NULL,'now','salt','hash');
                INSERT INTO relay_devices(id,owner_user_id,name,token_hash,token_preview,created_at) VALUES('a','owner','A','a','a','now'),('b','owner','B','b','b','now'),('c','other','C','c','c','now');").unwrap();
            (
                create_session(&c, &state.store.session_secret, "owner").unwrap(),
                create_session(&c, &state.store.session_secret, "other").unwrap(),
            )
        };
        let mut channels = Vec::new();
        for id in ["a", "b", "c"] {
            let (tx, rx) = crate::socket_queue::test_channel(16);
            let connection = Uuid::new_v4();
            state.sockets.write().await.insert(
                id.into(),
                DeviceSocket {
                    tx,
                    connection_id: connection,
                    connected_at: "now".into(),
                    last_seen_at: "now".into(),
                    clock_skew_ms: None,
                },
            );
            channels.push((connection, rx));
        }
        sync(
            &state,
            "a",
            channels[0].0,
            &json!({"models":["future-model","future-model-abliterated"],"version":null}),
        )
        .await;
        let first: Value = serde_json::from_str(&channels[0].1.recv().await.unwrap()).unwrap();
        assert_eq!(first["catalog"]["models"]["future-model"]["unpriced"], true);
        assert_eq!(
            first["catalog"]["models"]["future-model-abliterated"]["unpriced"],
            true
        );
        assert!(
            snapshot(&*state.store.conn.lock().await, "other").unwrap()["models"]["future-model"]
                .is_null()
        );
        sync(
            &state,
            "a",
            channels[0].0,
            &json!({"version":first["catalog"]["version"]}),
        )
        .await;
        assert!(channels[0].1.try_recv().is_err());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/relay/account/model-pricing",
            listener.local_addr().unwrap()
        );
        let app = routes().with_state(state.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        assert_eq!(
            client.get(&url).send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        let rates =
            json!({"inputUsdPerMillion":2,"cachedInputUsdPerMillion":0.2,"outputUsdPerMillion":8});
        let saved = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"id":"future-model","rates":rates}))
            .send()
            .await
            .unwrap();
        assert_eq!(saved.status(), StatusCode::OK);
        let saved = saved.json::<Value>().await.unwrap();
        assert_eq!(saved["models"]["future-model"]["custom"], true);
        assert!(saved["models"]["future-model-abliterated"].is_null());
        assert_eq!(
            match_model(&saved, "future-model-abliterated").as_deref(),
            Some("future-model")
        );
        for (_, rx) in &mut channels[..2] {
            assert!(rx.try_recv().unwrap().contains("pricing.changed"));
        }
        assert!(channels[2].1.try_recv().is_err());
        let stranger: Value = client
            .get(&url)
            .bearer_auth(&other)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(stranger["models"]["future-model"].is_null());
        let altered =
            json!({"inputUsdPerMillion":9,"cachedInputUsdPerMillion":1,"outputUsdPerMillion":9});
        let imported: Value = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"import":{"future-model":altered,"local-only":rates}}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(imported["models"]["future-model"]["inputUsdPerMillion"], 2);
        assert_eq!(imported["models"]["local-only"]["custom"], true);
        let reset: Value = client
            .patch(&url)
            .bearer_auth(&owner)
            .json(&json!({"id":"future-model","reset":true}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(reset["models"]["future-model"]["unpriced"], true);
        // A later feed fills the pending name for both of the owner's devices.
        state.store.conn.lock().await.execute("INSERT INTO relay_model_pricing VALUES(1,?1,'2030-01-01T00:00:00Z')",[json!({"models":{"future-model":{"inputUsdPerMillion":3,"cachedInputUsdPerMillion":0.3,"outputUsdPerMillion":12,"aliases":[]}}}).to_string()]).unwrap();
        sync(
            &state,
            "b",
            channels[1].0,
            &json!({"version":first["catalog"]["version"]}),
        )
        .await;
        let mut latest = None;
        while let Ok(msg) = channels[1].1.try_recv() {
            let msg: Value = serde_json::from_str(&msg).unwrap();
            if msg["type"] == "pricing.snapshot" {
                latest = Some(msg);
            }
        }
        assert_eq!(
            latest.unwrap()["catalog"]["models"]["future-model"]["inputUsdPerMillion"],
            3
        );
        let version =
            snapshot(&*state.store.conn.lock().await, "owner").unwrap()["version"].clone();
        state
            .store
            .conn
            .lock()
            .await
            .execute(
                "UPDATE relay_model_pricing SET fetched_at='2031-01-01T00:00:00Z'",
                [],
            )
            .unwrap();
        assert_eq!(
            snapshot(&*state.store.conn.lock().await, "owner").unwrap()["version"],
            version
        );
        server.abort();
        let _ = server.await;
        drop(state);
        let reopened =
            RelayStore::open(dir.join("relay-store.sqlite"), "test-secret".into()).unwrap();
        assert_eq!(
            snapshot(&*reopened.conn.lock().await, "owner").unwrap()["models"]["local-only"]
                ["custom"],
            true
        );
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn litellm_import_extracts_input_modalities_and_snapshot_preserves_bundled_input() {
        let imported = import_litellm(&json!({
            "mistral/deepseek-v4-1-flash-1017": {
                "litellm_provider": "mistral",
                "mode": "chat",
                "input_cost_per_token": 1e-6,
                "output_cost_per_token": 2e-6,
                "supports_vision": true
            },
            "openai/text-only-test": {
                "litellm_provider": "openai",
                "mode": "chat",
                "input_cost_per_token": 1e-6,
                "output_cost_per_token": 2e-6,
                "supports_vision": false
            },
            "gemini/multi-modal-test": {
                "litellm_provider": "gemini",
                "mode": "chat",
                "input_cost_per_token": 1e-6,
                "output_cost_per_token": 2e-6,
                "supports_vision": true,
                "supports_audio_input": true,
                "supports_pdf_input": true
            },
            "openai/unspecified-test": {
                "litellm_provider": "openai",
                "mode": "chat",
                "input_cost_per_token": 1e-6,
                "output_cost_per_token": 2e-6
            }
        }))
        .unwrap();
        assert_eq!(imported["schemaVersion"], CATALOG_SCHEMA_VERSION);
        assert_eq!(
            imported["models"]["deepseek-v4-1-flash-1017"]["input"],
            json!(["text", "image"])
        );
        assert_eq!(
            imported["models"]["text-only-test"]["input"],
            json!(["text"])
        );
        assert_eq!(
            imported["models"]["multi-modal-test"]["input"],
            json!(["text", "image", "audio", "pdf"])
        );
        assert!(imported["models"]["unspecified-test"]
            .get("input")
            .is_none());

        // An older live feed cached without `input` still inherits bundled `input`.
        let dir = std::env::temp_dir().join(format!("pockymoe-vision-snap-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = RelayStore::open(dir.join("relay.sqlite"), "secret".into()).unwrap();
        let conn = store.conn.lock().await;
        conn.execute(
            "INSERT INTO relay_model_pricing VALUES(1, ?1, '2030-01-01T00:00:00Z')",
            [json!({"models": {"deepseek-v4-1-flash-1017": {
                "inputUsdPerMillion": 0.5,
                "cachedInputUsdPerMillion": 0.1,
                "outputUsdPerMillion": 1.0,
                "aliases": ["mistral/deepseek-v4-1-flash-1017"]
            }}})
            .to_string()],
        )
        .unwrap();
        let snap = snapshot(&conn, "owner").unwrap();
        assert_eq!(
            snap["models"]["deepseek-v4-1-flash-1017"]["input"],
            json!(["text", "image"])
        );
        drop(conn);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
