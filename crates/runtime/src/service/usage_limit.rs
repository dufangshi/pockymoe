//! A task that ended because the account's allowance ran out
//! (docs/execution-reliability.md, "When the allowance runs out"). The thread
//! says when the allowance comes back, and continues by itself then if the
//! person switched that on.
use super::queue_pause;
use super::*;
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone, Utc};
use pockymoe_protocol::ThreadUsageLimitDto;
use regex::Regex;
use std::sync::{atomic::Ordering, LazyLock};

/// Allowances come back a little later than announced often enough that a
/// message sent on the second is refused again.
const MARGIN_SECONDS: i64 = 60;

const CONTINUE_PROMPT: &str = "[Pockymoe usage limit reset]\nThe owner asked for this task to continue once the allowance came back. Continue the previous task from where it stopped. First check whether interrupted commands completed or left partial changes; do not repeat completed side effects. Preserve the owner's scope, budget and permission settings.";

static LIMIT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)usage limit|spend limit|quota|hit your .{0,40}limit|\b(5-hour|daily|weekly|monthly|session) limit").unwrap()
});
static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)resets?(?: at)? (?:([a-z]{3})[a-z]* (\d{1,2}),? (?:at )?)?(\d{1,2})(?::(\d{2}))?\s*(am|pm)\s*\(([A-Za-z_/+\-0-9]+)\)").unwrap()
});
static STAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)reset at (?:(\d{4})-)?(\d{2})-(\d{2})[ T](\d{2}):(\d{2})(?::(\d{2}))? ?UTC")
        .unwrap()
});

/// Whether a turn's error says the allowance ran out. A passing "too many
/// requests" is not that: trying again shortly works.
pub(super) fn is_limit(error: &str) -> bool {
    LIMIT.is_match(error)
}

/// When the error itself says the allowance comes back.
fn announced_reset(error: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    if let Some(at) = STAMP.captures(error) {
        let number = |i: usize| at.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
        let time = NaiveTime::from_hms_opt(number(4)?, number(5)?, number(6).unwrap_or(0))?;
        let on = |year: i32| {
            Some(
                NaiveDate::from_ymd_opt(year, number(2)?, number(3)?)?
                    .and_time(time)
                    .and_utc(),
            )
        };
        return match number(1) {
            Some(year) => on(year as i32),
            // Without a year it is the next such day.
            None => on(now.year())
                .filter(|at| *at > now)
                .or_else(|| on(now.year() + 1)),
        };
    }
    let at = CLOCK.captures(error)?;
    let zone: chrono_tz::Tz = at.get(6)?.as_str().parse().ok()?;
    let hour: u32 = at.get(3)?.as_str().parse().ok()?;
    let minute: u32 = at.get(4).map_or(Some(0), |m| m.as_str().parse().ok())?;
    if !(1..=12).contains(&hour) {
        return None;
    }
    let pm = at.get(5)?.as_str().eq_ignore_ascii_case("pm");
    let time = NaiveTime::from_hms_opt(hour % 12 + if pm { 12 } else { 0 }, minute, 0)?;
    let today = now.with_timezone(&zone).date_naive();
    let local = |day: NaiveDate| {
        zone.from_local_datetime(&day.and_time(time))
            .earliest()
            .map(|at| at.with_timezone(&Utc))
    };
    if let (Some(month), Some(day)) = (at.get(1), at.get(2)) {
        let month = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ]
        .iter()
        .position(|name| month.as_str().eq_ignore_ascii_case(name))? as u32
            + 1;
        let day: u32 = day.as_str().parse().ok()?;
        return local(NaiveDate::from_ymd_opt(today.year(), month, day)?)
            .filter(|at| *at > now)
            .or_else(|| local(NaiveDate::from_ymd_opt(today.year() + 1, month, day)?));
    }
    // A time that has only just passed is still that reset, not tomorrow's.
    local(today)
        .filter(|at| *at > now - chrono::Duration::minutes(10))
        .or_else(|| local(today.succ_opt()?))
}

pub(super) fn hold_key(thread: &str) -> String {
    format!("limit-hold:{thread}")
}

/// Records that `turn` ended at the limit.
pub(super) fn record(
    conn: &Connection,
    thread: &str,
    turn: &str,
    error: &str,
    account_reset: Option<String>,
    now: &str,
) -> Result<()> {
    let reset = announced_reset(error, Utc::now())
        .map(|at| at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .or(account_reset);
    conn.execute(
        "INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value
         WHERE json_extract(kv.value,'$.turnId')<>json_extract(excluded.value,'$.turnId')",
        params![
            hold_key(thread),
            serde_json::to_string(&ThreadUsageLimitDto {
                turn_id: turn.into(),
                at: now.into(),
                resets_at: reset,
                resume: false,
            })?
        ],
    )?;
    Ok(())
}

/// The limit the thread stands at: its latest turn ended there.
fn current(conn: &Connection, thread: &str) -> Result<Option<ThreadUsageLimitDto>> {
    let hold: Option<ThreadUsageLimitDto> = conn
        .query_row(
            "SELECT value FROM kv WHERE key=?1",
            [hold_key(thread)],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let Some(hold) = hold else { return Ok(None) };
    let latest: Option<String> = conn
        .query_row(
            "SELECT id FROM thread_turns WHERE thread_id=?1 ORDER BY ordinal DESC LIMIT 1",
            [thread],
            |r| r.get(0),
        )
        .optional()?;
    Ok((latest.as_deref() == Some(hold.turn_id.as_str())).then_some(hold))
}

impl Supervisor {
    pub(super) fn usage_limit(&self, thread: &str) -> Result<Option<ThreadUsageLimitDto>> {
        self.db.with(|conn| current(conn, thread))
    }

    /// Switches "continue when the allowance is back" for the limit the thread
    /// stands at. Sending a message starts another turn, which ends it.
    pub async fn set_limit_resume(&self, thread: &str, resume: bool) -> Result<ThreadDetailDto> {
        self.ensure_prompt_allowed(&self.get_thread(thread)?)?;
        self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            let mut hold = current(&tx, thread)?.ok_or_else(|| {
                anyhow!("conflict: this thread is no longer waiting for its allowance")
            })?;
            ensure!(
                !resume || hold.resets_at.is_some(),
                "conflict: it is not known when the allowance comes back"
            );
            hold.resume = resume;
            tx.execute(
                "UPDATE kv SET value=?2 WHERE key=?1",
                params![hold_key(thread), serde_json::to_string(&hold)?],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        self.announce_limit(thread)?;
        self.thread_action_detail(thread).await
    }

    fn announce_limit(&self, thread: &str) -> Result<()> {
        self.bus.emit(pockymoe_protocol::ThreadEventEnvelope {
            event_type: pockymoe_protocol::ThreadEventType::ThreadUpdated,
            thread_id: thread.into(),
            timestamp: now_rfc3339(),
            payload: json!({"reason":"usage_limit_updated","usageLimit":self.usage_limit(thread)?}),
        });
        Ok(())
    }

    /// Continues the threads whose allowance is back, and asks the account when
    /// it comes back where the error did not say. Both survive a restart: they
    /// read only what is stored.
    pub(crate) async fn usage_limit_tick(self: &Arc<Self>, now: DateTime<Utc>) -> Result<()> {
        if self.update_draining.load(Ordering::SeqCst) {
            return Ok(());
        }
        let holds: Vec<(String, ThreadUsageLimitDto)> = self.db.with(|conn| {
            let mut stmt =
                conn.prepare("SELECT substr(key,12),value FROM kv WHERE key GLOB 'limit-hold:*'")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows
                .into_iter()
                .filter_map(|(id, raw)| Some((id, serde_json::from_str(&raw).ok()?)))
                .collect())
        })?;
        for (id, hold) in holds {
            let Ok(thread) = self.get_thread(&id) else {
                self.forget_limit(&id)?;
                continue;
            };
            if self.usage_limit(&id)?.is_none() {
                self.forget_limit(&id)?;
                continue;
            }
            match &hold.resets_at {
                None => self.look_up_reset(&thread, &hold).await?,
                Some(at) if hold.resume => {
                    let due = DateTime::parse_from_rfc3339(at)
                        .is_ok_and(|at| at + chrono::Duration::seconds(MARGIN_SECONDS) <= now);
                    if due && self.ensure_prompt_allowed(&thread).is_ok() {
                        self.continue_after_limit(&id, &hold)?;
                    }
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    fn forget_limit(&self, thread: &str) -> Result<()> {
        self.db.with(|conn| {
            conn.execute("DELETE FROM kv WHERE key=?1", [hold_key(thread)])?;
            Ok(())
        })
    }

    async fn look_up_reset(&self, thread: &ThreadDto, hold: &ThreadUsageLimitDto) -> Result<()> {
        let harness = Self::thread_harness_id(thread);
        let _ = self.subscription_usage.read(harness).await;
        let Some(at) = self.subscription_usage.exhausted_until(harness) else {
            return Ok(());
        };
        let changed = self.db.with(|conn| {
            Ok(conn.execute(
                "UPDATE kv SET value=json_set(value,'$.resetsAt',?2)
                 WHERE key=?1 AND json_extract(value,'$.turnId')=?3 AND json_extract(value,'$.resetsAt') IS NULL",
                params![hold_key(&thread.id), at, hold.turn_id],
            )?)
        })?;
        if changed > 0 {
            self.announce_limit(&thread.id)?;
        }
        Ok(())
    }

    /// Queues the one continuation ahead of the messages that waited for it.
    fn continue_after_limit(
        self: &Arc<Self>,
        thread: &str,
        hold: &ThreadUsageLimitDto,
    ) -> Result<()> {
        let now = now_rfc3339();
        let queued = self.db.with(|conn| {
            let tx = conn.unchecked_transaction()?;
            // Read again inside the transaction: the person may just have sent
            // something, or switched it off.
            if !current(&tx, thread)?.is_some_and(|c| c.resume && c.turn_id == hold.turn_id) {
                return Ok(false);
            }
            let id = format!("limit-continuation:{}", hold.turn_id);
            crate::interaction::enqueue(&tx, &id, thread, CONTINUE_PROMPT, None, &now)?;
            tx.execute(
                "INSERT OR REPLACE INTO kv(key,value) VALUES(?1,'system')",
                [format!("cli:prompt-origin:{id}")],
            )?;
            queue_pause::release(&tx, thread, None, Some(queue_pause::LIMIT), &now)?;
            tx.execute("DELETE FROM kv WHERE key=?1", [hold_key(thread)])?;
            tx.commit()?;
            Ok(true)
        })?;
        if queued {
            self.announce_limit(thread)?;
            self.dispatch_inbox(thread.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().to_utc()
    }

    #[test]
    fn a_limit_is_told_from_a_passing_refusal() {
        for error in [
            "Claude turn failed: You've hit your 5-hour limit · resets 2:20pm (America/Toronto)",
            "You've hit your monthly spend limit. Switch to another model",
            "turn failed: 429: {\"message\":\"Your token-plan 1-month quota has been exhausted.\"}",
            "You've hit your usage limit. Upgrade to Pro",
        ] {
            assert!(is_limit(error), "{error}");
        }
        for error in [
            "429 Too Many Requests",
            "rate limited, retry later",
            "context window limit reached",
            "Connection lost",
        ] {
            assert!(!is_limit(error), "{error}");
        }
    }

    #[test]
    fn the_reset_time_is_read_from_the_error() {
        let now = at("2026-12-28T15:00:00Z"); // 10:00 in Toronto
        let read = |error: &str| announced_reset(error, now).map(|at| at.to_rfc3339());
        assert_eq!(
            read("hit your 5-hour limit · resets 2:20pm (America/Toronto)").as_deref(),
            Some("2026-12-28T19:20:00+00:00")
        );
        assert_eq!(
            read("hit your 5-hour limit · resets 9:58am (America/Toronto)").as_deref(),
            Some("2026-12-28T14:58:00+00:00")
        );
        // Past today's time means tomorrow's.
        assert_eq!(
            read("hit your limit · resets 12am (America/Toronto)").as_deref(),
            Some("2026-12-29T05:00:00+00:00")
        );
        assert_eq!(
            read("hit your weekly limit · resets Jan 2, 4pm (America/Toronto)").as_deref(),
            Some("2027-01-02T21:00:00+00:00")
        );
        assert_eq!(
            read("The quota will reset at 12-30 16:00:00 UTC.").as_deref(),
            Some("2026-12-30T16:00:00+00:00")
        );
        assert_eq!(read("You've hit your monthly spend limit."), None);
        assert_eq!(read("resets 14:20pm (America/Toronto)"), None);
    }
}
