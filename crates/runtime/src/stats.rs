//! Indexed turn summaries; never load transcript/tool payloads or contact a harness.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::{bail, Result};
use chrono::{
    DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone,
    Timelike, Utc,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use crate::usage_accounting::{
    CatalogPricing, ModelUsage, SpeedSampleKind, TrustedSpeed, UsageSum,
};
use crate::Supervisor;

enum Zone {
    Iana(chrono_tz::Tz),
    Offset(FixedOffset),
}

impl Zone {
    fn parse(raw: &str) -> Result<Self> {
        if let Ok(minutes) = raw.parse::<i32>() {
            // Signed minutes east of UTC (the inverse of JS getTimezoneOffset).
            if (-840..=840).contains(&minutes) {
                return Ok(Self::Offset(FixedOffset::east_opt(minutes * 60).unwrap()));
            }
        } else if let Ok(zone) = raw.parse::<chrono_tz::Tz>() {
            return Ok(Self::Iana(zone));
        }
        bail!("tz must be an IANA timezone or minutes east of UTC (-840..840)")
    }

    fn date(&self, at: DateTime<Utc>) -> NaiveDate {
        match self {
            Self::Iana(zone) => at.with_timezone(zone).date_naive(),
            Self::Offset(zone) => at.with_timezone(zone).date_naive(),
        }
    }

    fn hour(&self, at: DateTime<Utc>) -> u32 {
        match self {
            Self::Iana(zone) => at.with_timezone(zone).hour(),
            Self::Offset(zone) => at.with_timezone(zone).hour(),
        }
    }

    fn weekday(&self, at: DateTime<Utc>) -> usize {
        match self {
            Self::Iana(zone) => at.with_timezone(zone).weekday().num_days_from_monday() as usize,
            Self::Offset(zone) => at.with_timezone(zone).weekday().num_days_from_monday() as usize,
        }
    }

    fn local_dt(&self, at: DateTime<Utc>) -> NaiveDateTime {
        match self {
            Self::Iana(zone) => at.with_timezone(zone).naive_local(),
            Self::Offset(zone) => at.with_timezone(zone).naive_local(),
        }
    }

    /// Resolve a civil local `(date, hour:00:00)` to a UTC instant.
    /// Uses `.earliest()` on DST fall-back repeats and advances minute-by-minute
    /// across a nonexistent spring-forward gap.
    fn civil_hour_to_utc(&self, date: NaiveDate, hour: u32) -> DateTime<Utc> {
        let naive = date.and_hms_opt(hour, 0, 0).unwrap();
        match self {
            Self::Offset(off) => off
                .from_local_datetime(&naive)
                .single()
                .unwrap()
                .with_timezone(&Utc),
            Self::Iana(tz) => match tz.from_local_datetime(&naive) {
                chrono::LocalResult::Single(dt) => dt.with_timezone(&Utc),
                chrono::LocalResult::Ambiguous(first, _) => first.with_timezone(&Utc),
                chrono::LocalResult::None => {
                    let mut probe = naive + Duration::minutes(1);
                    for _ in 0..180 {
                        if let Some(dt) = tz.from_local_datetime(&probe).earliest() {
                            return dt.with_timezone(&Utc);
                        }
                        probe += Duration::minutes(1);
                    }
                    naive.and_utc()
                }
            },
        }
    }
}

const ORIGINS: [&str; 5] = ["owner", "guest", "agent", "automation", "unknown"];
const MAX_THREADS: usize = 300;
pub const CUSTOM_MIN_SECS: i64 = 5 * 60;
pub const CUSTOM_MAX_SECS: i64 = 365 * 86_400;

fn parse_custom_bounds(
    start: Option<&str>,
    end: Option<&str>,
) -> Result<(DateTime<Utc>, DateTime<Utc>)> {
    let Some(start_raw) = start else {
        bail!("range=custom requires start and end RFC 3339 timestamps");
    };
    let Some(end_raw) = end else {
        bail!("range=custom requires start and end RFC 3339 timestamps");
    };
    let start_dt = DateTime::parse_from_rfc3339(start_raw)
        .map_err(|_| anyhow::anyhow!("start must be a valid RFC 3339 timestamp"))?
        .with_timezone(&Utc);
    let end_dt = DateTime::parse_from_rfc3339(end_raw)
        .map_err(|_| anyhow::anyhow!("end must be a valid RFC 3339 timestamp"))?
        .with_timezone(&Utc);
    let span = end_dt - start_dt;
    if span < Duration::seconds(CUSTOM_MIN_SECS) || span > Duration::seconds(CUSTOM_MAX_SECS) {
        bail!("custom window must be between 5 minutes and 365 days");
    }
    Ok((start_dt, end_dt))
}

fn is_standard_range(range: &str) -> bool {
    matches!(range, "1h" | "24h" | "7d" | "30d" | "all" | "today")
}

pub fn validate_query(range: &str, tz: &str) -> Result<()> {
    validate_query_bounds(range, tz, None, None)
}

pub fn validate_query_bounds(
    range: &str,
    tz: &str,
    start: Option<&str>,
    end: Option<&str>,
) -> Result<()> {
    Zone::parse(tz)?;
    if range == "custom" {
        parse_custom_bounds(start, end)?;
        return Ok(());
    }
    if start.is_some() || end.is_some() {
        bail!("start and end are only valid when range=custom");
    }
    anyhow::ensure!(
        is_standard_range(range),
        "range must be 1h, 24h, 7d, 30d, all, today or custom"
    );
    Ok(())
}
pub fn validate_origin(origin: &str) -> Result<()> {
    anyhow::ensure!(
        origin == "all" || ORIGINS.contains(&origin),
        "origin must be all, owner, guest, agent, automation or unknown"
    );
    Ok(())
}

#[derive(Clone)]
struct BucketSpec {
    key: String,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    partial: bool,
}

struct WindowPlan {
    kind: &'static str,
    granularity: &'static str,
    window_start: Option<DateTime<Utc>>,
    window_end: DateTime<Utc>,
    prev_start: Option<DateTime<Utc>>,
    prev_end: Option<DateTime<Utc>>,
    buckets: Vec<BucketSpec>,
}

fn iso_utc(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn prev_6h_slot(date: NaiveDate, hour: u32) -> (NaiveDate, u32) {
    if hour >= 6 {
        (date, hour - 6)
    } else {
        (date - Duration::days(1), 18)
    }
}

fn next_6h_slot(date: NaiveDate, hour: u32) -> (NaiveDate, u32) {
    if hour < 18 {
        (date, hour + 6)
    } else {
        (date + Duration::days(1), 0)
    }
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn floor_5m_utc(zone: &Zone, at: DateTime<Utc>) -> DateTime<Utc> {
    let local = zone.local_dt(at);
    let rem = Duration::seconds(((local.minute() % 5) * 60 + local.second()) as i64)
        + Duration::nanoseconds(local.nanosecond() as i64);
    at - rem
}

fn floor_hour_utc(zone: &Zone, at: DateTime<Utc>) -> DateTime<Utc> {
    let local = zone.local_dt(at);
    let rem = Duration::seconds((local.minute() * 60 + local.second()) as i64)
        + Duration::nanoseconds(local.nanosecond() as i64);
    at - rem
}

fn build_custom_buckets(
    zone: &Zone,
    start_dt: DateTime<Utc>,
    end_dt: DateTime<Utc>,
) -> (&'static str, Vec<BucketSpec>) {
    let span = end_dt - start_dt;
    let granularity = if span <= Duration::hours(2) {
        "5m"
    } else if span <= Duration::hours(48) {
        "hour"
    } else if span <= Duration::days(10) {
        "6h"
    } else if span <= Duration::days(45) {
        "day"
    } else if span <= Duration::days(210) {
        "week"
    } else {
        "month"
    };

    let mut buckets = Vec::new();
    match granularity {
        "5m" | "hour" => {
            let step = if granularity == "5m" {
                Duration::minutes(5)
            } else {
                Duration::hours(1)
            };
            let mut cur = if granularity == "5m" {
                floor_5m_utc(zone, start_dt)
            } else {
                floor_hour_utc(zone, start_dt)
            };
            while cur < end_dt {
                let full_end = cur + step;
                let eff_start = cur.max(start_dt);
                let eff_end = full_end.min(end_dt);
                let partial = eff_start > cur || eff_end < full_end;
                buckets.push(BucketSpec {
                    key: iso_utc(cur),
                    start: eff_start,
                    end: eff_end,
                    partial,
                });
                cur = full_end;
            }
        }
        "6h" => {
            let local_start = zone.local_dt(start_dt);
            let mut slot = (local_start.date(), (local_start.hour() / 6) * 6);
            loop {
                let cur = zone.civil_hour_to_utc(slot.0, slot.1);
                if cur >= end_dt {
                    break;
                }
                let next = next_6h_slot(slot.0, slot.1);
                let full_end = zone.civil_hour_to_utc(next.0, next.1);
                let eff_start = cur.max(start_dt);
                let eff_end = full_end.min(end_dt);
                let partial = eff_start > cur || eff_end < full_end;
                buckets.push(BucketSpec {
                    key: iso_utc(cur),
                    start: eff_start,
                    end: eff_end,
                    partial,
                });
                slot = next;
            }
        }
        "day" => {
            let mut d = zone.date(start_dt);
            loop {
                let cur = zone.civil_hour_to_utc(d, 0);
                if cur >= end_dt {
                    break;
                }
                let next_d = d + Duration::days(1);
                let full_end = zone.civil_hour_to_utc(next_d, 0);
                let eff_start = cur.max(start_dt);
                let eff_end = full_end.min(end_dt);
                let partial = eff_start > cur || eff_end < full_end;
                buckets.push(BucketSpec {
                    key: d.to_string(),
                    start: eff_start,
                    end: eff_end,
                    partial,
                });
                d = next_d;
            }
        }
        "week" => {
            let mut d = week_monday(zone.date(start_dt));
            loop {
                let cur = zone.civil_hour_to_utc(d, 0);
                if cur >= end_dt {
                    break;
                }
                let next_d = d + Duration::days(7);
                let full_end = zone.civil_hour_to_utc(next_d, 0);
                let eff_start = cur.max(start_dt);
                let eff_end = full_end.min(end_dt);
                let partial = eff_start > cur || eff_end < full_end;
                buckets.push(BucketSpec {
                    key: d.to_string(),
                    start: eff_start,
                    end: eff_end,
                    partial,
                });
                d = next_d;
            }
        }
        _ => {
            let sd = zone.date(start_dt);
            let (mut y, mut m) = (sd.year(), sd.month());
            loop {
                let cur_d = NaiveDate::from_ymd_opt(y, m, 1).unwrap();
                let cur = zone.civil_hour_to_utc(cur_d, 0);
                if cur >= end_dt {
                    break;
                }
                let (ny, nm) = next_month(y, m);
                let next_d = NaiveDate::from_ymd_opt(ny, nm, 1).unwrap();
                let full_end = zone.civil_hour_to_utc(next_d, 0);
                let eff_start = cur.max(start_dt);
                let eff_end = full_end.min(end_dt);
                let partial = eff_start > cur || eff_end < full_end;
                buckets.push(BucketSpec {
                    key: format!("{y:04}-{m:02}"),
                    start: eff_start,
                    end: eff_end,
                    partial,
                });
                y = ny;
                m = nm;
            }
        }
    }
    (granularity, buckets)
}

fn build_window_plan(
    range: &str,
    zone: &Zone,
    now: DateTime<Utc>,
    custom_bounds: Option<(DateTime<Utc>, DateTime<Utc>)>,
) -> Result<WindowPlan> {
    match range {
        "1h" => {
            let floored = floor_5m_utc(zone, now);
            let (last_start, last_partial) = if floored == now {
                (now - Duration::minutes(5), false)
            } else {
                (floored, true)
            };
            let buckets: Vec<BucketSpec> = (0..12)
                .map(|i| {
                    let b_start = last_start - Duration::minutes(5 * (11 - i));
                    let full_end = b_start + Duration::minutes(5);
                    let partial = i == 11 && last_partial;
                    BucketSpec {
                        key: iso_utc(b_start),
                        start: b_start,
                        end: full_end.min(now),
                        partial,
                    }
                })
                .collect();
            let ws = buckets[0].start;
            let elapsed = now - ws;
            Ok(WindowPlan {
                kind: "rolling",
                granularity: "5m",
                window_start: Some(ws),
                window_end: now,
                prev_start: Some(ws - elapsed),
                prev_end: Some(ws),
                buckets,
            })
        }
        "24h" => {
            let floored = floor_hour_utc(zone, now);
            let (last_start, last_partial) = if floored == now {
                (now - Duration::hours(1), false)
            } else {
                (floored, true)
            };
            let buckets: Vec<BucketSpec> = (0..24)
                .map(|i| {
                    let b_start = last_start - Duration::hours(23 - i);
                    let full_end = b_start + Duration::hours(1);
                    let partial = i == 23 && last_partial;
                    BucketSpec {
                        key: iso_utc(b_start),
                        start: b_start,
                        end: full_end.min(now),
                        partial,
                    }
                })
                .collect();
            let ws = buckets[0].start;
            let elapsed = now - ws;
            Ok(WindowPlan {
                kind: "rolling",
                granularity: "hour",
                window_start: Some(ws),
                window_end: now,
                prev_start: Some(ws - elapsed),
                prev_end: Some(ws),
                buckets,
            })
        }
        "7d" => {
            let local_now = zone.local_dt(now);
            let cur_slot = (local_now.date(), (local_now.hour() / 6) * 6);
            let cur_utc = zone.civil_hour_to_utc(cur_slot.0, cur_slot.1);
            let (last_slot, last_partial) = if cur_utc == now {
                (prev_6h_slot(cur_slot.0, cur_slot.1), false)
            } else {
                (cur_slot, true)
            };
            let mut slots = Vec::with_capacity(28);
            let mut s = last_slot;
            for _ in 0..28 {
                slots.push(s);
                s = prev_6h_slot(s.0, s.1);
            }
            slots.reverse();
            let buckets: Vec<BucketSpec> = slots
                .into_iter()
                .enumerate()
                .map(|(i, (d, h))| {
                    let b_start = zone.civil_hour_to_utc(d, h);
                    let ns = next_6h_slot(d, h);
                    let full_end = zone.civil_hour_to_utc(ns.0, ns.1);
                    let partial = i == 27 && last_partial;
                    BucketSpec {
                        key: iso_utc(b_start),
                        start: b_start,
                        end: full_end.min(now),
                        partial,
                    }
                })
                .collect();
            let ws = buckets[0].start;
            let elapsed = now - ws;
            Ok(WindowPlan {
                kind: "rolling",
                granularity: "6h",
                window_start: Some(ws),
                window_end: now,
                prev_start: Some(ws - elapsed),
                prev_end: Some(ws),
                buckets,
            })
        }
        "30d" => {
            let today = zone.date(now);
            let today_utc = zone.civil_hour_to_utc(today, 0);
            let (last_day, last_partial) = if today_utc == now {
                (today - Duration::days(1), false)
            } else {
                (today, true)
            };
            let buckets: Vec<BucketSpec> = (0..30)
                .map(|i| {
                    let d = last_day - Duration::days(29 - i);
                    let b_start = zone.civil_hour_to_utc(d, 0);
                    let full_end = zone.civil_hour_to_utc(d + Duration::days(1), 0);
                    let partial = i == 29 && last_partial;
                    BucketSpec {
                        key: d.to_string(),
                        start: b_start,
                        end: full_end.min(now),
                        partial,
                    }
                })
                .collect();
            let ws = buckets[0].start;
            let elapsed = now - ws;
            Ok(WindowPlan {
                kind: "rolling",
                granularity: "day",
                window_start: Some(ws),
                window_end: now,
                prev_start: Some(ws - elapsed),
                prev_end: Some(ws),
                buckets,
            })
        }
        "today" => {
            let today = zone.date(now);
            let yesterday = today - Duration::days(1);
            let ws = zone.civil_hour_to_utc(today, 0);
            let ps = zone.civil_hour_to_utc(yesterday, 0);
            Ok(WindowPlan {
                kind: "calendar",
                granularity: "hour",
                window_start: Some(ws),
                window_end: now,
                prev_start: Some(ps),
                prev_end: Some(ws),
                buckets: Vec::new(),
            })
        }
        "all" => Ok(WindowPlan {
            kind: "all",
            granularity: "day",
            window_start: None,
            window_end: now,
            prev_start: None,
            prev_end: None,
            buckets: Vec::new(),
        }),
        "custom" => {
            let (start_dt, end_dt) =
                custom_bounds.ok_or_else(|| anyhow::anyhow!("missing custom window bounds"))?;
            let (granularity, buckets) = build_custom_buckets(zone, start_dt, end_dt);
            let span = end_dt - start_dt;
            Ok(WindowPlan {
                kind: "custom",
                granularity,
                window_start: Some(start_dt),
                window_end: end_dt,
                prev_start: Some(start_dt - span),
                prev_end: Some(start_dt),
                buckets,
            })
        }
        _ => bail!("range must be 1h, 24h, 7d, 30d, all, today or custom"),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Bucket {
    #[serde(flatten)]
    usage: UsageSum,
    failed: u64,
}
impl Bucket {
    fn empty() -> Self {
        Self {
            usage: UsageSum::empty(),
            failed: 0,
        }
    }
    fn add(&mut self, failed: bool, rows: &[ModelUsage]) {
        self.failed += u64::from(failed);
        self.usage.add_turn(rows);
    }
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SeriesTotals {
    turns: u64,
    tokens: u64,
    input_tokens: u64,
    cached_tokens: u64,
    cache_write_tokens: u64,
    output_tokens: u64,
    cost_usd: Option<f64>,
    unpriced_tokens: u64,
}

impl SeriesTotals {
    fn empty() -> Self {
        Self {
            cost_usd: Some(0.0),
            ..Self::default()
        }
    }

    fn add_turn(&mut self, rows: &[ModelUsage]) {
        if self.turns == 0 {
            self.cost_usd = None;
        }
        self.turns += 1;
        for row in rows {
            if let Some(t) = &row.tokens {
                self.tokens = self.tokens.saturating_add(t.total_tokens);
                self.input_tokens = self.input_tokens.saturating_add(t.input_tokens);
                self.cached_tokens = self.cached_tokens.saturating_add(t.cached_input_tokens);
                self.cache_write_tokens = self
                    .cache_write_tokens
                    .saturating_add(t.cache_write_input_tokens);
                self.output_tokens = self.output_tokens.saturating_add(t.output_tokens);
                if row.cost.is_none() {
                    self.unpriced_tokens = self.unpriced_tokens.saturating_add(t.total_tokens);
                }
            }
            if let Some(cost) = row.cost {
                self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + cost);
            }
        }
    }

    fn merge_from(&mut self, other: &SeriesTotals) {
        if other.turns == 0 {
            return;
        }
        if self.turns == 0 {
            self.cost_usd = None;
        }
        self.turns += other.turns;
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_tokens = self.cached_tokens.saturating_add(other.cached_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        if let Some(cost) = other.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + cost);
        }
        self.unpriced_tokens = self.unpriced_tokens.saturating_add(other.unpriced_tokens);
    }
}

struct SeriesBucketAcc {
    totals: SeriesTotals,
    by_model: BTreeMap<String, SeriesTotals>,
    by_family: BTreeMap<&'static str, SeriesTotals>,
}

impl SeriesBucketAcc {
    fn empty() -> Self {
        Self {
            totals: SeriesTotals::empty(),
            by_model: BTreeMap::new(),
            by_family: BTreeMap::new(),
        }
    }

    fn add_turn(
        &mut self,
        parts: &[ModelUsage],
        per_model: &BTreeMap<&str, Vec<ModelUsage>>,
        per_family: &BTreeMap<&'static str, Vec<ModelUsage>>,
    ) {
        self.totals.add_turn(parts);
        for (model, rows) in per_model {
            self.by_model
                .entry((*model).to_owned())
                .or_insert_with(SeriesTotals::empty)
                .add_turn(rows);
        }
        for (family, rows) in per_family {
            self.by_family
                .entry(*family)
                .or_insert_with(SeriesTotals::empty)
                .add_turn(rows);
        }
    }

    fn merge_from(&mut self, other: SeriesBucketAcc) {
        self.totals.merge_from(&other.totals);
        for (model, totals) in other.by_model {
            self.by_model
                .entry(model)
                .or_insert_with(SeriesTotals::empty)
                .merge_from(&totals);
        }
        for (family, totals) in other.by_family {
            self.by_family
                .entry(family)
                .or_insert_with(SeriesTotals::empty)
                .merge_from(&totals);
        }
    }

    fn into_json(
        self,
        key: String,
        start: Option<DateTime<Utc>>,
        end: Option<DateTime<Utc>>,
        partial: bool,
    ) -> Value {
        let mut by_model: Vec<_> = self.by_model.into_iter().collect();
        by_model.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then_with(|| a.0.cmp(&b.0)));
        let mut by_family: Vec<_> = self.by_family.into_iter().collect();
        by_family.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then_with(|| a.0.cmp(b.0)));
        let mut v = json!(self.totals);
        v["key"] = json!(key);
        if let Some(s) = start {
            v["start"] = json!(iso_utc(s));
        }
        if let Some(e) = end {
            v["end"] = json!(iso_utc(e));
        }
        if partial {
            v["partial"] = json!(true);
        }
        v["byModel"] = json!(by_model
            .into_iter()
            .map(|(model, entry)| {
                let mut m = json!(entry);
                m["model"] = json!(model);
                m
            })
            .collect::<Vec<_>>());
        v["byFamily"] = json!(by_family
            .into_iter()
            .map(|(family, entry)| {
                let mut f = json!(entry);
                f["family"] = json!(family);
                f
            })
            .collect::<Vec<_>>());
        v
    }
}

#[derive(Default)]
struct SpeedAcc {
    speed_turns: u64,
    output_tokens: u64,
    output_time_ms: u64,
    first_token_ms_sum: f64,
    first_token_requests: u64,
    llm_requests: u64,
    burst_requests: u64,
    subagent_output_tokens: u64,
    llm_time_ms: u64,
    prefill_tokens: u64,
    prefill_time_ms: f64,
    decode_tokens: u64,
    decode_time_ms: u64,
}

impl SpeedAcc {
    fn add(&mut self, speed: TrustedSpeed) {
        if speed.output_tokens > 0 && speed.output_time_ms > 0 {
            self.speed_turns += 1;
            self.output_tokens = self.output_tokens.saturating_add(speed.output_tokens);
            self.output_time_ms = self.output_time_ms.saturating_add(speed.output_time_ms);
        }
        if speed.first_token_requests > 0 && speed.first_token_ms_sum > 0.0 {
            self.first_token_ms_sum += speed.first_token_ms_sum;
            self.first_token_requests = self
                .first_token_requests
                .saturating_add(speed.first_token_requests);
        }
        self.llm_requests = self.llm_requests.saturating_add(speed.llm_requests);
        self.burst_requests = self.burst_requests.saturating_add(speed.burst_requests);
        self.subagent_output_tokens = self
            .subagent_output_tokens
            .saturating_add(speed.subagent_output_tokens);
        self.llm_time_ms = self.llm_time_ms.saturating_add(speed.llm_time_ms);
        if speed.prefill_tokens > 0 && speed.prefill_time_ms > 0.0 {
            self.prefill_tokens = self.prefill_tokens.saturating_add(speed.prefill_tokens);
            self.prefill_time_ms += speed.prefill_time_ms;
        }
        if speed.decode_tokens > 0 && speed.decode_time_ms > 0 {
            self.decode_tokens = self.decode_tokens.saturating_add(speed.decode_tokens);
            self.decode_time_ms = self.decode_time_ms.saturating_add(speed.decode_time_ms);
        }
    }
}

#[derive(Default)]
struct EfficiencyAcc {
    turns: u64,
    completed: u64,
    failed: u64,
    interrupted: u64,
    stopped: u64,
    durations: Vec<u64>,
    speed: SpeedAcc,
    excluded_untrusted_turns: u64,
    excluded_tool_or_empty_turns: u64,
    excluded_subagent_turns: u64,
    excluded_no_sample_turns: u64,
}

impl EfficiencyAcc {
    fn record_turn(
        &mut self,
        status: &str,
        failed: bool,
        interrupted: bool,
        stopped: bool,
        term_ms: Option<u64>,
        speed: Option<TrustedSpeed>,
        speed_sample: SpeedSampleKind,
        is_subagent_turn: bool,
    ) {
        self.turns += 1;
        self.completed += u64::from(status == "completed");
        self.failed += u64::from(failed);
        // An owner stop before any output is "stopped", not "interrupted".
        self.interrupted += u64::from(interrupted);
        self.stopped += u64::from(stopped);
        if let Some(ms) = term_ms {
            self.durations.push(ms);
        }
        if let Some(sp) = speed {
            self.speed.add(sp);
        }
        match speed_sample {
            SpeedSampleKind::Trusted => {}
            SpeedSampleKind::Untrusted => self.excluded_untrusted_turns += 1,
            SpeedSampleKind::TrustedNoOutput => self.excluded_tool_or_empty_turns += 1,
            SpeedSampleKind::Missing => {
                if is_subagent_turn {
                    self.excluded_subagent_turns += 1;
                } else {
                    self.excluded_no_sample_turns += 1;
                }
            }
        }
    }
}

fn efficiency_row_json(model: String, mut eff: EfficiencyAcc) -> Value {
    let (e_avg, e_p50) = duration_stats(&mut eff.durations);
    json!({
        "model": model,
        "turns": eff.turns,
        "completed": eff.completed,
        "failed": eff.failed,
        "interrupted": eff.interrupted,
        "stopped": eff.stopped,
        "durationSamples": eff.durations.len(),
        "avgDurationMs": e_avg,
        "p50DurationMs": e_p50,
        "speedTurns": eff.speed.speed_turns,
        "speedOutputTokens": eff.speed.output_tokens,
        "speedOutputTimeMs": eff.speed.output_time_ms,
        "firstTokenMsSum": eff.speed.first_token_ms_sum,
        "firstTokenRequests": eff.speed.first_token_requests,
        "llmRequests": eff.speed.llm_requests,
        "burstRequests": eff.speed.burst_requests,
        "subagentOutputTokens": eff.speed.subagent_output_tokens,
        "llmTimeMs": eff.speed.llm_time_ms,
        "prefillTokens": eff.speed.prefill_tokens,
        "prefillTimeMs": eff.speed.prefill_time_ms,
        "decodeTokens": eff.speed.decode_tokens,
        "decodeTimeMs": eff.speed.decode_time_ms,
        "excludedUntrustedTurns": eff.excluded_untrusted_turns,
        "excludedToolOrEmptyTurns": eff.excluded_tool_or_empty_turns,
        "excludedSubagentTurns": eff.excluded_subagent_turns,
        "excludedNoSampleTurns": eff.excluded_no_sample_turns,
        "method": (eff.speed.speed_turns > 0 || eff.speed.first_token_requests > 0).then_some("parentStreamedRequests"),
    })
}

struct SessionModelTurn {
    started: Option<DateTime<Utc>>,
    model: String,
}

fn extract_concrete_model_from_usage(raw: &str) -> Option<String> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let cand = crate::usage::reported_parent_model(&val).or_else(|| {
        val.get("model")
            .and_then(Value::as_str)
            .map(crate::usage::model_name)
            .map(|m| m.trim().to_owned())
            .filter(|m| !m.is_empty() && m != "<synthetic>")
    })?;
    (cand != "unknown" && crate::usage::model_alias_tier(&cand).is_none()).then_some(cand)
}

fn resolve_session_concrete_model(
    c: &Connection,
    cache: &mut HashMap<String, Vec<SessionModelTurn>>,
    thread_id: &str,
    alias: &str,
    turn_start: Option<DateTime<Utc>>,
) -> Result<Option<String>> {
    if !cache.contains_key(thread_id) {
        let mut stmt = c.prepare_cached(
            "SELECT started_at, model, pricing_model_key, token_usage_json
             FROM all_turn_accounting
             WHERE thread_id=?1 AND history_copy_of IS NULL
             ORDER BY julianday(started_at) ASC, id ASC",
        )?;
        let mut rows = stmt.query([thread_id])?;
        let mut list = Vec::new();
        while let Some(r) = rows.next()? {
            let started_raw: Option<String> = r.get(0)?;
            let model: Option<String> = r.get(1)?;
            let price_model: Option<String> = r.get(2)?;
            let usage_raw: Option<String> = r.get(3)?;
            let mut candidate =
                crate::usage::prefer_concrete_model(price_model.as_deref(), model.as_deref());
            if candidate
                .as_deref()
                .is_none_or(|m| m == "unknown" || crate::usage::model_alias_tier(m).is_some())
            {
                if let Some(raw) = usage_raw.as_deref() {
                    candidate = extract_concrete_model_from_usage(raw);
                }
            }
            if let Some(concrete) = candidate.filter(|m| {
                !m.is_empty()
                    && m != "<synthetic>"
                    && m != "unknown"
                    && crate::usage::model_alias_tier(m).is_none()
            }) {
                let started = started_raw
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|d| d.with_timezone(&Utc));
                list.push(SessionModelTurn {
                    started,
                    model: concrete,
                });
            }
        }
        cache.insert(thread_id.to_owned(), list);
    }
    let Some(list) = cache.get(thread_id) else {
        return Ok(None);
    };
    let matching: Vec<&SessionModelTurn> = list
        .iter()
        .filter(|entry| crate::usage::concrete_model_matches_alias(alias, &entry.model))
        .collect();
    if matching.is_empty() {
        return Ok(None);
    }
    if let Some(ts) = turn_start {
        if let Some(prior) = matching
            .iter()
            .rev()
            .find(|entry| entry.started.is_some_and(|s| s <= ts))
        {
            return Ok(Some(prior.model.clone()));
        }
        if let Some(later) = matching
            .iter()
            .find(|entry| entry.started.is_some_and(|s| s > ts))
        {
            return Ok(Some(later.model.clone()));
        }
    }
    Ok(matching.last().map(|entry| entry.model.clone()))
}

fn is_owner_stopped_before_output(
    c: &Connection,
    thread_id: &str,
    turn_id: &str,
    status: &str,
    origin: &str,
    output_tokens: u64,
) -> Result<bool> {
    if status != "interrupted" || origin != "owner" || output_tokens > 0 {
        return Ok(false);
    }
    let mut err_stmt = c.prepare_cached("SELECT error FROM thread_turns WHERE id=?1")?;
    let Some(error): Option<Option<String>> =
        err_stmt.query_row([turn_id], |r| r.get(0)).optional()?
    else {
        return Ok(false);
    };
    if error.as_deref().is_some_and(|e| !e.trim().is_empty()) {
        return Ok(false);
    }
    let mut item_stmt = c.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM thread_history_items WHERE thread_id=?1 AND turn_id=?2 AND item_id <> (?2 || ':user'))",
    )?;
    let has_non_user_item: bool = item_stmt.query_row(params![thread_id, turn_id], |r| r.get(0))?;
    Ok(!has_non_user_item)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RawBucketKey {
    Index(usize),
    Hour(u32),
    Date(NaiveDate),
}

#[derive(Default, Clone)]
struct ThreadBucketVal {
    tokens: u64,
    cost_usd: Option<f64>,
    turns: u64,
}

impl ThreadBucketVal {
    fn add(&mut self, parts: &[ModelUsage]) {
        self.turns += 1;
        for row in parts {
            if let Some(t) = &row.tokens {
                self.tokens = self.tokens.saturating_add(t.total_tokens);
            }
            if let Some(c) = row.cost {
                self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
            }
        }
    }

    fn merge_from(&mut self, other: &ThreadBucketVal) {
        self.turns += other.turns;
        self.tokens = self.tokens.saturating_add(other.tokens);
        if let Some(c) = other.cost_usd {
            self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
        }
    }
}

struct ThreadAcc {
    thread_id: String,
    title: String,
    workspace_id: Option<String>,
    workspace_label: Option<String>,
    provider: Option<String>,
    agent_id: Option<String>,
    parent_thread_id: Option<String>,
    root_thread_id: Option<String>,
    deleted: bool,
    is_others: bool,
    others_count: u64,
    last_activity_at: Option<String>,
    usage: UsageSum,
    models: BTreeMap<String, (u64, u64)>, // model -> (tokens, turns)
    buckets: BTreeMap<RawBucketKey, ThreadBucketVal>,
}

impl ThreadAcc {
    #[allow(clippy::too_many_arguments)]
    fn new(
        thread_id: String,
        title: String,
        workspace_id: Option<String>,
        workspace_label: Option<String>,
        provider: Option<String>,
        agent_id: Option<String>,
        parent_thread_id: Option<String>,
        root_thread_id: Option<String>,
        deleted: bool,
    ) -> Self {
        Self {
            thread_id,
            title,
            workspace_id,
            workspace_label,
            provider,
            agent_id,
            parent_thread_id,
            root_thread_id,
            deleted,
            is_others: false,
            others_count: 0,
            last_activity_at: None,
            usage: UsageSum::empty(),
            models: BTreeMap::new(),
            buckets: BTreeMap::new(),
        }
    }

    fn add_turn(
        &mut self,
        parts: &[ModelUsage],
        per_model: &BTreeMap<&str, Vec<ModelUsage>>,
        last: &Option<String>,
        bucket_key: Option<RawBucketKey>,
    ) {
        self.usage.add_turn(parts);
        if *last > self.last_activity_at {
            self.last_activity_at = last.clone();
        }
        for (model, rows) in per_model {
            let entry = self.models.entry((*model).to_owned()).or_insert((0, 0));
            let tok: u64 = rows
                .iter()
                .filter_map(|r| r.tokens.as_ref().map(|t| t.total_tokens))
                .sum();
            entry.0 = entry.0.saturating_add(tok);
            entry.1 += 1;
        }
        if let Some(key) = bucket_key {
            self.buckets.entry(key).or_default().add(parts);
        }
    }

    fn merge_other(&mut self, other: ThreadAcc) {
        self.others_count += 1;
        self.usage.merge_from(&other.usage);
        if other.last_activity_at > self.last_activity_at {
            self.last_activity_at = other.last_activity_at;
        }
        for (model, (tok, turns)) in other.models {
            let entry = self.models.entry(model).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(tok);
            entry.1 += turns;
        }
        for (k, v) in other.buckets {
            self.buckets.entry(k).or_default().merge_from(&v);
        }
    }

    fn into_json(self, granularity: &str, specs: &[BucketSpec]) -> Value {
        let mut models: Vec<_> = self.models.into_iter().collect();
        models.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then_with(|| a.0.cmp(&b.0)));
        if self.is_others {
            models.truncate(12);
        }
        let mut collapsed: BTreeMap<String, ThreadBucketVal> = BTreeMap::new();
        for (raw_key, val) in self.buckets {
            let key = format_bucket_key(raw_key, granularity, specs);
            collapsed.entry(key).or_default().merge_from(&val);
        }
        let mut v = json!(self.usage);
        v["threadId"] = json!(self.thread_id);
        v["title"] = json!(self.title);
        v["workspaceId"] = json!(self.workspace_id);
        v["workspaceLabel"] = json!(self.workspace_label);
        v["provider"] = json!(self.provider);
        v["agentId"] = json!(self.agent_id);
        v["parentThreadId"] = json!(self.parent_thread_id);
        v["rootThreadId"] = json!(self.root_thread_id);
        v["lastActivityAt"] = json!(self.last_activity_at);
        if self.deleted {
            v["deleted"] = json!(true);
        }
        if self.is_others {
            v["isOthers"] = json!(true);
            v["othersCount"] = json!(self.others_count);
        }
        v["models"] = json!(models
            .into_iter()
            .map(
                |(model, (tokens, turns))| json!({"model": model, "tokens": tokens, "turns": turns})
            )
            .collect::<Vec<_>>());
        v["series"] = json!(collapsed
            .into_iter()
            .map(|(key, val)| json!({"key": key, "tokens": val.tokens, "costUsd": val.cost_usd, "turns": val.turns}))
            .collect::<Vec<_>>());
        v
    }
}

#[derive(Default)]
struct PrevGroupSum {
    input_tokens: u64,
    cached_tokens: u64,
    tokens: u64,
    cost_usd: Option<f64>,
}

impl PrevGroupSum {
    fn add(&mut self, rows: &[ModelUsage]) {
        for row in rows {
            if let Some(t) = &row.tokens {
                self.tokens = self.tokens.saturating_add(t.total_tokens);
                self.input_tokens = self.input_tokens.saturating_add(t.input_tokens);
                self.cached_tokens = self.cached_tokens.saturating_add(t.cached_input_tokens);
            }
            if let Some(c) = row.cost {
                self.cost_usd = Some(self.cost_usd.unwrap_or(0.0) + c);
            }
        }
    }
}

fn duration_stats(durations: &mut [u64]) -> (Option<f64>, Option<f64>) {
    if durations.is_empty() {
        return (None, None);
    }
    durations.sort_unstable();
    let avg = durations.iter().map(|d| *d as f64).sum::<f64>() / durations.len() as f64;
    let m = durations.len() / 2;
    let p50 = if durations.len() % 2 == 0 {
        (durations[m - 1] as f64 + durations[m] as f64) / 2.0
    } else {
        durations[m] as f64
    };
    (Some(avg), Some(p50))
}

fn week_monday(date: NaiveDate) -> NaiveDate {
    date - Duration::days(date.weekday().num_days_from_monday() as i64)
}

fn format_bucket_key(raw: RawBucketKey, granularity: &str, specs: &[BucketSpec]) -> String {
    match raw {
        RawBucketKey::Index(i) => specs[i].key.clone(),
        RawBucketKey::Hour(h) => format!("{h:02}"),
        RawBucketKey::Date(d) => match granularity {
            "week" => week_monday(d).to_string(),
            "month" => format!("{:04}-{:02}", d.year(), d.month()),
            _ => d.to_string(),
        },
    }
}

fn model_unpriced_reasons(
    model: &str,
    usage: &UsageSum,
    relay_catalog_missing: bool,
) -> (Option<&'static str>, Vec<&'static str>) {
    let mut reasons = Vec::new();
    if usage.unpriced_tokens > 0 {
        if relay_catalog_missing && model != "unknown" && model != "<synthetic>" {
            reasons.push("noCatalog");
        } else {
            reasons.push("unknownModel");
        }
    }
    if usage.partial_usage_turns > 0 || usage.usage_turns < usage.turns {
        reasons.push("partialUsage");
    }
    (reasons.first().copied(), reasons)
}

#[cfg(test)]
fn default_catalog_state(catalog: &Value) -> crate::pricing::RelayPricingCatalogState {
    let has_relay = catalog.get("version").is_some() || catalog.get("source").is_some();
    let synced_at = catalog
        .get("syncedAt")
        .and_then(Value::as_str)
        .or_else(|| catalog.get("receivedAt").and_then(Value::as_str))
        .map(str::to_owned);
    crate::pricing::RelayPricingCatalogState {
        relay_catalog_missing: false,
        source: if has_relay { "relay" } else { "bundled" },
        synced_at,
        stale: false,
    }
}

impl Supervisor {
    pub fn stats_summary(&self, range: &str, tz: &str) -> Result<Value> {
        self.stats_summary_with_bounds(range, tz, "all", None, None)
    }
    pub fn stats_summary_with_origin(&self, range: &str, tz: &str, origin: &str) -> Result<Value> {
        self.stats_summary_with_bounds(range, tz, origin, None, None)
    }
    pub fn stats_summary_with_bounds(
        &self,
        range: &str,
        tz: &str,
        origin: &str,
        start: Option<&str>,
        end: Option<&str>,
    ) -> Result<Value> {
        self.db
            .with(self.stats_query(range, tz, origin, start, end)?)
    }

    /// The map requests today's cost after activity. Queue both large reads on
    /// the same snapshot reader so streaming writes and short reads can proceed.
    pub async fn stats_summary_snapshot(
        &self,
        range: &str,
        tz: &str,
        origin: &str,
        start: Option<&str>,
        end: Option<&str>,
    ) -> Result<Value> {
        let query = self.stats_query(range, tz, origin, start, end)?;
        self.db
            .read_snapshot(crate::db::HistoryRead::Full, query)
            .await
    }

    fn stats_query(
        &self,
        range: &str,
        tz: &str,
        origin: &str,
        start: Option<&str>,
        end: Option<&str>,
    ) -> Result<impl FnOnce(&Connection) -> Result<Value> + Send + 'static> {
        validate_query_bounds(range, tz, start, end)?;
        validate_origin(origin)?;
        let now = Utc::now();
        let catalog = self.model_pricing();
        let catalog_state = self.relay_pricing_catalog_state(now);
        let (range, tz, origin) = (range.to_owned(), tz.to_owned(), origin.to_owned());
        let (start, end) = (start.map(str::to_owned), end.map(str::to_owned));
        Ok(move |c: &Connection| {
            summarize_origin_bounds_with_catalog_state(
                c,
                &range,
                &tz,
                &origin,
                start.as_deref(),
                end.as_deref(),
                now,
                &catalog,
                &catalog_state,
            )
        })
    }
}
#[cfg(test)]
fn summarize(
    c: &Connection,
    range: &str,
    tz: &str,
    now: DateTime<Utc>,
    catalog: &Value,
) -> Result<Value> {
    summarize_origin_bounds(c, range, tz, "all", None, None, now, catalog)
}
#[cfg(test)]
fn summarize_origin(
    c: &Connection,
    range: &str,
    tz: &str,
    origin: &str,
    now: DateTime<Utc>,
    catalog: &Value,
) -> Result<Value> {
    summarize_origin_bounds(c, range, tz, origin, None, None, now, catalog)
}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn summarize_origin_bounds(
    c: &Connection,
    range: &str,
    tz: &str,
    origin: &str,
    custom_start: Option<&str>,
    custom_end: Option<&str>,
    now: DateTime<Utc>,
    catalog: &Value,
) -> Result<Value> {
    let catalog_state = default_catalog_state(catalog);
    summarize_origin_bounds_with_catalog_state(
        c,
        range,
        tz,
        origin,
        custom_start,
        custom_end,
        now,
        catalog,
        &catalog_state,
    )
}
#[allow(clippy::too_many_arguments)]
fn summarize_origin_bounds_with_catalog_state(
    c: &Connection,
    range: &str,
    tz: &str,
    origin: &str,
    custom_start: Option<&str>,
    custom_end: Option<&str>,
    now: DateTime<Utc>,
    catalog: &Value,
    catalog_state: &crate::pricing::RelayPricingCatalogState,
) -> Result<Value> {
    validate_query_bounds(range, tz, custom_start, custom_end)?;
    validate_origin(origin)?;
    let zone = Zone::parse(tz)?;
    let custom_bounds = if range == "custom" {
        Some(parse_custom_bounds(custom_start, custom_end)?)
    } else {
        None
    };
    let plan = build_window_plan(range, &zone, now, custom_bounds)?;
    let is_finite = plan.window_start.is_some();
    let has_prebuilt = !plan.buckets.is_empty();
    let today = zone.date(now);
    // Include the preceding period of equal length in the same bounded index scan.
    // Pad SQL bounds by ±1 minute to absorb julianday floating-point rounding; Rust checks exact instants.
    let lower = plan
        .prev_start
        .map(|t| (t - Duration::minutes(1)).to_rfc3339());
    let upper = (plan.window_end + Duration::minutes(1)).to_rfc3339();
    let mut pricing = CatalogPricing::new(catalog, now);

    let mut daily: BTreeMap<String, Bucket> = BTreeMap::new();
    if range == "today" {
        daily.insert(today.to_string(), Bucket::empty());
    } else if let Some(ws) = plan.window_start {
        let start_d = zone.date(ws);
        let end_d = zone.date((plan.window_end - Duration::nanoseconds(1)).max(ws));
        let mut d = start_d;
        while d <= end_d {
            daily.insert(d.to_string(), Bucket::empty());
            d += Duration::days(1);
        }
    }
    let mut hourly =
        (range == "today").then(|| (0..24).map(|_| Bucket::empty()).collect::<Vec<_>>());
    let mut series_vec: Vec<SeriesBucketAcc> = if has_prebuilt {
        (0..plan.buckets.len())
            .map(|_| SeriesBucketAcc::empty())
            .collect()
    } else {
        Vec::new()
    };
    let mut series_raw: BTreeMap<RawBucketKey, SeriesBucketAcc> = BTreeMap::new();
    if range == "today" {
        for hour in 0..24 {
            series_raw.insert(RawBucketKey::Hour(hour), SeriesBucketAcc::empty());
        }
    }

    let mut models: BTreeMap<String, (UsageSum, Option<String>)> = BTreeMap::new();
    let mut families: BTreeMap<&'static str, (UsageSum, Option<String>)> = BTreeMap::new();
    let mut agents: BTreeMap<String, (UsageSum, Option<String>)> = BTreeMap::new();
    let mut origins: BTreeMap<&str, (UsageSum, Option<String>)> = ORIGINS
        .into_iter()
        .map(|o| (o, (UsageSum::empty(), None)))
        .collect();
    let mut workspaces: BTreeMap<String, (String, Bucket, Option<String>)> = BTreeMap::new();
    let mut longest_threads: BTreeMap<String, (String, String, u64, u64)> = BTreeMap::new();
    let mut by_thread_map: BTreeMap<String, ThreadAcc> = BTreeMap::new();
    let mut deleted_thread: Option<ThreadAcc> = None;
    let mut efficiency_map: BTreeMap<String, EfficiencyAcc> = BTreeMap::new();
    let mut activity = [[0u64; 24]; 7];

    let mut totals = Bucket::empty();
    let (mut completed, mut interrupted, mut stopped, mut undated) = (0u64, 0u64, 0u64, 0u64);
    let mut durations = Vec::new();
    let mut total_speed = SpeedAcc::default();

    let mut prev_totals = Bucket::empty();
    let (mut prev_completed, mut prev_interrupted, mut prev_stopped) = (0u64, 0u64, 0u64);
    let mut prev_durations = Vec::new();
    let mut prev_speed = SpeedAcc::default();
    let mut prev_by_family: BTreeMap<&'static str, PrevGroupSum> = BTreeMap::new();
    let mut prev_by_model: BTreeMap<String, PrevGroupSum> = BTreeMap::new();
    let mut session_models: HashMap<String, Vec<SessionModelTurn>> = HashMap::new();

    // Keep a bounded range scan on the expression index for finite ranges.
    let bounds = if is_finite {
        "julianday(tt.started_at)>=julianday(?1) AND julianday(tt.started_at)<=julianday(?2)"
    } else {
        "(julianday(tt.started_at) IS NULL OR julianday(tt.started_at)<=julianday(?2)) AND ?1 IS NULL"
    };
    let sql = format!(
        "SELECT tt.status,tt.started_at,tt.completed_at,tt.model,tt.token_usage_json,
        tt.pricing_model_key,tt.pricing_tier_key,tt.thread_id,t.id,t.title,
        t.workspace_id,w.label,tt.origin,t.provider,t.agent_id,
        t.parent_thread_id,t.root_thread_id,tt.id,COALESCE(t.fast_mode,0)
        FROM all_turn_accounting tt
        LEFT JOIN threads t ON t.id=tt.thread_id
        LEFT JOIN workspaces w ON w.id=t.workspace_id
        WHERE tt.history_copy_of IS NULL AND (?3='all' OR tt.origin=?3) AND {bounds}"
    );
    let mut stmt = c.prepare_cached(&sql)?;
    let mut query = stmt.query(params![lower, upper, origin])?;
    while let Some(row) = query.next()? {
        let started: Option<String> = row.get(1)?;
        let start = started
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let local = start.map(|s| zone.date(s));
        let in_previous = if let Some(ws) = plan.window_start {
            let Some(s) = start else { continue };
            if s > plan.window_end {
                continue;
            }
            if let Some(ps) = plan.prev_start {
                if s < ps {
                    continue;
                }
            }
            s < ws
        } else {
            if let Some(s) = start {
                if s > plan.window_end {
                    continue;
                }
            }
            false
        };

        let status: String = row.get(0)?;
        let end: Option<String> = row.get(2)?;
        let model: Option<String> = row.get(3)?;
        let raw: Option<String> = row.get(4)?;
        let price_model: Option<String> = row.get(5)?;
        let tier: Option<String> = row.get(6)?;
        let raw_thread_id: String = row.get(7)?;
        let turn_origin: String = row.get(12)?;
        let turn_id: String = row.get(17)?;
        let thread_fast_mode: i64 = row.get(18)?;

        // Resolve NULL pricing keys on read using live catalog + thread tier rules,
        // and fold picker aliases (e.g. `fable`, `opus[1m]`, `default`) under the
        // concrete model reported by the harness in this turn or session.
        let mut fallback =
            crate::usage::prefer_concrete_model(price_model.as_deref(), model.as_deref());
        if let Some(alias) = fallback
            .as_deref()
            .filter(|m| crate::usage::model_alias_tier(m).is_some())
            .map(str::to_owned)
        {
            let from_turn = raw
                .as_deref()
                .and_then(extract_concrete_model_from_usage)
                .filter(|m| crate::usage::concrete_model_matches_alias(&alias, m));
            if let Some(concrete) = from_turn {
                fallback = Some(concrete);
            } else if let Some(concrete) = resolve_session_concrete_model(
                c,
                &mut session_models,
                &raw_thread_id,
                &alias,
                start,
            )? {
                fallback = Some(concrete);
            }
        }
        let effective_tier = tier
            .as_deref()
            .filter(|t| matches!(*t, "standard" | "fast"))
            .or(if thread_fast_mode != 0 {
                Some("fast")
            } else {
                Some("standard")
            });
        let parsed = pricing.parse_turn_usage(
            raw.as_deref(),
            fallback.as_deref(),
            effective_tier,
            started.as_deref(),
        );
        let mut parts = parsed.parts;
        let output_tokens: u64 = parts
            .iter()
            .filter_map(|p| p.tokens.as_ref().map(|t| t.output_tokens))
            .sum();
        let is_stopped = is_owner_stopped_before_output(
            c,
            &raw_thread_id,
            &turn_id,
            &status,
            &turn_origin,
            output_tokens,
        )?;
        // An owner-stopped turn cancelled before any output has zero usage (not
        // missing/partial usage), so folding it under its concrete model must not
        // degrade that model's cost to a lower bound.
        if is_stopped && raw.is_none() {
            for part in &mut parts {
                part.tokens = Some(crate::usage::Tokens::default());
                part.usage_complete = true;
                part.requests_complete = true;
            }
        }
        let failed = status == "failed";
        let is_interrupted = status == "interrupted" && !is_stopped;
        let finish = end
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc));
        let term_ms = if matches!(status.as_str(), "completed" | "failed" | "interrupted") {
            start
                .zip(finish)
                .filter(|(s, e)| e >= s)
                .map(|(s, e)| (e - s).num_milliseconds() as u64)
        } else {
            None
        };

        if in_previous {
            prev_completed += u64::from(status == "completed");
            prev_interrupted += u64::from(is_interrupted);
            prev_stopped += u64::from(is_stopped);
            prev_totals.add(failed, &parts);
            if let Some(ms) = term_ms {
                prev_durations.push(ms);
            }
            if let Some(sp) = parsed.speed {
                prev_speed.add(sp);
            }
            let mut per_model: BTreeMap<&str, Vec<ModelUsage>> = BTreeMap::new();
            let mut per_family: BTreeMap<&'static str, Vec<ModelUsage>> = BTreeMap::new();
            for part in &parts {
                per_model.entry(&part.model).or_default().push(part.clone());
                let fam = crate::usage::model_family(&part.model);
                per_family.entry(fam).or_default().push(part.clone());
            }
            for (fam, rows) in &per_family {
                prev_by_family.entry(*fam).or_default().add(rows);
            }
            for (m, rows) in &per_model {
                prev_by_model.entry((*m).to_owned()).or_default().add(rows);
            }
            continue;
        }

        if local.is_none() {
            undated += 1;
        }
        let live_thread_id: Option<String> = row.get(8)?;
        let title: Option<String> = row.get(9)?;
        let workspace: Option<String> = row.get(10)?;
        let label: Option<String> = row.get(11)?;
        let provider: Option<String> = row.get(13)?;
        let agent_id: Option<String> = row.get(14)?;
        let parent_thread_id: Option<String> = row.get(15)?;
        let root_thread_id: Option<String> = row.get(16)?;

        let last = finish
            .filter(|end| start.is_some_and(|s| *end >= s))
            .or(start)
            .map(|d| d.to_rfc3339());

        completed += u64::from(status == "completed");
        interrupted += u64::from(is_interrupted);
        stopped += u64::from(is_stopped);
        totals.add(failed, &parts);
        if let Some(sp) = parsed.speed {
            total_speed.add(sp);
        }

        let mut per_model: BTreeMap<&str, Vec<ModelUsage>> = BTreeMap::new();
        let mut per_family: BTreeMap<&'static str, Vec<ModelUsage>> = BTreeMap::new();
        for part in &parts {
            per_model.entry(&part.model).or_default().push(part.clone());
            let fam = crate::usage::model_family(&part.model);
            per_family.entry(fam).or_default().push(part.clone());
        }

        let bucket_key = if has_prebuilt {
            start.map(|s| {
                let idx = plan
                    .buckets
                    .partition_point(|b| b.start <= s)
                    .saturating_sub(1);
                RawBucketKey::Index(idx)
            })
        } else {
            match (range, local, start) {
                ("today", Some(_), Some(s)) => Some(RawBucketKey::Hour(zone.hour(s))),
                (_, Some(d), _) => Some(RawBucketKey::Date(d)),
                _ => None,
            }
        };

        if let Some(local_date) = local {
            daily
                .entry(local_date.to_string())
                .or_insert_with(Bucket::empty)
                .add(failed, &parts);
            if let Some(hours) = &mut hourly {
                hours[zone.hour(start.unwrap()) as usize].add(failed, &parts);
            }
        }
        if let Some(bk) = bucket_key {
            match bk {
                RawBucketKey::Index(idx) => {
                    series_vec[idx].add_turn(&parts, &per_model, &per_family);
                }
                _ => {
                    series_raw
                        .entry(bk)
                        .or_insert_with(SeriesBucketAcc::empty)
                        .add_turn(&parts, &per_model, &per_family);
                }
            }
        }
        if let Some(s) = start {
            activity[zone.weekday(s)][zone.hour(s) as usize] += 1;
        }

        if let Some(orig) = origins.get_mut(turn_origin.as_str()) {
            orig.0.add_turn(&parts);
            if last > orig.1 {
                orig.1 = last.clone();
            }
        }

        for (m, rows) in &per_model {
            let entry = models
                .entry((*m).to_owned())
                .or_insert_with(|| (UsageSum::empty(), None));
            entry.0.add_turn(rows);
            if last > entry.1 {
                entry.1 = last.clone();
            }
        }

        for (fam, rows) in &per_family {
            let entry = families
                .entry(*fam)
                .or_insert_with(|| (UsageSum::empty(), None));
            entry.0.add_turn(rows);
            if last > entry.1 {
                entry.1 = last.clone();
            }
        }

        let agent_key = agent_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(provider.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("unknown")
            .to_owned();
        let agent_entry = agents
            .entry(agent_key)
            .or_insert_with(|| (UsageSum::empty(), None));
        agent_entry.0.add_turn(&parts);
        if last > agent_entry.1 {
            agent_entry.1 = last.clone();
        }

        if let Some(ref ws_id) = workspace {
            let ws = workspaces.entry(ws_id.clone()).or_insert_with(|| {
                (
                    label.clone().unwrap_or_else(|| ws_id.clone()),
                    Bucket::empty(),
                    None,
                )
            });
            ws.1.add(failed, &parts);
            if last > ws.2 {
                ws.2 = last.clone();
            }
        }

        if let Some(tid) = live_thread_id {
            let ws_label = label.clone().or_else(|| workspace.clone());
            let entry = by_thread_map.entry(tid.clone()).or_insert_with(|| {
                ThreadAcc::new(
                    tid.clone(),
                    title.clone().unwrap_or_default(),
                    workspace.clone(),
                    ws_label,
                    provider.clone(),
                    agent_id.clone(),
                    parent_thread_id.clone(),
                    root_thread_id.clone(),
                    false,
                )
            });
            entry.add_turn(&parts, &per_model, &last, bucket_key);

            if let Some(ms) = term_ms {
                durations.push(ms);
                let l = longest_threads.entry(tid).or_insert((
                    title.unwrap_or_default(),
                    workspace.unwrap_or_default(),
                    0,
                    0,
                ));
                l.2 = l.2.saturating_add(ms);
                l.3 += 1;
            }
        } else {
            let _ = raw_thread_id;
            let entry = deleted_thread.get_or_insert_with(|| {
                ThreadAcc::new(
                    "__deleted__".into(),
                    String::new(),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    true,
                )
            });
            entry.add_turn(&parts, &per_model, &last, bucket_key);
            if let Some(ms) = term_ms {
                durations.push(ms);
            }
        }

        let eff_model = parsed.primary_model.unwrap_or_else(|| "unknown".into());
        let is_subagent_turn = parent_thread_id.is_some() || turn_origin == "agent";
        efficiency_map.entry(eff_model).or_default().record_turn(
            &status,
            failed,
            is_interrupted,
            is_stopped,
            term_ms,
            parsed.speed,
            parsed.speed_sample,
            is_subagent_turn,
        );
    }

    // Determine series granularity and build zero-filled series buckets.
    let (series_granularity, series_json) = if has_prebuilt {
        let out: Vec<Value> = series_vec
            .into_iter()
            .zip(plan.buckets.iter())
            .map(|(acc, spec)| {
                acc.into_json(
                    spec.key.clone(),
                    Some(spec.start),
                    Some(spec.end),
                    spec.partial,
                )
            })
            .collect();
        (plan.granularity, out)
    } else if range == "today" {
        let cur_hour = zone.hour(now);
        let cur_partial = floor_hour_utc(&zone, now) < now;
        let out: Vec<Value> = series_raw
            .into_iter()
            .map(|(k, acc)| {
                let h = match k {
                    RawBucketKey::Hour(h) => h,
                    _ => 0,
                };
                acc.into_json(
                    format_bucket_key(k, "hour", &plan.buckets),
                    None,
                    None,
                    cur_partial && h == cur_hour,
                )
            })
            .collect();
        ("hour", out)
    } else {
        let dates: Vec<NaiveDate> = series_raw
            .keys()
            .filter_map(|k| match k {
                RawBucketKey::Date(d) => Some(*d),
                _ => None,
            })
            .collect();
        if let (Some(&min_d), Some(&max_d)) = (dates.first(), dates.last()) {
            let span = (max_d - min_d).num_days();
            let gran = if span <= 31 {
                "day"
            } else if span <= 180 {
                "week"
            } else {
                "month"
            };
            let mut bucket_specs: Vec<(String, DateTime<Utc>, DateTime<Utc>, bool)> = Vec::new();
            let mut buckets: BTreeMap<String, SeriesBucketAcc> = BTreeMap::new();
            match gran {
                "day" => {
                    let mut d = min_d;
                    while d <= max_d {
                        let b_start = zone.civil_hour_to_utc(d, 0);
                        let full_end = zone.civil_hour_to_utc(d + Duration::days(1), 0);
                        let partial = b_start <= now && now < full_end;
                        let key = d.to_string();
                        bucket_specs.push((key.clone(), b_start, full_end.min(now), partial));
                        buckets.insert(key, SeriesBucketAcc::empty());
                        d += Duration::days(1);
                    }
                }
                "week" => {
                    let mut d = week_monday(min_d);
                    let end = week_monday(max_d);
                    while d <= end {
                        let b_start = zone.civil_hour_to_utc(d, 0);
                        let full_end = zone.civil_hour_to_utc(d + Duration::days(7), 0);
                        let partial = b_start <= now && now < full_end;
                        let key = d.to_string();
                        bucket_specs.push((key.clone(), b_start, full_end.min(now), partial));
                        buckets.insert(key, SeriesBucketAcc::empty());
                        d += Duration::days(7);
                    }
                }
                _ => {
                    let (mut y, mut m) = (min_d.year(), min_d.month());
                    let (ey, em) = (max_d.year(), max_d.month());
                    while (y, m) <= (ey, em) {
                        let cur_d = NaiveDate::from_ymd_opt(y, m, 1).unwrap();
                        let (ny, nm) = next_month(y, m);
                        let next_d = NaiveDate::from_ymd_opt(ny, nm, 1).unwrap();
                        let b_start = zone.civil_hour_to_utc(cur_d, 0);
                        let full_end = zone.civil_hour_to_utc(next_d, 0);
                        let partial = b_start <= now && now < full_end;
                        let key = format!("{y:04}-{m:02}");
                        bucket_specs.push((key.clone(), b_start, full_end.min(now), partial));
                        buckets.insert(key, SeriesBucketAcc::empty());
                        y = ny;
                        m = nm;
                    }
                }
            }
            for (k, acc) in series_raw {
                let key = format_bucket_key(k, gran, &plan.buckets);
                buckets
                    .entry(key)
                    .or_insert_with(SeriesBucketAcc::empty)
                    .merge_from(acc);
            }
            let out: Vec<Value> = bucket_specs
                .into_iter()
                .map(|(key, b_start, b_end, partial)| {
                    let acc = buckets.remove(&key).unwrap_or_else(SeriesBucketAcc::empty);
                    acc.into_json(key, Some(b_start), Some(b_end), partial)
                })
                .collect();
            (gran, out)
        } else {
            ("day", Vec::new())
        }
    };

    // Sort threads by tokens DESC, cap top 300 while retaining parents/roots of kept
    // threads that also have usage, and fold the tail into one `others` aggregate.
    let mut thread_list: Vec<ThreadAcc> = by_thread_map.into_values().collect();
    thread_list.sort_by(|a, b| {
        b.usage
            .tokens
            .cmp(&a.usage.tokens)
            .then_with(|| a.thread_id.cmp(&b.thread_id))
    });
    let mut kept_ids: BTreeSet<String> = thread_list
        .iter()
        .take(MAX_THREADS)
        .map(|t| t.thread_id.clone())
        .collect();
    // Keep in-range parent/root threads referenced by top-300 threads so lineages stay intact.
    let mut needed_ancestors: BTreeSet<String> = BTreeSet::new();
    for t in thread_list.iter().take(MAX_THREADS) {
        if let Some(p) = &t.parent_thread_id {
            needed_ancestors.insert(p.clone());
        }
        if let Some(r) = &t.root_thread_id {
            needed_ancestors.insert(r.clone());
        }
    }
    let mut kept_threads: Vec<ThreadAcc> = Vec::with_capacity(kept_ids.len() + 2);
    let mut others_acc: Option<ThreadAcc> = None;
    for t in thread_list {
        if kept_ids.contains(&t.thread_id) || needed_ancestors.contains(&t.thread_id) {
            kept_ids.insert(t.thread_id.clone());
            kept_threads.push(t);
        } else {
            let agg = others_acc.get_or_insert_with(|| {
                let mut o = ThreadAcc::new(
                    "__others__".into(),
                    String::new(),
                    None,
                    None,
                    None,
                    None,
                    None,
                    None,
                    false,
                );
                o.is_others = true;
                o
            });
            agg.merge_other(t);
        }
    }
    // Resolve metadata for any ancestor thread referenced by kept_threads that had 0 turns in range.
    let mut missing_ancestors: BTreeSet<String> = BTreeSet::new();
    for t in &kept_threads {
        if let Some(p) = &t.parent_thread_id {
            if !kept_ids.contains(p) {
                missing_ancestors.insert(p.clone());
            }
        }
        if let Some(r) = &t.root_thread_id {
            if !kept_ids.contains(r) {
                missing_ancestors.insert(r.clone());
            }
        }
    }
    let mut ancestors_json: Vec<Value> = Vec::new();
    if !missing_ancestors.is_empty() {
        let mut anc_stmt = c.prepare_cached(
            "SELECT t.id,t.title,t.workspace_id,w.label,t.provider,t.agent_id,t.parent_thread_id,t.root_thread_id
             FROM threads t LEFT JOIN workspaces w ON w.id=t.workspace_id WHERE t.id=?1",
        )?;
        let mut seen: BTreeSet<String> = kept_ids.clone();
        let mut queue: Vec<String> = missing_ancestors.into_iter().collect();
        while let Some(id) = queue.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let mut rows = anc_stmt.query([&id])?;
            if let Some(r) = rows.next()? {
                let tid: String = r.get(0)?;
                let title: String = r.get(1)?;
                let ws_id: Option<String> = r.get(2)?;
                let ws_label: Option<String> = r.get(3)?;
                let provider: Option<String> = r.get(4)?;
                let agent_id: Option<String> = r.get(5)?;
                let parent_id: Option<String> = r.get(6)?;
                let root_id: Option<String> = r.get(7)?;
                if let Some(p) = &parent_id {
                    if !seen.contains(p) {
                        queue.push(p.clone());
                    }
                }
                if let Some(root) = &root_id {
                    if !seen.contains(root) {
                        queue.push(root.clone());
                    }
                }
                ancestors_json.push(json!({
                    "threadId": tid,
                    "title": title,
                    "workspaceId": ws_id,
                    "workspaceLabel": ws_label.or(ws_id),
                    "provider": provider,
                    "agentId": agent_id,
                    "parentThreadId": parent_id,
                    "rootThreadId": root_id,
                }));
            }
        }
    }
    if let Some(others) = others_acc {
        kept_threads.push(others);
    }
    if let Some(deleted) = deleted_thread {
        kept_threads.push(deleted);
    }
    let by_thread_json: Vec<Value> = kept_threads
        .into_iter()
        .map(|t| t.into_json(series_granularity, &plan.buckets))
        .collect();

    let (avg, p50) = duration_stats(&mut durations);
    let mut longest: Vec<_> = longest_threads.into_iter().collect();
    longest.sort_by(|a, b| {
        (b.1 .2 as f64 / b.1 .3 as f64)
            .total_cmp(&(a.1 .2 as f64 / a.1 .3 as f64))
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut by_model: Vec<_> = models.into_iter().collect();
    by_model.sort_by(|a, b| {
        b.1 .0
            .tokens
            .cmp(&a.1 .0.tokens)
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut by_family: Vec<_> = families.into_iter().collect();
    by_family.sort_by(|a, b| b.1 .0.tokens.cmp(&a.1 .0.tokens).then_with(|| a.0.cmp(b.0)));
    let mut by_agent: Vec<_> = agents.into_iter().collect();
    by_agent.sort_by(|a, b| {
        b.1 .0
            .tokens
            .cmp(&a.1 .0.tokens)
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut by_workspace: Vec<_> = workspaces.into_iter().collect();
    by_workspace.sort_by(|a, b| {
        b.1 .1
            .usage
            .turns
            .cmp(&a.1 .1.usage.turns)
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut efficiency_rows: Vec<_> = efficiency_map.into_iter().collect();
    efficiency_rows.sort_by(|a, b| b.1.turns.cmp(&a.1.turns).then_with(|| a.0.cmp(&b.0)));

    let active: u64 = c.query_row(
        "SELECT count(*) FROM threads WHERE status='running' AND closed_at IS NULL",
        [],
        |r| r.get(0),
    )?;
    let running: u64 = c.query_row(
        "SELECT count(*) FROM all_turn_accounting tt JOIN threads t ON t.id=tt.thread_id WHERE tt.history_copy_of IS NULL AND tt.status='inProgress' AND t.status='running'",
        [],
        |r| r.get(0),
    )?;
    let (mut excluded_undated, mut excluded_copies) = (0u64, 0u64);
    let mut coverage_stmt = c.prepare_cached(
        "SELECT tt.started_at,tt.history_copy_of FROM all_turn_accounting tt WHERE ?1='all' OR tt.origin=?1",
    )?;
    let mut coverage_rows = coverage_stmt.query([origin])?;
    while let Some(row) = coverage_rows.next()? {
        let copied: Option<String> = row.get(1)?;
        if copied.is_some() {
            excluded_copies += 1;
            continue;
        }
        let started: Option<String> = row.get(0)?;
        if started
            .as_deref()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .is_none()
        {
            excluded_undated += 1;
        }
    }

    let mut total = serde_json::to_value(&totals)?;
    total["completed"] = json!(completed);
    total["interrupted"] = json!(interrupted);
    total["stopped"] = json!(stopped);
    total["avgDurationMs"] = json!(avg);
    total["p50DurationMs"] = json!(p50);
    total["durationSamples"] = json!(durations.len());
    total["speedTurns"] = json!(total_speed.speed_turns);
    total["speedOutputTokens"] = json!(total_speed.output_tokens);
    total["speedOutputTimeMs"] = json!(total_speed.output_time_ms);
    total["firstTokenMsSum"] = json!(total_speed.first_token_ms_sum);
    total["firstTokenRequests"] = json!(total_speed.first_token_requests);

    let previous_json = if is_finite {
        let (p_avg, p_p50) = duration_stats(&mut prev_durations);
        let mut pf: Vec<_> = prev_by_family.into_iter().collect();
        pf.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then_with(|| a.0.cmp(b.0)));
        let mut pm: Vec<_> = prev_by_model.into_iter().collect();
        pm.sort_by(|a, b| b.1.tokens.cmp(&a.1.tokens).then_with(|| a.0.cmp(&b.0)));
        let mut prev = serde_json::to_value(&prev_totals)?;
        prev["completed"] = json!(prev_completed);
        prev["interrupted"] = json!(prev_interrupted);
        prev["stopped"] = json!(prev_stopped);
        prev["avgDurationMs"] = json!(p_avg);
        prev["p50DurationMs"] = json!(p_p50);
        prev["durationSamples"] = json!(prev_durations.len());
        prev["speedTurns"] = json!(prev_speed.speed_turns);
        prev["speedOutputTokens"] = json!(prev_speed.output_tokens);
        prev["speedOutputTimeMs"] = json!(prev_speed.output_time_ms);
        prev["byFamily"] = json!(pf
            .into_iter()
            .map(|(family, s)| json!({"family": family, "inputTokens": s.input_tokens, "cachedTokens": s.cached_tokens, "tokens": s.tokens, "costUsd": s.cost_usd}))
            .collect::<Vec<_>>());
        prev["byModel"] = json!(pm
            .into_iter()
            .map(|(model, s)| json!({"model": model, "inputTokens": s.input_tokens, "cachedTokens": s.cached_tokens, "tokens": s.tokens, "costUsd": s.cost_usd}))
            .collect::<Vec<_>>());
        prev
    } else {
        Value::Null
    };

    let window_json = json!({
        "kind": plan.kind,
        "start": plan.window_start.map(iso_utc),
        "end": iso_utc(plan.window_end),
        "previousStart": plan.prev_start.map(iso_utc),
        "previousEnd": plan.prev_end.map(iso_utc),
        "timeZone": tz,
    });

    let mut summary = json!({
        "range": range,
        "origin": origin,
        "generatedAt": now.to_rfc3339(),
        "window": window_json,
        "totals": total,
        "daily": daily.into_iter().map(|(date, b)| { let mut v = json!(b); v["date"] = json!(date); v }).collect::<Vec<_>>(),
        "byModel": by_model.into_iter().map(|(model, (b, last))| {
            let (reason, reasons) =
                model_unpriced_reasons(&model, &b, catalog_state.relay_catalog_missing);
            let mut v = json!(b);
            v["model"] = json!(model);
            v["lastActivityAt"] = json!(last);
            v["unpricedReason"] = json!(reason);
            v["unpricedReasons"] = json!(reasons);
            v
        }).collect::<Vec<_>>(),
        "byFamily": by_family.into_iter().map(|(family, (b, last))| { let mut v = json!(b); v["family"] = json!(family); v["lastActivityAt"] = json!(last); v }).collect::<Vec<_>>(),
        "byAgent": by_agent.into_iter().map(|(agent, (b, last))| { let mut v = json!(b); v["agent"] = json!(agent); v["lastActivityAt"] = json!(last); v }).collect::<Vec<_>>(),
        "byThread": by_thread_json,
        "threadAncestors": ancestors_json,
        "byOrigin": origins.iter().map(|(origin, (b, last))| { let mut v = json!(b); v["origin"] = json!(origin); v["lastActivityAt"] = json!(last); v }).collect::<Vec<_>>(),
        "byWorkspace": by_workspace.into_iter().map(|(id, (label, b, last))| { let mut v = json!(b); v["workspaceId"] = json!(id); v["label"] = json!(label); v["lastActivityAt"] = json!(last); v }).collect::<Vec<_>>(),
        "seriesGranularity": series_granularity,
        "series": series_json,
        "efficiency": efficiency_rows
            .into_iter()
            .map(|(model, eff)| efficiency_row_json(model, eff))
            .collect::<Vec<_>>(),
        "activity": activity,
        "previous": previous_json,
        "longestThreads": longest.into_iter().take(5).map(|(id, (title, ws, ms, n))| json!({"threadId": id, "title": title, "workspaceId": ws, "durationMs": ms as f64 / n as f64})).collect::<Vec<_>>(),
        "activeThreads": active,
        "runningTurns": running,
        "coverage": {
            "source": "persisted",
            "partialUsageTurns": totals.usage.partial_usage_turns,
            "missingUsageTurns": totals.usage.turns - totals.usage.usage_turns,
            "unknownOriginTurns": origins["unknown"].0.turns,
            "undatedTurns": undated,
            "excludedUndatedTurns": if is_finite { excluded_undated } else { 0 },
            "excludedHistoryCopies": excluded_copies,
            "pricingCatalogSource": catalog_state.source,
            "pricingCatalogSyncedAt": catalog_state.synced_at,
            "pricingCatalogStale": catalog_state.stale
        }
    });
    if let Some(hours) = hourly {
        summary["hourly"] = json!(hours
            .into_iter()
            .enumerate()
            .map(|(hour, b)| {
                let mut v = json!(b);
                v["hour"] = json!(hour);
                v
            })
            .collect::<Vec<_>>());
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, crate::Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::Database::open(&dir.path().join("isolated.sqlite")).unwrap();
        db.with(|conn| {
            conn.execute("INSERT INTO workspaces(id,host_id,label,abs_path,created_at) VALUES ('ws','host','Workspace','/isolated','now')", [])?;
            conn.execute("INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status) VALUES ('thread','ws','codex','Thread','now','now','running')", [])?;
            Ok(())
        }).unwrap();
        (dir, db)
    }

    fn add(
        conn: &Connection,
        id: &str,
        status: &str,
        start: &str,
        end: Option<&str>,
        model: &str,
    ) -> Result<()> {
        let usage = json!({"total":{"inputTokens":100,"outputTokens":50,"cachedInputTokens":20},"last":{"inputTokens":100,"outputTokens":50}});
        conn.execute("INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json) VALUES (?1,'thread',?2,?3,?4,1,?5,?5,?6)", params![id,status,start,end,model,usage.to_string()])?;
        Ok(())
    }

    #[test]
    fn stats_empty_database_and_invalid_queries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = crate::Database::open(&dir.path().join("empty.sqlite"))?;
        db.with(|conn| {
            let stats = summarize(
                conn,
                "7d",
                "UTC",
                "2026-11-01T12:00:00Z".parse()?,
                crate::usage::pricing(),
            )?;
            assert!(stats.get("hourly").is_none());
            assert_eq!(stats["totals"]["turns"], 0);
            assert_eq!(stats["totals"]["costUsd"], 0.0);
            assert_eq!(stats["totals"]["durationSamples"], 0);
            assert!(stats["totals"]["avgDurationMs"].is_null());
            assert!(stats["totals"]["p50DurationMs"].is_null());
            assert_eq!(stats["seriesGranularity"], "6h");
            assert_eq!(stats["series"].as_array().unwrap().len(), 28);
            assert_eq!(stats["daily"].as_array().unwrap().len(), 8);
            assert_eq!(stats["daily"][0]["date"], "2026-10-25");
            assert_eq!(stats["byModel"], json!([]));
            assert_eq!(stats["activeThreads"], 0);
            Ok(())
        })?;
        for (range, tz) in [
            ("1d", "UTC"),
            ("7d", "invalid"),
            ("today", "841"),
            ("custom", "UTC"),
        ] {
            assert!(validate_query(range, tz).is_err());
        }
        assert!(validate_query_bounds(
            "custom",
            "UTC",
            Some("2026-11-01T10:00:00Z"),
            Some("2026-11-01T10:04:59Z")
        )
        .is_err());
        assert!(validate_query_bounds(
            "custom",
            "UTC",
            Some("2025-01-01T00:00:00Z"),
            Some("2026-01-02T00:00:01Z")
        )
        .is_err());
        assert!(validate_query_bounds(
            "24h",
            "UTC",
            Some("2026-11-01T00:00:00Z"),
            Some("2026-11-02T00:00:00Z")
        )
        .is_err());
        assert!(validate_query_bounds(
            "custom",
            "America/Toronto",
            Some("2026-11-01T10:00:00Z"),
            Some("2026-11-01T16:00:00Z")
        )
        .is_ok());
        Ok(())
    }

    #[test]
    fn stats_audit_origins_statuses_unknown_dates_and_copied_context_reconcile() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            for (id, origin, status) in [
                ("o", "owner", "completed"),
                ("g", "guest", "failed"),
                ("a", "agent", "interrupted"),
                ("auto", "automation", "recovering"),
                ("u", "unknown", "completed"),
            ] {
                add(c, id, status, "2026-11-01T10:00:00Z", None, "gpt-6.1-sol")?;
                c.execute(
                    "UPDATE thread_turns SET origin=?1 WHERE id=?2",
                    params![origin, id],
                )?;
            }
            c.execute("UPDATE thread_turns SET started_at=NULL WHERE id='g'", [])?;
            c.execute(
                "UPDATE thread_turns SET started_at='2026-11-01' WHERE id='u'",
                [],
            )?;
            add(
                c,
                "copy",
                "completed",
                "2026-11-01T10:00:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            c.execute(
                "UPDATE thread_turns SET history_copy_of='o' WHERE id='copy'",
                [],
            )?;
            let now = "2026-11-01T12:00:00Z".parse()?;
            let all = summarize(c, "all", "UTC", now, crate::usage::pricing())?;
            assert_eq!(all["totals"]["turns"], 5);
            assert_eq!(all["totals"]["completed"], 2);
            assert_eq!(all["totals"]["failed"], 1);
            assert_eq!(all["totals"]["interrupted"], 1);
            assert_eq!(all["coverage"]["undatedTurns"], 2);
            assert_eq!(all["coverage"]["excludedHistoryCopies"], 1);
            for origin in ORIGINS {
                let filtered =
                    summarize_origin(c, "all", "UTC", origin, now, crate::usage::pricing())?;
                assert_eq!(filtered["totals"]["turns"], 1);
            }
            let today = summarize(c, "today", "UTC", now, crate::usage::pricing())?;
            assert_eq!(today["totals"]["turns"], 3);
            assert_eq!(today["coverage"]["excludedUndatedTurns"], 2);
            Ok(())
        })
    }

    #[test]
    fn stats_audit_all_includes_undated_and_keeps_known_price_subtotal() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            add(
                c,
                "dated",
                "completed",
                "2026-11-01T10:00:00Z",
                Some("2026-11-01T10:00:01Z"),
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "undated",
                "failed",
                "2026-11-01T10:00:00Z",
                None,
                "unpriced-model",
            )?;
            c.execute(
                "UPDATE thread_turns SET started_at=NULL WHERE id='undated'",
                [],
            )?;
            let stats = summarize(
                c,
                "all",
                "UTC",
                "2026-11-02T12:00:00Z".parse()?,
                crate::usage::pricing(),
            )?;
            assert_eq!(stats["totals"]["turns"], 2);
            assert_eq!(stats["coverage"]["undatedTurns"], 1);
            assert!(stats["totals"]["costUsd"].as_f64().unwrap() > 0.0);
            assert_eq!(stats["totals"]["unpricedTokens"], 150);
            Ok(())
        })
    }

    #[test]
    fn stats_audit_native_requests_use_actual_models_and_canonical_aliases() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            add(c,"native","completed","2026-11-01T10:00:00Z",None,"opus")?;
            let requests=json!([
                {"messageId":"parent","parent":true,"model":"claude-opus-5-5","total":{"inputTokens":100,"cachedInputTokens":40,"outputTokens":10}},
                {"messageId":"child","parent":false,"model":"gpt-6.1-sol","total":{"inputTokens":200,"cacheWriteInputTokens":20,"outputTokens":30,"reasoningOutputTokens":5}}
            ]);
            c.execute("UPDATE thread_turns SET token_usage_json=?1 WHERE id='native'",[json!({"total":{"inputTokens":300,"cachedInputTokens":40,"cacheWriteInputTokens":20,"outputTokens":40},"last":{"inputTokens":200,"outputTokens":30},"requests":requests}).to_string()])?;
            add(c,"alias","completed","2026-11-01T10:01:00Z",None,"6.1 Sol")?;
            let stats=summarize(c,"today","UTC","2026-11-01T12:00:00Z".parse()?,crate::usage::pricing())?;
            assert_eq!(stats["totals"]["tokens"],490);
            assert_eq!(stats["byModel"].as_array().unwrap().len(),2);
            let sol=stats["byModel"].as_array().unwrap().iter().find(|m|m["model"]=="gpt-6.1-sol").unwrap();
            assert_eq!(sol["turns"],2);
            assert_eq!(sol["tokens"],380);
            assert_eq!(sol["cacheWriteTokens"],20);
            assert_eq!(sol["reasoningTokens"],5);
            assert_eq!(sol["knownRequests"],1);
            assert!(sol["requests"].is_null());
            Ok(())
        })
    }

    #[test]
    fn stats_today_hourly_zero_fill_and_unknown_costs() -> Result<()> {
        let (_dir, db) = db();
        db.with(|conn| {
            let now = "2026-11-02T04:59:00Z".parse()?;
            let empty = summarize(
                conn,
                "today",
                "America/New_York",
                now,
                crate::usage::pricing(),
            )?;
            assert_eq!(empty["hourly"].as_array().unwrap().len(), 24);
            for hour in 0..24 {
                for (key, value) in
                    json!({"hour":hour,"turns":0,"failed":0,"tokens":0,"costUsd":0.0})
                        .as_object()
                        .unwrap()
                {
                    assert_eq!(&empty["hourly"][hour][key], value);
                }
            }
            add(
                conn,
                "before",
                "failed",
                "2026-11-01T03:59:00Z",
                None,
                "unknown",
            )?;
            add(
                conn,
                "first",
                "completed",
                "2026-11-01T05:30:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "second",
                "failed",
                "2026-11-01T06:30:00Z",
                None,
                "unknown",
            )?;
            add(
                conn,
                "future",
                "failed",
                "2026-11-02T05:00:00Z",
                None,
                "unknown",
            )?;
            let stats = summarize(
                conn,
                "today",
                "America/New_York",
                now,
                crate::usage::pricing(),
            )?;
            assert_eq!(stats["hourly"][1]["turns"], 2);
            assert_eq!(stats["hourly"][1]["failed"], 1);
            assert_eq!(stats["hourly"][1]["tokens"], 300);
            assert!(stats["hourly"][1]["costUsd"].as_f64().unwrap() > 0.0);
            assert_eq!(stats["hourly"][1]["unpricedTokens"], 150);
            assert_eq!(stats["hourly"][23]["costUsd"], 0.0);
            assert_eq!(
                stats["hourly"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b["turns"].as_u64().unwrap())
                    .sum::<u64>(),
                stats["totals"]["turns"].as_u64().unwrap()
            );
            assert_eq!(stats["totals"]["turns"], 2);
            assert!(summarize(
                conn,
                "30d",
                "America/New_York",
                now,
                crate::usage::pricing()
            )?
            .get("hourly")
            .is_none());
            Ok(())
        })
    }

    #[test]
    fn stats_aggregation_prices_statuses_durations_and_unknowns() -> Result<()> {
        let (_dir, db) = db();
        db.with(|conn| {
            add(
                conn,
                "one",
                "completed",
                "2026-11-01T10:00:00Z",
                Some("2026-11-01T10:00:01Z"),
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "two",
                "failed",
                "2026-11-01T10:01:00Z",
                Some("2026-11-01T10:01:03Z"),
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "three",
                "interrupted",
                "2026-11-01T10:02:00Z",
                Some("2026-11-01T10:02:05Z"),
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "four",
                "inProgress",
                "2026-11-01T10:03:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "outside",
                "completed",
                "2026-10-30T10:00:00Z",
                Some("2026-10-30T10:00:02Z"),
                "unpriced",
            )?;
            let now = "2026-11-01T12:00:00Z".parse()?;
            let stats = summarize(conn, "today", "UTC", now, crate::usage::pricing())?;
            let totals = &stats["totals"];
            assert_eq!(totals["turns"], 4);
            assert_eq!(totals["completed"], 1);
            assert_eq!(totals["failed"], 1);
            assert_eq!(totals["interrupted"], 1);
            assert_eq!(totals["inputTokens"], 400);
            assert_eq!(totals["outputTokens"], 200);
            assert_eq!(totals["cachedTokens"], 80);
            assert_eq!(totals["durationSamples"], 3);
            assert_eq!(totals["avgDurationMs"], 3000.0);
            assert_eq!(totals["p50DurationMs"], 3000.0);
            let expected = crate::usage::estimate_price(
                &json!({"total":{"inputTokens":100,"outputTokens":50,"cachedInputTokens":20}}),
                Some("gpt-6.1-sol"),
                None,
            )
            .unwrap()["totalUsd"]
                .as_f64()
                .unwrap()
                * 4.0;
            assert!((totals["costUsd"].as_f64().unwrap() - expected).abs() < 1e-10);
            assert_eq!(stats["hourly"].as_array().unwrap().len(), 24);
            assert_eq!(stats["hourly"][10]["hour"], 10);
            assert_eq!(stats["hourly"][10]["turns"], 4);
            assert_eq!(stats["hourly"][10]["failed"], 1);
            assert_eq!(stats["hourly"][10]["tokens"], 600);
            assert_eq!(stats["hourly"][10]["costUsd"], totals["costUsd"]);
            assert_eq!(stats["daily"][0]["tokens"], 600);
            assert_eq!(stats["byModel"][0]["turns"], 4);
            assert_eq!(stats["byWorkspace"][0]["label"], "Workspace");
            assert_eq!(
                stats["byWorkspace"][0]["lastActivityAt"],
                "2026-11-01T10:03:00+00:00"
            );
            assert_eq!(stats["longestThreads"][0]["durationMs"], 3000.0);
            assert_eq!(stats["activeThreads"], 1);
            assert_eq!(stats["runningTurns"], 1);
            let seven = summarize(conn, "7d", "UTC", now, crate::usage::pricing())?;
            assert_eq!(seven["totals"]["costUsd"], totals["costUsd"]);
            assert_eq!(seven["totals"]["unpricedTokens"], 150);
            assert_eq!(seven["byWorkspace"][0]["costUsd"], totals["costUsd"]);
            assert!(seven["byModel"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["model"] == "unpriced" && m["costUsd"].is_null()));
            conn.execute(
                "UPDATE threads SET status='recovering' WHERE status='running'",
                [],
            )?;
            conn.execute(
                "UPDATE thread_turns SET status='recovering' WHERE status='inProgress'",
                [],
            )?;
            let recovering = summarize(conn, "today", "UTC", now, crate::usage::pricing())?;
            assert_eq!(recovering["activeThreads"], 0);
            assert_eq!(recovering["runningTurns"], 0);
            Ok(())
        })
    }

    #[test]
    fn stats_duration_samples_exclude_invalid_missing_and_live_durations() -> Result<()> {
        let (_dir, db) = db();
        db.with(|conn| {
            for (id, status, end) in [
                ("valid", "completed", Some("2026-11-01T10:00:01Z")),
                ("failed", "failed", Some("2026-11-01T10:00:03Z")),
                ("missing", "completed", None),
                ("invalid", "interrupted", Some("invalid")),
                ("negative", "completed", Some("2026-11-01T09:59:59Z")),
                ("live", "inProgress", Some("2026-11-01T10:00:05Z")),
            ] {
                add(conn, id, status, "2026-11-01T10:00:00Z", end, "gpt-6.1-sol")?;
            }
            let stats = summarize(
                conn,
                "today",
                "UTC",
                "2026-11-01T12:00:00Z".parse()?,
                crate::usage::pricing(),
            )?;
            assert_eq!(stats["totals"]["turns"], 6);
            assert_eq!(stats["totals"]["durationSamples"], 2);
            assert_eq!(stats["totals"]["avgDurationMs"], 2000.0);
            assert_eq!(stats["totals"]["p50DurationMs"], 2000.0);
            Ok(())
        })
    }

    #[test]
    fn stats_timezone_buckets_include_dst_and_signed_offsets() -> Result<()> {
        let (_dir, db) = db();
        db.with(|conn| {
            // New York's fall-back day is 25 hours; both 01:30 occurrences count.
            for (id, start) in [
                ("before", "2026-11-01T03:59:00Z"),
                ("first", "2026-11-01T05:30:00Z"),
                ("second", "2026-11-01T06:30:00Z"),
                ("late", "2026-11-02T04:30:00Z"),
            ] {
                add(conn, id, "completed", start, Some(start), "gpt-6.1-sol")?;
            }
            let now = "2026-11-02T04:59:00Z".parse()?;
            let stats = summarize(
                conn,
                "today",
                "America/New_York",
                now,
                crate::usage::pricing(),
            )?;
            assert_eq!(stats["daily"][0]["date"], "2026-11-01");
            assert_eq!(stats["totals"]["turns"], 3);
            assert_eq!(stats["hourly"][1]["turns"], 2);
            assert_eq!(stats["hourly"][23]["turns"], 1);
            assert_eq!(stats["hourly"][0]["turns"], 0);
            let offset = summarize(conn, "today", "-300", now, crate::usage::pricing())?;
            assert_eq!(offset["totals"]["turns"], 3);
            assert_eq!(offset["hourly"][0]["turns"], 1);
            assert_eq!(offset["hourly"][1]["turns"], 1);
            let east = summarize(conn, "today", "330", now, crate::usage::pricing())?;
            assert_eq!(east["daily"][0]["date"], "2026-11-02");
            assert_eq!(east["totals"]["turns"], 1);
            assert_eq!(east["hourly"][10]["turns"], 1);
            // An explicitly offset timestamp must be included by the UTC index.
            add(
                conn,
                "offset",
                "completed",
                "2026-11-01T23:45:00-05:00",
                Some("2026-11-01T23:45:01-05:00"),
                "gpt-6.1-sol",
            )?;
            assert_eq!(
                summarize(
                    conn,
                    "today",
                    "America/New_York",
                    now,
                    crate::usage::pricing()
                )?["totals"]["turns"],
                4
            );
            // Spring-forward keeps a 23-hour calendar day.
            add(
                conn,
                "spring-before",
                "completed",
                "2026-03-08T04:59:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "spring-first",
                "completed",
                "2026-03-08T05:00:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                conn,
                "spring-last",
                "completed",
                "2026-03-09T03:59:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            let spring = summarize(
                conn,
                "today",
                "America/New_York",
                "2026-03-09T03:59:30Z".parse()?,
                crate::usage::pricing(),
            )?;
            assert_eq!(spring["totals"]["turns"], 2);
            assert_eq!(spring["hourly"][0]["turns"], 1);
            assert_eq!(spring["hourly"][2]["turns"], 0);
            assert_eq!(spring["hourly"][23]["turns"], 1);
            Ok(())
        })
    }

    #[test]
    #[ignore = "latency benchmark: run with --release --ignored --nocapture"]
    fn stats_indexed_five_thousand_turns_under_150ms() -> Result<()> {
        let (_dir, db) = db();
        db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            for i in 0..5000 { add(&tx,&format!("turn-{i}"),"completed","2026-11-01T10:00:00Z",Some("2026-11-01T10:00:01Z"),"gpt-6.1-sol")?; }
            tx.commit()?;
            let plan: String = conn.query_row("EXPLAIN QUERY PLAN SELECT id FROM thread_turns WHERE julianday(started_at)>=julianday('2026-10-31') AND julianday(started_at)<=julianday('2026-11-02')", [], |r|r.get(3))?;
            assert!(plan.contains("thread_turns_started_day_idx"),"{plan}");
            let start = std::time::Instant::now();
            let stats = summarize(conn,"30d","America/Toronto","2026-11-01T12:00:00Z".parse()?,crate::usage::pricing())?;
            let elapsed = start.elapsed();
            eprintln!("5000-turn summary: {elapsed:?}");
            assert_eq!(stats["totals"]["turns"], 5000);
            assert!(elapsed < std::time::Duration::from_millis(150), "{elapsed:?}");
            Ok(())
        })
    }

    #[test]
    #[ignore = "real database copy benchmark: set STATS_BENCH_DB and run with --release --ignored --nocapture"]
    fn stats_rolling_windows_real_db_benchmark() -> Result<()> {
        let Some(path) = std::env::var_os("STATS_BENCH_DB") else {
            return Ok(());
        };
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let now: DateTime<Utc> = "2026-11-30T01:25:00Z".parse()?;
        // Warm SQLite page cache once.
        let _ = summarize(&conn, "1h", "America/Toronto", now, crate::usage::pricing())?;
        for (label, range, start, end) in [
            ("1h", "1h", None, None),
            ("24h", "24h", None, None),
            ("7d", "7d", None, None),
            ("30d", "30d", None, None),
            ("all", "all", None, None),
            ("today", "today", None, None),
            (
                "custom-6h",
                "custom",
                Some("2026-11-29T20:00:00Z"),
                Some("2026-11-30T01:25:00Z"),
            ),
        ] {
            let t0 = std::time::Instant::now();
            let res = summarize_origin_bounds(
                &conn,
                range,
                "America/Toronto",
                "all",
                start,
                end,
                now,
                crate::usage::pricing(),
            )?;
            let elapsed = t0.elapsed();
            let bytes = serde_json::to_vec(&res)?.len();
            eprintln!(
                "bench {label:10}: {:>7.2} ms | turns={:<5} | gran={:<5} | buckets={:<3} | payload={:.1} KB",
                elapsed.as_secs_f64() * 1000.0,
                res["totals"]["turns"],
                res["seriesGranularity"].as_str().unwrap_or("-"),
                res["series"].as_array().map_or(0, Vec::len),
                bytes as f64 / 1024.0,
            );
        }
        Ok(())
    }

    #[test]
    fn deleting_a_thread_keeps_what_it_used() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            c.execute(
                "INSERT INTO threads(id,workspace_id,provider,title,fast_mode,created_at,updated_at,status)
                 VALUES ('gone','ws','codex','Gone',1,'now','now','idle'),('kept','ws','codex','Kept',0,'now','now','idle')",
                [],
            )?;
            let turn = |id: &str, thread: &str, copy: Option<&str>, status: &str| -> Result<()> {
                let usage = json!({"total":{"inputTokens":900,"cachedInputTokens":0,"outputTokens":100,"totalTokens":1000}});
                c.execute(
                    "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json,history_copy_of)
                     VALUES (?1,?2,?3,'2026-11-29T14:00:00Z','2026-11-29T14:01:00Z',1,'gpt-6.1-sol','gpt-6.1-sol',?4,?5)",
                    params![id, thread, status, usage.to_string(), copy],
                )?;
                Ok(())
            };
            turn("t1", "gone", None, "completed")?;
            turn("t2", "gone", None, "interrupted")?;
            // A fork's copy of the deleted thread's turn is still not counted.
            turn("copy", "kept", Some("t1"), "completed")?;
            // A turn the reader rewound before deleting the thread.
            c.execute(
                "INSERT INTO rewound_turn_accounting SELECT id,thread_id,status,started_at,completed_at,model,token_usage_json,pricing_model_key,pricing_tier_key,origin,history_copy_of FROM thread_turns WHERE id='t2'",
                [],
            )?;
            c.execute("DELETE FROM thread_turns WHERE id='t2'", [])?;
            let now: DateTime<Utc> = "2026-11-29T20:00:00Z".parse()?;
            let before = summarize(c, "today", "UTC", now, crate::usage::pricing())?;
            assert_eq!(before["totals"]["tokens"], 2000);

            crate::service::thread_delete::queue_thread_deletion(c, "gone")?;

            let after = summarize(c, "today", "UTC", now, crate::usage::pricing())?;
            for field in ["turns", "tokens", "costUsd"] {
                assert_eq!(after["totals"][field], before["totals"][field], "{field}");
            }
            let rows = after["byThread"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["deleted"], true);
            assert_eq!(rows[0]["tokens"], 2000);
            // Only accounting stays: nothing of the thread or its turns.
            let left: i64 = c.query_row(
                "SELECT (SELECT COUNT(*) FROM threads WHERE id='gone')+(SELECT COUNT(*) FROM thread_turns WHERE thread_id='gone')",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(left, 0);
            Ok(())
        })
    }

    #[test]
    fn stats_by_thread_lineage_two_models_deleted_agents_and_history_copies() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            // Root thread (claude) with 0 turns today, child (acp/antigravity) with 2 models, grandchild (codex).
            c.execute(
                "INSERT INTO threads(id,workspace_id,provider,agent_id,title,created_at,updated_at,status)
                 VALUES ('root','ws','claude',NULL,'Root Lead','now','now','idle')",
                [],
            )?;
            c.execute(
                "INSERT INTO threads(id,workspace_id,provider,agent_id,title,parent_thread_id,root_thread_id,lineage_depth,created_at,updated_at,status)
                 VALUES ('child','ws','acp','antigravity','Delegate Child','root','root',1,'now','now','idle')",
                [],
            )?;
            c.execute(
                "INSERT INTO threads(id,workspace_id,provider,agent_id,title,parent_thread_id,root_thread_id,lineage_depth,created_at,updated_at,status)
                 VALUES ('grand','ws','codex',NULL,'Grandchild','child','root',2,'now','now','idle')",
                [],
            )?;
            let insert_turn = |id: &str, tid: &str, start: &str, model: &str, input: u64, cached: u64, out: u64| -> Result<()> {
                let usage = json!({"total":{"inputTokens":input,"cachedInputTokens":cached,"outputTokens":out,"totalTokens":input+out},"last":{"inputTokens":input,"outputTokens":out}});
                c.execute(
                    "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                     VALUES (?1,?2,'completed',?3,?3,1,?4,?4,?5)",
                    params![id, tid, start, model, usage.to_string()],
                )?;
                Ok(())
            };
            // Child switches models across two turns today.
            insert_turn("c1", "child", "2026-11-29T14:00:00Z", "gemini-3.8-flash", 1000, 800, 200)?;
            insert_turn("c2", "child", "2026-11-29T15:00:00Z", "claude-opus-5-5", 500, 400, 100)?;
            // History copy on child must be excluded.
            insert_turn("c-copy", "child", "2026-11-29T15:05:00Z", "claude-opus-5-5", 9999, 0, 1)?;
            c.execute("UPDATE thread_turns SET history_copy_of='c2' WHERE id='c-copy'", [])?;
            // Grandchild runs today.
            insert_turn("g1", "grand", "2026-11-29T16:00:00Z", "gpt-6.1-sol", 400, 100, 50)?;
            // Deleted thread still has an accounting turn.
            insert_turn("del1", "deleted-tid", "2026-11-29T17:00:00Z", "deepseek-v4-flash", 300, 150, 50)?;

            let now: DateTime<Utc> = "2026-11-29T20:00:00Z".parse()?;
            let stats = summarize(c, "today", "UTC", now, crate::usage::pricing())?;

            // History copy excluded.
            assert_eq!(stats["coverage"]["excludedHistoryCopies"], 1);
            assert_eq!(stats["totals"]["turns"], 4);
            assert_eq!(stats["totals"]["tokens"], 2600);
            assert!(stats["totals"]["cacheSavingsUsd"].as_f64().unwrap() > 0.0);

            // byThread has child, grand, and one __deleted__ entry.
            let by_thread = stats["byThread"].as_array().unwrap();
            assert_eq!(by_thread.len(), 3);
            let child = by_thread.iter().find(|t| t["threadId"] == "child").unwrap();
            assert_eq!(child["parentThreadId"], "root");
            assert_eq!(child["rootThreadId"], "root");
            assert_eq!(child["agentId"], "antigravity");
            assert_eq!(child["tokens"], 1800);
            assert_eq!(child["turns"], 2);
            assert_eq!(child["models"].as_array().unwrap().len(), 2);
            assert_eq!(child["models"][0]["model"], "gemini-3.8-flash");
            assert_eq!(child["models"][0]["tokens"], 1200);
            assert_eq!(child["models"][1]["model"], "claude-opus-5-5");
            assert_eq!(child["models"][1]["tokens"], 600);
            assert_eq!(child["series"].as_array().unwrap().len(), 2);

            let deleted = by_thread.iter().find(|t| t["deleted"] == true).unwrap();
            assert_eq!(deleted["threadId"], "__deleted__");
            assert_eq!(deleted["tokens"], 350);

            // Root had 0 turns today so it appears in threadAncestors.
            let ancestors = stats["threadAncestors"].as_array().unwrap();
            assert_eq!(ancestors.len(), 1);
            assert_eq!(ancestors[0]["threadId"], "root");
            assert_eq!(ancestors[0]["title"], "Root Lead");

            // byAgent uses agentId when present, else provider, else unknown.
            let by_agent = stats["byAgent"].as_array().unwrap();
            assert!(by_agent.iter().any(|a| a["agent"] == "antigravity" && a["tokens"] == 1800));
            assert!(by_agent.iter().any(|a| a["agent"] == "codex" && a["tokens"] == 450));
            assert!(by_agent.iter().any(|a| a["agent"] == "unknown" && a["tokens"] == 350));

            // byFamily groups into gemini, claude, gpt, deepseek.
            let by_family = stats["byFamily"].as_array().unwrap();
            assert_eq!(by_family.len(), 4);
            assert_eq!(by_family[0]["family"], "gemini");
            assert_eq!(by_family[0]["cachedTokens"], 800);
            assert_eq!(by_family[0]["inputTokens"], 1000);
            Ok(())
        })
    }

    #[test]
    fn stats_series_previous_activity_and_trustworthy_efficiency() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            // Yesterday (Nov 28, Saturday): 1 turn for previous comparison.
            let prev_usage = json!({
                "total":{"inputTokens":1000,"cachedInputTokens":500,"outputTokens":200,"totalTokens":1200},
                "last":{"inputTokens":1000,"outputTokens":200},
                "generationSpeed":{"splitMethod":"parentStreamedRequests","outputTokens":200,"outputTimeMs":2000,"firstTokenMs":400.0,"firstTokenRequests":2}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('y1','thread','completed','2026-11-28T10:00:00Z','2026-11-28T10:00:10Z',1,'gpt-6.1-sol','gpt-6.1-sol',?1)",
                [prev_usage.to_string()],
            )?;
            // Today (Nov 29, Sunday = weekday 6):
            // Hour 10: trustworthy speed turn #1 (output=100, time=1000ms, ttft=200ms * 1 req)
            let t1 = json!({
                "total":{"inputTokens":2000,"cachedInputTokens":1600,"outputTokens":100,"totalTokens":2100},
                "last":{"inputTokens":2000,"outputTokens":100},
                "generationSpeed":{"splitMethod":"parentStreamedRequests","outputTokens":100,"outputTimeMs":1000,"firstTokenMs":200.0,"firstTokenRequests":1}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('t1','thread','completed','2026-11-29T10:15:00Z','2026-11-29T10:15:04Z',2,'gpt-6.1-sol','gpt-6.1-sol',?1)",
                [t1.to_string()],
            )?;
            // Hour 12: trustworthy speed turn #2 (output=300, time=3000ms, ttft=500ms * 3 reqs) + zero-input hour 11 gap in between!
            let t2 = json!({
                "total":{"inputTokens":0,"cachedInputTokens":0,"outputTokens":300,"totalTokens":300},
                "last":{"inputTokens":0,"outputTokens":300},
                "generationSpeed":{"splitMethod":"parentStreamedRequests","outputTokens":300,"outputTimeMs":3000,"firstTokenMs":500.0,"firstTokenRequests":3}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('t2','thread','failed','2026-11-29T12:30:00Z','2026-11-29T12:30:08Z',3,'gpt-6.1-sol','gpt-6.1-sol',?1)",
                [t2.to_string()],
            )?;
            // Hour 12: legacy streamedRequests snapshot must NOT contribute to speed sums.
            let t3 = json!({
                "total":{"inputTokens":500,"cachedInputTokens":100,"outputTokens":500,"totalTokens":1000},
                "last":{"inputTokens":500,"outputTokens":500},
                "generationSpeed":{"splitMethod":"streamedRequests","outputTokens":99999,"outputTimeMs":10,"firstTokenMs":1.0,"firstTokenRequests":99}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('t3','thread','completed','2026-11-29T12:45:00Z','2026-11-29T12:45:06Z',4,'gpt-6.1-sol','gpt-6.1-sol',?1)",
                [t3.to_string()],
            )?;

            let now: DateTime<Utc> = "2026-11-29T18:00:00Z".parse()?;
            let today = summarize(c, "today", "UTC", now, crate::usage::pricing())?;

            // Series has 24 hourly buckets; hour 11 has 0 input (gap); hour 10 has 2000 input / 1600 cached.
            assert_eq!(today["seriesGranularity"], "hour");
            let series = today["series"].as_array().unwrap();
            assert_eq!(series.len(), 24);
            assert_eq!(series[10]["key"], "10");
            assert_eq!(series[10]["inputTokens"], 2000);
            assert_eq!(series[10]["cachedTokens"], 1600);
            assert_eq!(series[10]["byFamily"][0]["family"], "gpt");
            assert_eq!(series[11]["inputTokens"], 0);
            assert_eq!(series[11]["byFamily"], json!([]));

            // Activity heatmap: Sunday (index 6), hour 10 has 1 turn, hour 12 has 2 turns.
            assert_eq!(today["activity"][6][10], 1);
            assert_eq!(today["activity"][6][12], 2);
            assert_eq!(today["activity"][5][10], 0); // yesterday excluded from today's activity

            // Efficiency sums parent output & time across trustworthy snapshots only.
            let eff = &today["efficiency"][0];
            assert_eq!(eff["model"], "gpt-6.1-sol");
            assert_eq!(eff["turns"], 3);
            assert_eq!(eff["completed"], 2);
            assert_eq!(eff["failed"], 1);
            assert_eq!(eff["speedTurns"], 2);
            assert_eq!(eff["excludedUntrustedTurns"], 1);
            assert_eq!(eff["method"], "parentStreamedRequests");
            assert_eq!(eff["speedOutputTokens"], 400);
            assert_eq!(eff["speedOutputTimeMs"], 4000);
            assert_eq!(eff["firstTokenRequests"], 4);
            // 200*1 + 500*3 = 1700ms weighted sum
            assert!((eff["firstTokenMsSum"].as_f64().unwrap() - 1700.0).abs() < 1e-9);
            assert_eq!(eff["p50DurationMs"], 6000.0);
            assert_eq!(eff["avgDurationMs"], 6000.0);

            // Previous period is yesterday (Nov 28).
            let prev = &today["previous"];
            assert_eq!(prev["turns"], 1);
            assert_eq!(prev["tokens"], 1200);
            assert_eq!(prev["cachedTokens"], 500);
            assert_eq!(prev["inputTokens"], 1000);
            assert_eq!(prev["byFamily"][0]["family"], "gpt");
            assert_eq!(prev["byFamily"][0]["cachedTokens"], 500);
            assert_eq!(prev["speedOutputTokens"], 200);
            assert_eq!(prev["speedOutputTimeMs"], 2000);

            // Range `all` sets previous to null and picks day/week/month granularity.
            let all = summarize(c, "all", "UTC", now, crate::usage::pricing())?;
            assert!(all["previous"].is_null());
            assert_eq!(all["seriesGranularity"], "day");
            assert_eq!(all["series"].as_array().unwrap().len(), 2);
            Ok(())
        })
    }

    #[test]
    fn stats_efficiency_reports_prefill_decode_and_exclusion_breakdown() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            c.execute(
                "INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status,parent_thread_id,root_thread_id)
                 VALUES ('child','ws','claude','subagent','now','now','idle','thread','thread')",
                [],
            )?;
            // 1. Measured turn with prefill, decode, burst and subagent output excluded.
            let measured = json!({
                "total":{"inputTokens":4000,"cachedInputTokens":2000,"outputTokens":500,"totalTokens":4500},
                "generationSpeed":{
                    "splitMethod":"parentStreamedRequests",
                    "outputTokens":400,"outputTimeMs":5000,"subagentOutputTokens":100,
                    "llmTimeMs":7000,"llmRequests":4,"firstTokenMs":600.0,"firstTokenRequests":3,"burstRequests":1,
                    "prefillTokens":2000,"prefillTokensPerSecond":1000.0,
                    "decodeTokens":360,"decodeMs":4000
                }
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('m1','thread','completed','2026-11-29T10:00:00Z','2026-11-29T10:00:10Z',1,'claude-fable-5-2','claude-fable-5-2',?1)",
                [measured.to_string()],
            )?;
            // 2. Trusted speed record with 0 timed output (tool/empty turn).
            let tool_only = json!({
                "total":{"inputTokens":500,"cachedInputTokens":0,"outputTokens":0,"totalTokens":500},
                "generationSpeed":{"splitMethod":"parentStreamedRequests","outputTokens":0,"outputTimeMs":0,"llmRequests":1}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('m2','thread','completed','2026-11-29T10:05:00Z','2026-11-29T10:05:05Z',2,'claude-fable-5-2','claude-fable-5-2',?1)",
                [tool_only.to_string()],
            )?;
            // 3. Untrusted legacy snapshot.
            let untrusted = json!({
                "total":{"inputTokens":500,"cachedInputTokens":0,"outputTokens":100,"totalTokens":600},
                "generationSpeed":{"splitMethod":"streamedRequests","outputTokens":100,"outputTimeMs":500}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('m3','thread','completed','2026-11-29T10:10:00Z','2026-11-29T10:10:04Z',3,'claude-fable-5-2','claude-fable-5-2',?1)",
                [untrusted.to_string()],
            )?;
            // 4. Sub-agent turn without parent generationSpeed.
            let subagent = json!({
                "total":{"inputTokens":300,"cachedInputTokens":0,"outputTokens":80,"totalTokens":380}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,origin,token_usage_json)
                 VALUES ('m4','child','completed','2026-11-29T10:15:00Z','2026-11-29T10:15:03Z',1,'claude-fable-5-2','claude-fable-5-2','agent',?1)",
                [subagent.to_string()],
            )?;
            // 5. Parent turn without any generationSpeed sample (imported/interrupted).
            let missing = json!({
                "total":{"inputTokens":200,"cachedInputTokens":0,"outputTokens":40,"totalTokens":240}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,token_usage_json)
                 VALUES ('m5','thread','interrupted','2026-11-29T10:20:00Z','2026-11-29T10:20:02Z',4,'claude-fable-5-2','claude-fable-5-2',?1)",
                [missing.to_string()],
            )?;

            let now: DateTime<Utc> = "2026-11-29T18:00:00Z".parse()?;
            let res = summarize(c, "today", "UTC", now, crate::usage::pricing())?;
            let eff = &res["efficiency"][0];
            assert_eq!(eff["model"], "claude-fable-5-2");
            assert_eq!(eff["turns"], 5);
            assert_eq!(eff["speedTurns"], 1);
            assert_eq!(eff["excludedToolOrEmptyTurns"], 1);
            assert_eq!(eff["excludedUntrustedTurns"], 1);
            assert_eq!(eff["excludedSubagentTurns"], 1);
            assert_eq!(eff["excludedNoSampleTurns"], 1);
            assert_eq!(eff["llmRequests"], 5);
            assert_eq!(eff["firstTokenRequests"], 3);
            assert_eq!(eff["burstRequests"], 1);
            assert_eq!(eff["subagentOutputTokens"], 100);
            assert_eq!(eff["llmTimeMs"], 7000);
            assert_eq!(eff["prefillTokens"], 2000);
            assert!((eff["prefillTimeMs"].as_f64().unwrap() - 2000.0).abs() < 1e-9);
            assert_eq!(eff["decodeTokens"], 360);
            assert_eq!(eff["decodeTimeMs"], 4000);
            assert_eq!(eff["method"], "parentStreamedRequests");
            Ok(())
        })
    }

    #[test]
    fn stats_by_thread_caps_at_300_with_others_aggregate() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            let tx = c.unchecked_transaction()?;
            for i in 0..305 {
                let tid = format!("t-{i:03}");
                tx.execute(
                    "INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status)
                     VALUES (?1,'ws','codex',?1,'now','now','idle')",
                    [&tid],
                )?;
                let tok = (305 - i) as u64 * 10;
                let usage = json!({"total":{"inputTokens":tok,"outputTokens":0,"totalTokens":tok}});
                tx.execute(
                    "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,token_usage_json)
                     VALUES (?1,?2,'completed','2026-11-29T10:00:00Z','2026-11-29T10:00:01Z',1,'gpt-6.1-sol',?3)",
                    params![format!("turn-{i}"), tid, usage.to_string()],
                )?;
            }
            tx.commit()?;
            let stats = summarize(c, "today", "UTC", "2026-11-29T12:00:00Z".parse()?, crate::usage::pricing())?;
            let threads = stats["byThread"].as_array().unwrap();
            assert_eq!(threads.len(), 301);
            let others = threads.last().unwrap();
            assert_eq!(others["isOthers"], true);
            assert_eq!(others["othersCount"], 5);
            // Bottom 5 threads: 50 + 40 + 30 + 20 + 10 = 150 tokens
            assert_eq!(others["tokens"], 150);
            Ok(())
        })
    }

    #[test]
    fn stats_rolling_1h_and_24h_cross_midnight_partial_last_and_previous_window() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            // 2026-11-30 00:07:23 EST (America/Toronto, UTC-5) = 2026-11-30T05:07:23Z
            let now: DateTime<Utc> = "2026-11-30T05:07:23Z".parse()?;

            // --- 1h window: [23:10 EST, 00:07:23 EST] = [04:10:00Z, 05:07:23Z], elapsed = 57m23s ---
            // Previous 1h window: [03:12:37Z, 04:10:00Z)
            add(
                c,
                "too-old-1h",
                "completed",
                "2026-11-30T03:12:36Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "prev-1h",
                "completed",
                "2026-11-30T03:30:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "cur-1h-first",
                "completed",
                "2026-11-30T04:10:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 23:10 EST (bucket 0)
            add(
                c,
                "cur-1h-midnight",
                "completed",
                "2026-11-30T05:01:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 00:00 EST (bucket 10)
            add(
                c,
                "cur-1h-partial",
                "completed",
                "2026-11-30T05:06:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 00:05 EST (bucket 11, partial)
            add(
                c,
                "future",
                "completed",
                "2026-11-30T05:08:00Z",
                None,
                "gpt-6.1-sol",
            )?;

            let one_h = summarize(c, "1h", "America/Toronto", now, crate::usage::pricing())?;
            assert_eq!(one_h["range"], "1h");
            assert_eq!(one_h["window"]["kind"], "rolling");
            assert_eq!(one_h["window"]["start"], "2026-11-30T04:10:00Z");
            assert_eq!(one_h["window"]["end"], "2026-11-30T05:07:23Z");
            assert_eq!(one_h["window"]["previousStart"], "2026-11-30T03:12:37Z");
            assert_eq!(one_h["window"]["previousEnd"], "2026-11-30T04:10:00Z");
            assert_eq!(one_h["seriesGranularity"], "5m");
            let s1h = one_h["series"].as_array().unwrap();
            assert_eq!(s1h.len(), 12);
            assert_eq!(s1h[0]["key"], "2026-11-30T04:10:00Z");
            assert_eq!(s1h[0]["turns"], 1);
            assert!(s1h[0].get("partial").is_none());
            assert_eq!(s1h[10]["key"], "2026-11-30T05:00:00Z");
            assert_eq!(s1h[10]["turns"], 1);
            assert_eq!(s1h[11]["key"], "2026-11-30T05:05:00Z");
            assert_eq!(s1h[11]["end"], "2026-11-30T05:07:23Z");
            assert_eq!(s1h[11]["partial"], true);
            assert_eq!(s1h[11]["turns"], 1);
            assert_eq!(one_h["totals"]["turns"], 3);
            assert_eq!(one_h["previous"]["turns"], 1);
            // Thread series keys match global series keys.
            let t_series = one_h["byThread"][0]["series"].as_array().unwrap();
            assert_eq!(t_series.len(), 3);
            assert_eq!(t_series[0]["key"], "2026-11-30T04:10:00Z");
            assert_eq!(t_series[2]["key"], "2026-11-30T05:05:00Z");

            // --- 24h window: [Nov 29 01:00 EST, Nov 30 00:07:23 EST] = [2026-11-29T06:00:00Z, 2026-11-30T05:07:23Z] ---
            // Previous 24h window: [2026-11-28T06:52:37Z, 2026-11-29T06:00:00Z)
            add(
                c,
                "prev-24h",
                "completed",
                "2026-11-28T12:00:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "too-old-24h",
                "completed",
                "2026-11-28T06:50:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "yest-24h",
                "completed",
                "2026-11-29T18:30:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 13:30 EST

            let day = summarize(c, "24h", "America/Toronto", now, crate::usage::pricing())?;
            assert_eq!(day["seriesGranularity"], "hour");
            let s24 = day["series"].as_array().unwrap();
            assert_eq!(s24.len(), 24);
            assert_eq!(s24[0]["key"], "2026-11-29T06:00:00Z");
            assert_eq!(s24[22]["key"], "2026-11-30T04:00:00Z"); // 23:00 EST (has cur-1h-first)
            assert_eq!(s24[22]["turns"], 1);
            assert!(s24[22].get("partial").is_none());
            assert_eq!(s24[23]["key"], "2026-11-30T05:00:00Z"); // 00:00 EST (partial, has midnight + partial)
            assert_eq!(s24[23]["turns"], 2);
            assert_eq!(s24[23]["partial"], true);
            assert_eq!(day["totals"]["turns"], 6); // too-old-1h + prev-1h + cur-1h-first + midnight + partial + yest-24h
            assert_eq!(day["previous"]["turns"], 1);
            assert!(day.get("hourly").is_none());

            // Exact boundary now (05:00:00Z = 00:00:00 EST): last bucket is full [04:00Z, 05:00Z], not partial.
            let exact_now: DateTime<Utc> = "2026-11-30T05:00:00Z".parse()?;
            let exact_24 = summarize(
                c,
                "24h",
                "America/Toronto",
                exact_now,
                crate::usage::pricing(),
            )?;
            let exact_s = exact_24["series"].as_array().unwrap();
            assert_eq!(exact_s.len(), 24);
            assert_eq!(exact_s[23]["key"], "2026-11-30T04:00:00Z");
            assert_eq!(exact_s[23]["end"], "2026-11-30T05:00:00Z");
            assert!(exact_s[23].get("partial").is_none());

            // Legacy `today` still works as calendar day.
            let legacy_today =
                summarize(c, "today", "America/Toronto", now, crate::usage::pricing())?;
            assert_eq!(legacy_today["window"]["kind"], "calendar");
            assert_eq!(legacy_today["totals"]["turns"], 2); // only Nov 30 turns (midnight + partial)
            assert_eq!(legacy_today["hourly"].as_array().unwrap().len(), 24);
            assert_eq!(legacy_today["series"][0]["key"], "00");
            assert_eq!(legacy_today["series"][0]["partial"], true);
            Ok(())
        })
    }

    #[test]
    fn stats_rolling_dst_transitions_in_toronto_for_24h_and_7d() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            // Fall-back day: 2026-11-01 in America/Toronto (01:00 EDT = 05:00Z, 01:00 EST = 06:00Z).
            add(
                c,
                "fb-edt",
                "completed",
                "2026-11-01T05:30:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 01:30 EDT
            add(
                c,
                "fb-est",
                "completed",
                "2026-11-01T06:30:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 01:30 EST
            add(
                c,
                "fb-late",
                "completed",
                "2026-11-01T17:15:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 12:15 EST
            let fb_now: DateTime<Utc> = "2026-11-01T17:30:00Z".parse()?; // 12:30 EST

            let fb_24h = summarize(c, "24h", "America/Toronto", fb_now, crate::usage::pricing())?;
            let s = fb_24h["series"].as_array().unwrap();
            assert_eq!(s.len(), 24);
            // Both 01:xx hours occupy distinct chronological UTC hourly buckets!
            let b_edt = s
                .iter()
                .find(|b| b["key"] == "2026-11-01T05:00:00Z")
                .unwrap();
            let b_est = s
                .iter()
                .find(|b| b["key"] == "2026-11-01T06:00:00Z")
                .unwrap();
            assert_eq!(b_edt["turns"], 1);
            assert_eq!(b_est["turns"], 1);
            assert_eq!(s[23]["key"], "2026-11-01T17:00:00Z");
            assert_eq!(s[23]["partial"], true);
            assert_eq!(s[23]["turns"], 1);
            assert_eq!(fb_24h["totals"]["turns"], 3);

            // 7d across fall-back: 28 civil 6h buckets; 2026-11-01 00:00..06:00 spans 7 real hours (04:00Z..11:00Z).
            let fb_7d = summarize(c, "7d", "America/Toronto", fb_now, crate::usage::pricing())?;
            assert_eq!(fb_7d["seriesGranularity"], "6h");
            let s7 = fb_7d["series"].as_array().unwrap();
            assert_eq!(s7.len(), 28);
            let b_midnight = s7
                .iter()
                .find(|b| b["key"] == "2026-11-01T04:00:00Z")
                .unwrap();
            assert_eq!(b_midnight["end"], "2026-11-01T11:00:00Z");
            assert_eq!(b_midnight["turns"], 2); // both 01:30 EDT and 01:30 EST land here
            assert_eq!(s7[27]["key"], "2026-11-01T17:00:00Z");
            assert_eq!(s7[27]["partial"], true);
            assert_eq!(s7[27]["turns"], 1);

            // Spring-forward day: 2026-03-08 in America/Toronto (01:59 EST -> 03:00 EDT; 06:00Z = 01:00 EST, 07:00Z = 03:00 EDT).
            add(
                c,
                "sf-est",
                "completed",
                "2026-03-08T06:30:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 01:30 EST
            add(
                c,
                "sf-edt",
                "completed",
                "2026-03-08T07:15:00Z",
                None,
                "gpt-6.1-sol",
            )?; // 03:15 EDT
            let sf_now: DateTime<Utc> = "2026-03-08T09:20:00Z".parse()?; // 05:20 EDT

            let sf_24h = summarize(c, "24h", "America/Toronto", sf_now, crate::usage::pricing())?;
            let ss = sf_24h["series"].as_array().unwrap();
            assert_eq!(ss.len(), 24);
            let idx_est = ss
                .iter()
                .position(|b| b["key"] == "2026-03-08T06:00:00Z")
                .unwrap();
            let idx_edt = ss
                .iter()
                .position(|b| b["key"] == "2026-03-08T07:00:00Z")
                .unwrap();
            assert_eq!(idx_edt, idx_est + 1); // adjacent real hours, no phantom 02:00 gap
            assert_eq!(ss[idx_est]["turns"], 1);
            assert_eq!(ss[idx_edt]["turns"], 1);

            // 7d across spring-forward: 2026-03-08 00:00..06:00 spans 5 real hours (05:00Z..10:00Z), clamped to 09:20Z (partial).
            let sf_7d = summarize(c, "7d", "America/Toronto", sf_now, crate::usage::pricing())?;
            let ss7 = sf_7d["series"].as_array().unwrap();
            assert_eq!(ss7.len(), 28);
            assert_eq!(ss7[27]["key"], "2026-03-08T05:00:00Z");
            assert_eq!(ss7[27]["end"], "2026-03-08T09:20:00Z");
            assert_eq!(ss7[27]["partial"], true);
            assert_eq!(ss7[27]["turns"], 2);
            Ok(())
        })
    }

    #[test]
    fn stats_custom_window_granularities_partial_bounds_and_previous() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            add(
                c,
                "prev",
                "completed",
                "2026-11-29T13:00:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "cur1",
                "completed",
                "2026-11-29T18:30:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            add(
                c,
                "cur2",
                "completed",
                "2026-11-30T00:05:00Z",
                None,
                "gpt-6.1-sol",
            )?;
            let now: DateTime<Utc> = "2026-11-30T00:10:00Z".parse()?;

            // 6h custom window aligned on start, partial on end: [18:00Z, 00:10Z] (6h10m -> hour granularity, 7 buckets).
            let custom_6h = summarize_origin_bounds(
                c,
                "custom",
                "UTC",
                "all",
                Some("2026-11-29T18:00:00Z"),
                Some("2026-11-30T00:10:00Z"),
                now,
                crate::usage::pricing(),
            )?;
            assert_eq!(custom_6h["range"], "custom");
            assert_eq!(custom_6h["window"]["kind"], "custom");
            assert_eq!(custom_6h["seriesGranularity"], "hour");
            let s6 = custom_6h["series"].as_array().unwrap();
            assert_eq!(s6.len(), 7);
            assert!(s6[0].get("partial").is_none());
            assert_eq!(s6[6]["partial"], true);
            assert_eq!(s6[6]["end"], "2026-11-30T00:10:00Z");
            assert_eq!(custom_6h["totals"]["turns"], 2);
            assert_eq!(custom_6h["previous"]["turns"], 1);

            // Granularity escalation by span length: 45m -> 5m, 4d -> 6h, 20d -> day, 90d -> week, 300d -> month.
            for (start, end, expected_gran) in [
                ("2026-11-29T23:25:00Z", "2026-11-30T00:10:00Z", "5m"),
                ("2026-11-26T00:00:00Z", "2026-11-30T00:00:00Z", "6h"),
                ("2026-11-10T00:00:00Z", "2026-11-30T00:00:00Z", "day"),
                ("2026-09-01T00:00:00Z", "2026-11-30T00:00:00Z", "week"),
                ("2026-02-01T00:00:00Z", "2026-11-30T00:00:00Z", "month"),
            ] {
                let res = summarize_origin_bounds(
                    c,
                    "custom",
                    "UTC",
                    "all",
                    Some(start),
                    Some(end),
                    now,
                    crate::usage::pricing(),
                )?;
                assert_eq!(res["seriesGranularity"], expected_gran, "{start}..{end}");
            }
            Ok(())
        })
    }

    #[test]
    fn stats_null_pricing_keys_resolve_on_read_without_inventing_unknown_prices() -> Result<()> {
        let (_dir, db) = db();
        let mut catalog = crate::usage::pricing().clone();
        catalog["models"]["claude-fable-5-2"] = json!({
            "inputUsdPerMillion": 15.0,
            "cachedInputUsdPerMillion": 1.5,
            "cacheWriteInputUsdPerMillion": 18.75,
            "outputUsdPerMillion": 75.0,
            "supportsFastMode": true,
            "fastMultiplier": 2.0
        });
        db.with(|c| {
            c.execute(
                "INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status,fast_mode)
                 VALUES ('fast-thread','ws','claude','Fast','now','now','idle',1)",
                [],
            )?;
            // 1. Live turn with pricing keys populated.
            let live_usage = json!({
                "source": "claudeRollout",
                "total": {"inputTokens": 1000, "outputTokens": 200},
                "last": {"inputTokens": 1000, "outputTokens": 200},
                "requests": [{
                    "messageId": "live-1",
                    "model": "claude-fable-5-2",
                    "parent": true,
                    "observedAt": "2026-11-30T10:00:00Z",
                    "total": {"inputTokens": 1000, "outputTokens": 200},
                    "last": {"inputTokens": 1000, "outputTokens": 200}
                }]
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('live-turn','thread','completed','2026-11-30T10:00:00Z','2026-11-30T10:00:10Z',1,'claude-fable-5-2','claude-fable-5-2','standard',?1,'owner')",
                [live_usage.to_string()],
            )?;
            // 2. Existing recovered scheduled turn with BOTH pricing keys NULL.
            let sched_usage = json!({
                "source": "claudeScheduledImport",
                "total": {"inputTokens": 1000, "outputTokens": 200},
                "last": {"inputTokens": 1000, "outputTokens": 200},
                "requests": [{
                    "messageId": "sched-1",
                    "model": "claude-fable-5-2",
                    "parent": true,
                    "observedAt": "2026-11-30T11:00:00Z",
                    "total": {"inputTokens": 1000, "outputTokens": 200},
                    "last": {"inputTokens": 1000, "outputTokens": 200}
                }]
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('thread:scheduled:uuid-1','thread','completed','2026-11-30T11:00:00Z','2026-11-30T11:00:05Z',2,'claude-fable-5-2',NULL,NULL,?1,'automation')",
                [sched_usage.to_string()],
            )?;
            // 3. Fast-mode thread turn with NULL pricing keys must inherit fast tier on read.
            let fast_usage = json!({
                "total": {"inputTokens": 1000, "outputTokens": 200},
                "last": {"inputTokens": 1000, "outputTokens": 200}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fast-null-turn','fast-thread','completed','2026-11-30T11:30:00Z','2026-11-30T11:30:05Z',1,'claude-fable-5-2',NULL,NULL,?1,'automation')",
                [fast_usage.to_string()],
            )?;
            // 4. Unknown model not in catalog stays unpriced with unpricedTokens > 0.
            let unk_usage = json!({
                "total": {"inputTokens": 500, "outputTokens": 100},
                "last": {"inputTokens": 500, "outputTokens": 100}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('unk-turn','thread','completed','2026-11-30T11:45:00Z','2026-11-30T11:45:05Z',3,'unlisted-lab-model',NULL,NULL,?1,'owner')",
                [unk_usage.to_string()],
            )?;

            let now: DateTime<Utc> = "2026-11-30T12:00:00Z".parse()?;
            let summary = summarize(c, "24h", "UTC", now, &catalog)?;
            let by_model = summary["byModel"].as_array().unwrap();
            let fable = by_model
                .iter()
                .find(|r| r["model"] == "claude-fable-5-2")
                .unwrap();
            // 1000 in ($0.015) + 200 out ($0.015) = $0.03 standard; fast = $0.06; total = $0.12.
            assert_eq!(fable["turns"], 3);
            assert_eq!(fable["usageTurns"], 3);
            assert_eq!(fable["partialUsageTurns"], 0);
            assert_eq!(fable["unpricedTokens"], 0);
            assert!((fable["costUsd"].as_f64().unwrap() - 0.12).abs() < 1e-9);

            let unk = by_model
                .iter()
                .find(|r| r["model"] == "unlisted-lab-model")
                .unwrap();
            assert!(unk["costUsd"].is_null());
            assert_eq!(unk["unpricedTokens"], 600);
            assert_eq!(summary["totals"]["unpricedTokens"], 600);
            Ok(())
        })
    }

    #[test]
    fn stats_alias_resolution_and_owner_stopped_turns_match_live_fable_scenario() -> Result<()> {
        let (_dir, db) = db();
        let mut catalog = crate::usage::pricing().clone();
        catalog["models"]["claude-fable-5-2"] = json!({
            "inputUsdPerMillion": 15.0,
            "cachedInputUsdPerMillion": 1.5,
            "cacheWriteInputUsdPerMillion": 18.75,
            "outputUsdPerMillion": 75.0
        });
        db.with(|c| {
            for (tid, title) in [
                ("t-fable", "Fable session"),
                ("t-opus", "Opus session"),
                ("t-mismatch", "Mismatch session"),
                ("t-default", "Default session"),
                ("t-failures", "Failure checks"),
            ] {
                c.execute(
                    "INSERT INTO threads(id,workspace_id,provider,title,created_at,updated_at,status)
                     VALUES (?1,'ws','claude',?2,'now','now','idle')",
                    params![tid, title],
                )?;
            }

            let fable_usage = json!({
                "source": "claudeRollout",
                "total": {"inputTokens": 1000, "outputTokens": 200},
                "last": {"inputTokens": 1000, "outputTokens": 200},
                "requests": [{
                    "messageId": "f1",
                    "model": "claude-fable-5-2",
                    "parent": true,
                    "observedAt": "2026-11-30T10:00:00Z",
                    "total": {"inputTokens": 1000, "outputTokens": 200},
                    "last": {"inputTokens": 1000, "outputTokens": 200}
                }]
            });
            // Thread t-fable: concrete turn outside 24h window + concrete turn inside 24h + owner-stopped `fable` turn with NULL usage.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fable-old','t-fable','completed','2026-11-28T10:00:00Z','2026-11-28T10:00:10Z',1,'claude-fable-5-2','claude-fable-5-2','standard',?1,'owner')",
                [fable_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fable-live','t-fable','completed','2026-11-30T10:00:00Z','2026-11-30T10:00:12Z',2,'claude-fable-5-2','claude-fable-5-2','standard',?1,'owner')",
                [fable_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fable-stopped','t-fable','interrupted',NULL,'2026-11-30T10:05:00Z','2026-11-30T10:05:08Z',3,'fable','fable','standard',NULL,'owner')",
                [],
            )?;
            // Only the user prompt item exists for the stopped turn.
            c.execute(
                "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                 VALUES ('i1','t-fable','fable-stopped','fable-stopped:user','{}','2026-11-30T10:05:00Z','2026-11-30T10:05:00Z')",
                [],
            )?;

            // Thread t-opus: `opus[1m]` folds into `claude-opus-5-5` reported earlier in the session (outside 24h window).
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('opus-old','t-opus','completed','2026-11-28T09:00:00Z','2026-11-28T09:00:05Z',1,'claude-opus-5-5','claude-opus-5-5','standard',NULL,'owner')",
                [],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('opus-stopped','t-opus','interrupted',NULL,'2026-11-30T10:10:00Z','2026-11-30T10:10:04Z',2,'opus[1m]','opus[1m]','standard',NULL,'owner')",
                [],
            )?;

            // Thread t-mismatch: session only ever ran `claude-opus-5-5`; a `fable` turn must NOT fold into opus and keeps its own row.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('mm-old','t-mismatch','completed','2026-11-28T09:00:00Z','2026-11-28T09:00:05Z',1,'claude-opus-5-5','claude-opus-5-5','standard',NULL,'owner')",
                [],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('mm-fable','t-mismatch','interrupted',NULL,'2026-11-30T10:15:00Z','2026-11-30T10:15:08Z',2,'fable','fable','standard',NULL,'owner')",
                [],
            )?;

            // Thread t-default: first turn (`default`) stopped, second turn ran `claude-sonnet-4-6` -> folds forward into sonnet.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('def-stopped','t-default','interrupted',NULL,'2026-11-30T10:20:00Z','2026-11-30T10:20:02Z',1,'default','default','standard',NULL,'owner')",
                [],
            )?;
            let sonnet_usage = json!({"total":{"inputTokens":100,"outputTokens":20},"last":{"inputTokens":100,"outputTokens":20}});
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('def-run','t-default','completed','2026-11-30T10:25:00Z','2026-11-30T10:25:10Z',2,'claude-sonnet-4-6','claude-sonnet-4-6','standard',?1,'owner')",
                [sonnet_usage.to_string()],
            )?;

            // Thread t-failures: verify restart-abandoned, failed, non-owner interrupted, and post-output interrupted all STAY failures.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fail-err','t-failures','failed','boom','2026-11-30T10:30:00Z','2026-11-30T10:30:05Z',1,'gpt-6.1-sol','gpt-6.1-sol','standard',NULL,'owner')",
                [],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fail-restart','t-failures','interrupted','Interrupted by supervisor restart','2026-11-30T10:31:00Z','2026-11-30T10:31:05Z',2,'gpt-6.1-sol','gpt-6.1-sol','standard',NULL,'owner')",
                [],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fail-agent','t-failures','interrupted',NULL,'2026-11-30T10:32:00Z','2026-11-30T10:32:05Z',3,'gpt-6.1-sol','gpt-6.1-sol','standard',NULL,'agent')",
                [],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fail-after-item','t-failures','interrupted',NULL,'2026-11-30T10:33:00Z','2026-11-30T10:33:05Z',4,'gpt-6.1-sol','gpt-6.1-sol','standard',NULL,'owner')",
                [],
            )?;
            c.execute(
                "INSERT INTO thread_history_items(id,thread_id,turn_id,item_id,item_json,created_at,updated_at)
                 VALUES ('i2','t-failures','fail-after-item','fail-after-item:agent:1','{}','2026-11-30T10:33:02Z','2026-11-30T10:33:02Z')",
                [],
            )?;
            let partial_out = json!({"total":{"inputTokens":100,"outputTokens":12},"last":{"inputTokens":100,"outputTokens":12}});
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,error,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fail-after-tok','t-failures','interrupted',NULL,'2026-11-30T10:34:00Z','2026-11-30T10:34:05Z',5,'gpt-6.1-sol','gpt-6.1-sol','standard',?1,'owner')",
                [partial_out.to_string()],
            )?;

            let now: DateTime<Utc> = "2026-11-30T12:00:00Z".parse()?;
            let summary = summarize(c, "24h", "UTC", now, &catalog)?;
            let by_model = summary["byModel"].as_array().unwrap();
            let eff = summary["efficiency"].as_array().unwrap();

            // `claude-fable-5-2` absorbed `fable-stopped` with complete usage/cost and 0 interrupted/failed.
            let fable_row = by_model
                .iter()
                .find(|r| r["model"] == "claude-fable-5-2")
                .unwrap();
            assert_eq!(fable_row["turns"], 2);
            assert_eq!(fable_row["usageTurns"], 2);
            assert_eq!(fable_row["partialUsageTurns"], 0);
            assert_eq!(fable_row["unpricedTokens"], 0);
            assert!((fable_row["costUsd"].as_f64().unwrap() - 0.03).abs() < 1e-9);
            let fable_eff = eff
                .iter()
                .find(|r| r["model"] == "claude-fable-5-2")
                .unwrap();
            assert_eq!(fable_eff["turns"], 2);
            assert_eq!(fable_eff["completed"], 1);
            assert_eq!(fable_eff["failed"], 0);
            assert_eq!(fable_eff["interrupted"], 0);
            assert_eq!(fable_eff["stopped"], 1);

            // `opus[1m]` folded into `claude-opus-5-5`, no stray `opus[1m]` row.
            assert!(!by_model.iter().any(|r| r["model"] == "opus[1m]"));
            let opus_eff = eff
                .iter()
                .find(|r| r["model"] == "claude-opus-5-5")
                .unwrap();
            assert_eq!(opus_eff["turns"], 1);
            assert_eq!(opus_eff["stopped"], 1);
            assert_eq!(opus_eff["interrupted"], 0);

            // `default` folded forward into `claude-sonnet-4-6`, no stray `default` row.
            assert!(!by_model.iter().any(|r| r["model"] == "default"));
            let sonnet_eff = eff
                .iter()
                .find(|r| r["model"] == "claude-sonnet-4-6")
                .unwrap();
            assert_eq!(sonnet_eff["turns"], 2);
            assert_eq!(sonnet_eff["completed"], 1);
            assert_eq!(sonnet_eff["stopped"], 1);
            assert_eq!(sonnet_eff["interrupted"], 0);

            // Unmatched `fable` in `t-mismatch` kept its own row with `costUsd: null` and `stopped: 1`.
            let stray_fable = by_model.iter().find(|r| r["model"] == "fable").unwrap();
            assert_eq!(stray_fable["turns"], 1);
            assert!(stray_fable["costUsd"].is_null());
            let stray_eff = eff.iter().find(|r| r["model"] == "fable").unwrap();
            assert_eq!(stray_eff["stopped"], 1);
            assert_eq!(stray_eff["interrupted"], 0);
            assert_eq!(stray_eff["failed"], 0);

            // All 5 non-stopped failure/interrupted turns on `gpt-6.1-sol` remain failures.
            let gpt_eff = eff.iter().find(|r| r["model"] == "gpt-6.1-sol").unwrap();
            assert_eq!(gpt_eff["turns"], 5);
            assert_eq!(gpt_eff["failed"], 1);
            assert_eq!(gpt_eff["interrupted"], 4);
            assert_eq!(gpt_eff["stopped"], 0);

            // Overall totals reconcile: 2 completed, 1 failed, 4 interrupted, 4 stopped = 11 turns.
            assert_eq!(summary["totals"]["turns"], 11);
            assert_eq!(summary["totals"]["completed"], 2);
            assert_eq!(summary["totals"]["failed"], 1);
            assert_eq!(summary["totals"]["interrupted"], 4);
            assert_eq!(summary["totals"]["stopped"], 4);
            Ok(())
        })
    }

    #[test]
    fn stats_by_model_explains_unpriced_reasons_and_bundled_gpt62_prices() -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            // Bundled GPT-6.2 Sol (standard + long-context + fast), GPT-6.2 Astra, Claude Fable 5.2,
            // Gemini 4 Neon, and Grok 4.7 all price without a Relay catalog.
            let std_usage = json!({
                "total": {"inputTokens": 100000, "cachedInputTokens": 20000, "outputTokens": 10000},
                "last": {"inputTokens": 100000, "outputTokens": 10000}
            });
            let long_usage = json!({
                "total": {"inputTokens": 300000, "cachedInputTokens": 0, "outputTokens": 10000},
                "last": {"inputTokens": 300000, "outputTokens": 10000}
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('sol-std','thread','completed','2026-11-30T10:00:00Z','2026-11-30T10:00:10Z',1,'gpt-6.2-sol','gpt-6.2-sol','standard',?1,'owner')",
                [std_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('sol-long','thread','completed','2026-11-30T10:01:00Z','2026-11-30T10:01:10Z',2,'gpt-6.2-sol','gpt-6.2-sol','standard',?1,'owner')",
                [long_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('astra-fast','thread','completed','2026-11-30T10:02:00Z','2026-11-30T10:02:10Z',3,'gpt-6.2-astra','gpt-6.2-astra','fast',?1,'owner')",
                [std_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('fable52','thread','completed','2026-11-30T10:03:00Z','2026-11-30T10:03:10Z',4,'claude-fable-5-2','claude-fable-5-2','standard',?1,'owner')",
                [std_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('neon','thread','completed','2026-11-30T10:04:00Z','2026-11-30T10:04:10Z',5,'gemini-4-neon','gemini-4-neon','standard',?1,'owner')",
                [std_usage.to_string()],
            )?;
            // Priced model with one missing-usage turn => partialUsage only.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('grok-ok','thread','completed','2026-11-30T10:05:00Z','2026-11-30T10:05:10Z',6,'grok-4.7','grok-4.7','standard',?1,'owner')",
                [std_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('grok-missing','thread','completed','2026-11-30T10:06:00Z','2026-11-30T10:06:10Z',7,'grok-4.7','grok-4.7','standard',NULL,'owner')",
                [],
            )?;
            // Uncatalogued model with one usage turn + one missing-usage turn => noCatalog/unknownModel + partialUsage.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('unlisted-1','thread','completed','2026-11-30T10:07:00Z','2026-11-30T10:07:10Z',8,'unlisted-gpt-7','unlisted-gpt-7','standard',?1,'owner')",
                [std_usage.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('unlisted-2','thread','completed','2026-11-30T10:08:00Z','2026-11-30T10:08:10Z',9,'unlisted-gpt-7','unlisted-gpt-7','standard',NULL,'owner')",
                [],
            )?;
            // Model literally missing (`unknown`) must report `unknownModel` even when no Relay catalog exists.
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('no-model','thread','completed','2026-11-30T10:09:00Z','2026-11-30T10:09:10Z',10,NULL,NULL,'standard',?1,'owner')",
                [std_usage.to_string()],
            )?;

            let now: DateTime<Utc> = "2026-11-30T12:00:00Z".parse()?;
            let missing_catalog = crate::pricing::RelayPricingCatalogState {
                relay_catalog_missing: true,
                source: "bundled",
                synced_at: None,
                stale: true,
            };
            let s_missing = summarize_origin_bounds_with_catalog_state(
                c,
                "24h",
                "UTC",
                "all",
                None,
                None,
                now,
                crate::usage::pricing(),
                &missing_catalog,
            )?;
            assert_eq!(s_missing["coverage"]["pricingCatalogSource"], "bundled");
            assert_eq!(s_missing["coverage"]["pricingCatalogStale"], true);
            let find = |summary: &Value, model: &str| {
                summary["byModel"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["model"] == model)
                    .unwrap()
                    .clone()
            };

            // Bundled gpt-6.2-sol: std = 80k*$2 + 20k*$0.1 + 10k*$10 = $0.262;
            // long (>272k) = 300k*$4 + 10k*$15 = $1.35 => total $1.612.
            let sol = find(&s_missing, "gpt-6.2-sol");
            assert_eq!(sol["unpricedTokens"], 0);
            assert!(sol["unpricedReason"].is_null());
            assert_eq!(sol["unpricedReasons"], json!([]));
            assert!((sol["costUsd"].as_f64().unwrap() - 1.612).abs() < 1e-9);

            // Bundled gpt-6.2-astra fast tier: 80k*$16 + 20k*$0.8 + 10k*$80 = $2.096.
            let astra = find(&s_missing, "gpt-6.2-astra");
            assert_eq!(astra["unpricedTokens"], 0);
            assert!(astra["unpricedReason"].is_null());
            assert!((astra["costUsd"].as_f64().unwrap() - 2.096).abs() < 1e-9);

            // Bundled claude-fable-5-2 ($8/$0.2/$40) and gemini-4-neon ($3/$0.15/$15).
            assert_eq!(find(&s_missing, "claude-fable-5-2")["unpricedTokens"], 0);
            assert_eq!(find(&s_missing, "gemini-4-neon")["unpricedTokens"], 0);

            // grok-4.7: priced tokens but missing usage on 1 turn => `partialUsage`.
            let grok = find(&s_missing, "grok-4.7");
            assert_eq!(grok["unpricedTokens"], 0);
            assert_eq!(grok["unpricedReason"], "partialUsage");
            assert_eq!(grok["unpricedReasons"], json!(["partialUsage"]));

            // Unlisted model when Relay catalog is missing => `noCatalog` + `partialUsage`.
            let unlisted = find(&s_missing, "unlisted-gpt-7");
            assert_eq!(unlisted["unpricedTokens"], 110000);
            assert_eq!(unlisted["unpricedReason"], "noCatalog");
            assert_eq!(
                unlisted["unpricedReasons"],
                json!(["noCatalog", "partialUsage"])
            );

            // Literal `unknown` model reports `unknownModel` even when Relay catalog is missing.
            let unknown = find(&s_missing, "unknown");
            assert_eq!(unknown["unpricedReason"], "unknownModel");
            assert_eq!(unknown["unpricedReasons"], json!(["unknownModel"]));

            // Once a synced Relay catalog is present, an unlisted model reports `unknownModel`.
            let synced_catalog = crate::pricing::RelayPricingCatalogState {
                relay_catalog_missing: false,
                source: "relay",
                synced_at: Some("2026-11-30T11:00:00Z".into()),
                stale: false,
            };
            let s_synced = summarize_origin_bounds_with_catalog_state(
                c,
                "24h",
                "UTC",
                "all",
                None,
                None,
                now,
                crate::usage::pricing(),
                &synced_catalog,
            )?;
            assert_eq!(s_synced["coverage"]["pricingCatalogSource"], "relay");
            assert_eq!(s_synced["coverage"]["pricingCatalogStale"], false);
            let unlisted_synced = find(&s_synced, "unlisted-gpt-7");
            assert_eq!(unlisted_synced["unpricedReason"], "unknownModel");
            assert_eq!(
                unlisted_synced["unpricedReasons"],
                json!(["unknownModel", "partialUsage"])
            );
            Ok(())
        })
    }

    #[test]
    fn stats_excludes_pre_v0149_codex_sleep_diluted_speed_and_keeps_trusted_gpt62_speed(
    ) -> Result<()> {
        let (_dir, db) = db();
        db.with(|c| {
            // Reproduces the real pre-0.14.9 Codex turn (be9be629) where 50×30m sleep waits
            // polluted `outputTimeMs` (19.64h => 0.81 tok/s) and `decodeMs` (3.70h).
            // Tagged `splitMethod = "streamedRequests"` => MUST be excluded as untrusted.
            let legacy_sleep_diluted = json!({
                "source": "codexRollout",
                "total": {"inputTokens": 200000, "outputTokens": 57578},
                "last": {"inputTokens": 50000, "outputTokens": 500},
                "generationSpeed": {
                    "splitMethod": "streamedRequests",
                    "outputTokens": 57578,
                    "outputTimeMs": 70703790,
                    "llmTimeMs": 70704711,
                    "llmRequests": 298,
                    "decodeTokens": 4738,
                    "decodeMs": 13312553,
                    "firstTokenMs": 7017.72,
                    "firstTokenRequests": 150
                }
            });
            // Current v0.14.9+ Codex gpt-6.2-sol turn with `parentStreamedRequests`.
            let trusted_sol = json!({
                "source": "codexRollout",
                "total": {"inputTokens": 100000, "outputTokens": 1000},
                "last": {"inputTokens": 50000, "outputTokens": 500},
                "generationSpeed": {
                    "splitMethod": "parentStreamedRequests",
                    "outputTokens": 1000,
                    "outputTimeMs": 40000,
                    "llmTimeMs": 40100,
                    "llmRequests": 5,
                    "decodeTokens": 200,
                    "decodeMs": 4000,
                    "firstTokenMs": 5000.0,
                    "firstTokenRequests": 5
                }
            });
            // Current v0.14.9+ Codex gpt-6.2-astra turn with `parentStreamedRequests` (~73 tok/s).
            let trusted_astra = json!({
                "source": "codexRollout",
                "total": {"inputTokens": 100000, "outputTokens": 7300},
                "last": {"inputTokens": 50000, "outputTokens": 1000},
                "generationSpeed": {
                    "splitMethod": "parentStreamedRequests",
                    "outputTokens": 7300,
                    "outputTimeMs": 100000,
                    "llmTimeMs": 100500,
                    "llmRequests": 10,
                    "decodeTokens": 1000,
                    "decodeMs": 15000,
                    "firstTokenMs": 4400.0,
                    "firstTokenRequests": 8
                }
            });
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('sol-legacy','thread','completed','2026-11-30T01:00:00Z','2026-11-30T01:10:00Z',1,'gpt-6.2-sol','gpt-6.2-sol','standard',?1,'owner')",
                [legacy_sleep_diluted.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('sol-trusted','thread','completed','2026-11-30T02:00:00Z','2026-11-30T02:01:00Z',2,'gpt-6.2-sol','gpt-6.2-sol','standard',?1,'owner')",
                [trusted_sol.to_string()],
            )?;
            c.execute(
                "INSERT INTO thread_turns(id,thread_id,status,started_at,completed_at,ordinal,model,pricing_model_key,pricing_tier_key,token_usage_json,origin)
                 VALUES ('astra-trusted','thread','completed','2026-11-30T03:00:00Z','2026-11-30T03:02:00Z',3,'gpt-6.2-astra','gpt-6.2-astra','standard',?1,'owner')",
                [trusted_astra.to_string()],
            )?;
            let now: DateTime<Utc> = "2026-11-30T12:00:00Z".parse()?;
            let res = summarize(c, "24h", "UTC", now, crate::usage::pricing())?;
            let eff = res["efficiency"].as_array().unwrap();
            let sol = eff.iter().find(|r| r["model"] == "gpt-6.2-sol").unwrap();
            assert_eq!(sol["turns"], 2);
            assert_eq!(sol["speedTurns"], 1);
            assert_eq!(sol["excludedUntrustedTurns"], 1);
            assert_eq!(sol["speedOutputTokens"], 1000);
            assert_eq!(sol["speedOutputTimeMs"], 40000);
            assert_eq!(sol["decodeTimeMs"], 4000);

            let astra = eff.iter().find(|r| r["model"] == "gpt-6.2-astra").unwrap();
            assert_eq!(astra["turns"], 1);
            assert_eq!(astra["speedTurns"], 1);
            assert_eq!(astra["excludedUntrustedTurns"], 0);
            assert_eq!(astra["speedOutputTokens"], 7300);
            assert_eq!(astra["speedOutputTimeMs"], 100000);
            Ok(())
        })
    }
}
