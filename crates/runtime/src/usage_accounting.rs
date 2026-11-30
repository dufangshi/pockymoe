//! Shared reporting of persisted usage. Request snapshots replace the parent
//! aggregate; they are never added to it. No transcript I/O or guessed requests.
use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Datelike, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::usage::Tokens;

#[derive(Clone)]
pub(crate) struct ModelUsage {
    pub model: String,
    pub tokens: Option<Tokens>,
    pub cost: Option<f64>,
    pub cache_savings: Option<f64>,
    pub known_requests: u64,
    pub requests_complete: bool,
    pub usage_complete: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SpeedSampleKind {
    #[default]
    Missing,
    Trusted,
    TrustedNoOutput,
    Untrusted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TrustedSpeed {
    pub output_tokens: u64,
    pub output_time_ms: u64,
    pub first_token_ms_sum: f64,
    pub first_token_requests: u64,
    pub llm_requests: u64,
    pub burst_requests: u64,
    pub subagent_output_tokens: u64,
    pub llm_time_ms: u64,
    pub prefill_tokens: u64,
    pub prefill_time_ms: f64,
    pub decode_tokens: u64,
    pub decode_time_ms: u64,
}

pub(crate) struct ParsedTurnUsage {
    pub parts: Vec<ModelUsage>,
    pub primary_model: Option<String>,
    pub speed: Option<TrustedSpeed>,
    pub speed_sample: SpeedSampleKind,
}

pub(crate) fn components(
    usage: Option<&Value>,
    model: Option<&str>,
    tier: Option<&str>,
    catalog: &Value,
    at: Option<&str>,
) -> Vec<ModelUsage> {
    let one = |usage: Option<&Value>, model: Option<&str>, known_requests, requests_complete| {
        let normalized = usage.and_then(crate::usage::normalize_usage);
        let tokens = normalized.as_ref().and_then(|u| Tokens::parse(&u["total"]));
        let price_usage = usage
            .filter(|u| u["total"].is_object())
            .or(normalized.as_ref());
        let price = price_usage
            .and_then(|u| crate::usage::estimate_price_with_catalog(u, model, tier, catalog, at));
        let cost = price.as_ref().and_then(|p| p["totalUsd"].as_f64());
        let cache_savings = price.as_ref().and_then(|p| p["cacheSavingsUsd"].as_f64());
        ModelUsage {
            model: model
                .and_then(|m| crate::pricing::match_model(catalog, m))
                .or_else(|| model.filter(|m| !m.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| "unknown".into()),
            usage_complete: tokens.is_some(),
            tokens,
            cost,
            cache_savings,
            known_requests,
            requests_complete,
        }
    };
    if let Some(requests) = usage
        .and_then(|u| u["requests"].as_array())
        .filter(|r| !r.is_empty())
    {
        return request_snapshots(requests)
            .into_iter()
            .map(|r| {
                let req_model = r["model"].as_str().filter(|m| !m.is_empty());
                let eff_model = match (req_model, model) {
                    (Some(rm), Some(fb)) if crate::usage::concrete_model_matches_alias(rm, fb) => {
                        Some(fb)
                    }
                    (Some(rm), _) => Some(rm),
                    (None, fb) => fb,
                };
                let known = r["model"] != "<synthetic>"
                    && (r["messageId"].is_string() || r["requestId"].is_string());
                let mut row = one(Some(r), eff_model, u64::from(known), known);
                // External Claude transcript imports lack child subagent logs;
                // native scheduled recovery scans subagents alongside the session.
                if usage.is_some_and(|u| u["source"].as_str() == Some("claudeImport")) {
                    row.requests_complete = false;
                    row.usage_complete = false;
                }
                let price = crate::usage::estimate_price_with_catalog(
                    r,
                    eff_model,
                    tier,
                    catalog,
                    r["observedAt"].as_str().or(at),
                );
                row.cost = price.as_ref().and_then(|p| p["totalUsd"].as_f64());
                row.cache_savings = price.as_ref().and_then(|p| p["cacheSavingsUsd"].as_f64());
                row
            })
            .collect();
    }
    vec![one(usage, model, 0, false)]
}

#[derive(Clone)]
struct RateSlice {
    input: f64,
    cached: f64,
    output: f64,
    cache_write: f64,
    cache_write_1h: f64,
    supports_fast: bool,
    fast_multiplier: f64,
    long_threshold: Option<u64>,
    long_input_mul: f64,
    long_output_mul: f64,
    off_peak_mul: f64,
    rates_change_at: Option<DateTime<Utc>>,
    rates_change_mul: f64,
}

impl RateSlice {
    fn from_value(model: &str, rates: &Value) -> Option<Self> {
        let input = rates.get("inputUsdPerMillion")?.as_f64()?;
        let cached = rates.get("cachedInputUsdPerMillion")?.as_f64()?;
        let output = rates.get("outputUsdPerMillion")?.as_f64()?;
        let cache_write = rates
            .get("cacheWriteInputUsdPerMillion")
            .and_then(Value::as_f64)
            .unwrap_or(input);
        let cache_write_1h = rates
            .get("cacheWriteOneHourInputUsdPerMillion")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| {
                if model.starts_with("claude-") {
                    input * 2.0
                } else {
                    cache_write
                }
            });
        Some(Self {
            input,
            cached,
            output,
            cache_write,
            cache_write_1h,
            supports_fast: rates.get("supportsFastMode") == Some(&Value::Bool(true)),
            fast_multiplier: rates
                .get("fastMultiplier")
                .and_then(Value::as_f64)
                .unwrap_or(2.0),
            long_threshold: rates
                .get("longContextThresholdTokens")
                .and_then(Value::as_u64),
            long_input_mul: rates
                .get("longContextInputMultiplier")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(1.0),
            long_output_mul: rates
                .get("longContextOutputMultiplier")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                .max(1.0),
            off_peak_mul: rates
                .get("offPeakMultiplier")
                .and_then(Value::as_f64)
                .unwrap_or(1.0),
            rates_change_at: rates
                .get("ratesChangeAt")
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc)),
            rates_change_mul: rates
                .get("ratesChangeMultiplier")
                .and_then(Value::as_f64)
                .unwrap_or(1.0),
        })
    }

    fn price(
        &self,
        tokens: &Tokens,
        last_input: u64,
        fast: bool,
        explicit_fast: bool,
        when: DateTime<Utc>,
    ) -> (f64, f64) {
        let mut multiplier = if fast && self.supports_fast && !explicit_fast {
            self.fast_multiplier
        } else {
            1.0
        };
        if (self.off_peak_mul - 1.0).abs() > f64::EPSILON {
            let peak = when.weekday().num_days_from_monday() < 5
                && ((1..4).contains(&when.hour()) || (6..10).contains(&when.hour()));
            if !peak {
                multiplier *= self.off_peak_mul;
            }
        }
        if let Some(change_at) = self.rates_change_at {
            if when >= change_at {
                multiplier *= self.rates_change_mul;
            }
        }
        let long = self
            .long_threshold
            .is_some_and(|threshold| last_input > threshold);
        let input_mul = if long {
            multiplier * self.long_input_mul
        } else {
            multiplier
        };
        let output_mul = if long {
            multiplier * self.long_output_mul
        } else {
            multiplier
        };
        let uncached_input = tokens
            .input_tokens
            .saturating_sub(tokens.cached_input_tokens)
            .saturating_sub(tokens.cache_write_input_tokens);
        let input_usd = uncached_input as f64 * self.input * input_mul / 1e6;
        let cached_usd = tokens.cached_input_tokens as f64 * self.cached * input_mul / 1e6;
        let written_usd = ((tokens
            .cache_write_input_tokens
            .saturating_sub(tokens.cache_write_one_hour_input_tokens))
            as f64
            * self.cache_write
            + tokens.cache_write_one_hour_input_tokens as f64 * self.cache_write_1h)
            * input_mul
            / 1e6;
        let output_usd = tokens.output_tokens as f64 * self.output * output_mul / 1e6;
        let cache_savings =
            ((self.input - self.cached).max(0.0) * tokens.cached_input_tokens as f64 * input_mul)
                / 1e6;
        (
            input_usd + cached_usd + written_usd + output_usd,
            cache_savings,
        )
    }
}

struct ParsedModelRates {
    base: Option<RateSlice>,
    fast: Option<RateSlice>,
    has_context_tiers: bool,
}

/// Pre-indexed pricing catalog and model-name lookup cache for summary scans.
pub(crate) struct CatalogPricing<'a> {
    catalog: &'a Value,
    models: HashMap<String, ParsedModelRates>,
    match_cache: HashMap<String, Option<String>>,
    now: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeanTokens {
    #[serde(default)]
    total_tokens: Option<u64>,
    input_tokens: u64,
    #[serde(default)]
    cached_input_tokens: u64,
    #[serde(default)]
    cache_write_input_tokens: u64,
    #[serde(default)]
    cache_write_one_hour_input_tokens: u64,
    output_tokens: u64,
    #[serde(default)]
    reasoning_output_tokens: u64,
}

impl LeanTokens {
    fn into_tokens(self) -> Tokens {
        Tokens {
            total_tokens: self
                .total_tokens
                .unwrap_or_else(|| self.input_tokens.saturating_add(self.output_tokens)),
            input_tokens: self.input_tokens,
            cached_input_tokens: self.cached_input_tokens,
            cache_write_input_tokens: self.cache_write_input_tokens,
            cache_write_one_hour_input_tokens: self
                .cache_write_one_hour_input_tokens
                .min(self.cache_write_input_tokens),
            output_tokens: self.output_tokens,
            reasoning_output_tokens: self.reasoning_output_tokens,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeanLast {
    input_tokens: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeanRequest {
    message_id: Option<String>,
    request_id: Option<String>,
    model: Option<String>,
    observed_at: Option<String>,
    parent: Option<bool>,
    total: Option<LeanTokens>,
    last: Option<LeanLast>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeanSpeed {
    split_method: Option<String>,
    output_tokens: Option<u64>,
    output_time_ms: Option<u64>,
    first_token_ms: Option<f64>,
    first_token_requests: Option<u64>,
    llm_requests: Option<u64>,
    burst_requests: Option<u64>,
    subagent_output_tokens: Option<u64>,
    llm_time_ms: Option<u64>,
    prefill_tokens: Option<u64>,
    prefill_ms: Option<f64>,
    prefill_tokens_per_second: Option<f64>,
    decode_tokens: Option<u64>,
    decode_ms: Option<u64>,
}

fn prefill_duration_ms(tokens: u64, direct_ms: Option<f64>, rate: Option<f64>) -> f64 {
    if tokens == 0 {
        return 0.0;
    }
    if let Some(ms) = direct_ms.filter(|v| v.is_finite() && *v > 0.0) {
        return ms;
    }
    if let Some(tps) = rate.filter(|v| v.is_finite() && *v > 0.0) {
        return tokens as f64 * 1000.0 / tps;
    }
    0.0
}

impl LeanSpeed {
    fn into_trusted_classified(self) -> (Option<TrustedSpeed>, SpeedSampleKind) {
        if self.split_method.as_deref() != Some("parentStreamedRequests") {
            return (None, SpeedSampleKind::Untrusted);
        }
        let output_tokens = self.output_tokens.unwrap_or(0);
        let output_time_ms = self.output_time_ms.unwrap_or(0);
        let first_token_requests = self.first_token_requests.unwrap_or(0);
        let first_token_ms_sum = match (self.first_token_ms, first_token_requests) {
            (Some(avg), n) if n > 0 && avg.is_finite() && avg >= 0.0 => avg * n as f64,
            _ => 0.0,
        };
        let llm_requests = self.llm_requests.unwrap_or(0);
        let burst_requests = self.burst_requests.unwrap_or(0);
        let subagent_output_tokens = self.subagent_output_tokens.unwrap_or(0);
        let llm_time_ms = self.llm_time_ms.unwrap_or(0);
        let prefill_tokens_raw = self.prefill_tokens.unwrap_or(0);
        let prefill_time_ms = prefill_duration_ms(
            prefill_tokens_raw,
            self.prefill_ms,
            self.prefill_tokens_per_second,
        );
        let has_prefill = prefill_tokens_raw > 0 && prefill_time_ms > 0.0;
        let decode_tokens_raw = self.decode_tokens.unwrap_or(0);
        let decode_time_ms_raw = self.decode_ms.unwrap_or(0);
        let has_decode = decode_tokens_raw > 0 && decode_time_ms_raw > 0;
        let has_speed = output_tokens > 0 && output_time_ms > 0;
        let has_ttft = first_token_requests > 0 && first_token_ms_sum > 0.0;
        let has_any = has_speed
            || has_ttft
            || has_prefill
            || has_decode
            || llm_requests > 0
            || burst_requests > 0
            || subagent_output_tokens > 0;
        let kind = if has_speed {
            SpeedSampleKind::Trusted
        } else {
            SpeedSampleKind::TrustedNoOutput
        };
        let speed = has_any.then_some(TrustedSpeed {
            output_tokens: if has_speed { output_tokens } else { 0 },
            output_time_ms: if has_speed { output_time_ms } else { 0 },
            first_token_ms_sum: if has_ttft { first_token_ms_sum } else { 0.0 },
            first_token_requests: if has_ttft { first_token_requests } else { 0 },
            llm_requests,
            burst_requests,
            subagent_output_tokens,
            llm_time_ms,
            prefill_tokens: if has_prefill { prefill_tokens_raw } else { 0 },
            prefill_time_ms: if has_prefill { prefill_time_ms } else { 0.0 },
            decode_tokens: if has_decode { decode_tokens_raw } else { 0 },
            decode_time_ms: if has_decode { decode_time_ms_raw } else { 0 },
        });
        (speed, kind)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeanTurnUsage {
    source: Option<String>,
    total: Option<LeanTokens>,
    last: Option<LeanLast>,
    requests: Option<Vec<LeanRequest>>,
    generation_speed: Option<LeanSpeed>,
}

fn speed_from_value(usage: &Value) -> (Option<TrustedSpeed>, SpeedSampleKind) {
    let Some(gs) = usage.get("generationSpeed") else {
        return (None, SpeedSampleKind::Missing);
    };
    if gs.is_null() {
        return (None, SpeedSampleKind::Missing);
    }
    if gs.get("splitMethod").and_then(Value::as_str) != Some("parentStreamedRequests") {
        return (None, SpeedSampleKind::Untrusted);
    }
    let output_tokens = gs.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
    let output_time_ms = gs.get("outputTimeMs").and_then(Value::as_u64).unwrap_or(0);
    let first_token_requests = gs
        .get("firstTokenRequests")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let first_token_ms_sum = match (
        gs.get("firstTokenMs").and_then(Value::as_f64),
        first_token_requests,
    ) {
        (Some(avg), n) if n > 0 && avg.is_finite() && avg >= 0.0 => avg * n as f64,
        _ => 0.0,
    };
    let llm_requests = gs.get("llmRequests").and_then(Value::as_u64).unwrap_or(0);
    let burst_requests = gs.get("burstRequests").and_then(Value::as_u64).unwrap_or(0);
    let subagent_output_tokens = gs
        .get("subagentOutputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let llm_time_ms = gs.get("llmTimeMs").and_then(Value::as_u64).unwrap_or(0);
    let prefill_tokens_raw = gs.get("prefillTokens").and_then(Value::as_u64).unwrap_or(0);
    let prefill_time_ms = prefill_duration_ms(
        prefill_tokens_raw,
        gs.get("prefillMs").and_then(Value::as_f64),
        gs.get("prefillTokensPerSecond").and_then(Value::as_f64),
    );
    let has_prefill = prefill_tokens_raw > 0 && prefill_time_ms > 0.0;
    let decode_tokens_raw = gs.get("decodeTokens").and_then(Value::as_u64).unwrap_or(0);
    let decode_time_ms_raw = gs.get("decodeMs").and_then(Value::as_u64).unwrap_or(0);
    let has_decode = decode_tokens_raw > 0 && decode_time_ms_raw > 0;
    let has_speed = output_tokens > 0 && output_time_ms > 0;
    let has_ttft = first_token_requests > 0 && first_token_ms_sum > 0.0;
    let has_any = has_speed
        || has_ttft
        || has_prefill
        || has_decode
        || llm_requests > 0
        || burst_requests > 0
        || subagent_output_tokens > 0;
    let kind = if has_speed {
        SpeedSampleKind::Trusted
    } else {
        SpeedSampleKind::TrustedNoOutput
    };
    let speed = has_any.then_some(TrustedSpeed {
        output_tokens: if has_speed { output_tokens } else { 0 },
        output_time_ms: if has_speed { output_time_ms } else { 0 },
        first_token_ms_sum: if has_ttft { first_token_ms_sum } else { 0.0 },
        first_token_requests: if has_ttft { first_token_requests } else { 0 },
        llm_requests,
        burst_requests,
        subagent_output_tokens,
        llm_time_ms,
        prefill_tokens: if has_prefill { prefill_tokens_raw } else { 0 },
        prefill_time_ms: if has_prefill { prefill_time_ms } else { 0.0 },
        decode_tokens: if has_decode { decode_tokens_raw } else { 0 },
        decode_time_ms: if has_decode { decode_time_ms_raw } else { 0 },
    });
    (speed, kind)
}

fn pick_primary_model(
    parts: &[ModelUsage],
    parent_models: &BTreeMap<String, u64>,
) -> Option<String> {
    if !parent_models.is_empty() {
        return parent_models
            .iter()
            .max_by(|(ma, ta), (mb, tb)| ta.cmp(tb).then_with(|| mb.cmp(ma)))
            .map(|(m, _)| m.clone());
    }
    let mut totals: BTreeMap<&str, u64> = BTreeMap::new();
    for part in parts {
        if part.model == "<synthetic>" {
            continue;
        }
        *totals.entry(part.model.as_str()).or_default() +=
            part.tokens.as_ref().map_or(0, |t| t.total_tokens);
    }
    totals
        .into_iter()
        .max_by(|(ma, ta), (mb, tb)| ta.cmp(tb).then_with(|| mb.cmp(ma)))
        .map(|(m, _)| m.to_owned())
        .or_else(|| parts.first().map(|p| p.model.clone()))
}

impl<'a> CatalogPricing<'a> {
    pub(crate) fn new(catalog: &'a Value, now: DateTime<Utc>) -> Self {
        let mut models = HashMap::new();
        if let Some(map) = catalog.get("models").and_then(Value::as_object) {
            for (id, base_rates) in map {
                let has_context_tiers = base_rates
                    .get("contextTiers")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());
                let base = RateSlice::from_value(id, base_rates);
                let fast = base_rates
                    .get("serviceTiers")
                    .and_then(|s| s.get("fast"))
                    .and_then(Value::as_object)
                    .and_then(|overrides| {
                        let mut merged = base_rates.clone();
                        for (k, v) in overrides {
                            merged[k] = v.clone();
                        }
                        RateSlice::from_value(id, &merged)
                    });
                models.insert(
                    id.clone(),
                    ParsedModelRates {
                        base,
                        fast,
                        has_context_tiers,
                    },
                );
            }
        }
        Self {
            catalog,
            models,
            match_cache: HashMap::new(),
            now,
        }
    }

    pub(crate) fn match_model_cached(&mut self, raw: &str) -> Option<String> {
        if let Some(hit) = self.match_cache.get(raw) {
            return hit.clone();
        }
        let matched = crate::pricing::match_model(self.catalog, raw);
        self.match_cache.insert(raw.to_owned(), matched.clone());
        matched
    }

    fn price_tokens(
        &mut self,
        tokens: &Tokens,
        last_input: u64,
        raw_model: Option<&str>,
        tier: Option<&str>,
        at: Option<&str>,
    ) -> (String, Option<(f64, f64)>) {
        let canonical = raw_model.and_then(|m| self.match_model_cached(m));
        let display_model = canonical
            .clone()
            .or_else(|| raw_model.filter(|m| !m.is_empty()).map(str::to_owned))
            .unwrap_or_else(|| "unknown".into());
        let Some(key) = canonical else {
            return (display_model, None);
        };
        let Some(parsed) = self.models.get(&key) else {
            return (display_model, None);
        };
        if parsed.has_context_tiers {
            let usage = serde_json::json!({
                "total": tokens,
                "last": { "inputTokens": last_input }
            });
            let price = crate::usage::estimate_price_with_catalog(
                &usage,
                Some(&key),
                tier,
                self.catalog,
                at,
            );
            let pair = price.and_then(|p| {
                Some((
                    p.get("totalUsd")?.as_f64()?,
                    p.get("cacheSavingsUsd")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                ))
            });
            return (display_model, pair);
        }
        let fast = tier == Some("fast");
        let (slice, explicit_fast) = if fast && parsed.fast.is_some() {
            (parsed.fast.as_ref().unwrap(), true)
        } else {
            let Some(base) = parsed.base.as_ref() else {
                return (display_model, None);
            };
            (base, false)
        };
        let when = at
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or(self.now);
        let priced = slice.price(tokens, last_input, fast, explicit_fast, when);
        (display_model, Some(priced))
    }

    /// Parses one turn's `token_usage_json` using the zero-Value typed path for
    /// canonical persisted records, falling back to `serde_json::Value` for legacy
    /// or non-canonical payloads.
    pub(crate) fn parse_turn_usage(
        &mut self,
        raw_json: Option<&str>,
        fallback_model: Option<&str>,
        tier: Option<&str>,
        started_at: Option<&str>,
    ) -> ParsedTurnUsage {
        let Some(raw) = raw_json else {
            let model = fallback_model
                .and_then(|m| self.match_model_cached(m))
                .or_else(|| fallback_model.filter(|m| !m.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| "unknown".into());
            return ParsedTurnUsage {
                primary_model: Some(model.clone()),
                parts: vec![ModelUsage {
                    model,
                    tokens: None,
                    cost: None,
                    cache_savings: None,
                    known_requests: 0,
                    requests_complete: false,
                    usage_complete: false,
                }],
                speed: None,
                speed_sample: SpeedSampleKind::Missing,
            };
        };

        if let Ok(lean) = serde_json::from_str::<LeanTurnUsage>(raw) {
            let has_requests = lean.requests.as_ref().is_some_and(|r| !r.is_empty());
            if has_requests || lean.total.is_some() {
                let (speed, speed_sample) = lean.generation_speed.map_or(
                    (None, SpeedSampleKind::Missing),
                    LeanSpeed::into_trusted_classified,
                );
                if let Some(requests) = lean.requests.filter(|r| !r.is_empty()) {
                    // External Claude transcript imports lack child subagent logs;
                    // scheduled session turns recover parent + subagent usage together.
                    let is_claude_import = lean.source.as_deref() == Some("claudeImport");
                    let mut unique: BTreeMap<String, LeanRequest> = BTreeMap::new();
                    let mut anonymous: Vec<LeanRequest> = Vec::new();
                    for req in requests {
                        let id = req
                            .message_id
                            .as_deref()
                            .or(req.request_id.as_deref())
                            .map(str::to_owned);
                        if let Some(id) = id {
                            let new_out = req.total.as_ref().map_or(0, |t| t.output_tokens);
                            match unique.get_mut(&id) {
                                Some(prev) => {
                                    let prev_out =
                                        prev.total.as_ref().map_or(0, |t| t.output_tokens);
                                    if new_out >= prev_out {
                                        *prev = req;
                                    }
                                }
                                None => {
                                    unique.insert(id, req);
                                }
                            }
                        } else {
                            anonymous.push(req);
                        }
                    }
                    let mut parts = Vec::with_capacity(unique.len() + anonymous.len());
                    let mut parent_models: BTreeMap<String, u64> = BTreeMap::new();
                    for req in unique.into_values().chain(anonymous) {
                        let known = req.model.as_deref() != Some("<synthetic>")
                            && (req.message_id.is_some() || req.request_id.is_some());
                        let tokens = req.total.map(LeanTokens::into_tokens);
                        let last_input = req
                            .last
                            .and_then(|l| l.input_tokens)
                            .or_else(|| tokens.as_ref().map(|t| t.input_tokens))
                            .unwrap_or(0);
                        let at = req.observed_at.as_deref().or(started_at);
                        let req_model = req.model.as_deref().filter(|m| !m.is_empty());
                        let eff_model = match (req_model, fallback_model) {
                            (Some(rm), Some(fb))
                                if crate::usage::concrete_model_matches_alias(rm, fb) =>
                            {
                                Some(fb)
                            }
                            (Some(rm), _) => Some(rm),
                            (None, fb) => fb,
                        };
                        let (model, priced) = if let Some(ref t) = tokens {
                            self.price_tokens(t, last_input, eff_model, tier, at)
                        } else {
                            let m = eff_model
                                .and_then(|m| self.match_model_cached(m))
                                .or_else(|| eff_model.filter(|m| !m.is_empty()).map(str::to_owned))
                                .unwrap_or_else(|| "unknown".into());
                            (m, None)
                        };
                        if req.parent == Some(true) && model != "<synthetic>" {
                            *parent_models.entry(model.clone()).or_default() +=
                                tokens.as_ref().map_or(0, |t| t.total_tokens);
                        }
                        parts.push(ModelUsage {
                            model,
                            usage_complete: tokens.is_some() && !is_claude_import,
                            tokens,
                            cost: priced.map(|(c, _)| c),
                            cache_savings: priced.map(|(_, s)| s),
                            known_requests: u64::from(known),
                            requests_complete: known && !is_claude_import,
                        });
                    }
                    let primary_model = pick_primary_model(&parts, &parent_models);
                    return ParsedTurnUsage {
                        parts,
                        primary_model,
                        speed,
                        speed_sample,
                    };
                }
                if let Some(lean_total) = lean.total {
                    let tokens = lean_total.into_tokens();
                    let last_input = lean
                        .last
                        .and_then(|l| l.input_tokens)
                        .unwrap_or(tokens.input_tokens);
                    let (model, priced) =
                        self.price_tokens(&tokens, last_input, fallback_model, tier, started_at);
                    let primary_model = Some(model.clone());
                    return ParsedTurnUsage {
                        parts: vec![ModelUsage {
                            model,
                            usage_complete: true,
                            tokens: Some(tokens),
                            cost: priced.map(|(c, _)| c),
                            cache_savings: priced.map(|(_, s)| s),
                            known_requests: 0,
                            requests_complete: false,
                        }],
                        primary_model,
                        speed,
                        speed_sample,
                    };
                }
            }
        }

        // Legacy / non-canonical JSON fallback.
        let usage: Option<Value> = serde_json::from_str(raw).ok();
        let (speed, speed_sample) = usage
            .as_ref()
            .map_or((None, SpeedSampleKind::Missing), speed_from_value);
        let parts = components(
            usage.as_ref(),
            fallback_model,
            tier,
            self.catalog,
            started_at,
        );
        let mut parent_models: BTreeMap<String, u64> = BTreeMap::new();
        if let Some(requests) = usage
            .as_ref()
            .and_then(|u| u["requests"].as_array())
            .filter(|r| !r.is_empty())
        {
            for r in request_snapshots(requests) {
                if r.get("parent").and_then(Value::as_bool) == Some(true) {
                    if let Some(raw_m) = r["model"]
                        .as_str()
                        .filter(|m| !m.is_empty() && *m != "<synthetic>")
                    {
                        let m = match fallback_model {
                            Some(fb) if crate::usage::concrete_model_matches_alias(raw_m, fb) => fb,
                            _ => raw_m,
                        };
                        let canonical = self.match_model_cached(m).unwrap_or_else(|| m.to_owned());
                        let tok = Tokens::parse(&r["total"]).map_or(0, |t| t.total_tokens);
                        *parent_models.entry(canonical).or_default() += tok;
                    }
                }
            }
        }
        let primary_model = pick_primary_model(&parts, &parent_models);
        ParsedTurnUsage {
            parts,
            primary_model,
            speed,
            speed_sample,
        }
    }
}

/// Keep the largest response snapshot per native ID. IDs are unique within
/// the owning turn; anonymous records remain unknown rather than guessed calls.
pub(crate) fn request_snapshots(requests: &[Value]) -> Vec<&Value> {
    let mut unique: BTreeMap<&str, &Value> = BTreeMap::new();
    let mut anonymous = Vec::new();
    for request in requests {
        if let Some(id) = request["messageId"]
            .as_str()
            .or(request["requestId"].as_str())
        {
            let previous = unique.entry(id).or_insert(request);
            let output = |v: &Value| {
                v.pointer("/total/outputTokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            };
            if output(request) >= output(previous) {
                *previous = request;
            }
        } else {
            anonymous.push(request);
        }
    }
    unique.into_values().chain(anonymous).collect()
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageSum {
    pub turns: u64,
    pub usage_turns: u64,
    pub partial_usage_turns: u64,
    pub tokens: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub known_requests: u64,
    pub requests: Option<u64>,
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_savings_usd: Option<f64>,
    pub unpriced_tokens: u64,
}

impl UsageSum {
    pub fn empty() -> Self {
        Self {
            cost_usd: Some(0.0),
            requests: Some(0),
            ..Self::default()
        }
    }
    /// Call once per turn for this group; a model can have many requests in it.
    pub fn add_turn(&mut self, rows: &[ModelUsage]) {
        if self.turns == 0 {
            self.cost_usd = None;
        }
        self.turns += 1;
        self.partial_usage_turns += u64::from(rows.iter().any(|r| !r.usage_complete));
        self.usage_turns += u64::from(rows.iter().any(|r| r.tokens.is_some()));
        for row in rows {
            self.known_requests += row.known_requests;
            self.requests = self
                .requests
                .filter(|_| row.requests_complete)
                .map(|n| n + row.known_requests);
            if let Some(t) = &row.tokens {
                self.tokens = self.tokens.saturating_add(t.total_tokens);
                self.input_tokens = self.input_tokens.saturating_add(t.input_tokens);
                self.cached_tokens = self.cached_tokens.saturating_add(t.cached_input_tokens);
                self.cache_write_tokens = self
                    .cache_write_tokens
                    .saturating_add(t.cache_write_input_tokens);
                self.output_tokens = self.output_tokens.saturating_add(t.output_tokens);
                self.reasoning_tokens = self
                    .reasoning_tokens
                    .saturating_add(t.reasoning_output_tokens);
                if row.cost.is_none() {
                    self.unpriced_tokens = self.unpriced_tokens.saturating_add(t.total_tokens);
                }
            }
            if let Some(cost) = row.cost {
                self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + cost);
            }
            if let Some(savings) = row.cache_savings {
                self.cache_savings_usd = Some(self.cache_savings_usd.unwrap_or(0.0) + savings);
            }
        }
    }

    pub fn merge_from(&mut self, other: &UsageSum) {
        if other.turns == 0 {
            return;
        }
        if self.turns == 0 {
            self.cost_usd = None;
        }
        self.turns += other.turns;
        self.usage_turns += other.usage_turns;
        self.partial_usage_turns += other.partial_usage_turns;
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(other.cached_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
        self.known_requests += other.known_requests;
        self.requests = self.requests.zip(other.requests).map(|(a, b)| a + b);
        if let Some(cost) = other.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + cost);
        }
        if let Some(savings) = other.cache_savings_usd {
            self.cache_savings_usd = Some(self.cache_savings_usd.unwrap_or(0.0) + savings);
        }
        self.unpriced_tokens = self.unpriced_tokens.saturating_add(other.unpriced_tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn accounting_request_snapshots_keep_latest_and_unknown_prices_preserve_priced_siblings() {
        let usage = json!({"total":{"inputTokens":999999,"outputTokens":999999},"requests":[
            {"messageId":"same","model":"gpt-6.1-sol","total":{"inputTokens":100,"outputTokens":1}},
            {"messageId":"same","model":"gpt-6.1-sol","total":{"inputTokens":100,"outputTokens":10}},
            {"messageId":"child","model":"unpriced-child","total":{"inputTokens":200,"cachedInputTokens":80,"cacheWriteInputTokens":20,"outputTokens":30,"reasoningOutputTokens":5}}
        ]});
        let parts = components(
            Some(&usage),
            Some("parent"),
            None,
            crate::usage::pricing(),
            None,
        );
        assert_eq!(parts.len(), 2);
        let mut sum = UsageSum::empty();
        sum.add_turn(&parts);
        assert_eq!(sum.turns, 1);
        assert_eq!(sum.requests, Some(2));
        assert_eq!(sum.tokens, 340);
        assert_eq!(sum.cached_tokens, 80);
        assert_eq!(sum.cache_write_tokens, 20);
        assert_eq!(sum.reasoning_tokens, 5);
        assert_eq!(sum.unpriced_tokens, 230);
        assert!(sum.cost_usd.unwrap() > 0.0);
        assert_eq!(
            crate::usage::public_usage(&usage).unwrap()["total"]["totalTokens"],
            340
        );
        let price = crate::usage::estimate_price(&usage, Some("parent"), None).unwrap();
        assert_eq!(price["unpricedTokens"], 230);
        assert!((price["totalUsd"].as_f64().unwrap() - sum.cost_usd.unwrap()).abs() < 1e-12);
    }

    #[test]
    fn accounting_legacy_flat_usage_is_normalized_and_imported_request_coverage_is_partial() {
        let raw = json!({"input_tokens":100,"cache_read_input_tokens":20,"cache_creation_input_tokens":10,"output_tokens":5});
        let parts = components(
            Some(&raw),
            Some("claude-opus-5-5"),
            None,
            crate::usage::pricing(),
            None,
        );
        let mut sum = UsageSum::empty();
        sum.add_turn(&parts);
        assert_eq!(sum.tokens, 135);
        assert_eq!(sum.input_tokens, 130);
        assert!(sum.requests.is_none());
        assert_eq!(
            crate::usage::public_usage(&raw).unwrap()["total"]["totalTokens"],
            135
        );
        assert!(crate::usage::estimate_price(&raw, Some("claude-opus-5-5"), None).is_some());
        let imported = json!({"source":"claudeImport","requests":[{"messageId":"parent","model":"claude-opus-5-5","total":{"inputTokens":100,"outputTokens":5}}]});
        let mut sum = UsageSum::empty();
        sum.add_turn(&components(
            Some(&imported),
            None,
            None,
            crate::usage::pricing(),
            None,
        ));
        assert_eq!(sum.usage_turns, 1);
        assert_eq!(sum.partial_usage_turns, 1);
        assert_eq!(sum.known_requests, 1);
        assert!(sum.requests.is_none());
    }

    #[test]
    fn fast_catalog_matches_components_and_filters_speed_snapshots() {
        let now: DateTime<Utc> = "2026-11-29T12:00:00Z".parse().unwrap();
        let catalog = crate::usage::pricing();
        let mut fast = CatalogPricing::new(catalog, now);
        let usage = json!({
            "total":{"inputTokens":300,"cachedInputTokens":100,"outputTokens":40},
            "requests":[
                {"messageId":"p1","parent":true,"model":"claude-opus-5-5","total":{"inputTokens":200,"cachedInputTokens":80,"cacheWriteInputTokens":20,"outputTokens":30},"last":{"inputTokens":200}},
                {"messageId":"c1","parent":false,"model":"gpt-6.1-sol","total":{"inputTokens":100,"cachedInputTokens":20,"outputTokens":10},"last":{"inputTokens":100}}
            ],
            "generationSpeed":{
                "splitMethod":"parentStreamedRequests",
                "outputTokens":30,"outputTimeMs":500,
                "firstTokenMs":250.0,"firstTokenRequests":2
            }
        });
        let raw = usage.to_string();
        let parsed =
            fast.parse_turn_usage(Some(&raw), Some("opus"), None, Some("2026-11-29T10:00:00Z"));
        let slow = components(
            Some(&usage),
            Some("opus"),
            None,
            catalog,
            Some("2026-11-29T10:00:00Z"),
        );
        let mut s_fast = UsageSum::empty();
        s_fast.add_turn(&parsed.parts);
        let mut s_slow = UsageSum::empty();
        s_slow.add_turn(&slow);
        assert_eq!(s_fast.tokens, s_slow.tokens);
        assert_eq!(s_fast.cached_tokens, s_slow.cached_tokens);
        assert_eq!(s_fast.requests, s_slow.requests);
        assert!((s_fast.cost_usd.unwrap() - s_slow.cost_usd.unwrap()).abs() < 1e-12);
        assert!(
            (s_fast.cache_savings_usd.unwrap() - s_slow.cache_savings_usd.unwrap()).abs() < 1e-12
        );
        assert_eq!(parsed.primary_model.as_deref(), Some("claude-opus-5-5"));
        let sp = parsed.speed.unwrap();
        assert_eq!(sp.output_tokens, 30);
        assert_eq!(sp.output_time_ms, 500);
        assert_eq!(sp.first_token_requests, 2);
        assert!((sp.first_token_ms_sum - 500.0).abs() < 1e-12);
        assert_eq!(parsed.speed_sample, SpeedSampleKind::Trusted);

        // Prefill, decode, burst and sub-agent exclusions are extracted when present.
        let mut detailed = usage.clone();
        detailed["generationSpeed"]["llmRequests"] = json!(5);
        detailed["generationSpeed"]["burstRequests"] = json!(1);
        detailed["generationSpeed"]["subagentOutputTokens"] = json!(120);
        detailed["generationSpeed"]["llmTimeMs"] = json!(800);
        detailed["generationSpeed"]["prefillTokens"] = json!(2000);
        detailed["generationSpeed"]["prefillTokensPerSecond"] = json!(1000.0);
        detailed["generationSpeed"]["decodeTokens"] = json!(25);
        detailed["generationSpeed"]["decodeMs"] = json!(250);
        let parsed_detailed =
            fast.parse_turn_usage(Some(&detailed.to_string()), Some("opus"), None, None);
        let spd = parsed_detailed.speed.unwrap();
        assert_eq!(spd.llm_requests, 5);
        assert_eq!(spd.burst_requests, 1);
        assert_eq!(spd.subagent_output_tokens, 120);
        assert_eq!(spd.llm_time_ms, 800);
        assert_eq!(spd.prefill_tokens, 2000);
        assert!((spd.prefill_time_ms - 2000.0).abs() < 1e-9);
        assert_eq!(spd.decode_tokens, 25);
        assert_eq!(spd.decode_time_ms, 250);

        // Legacy splitMethod="streamedRequests" must be ignored and marked Untrusted.
        let mut legacy = usage.clone();
        legacy["generationSpeed"]["splitMethod"] = json!("streamedRequests");
        let parsed_legacy =
            fast.parse_turn_usage(Some(&legacy.to_string()), Some("opus"), None, None);
        assert!(parsed_legacy.speed.is_none());
        assert_eq!(parsed_legacy.speed_sample, SpeedSampleKind::Untrusted);

        // Trusted record with zero timed output is classified as TrustedNoOutput.
        let mut no_out = usage.clone();
        no_out["generationSpeed"]["outputTokens"] = json!(0);
        no_out["generationSpeed"]["outputTimeMs"] = json!(0);
        no_out["generationSpeed"]["firstTokenRequests"] = json!(0);
        let parsed_no_out =
            fast.parse_turn_usage(Some(&no_out.to_string()), Some("opus"), None, None);
        assert_eq!(parsed_no_out.speed_sample, SpeedSampleKind::TrustedNoOutput);
    }
}
