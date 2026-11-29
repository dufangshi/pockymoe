//! `cron {expression, timeZone}` triggers: one more way to compute `nextRunAt`.
//! Parsing and the search are croner's (MIT, pure Rust over chrono), with the
//! zone from chrono-tz; everything after `nextRunAt` (coalescing, lateness,
//! busy queueing, pause/resume) is the shared time-rule machinery.
//!
//! Accepted: five standard fields (minute hour day-of-month month day-of-week)
//! with numbers, `*`, lists, ranges, steps and English month/day names, or one
//! of `@hourly @daily @weekly @monthly @yearly @annually`. No seconds or year
//! field and no `L`/`W`/`#`/`?` extensions. Day-of-month and day-of-week
//! combine with OR when both are restricted, as in Vixie cron.
//!
//! DST: every search moves in real time. A job with fixed minutes and hours
//! (lists included, e.g. `30 2,14 * * *`) that falls into a skipped local time
//! runs once at the first valid time after the gap, and runs once when its
//! local time happens twice. A wildcard or stepped job (`*/15 * * * *`) keeps
//! its real-time rhythm: it has no runs inside a gap and runs in both passes of
//! a repeated hour.
use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use croner::parser::{CronParser, FixedTimeRule, Seconds, Year};

const ALIASES: &[&str] = &[
    "@hourly",
    "@daily",
    "@weekly",
    "@monthly",
    "@yearly",
    "@annually",
];

#[derive(Debug, Clone)]
pub(crate) struct CronRule {
    cron: croner::Cron,
    zone: chrono_tz::Tz,
}

/// Validate a definition's rule: syntax, zone, and that it ever runs.
pub(crate) fn parse(expression: &str, time_zone: &str) -> Result<CronRule> {
    let rule = rule(expression, time_zone)?;
    // A pattern such as `0 0 30 2 *` parses but never runs.
    rule.next_after(Utc::now()).map_err(|_| {
        anyhow::anyhow!("invalidCron: {:?} never matches a date", expression.trim())
    })?;
    Ok(rule)
}

/// Build the rule of an accepted definition.
pub(crate) fn rule(expression: &str, time_zone: &str) -> Result<CronRule> {
    let expression = expression.trim();
    if expression.is_empty() || expression.len() > 200 {
        bail!("invalidCron: expression must be 1..200 characters");
    }
    if expression.starts_with('@') {
        if !ALIASES.iter().any(|a| a.eq_ignore_ascii_case(expression)) {
            bail!(
                "invalidCron: unknown alias {expression:?}; use one of {}",
                ALIASES.join(", ")
            );
        }
    } else {
        let fields: Vec<&str> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            bail!(
                "invalidCron: expected 5 fields (minute hour day-of-month month day-of-week), got {}",
                fields.len()
            );
        }
        if let Some(field) = fields.iter().find(|f| !standard_field(f)) {
            bail!("invalidCron: field {field:?} may only use numbers, month or day names, * , - and /");
        }
    }
    let zone = parse_zone(time_zone)?;
    let cron = CronParser::builder()
        .seconds(Seconds::Disallowed)
        .year(Year::Disallowed)
        .fixed_time_rule(FixedTimeRule::NoWildcard)
        .build()
        .parse(expression)
        .map_err(|e| anyhow::anyhow!("invalidCron: {e}"))?;
    Ok(CronRule { cron, zone })
}

const NAMES: &[&str] = &[
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC", "SUN",
    "MON", "TUE", "WED", "THU", "FRI", "SAT",
];
/// Numbers, `*` and English month/day names joined by `,` `-` `/`: no croner
/// extensions, so every accepted rule reads the same in any cron.
fn standard_field(field: &str) -> bool {
    field.split([',', '-', '/']).all(|token| {
        token == "*"
            || (!token.is_empty() && token.len() <= 2 && token.chars().all(|c| c.is_ascii_digit()))
            || NAMES.iter().any(|n| n.eq_ignore_ascii_case(token))
    })
}

pub(crate) fn parse_zone(time_zone: &str) -> Result<chrono_tz::Tz> {
    let name = time_zone.trim();
    if name.is_empty() {
        bail!("invalidTimeZone: timeZone is required (an IANA name such as Europe/Berlin)");
    }
    name.parse::<chrono_tz::Tz>().map_err(|_| {
        anyhow::anyhow!(
            "invalidTimeZone: {name:?} is not an IANA time zone name such as Europe/Berlin"
        )
    })
}

impl CronRule {
    /// The first occurrence strictly after `t`.
    pub(crate) fn next_after(&self, t: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let local = t.with_timezone(&self.zone);
        Ok(self
            .cron
            .find_next_occurrence(&local, false)
            .map_err(|e| anyhow::anyhow!("cron search failed: {e}"))?
            .with_timezone(&Utc))
    }
    /// The latest occurrence at or before `t`.
    pub(crate) fn latest_at_or_before(&self, t: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let local = t.with_timezone(&self.zone);
        self.cron
            .find_previous_occurrence(&local, true)
            .ok()
            .map(|d| d.with_timezone(&Utc))
    }
    /// Occurrences in `(from, to]`, counting at most `cap`.
    pub(crate) fn count_after(&self, from: DateTime<Utc>, to: DateTime<Utc>, cap: i64) -> i64 {
        let mut count = 0;
        let mut at = from;
        while count < cap {
            match self.next_after(at) {
                Ok(next) if next <= to => {
                    count += 1;
                    at = next;
                }
                _ => break,
            }
        }
        count
    }
    /// The next `n` occurrences strictly after `t`.
    pub(crate) fn upcoming(&self, t: DateTime<Utc>, n: usize) -> Vec<DateTime<Utc>> {
        let mut out = Vec::with_capacity(n);
        let mut at = t;
        while out.len() < n {
            let Ok(next) = self.next_after(at) else { break };
            out.push(next);
            at = next;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }
    fn times(rule: &CronRule, from: &str, n: usize) -> Vec<String> {
        rule.upcoming(utc(from), n)
            .into_iter()
            .map(|d| d.to_rfc3339())
            .collect()
    }

    #[test]
    fn daily_local_time_follows_the_zone_across_dst() {
        let rule = parse("30 9 * * *", "America/New_York").unwrap();
        // 2030-03-10 is the US spring-forward day: 09:30 EDT is 13:30 UTC.
        assert_eq!(
            times(&rule, "2030-03-09T00:00:00Z", 2),
            ["2030-03-09T14:30:00+00:00", "2030-03-10T13:30:00+00:00"]
        );
    }

    #[test]
    fn skipped_local_time_runs_once_at_the_next_valid_time() {
        // New York skips 02:00-03:00 on 2030-03-10; Berlin skips 02:00-03:00 on 2030-03-31.
        let ny = parse("30 2 * * *", "America/New_York").unwrap();
        assert_eq!(
            times(&ny, "2030-03-09T12:00:00Z", 3),
            [
                "2030-03-10T07:00:00+00:00", // 03:00 EDT, right after the gap
                "2030-03-11T06:30:00+00:00", // 02:30 EDT
                "2030-03-12T06:30:00+00:00",
            ]
        );
        let berlin = parse("15 2 * * *", "Europe/Berlin").unwrap();
        assert_eq!(
            times(&berlin, "2030-03-30T12:00:00Z", 2),
            ["2030-03-31T01:00:00+00:00", "2030-04-01T00:15:00+00:00"]
        );
    }

    #[test]
    fn repeated_local_hour_runs_once() {
        // New York repeats 01:00-02:00 on 2030-11-03; Berlin repeats 02:00-03:00 on 2030-10-27.
        let ny = parse("30 1 * * *", "America/New_York").unwrap();
        assert_eq!(
            times(&ny, "2030-11-02T12:00:00Z", 2),
            ["2030-11-03T05:30:00+00:00", "2030-11-04T06:30:00+00:00"]
        );
        let berlin = parse("30 2,14 * * *", "Europe/Berlin").unwrap();
        assert_eq!(
            times(&berlin, "2030-10-26T20:00:00Z", 3),
            [
                "2030-10-27T00:30:00+00:00", // 02:30 CEST, the first pass only
                "2030-10-27T13:30:00+00:00", // 14:30 CET
                "2030-10-28T01:30:00+00:00",
            ]
        );
    }

    #[test]
    fn stepped_jobs_keep_real_time_through_transitions() {
        let rule = parse("0 * * * *", "Europe/Berlin").unwrap();
        // The repeated 02:00 local hour is two real hours: both run.
        assert_eq!(
            times(&rule, "2030-10-26T23:30:00Z", 3),
            [
                "2030-10-27T00:00:00+00:00",
                "2030-10-27T01:00:00+00:00",
                "2030-10-27T02:00:00+00:00",
            ]
        );
    }

    #[test]
    fn weekday_names_aliases_and_dom_or_dow() {
        let rule = parse("0 9 * * MON-FRI", "UTC").unwrap();
        // 2030-01-05 is a Saturday.
        assert_eq!(
            times(&rule, "2030-01-05T00:00:00Z", 1),
            ["2030-01-07T09:00:00+00:00"]
        );
        let daily = parse("@daily", "Asia/Shanghai").unwrap();
        assert_eq!(
            times(&daily, "2030-01-01T00:00:00Z", 1),
            ["2030-01-01T16:00:00+00:00"]
        );
        // Day 1 OR Monday.
        let either = parse("0 0 1 * MON", "UTC").unwrap();
        assert_eq!(
            times(&either, "2030-01-01T00:00:00Z", 2),
            ["2030-01-07T00:00:00+00:00", "2030-01-14T00:00:00+00:00"]
        );
    }

    #[test]
    fn invalid_expressions_and_zones_are_explained() {
        for (expression, needle) in [
            ("", "1..200"),
            ("* * * *", "expected 5 fields"),
            ("0 * * * * *", "expected 5 fields"),
            ("61 * * * *", "invalidCron"),
            ("0 25 * * *", "invalidCron"),
            ("0 0 L * *", "may only use"),
            ("0 0 1W * *", "may only use"),
            ("0 0 * * 5#3", "may only use"),
            ("0 0 ? * MON", "may only use"),
            ("@reboot", "unknown alias"),
            ("0 0 30 2 *", "never matches"),
        ] {
            let error = parse(expression, "UTC").unwrap_err().to_string();
            assert!(error.contains(needle), "{expression:?}: {error}");
            assert!(error.starts_with("invalidCron"), "{error}");
            assert!(!error.contains("not found"), "maps to 404: {error}");
        }
        for zone in ["", "Mars/Olympus", "EST5EDT-ish", "+02:00"] {
            let error = parse("0 9 * * *", zone).unwrap_err().to_string();
            assert!(error.starts_with("invalidTimeZone"), "{zone:?}: {error}");
            assert!(!error.contains("not found"), "maps to 404: {error}");
        }
    }

    #[test]
    fn counting_and_latest_for_downtime() {
        let rule = parse("*/15 * * * *", "UTC").unwrap();
        let from = utc("2030-01-01T00:00:00Z");
        let to = utc("2030-01-01T01:07:00Z");
        // 00:15, 00:30, 00:45 and 01:00 follow the due 00:00 run.
        assert_eq!(rule.count_after(from, to, 1000), 4);
        assert_eq!(rule.count_after(from, to, 3), 3);
        assert_eq!(
            rule.latest_at_or_before(to).unwrap(),
            utc("2030-01-01T01:00:00Z")
        );
        assert_eq!(
            rule.latest_at_or_before(utc("2030-01-01T01:00:00Z"))
                .unwrap(),
            utc("2030-01-01T01:00:00Z")
        );
    }
}
