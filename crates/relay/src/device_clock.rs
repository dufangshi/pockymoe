//! A device's clock as the relay sees it (docs/auth-and-connectivity-modes.md,
//! "Device clocks"). A device stamps its state and notification frames with
//! its own time (`timestamp`). Each stamp against the relay's receipt time is
//! one sample of `relay − device`: the clock offset plus that frame's delay,
//! which is never negative. The smallest recent sample is therefore the best
//! estimate, however slow some frames were. Every time the device reports is
//! moved onto the relay's clock with it before it is checked or stored, and
//! what still lies ahead of the relay is taken as now: a device is never
//! refused for its clock.
use super::*;
use std::collections::VecDeque;
use std::time::Instant;

/// Samples kept per connection.
const SAMPLES: usize = 8;
/// How long a sample counts. The newest always does; older ones expire so a
/// device clock set back during a connection is followed within this time
/// (one set forward is followed at once: its first sample is the smallest).
const SAMPLE_LIFETIME: Duration = Duration::from_secs(10 * 60);
/// A difference at most this large is not reported as clock skew.
pub(crate) const REPORTED_SKEW_MS: i64 = 60_000;

/// One tunnel connection's view of its device's clock. A new connection
/// starts without samples.
#[derive(Default)]
pub(crate) struct DeviceClock {
    /// `relay − device` in milliseconds, and when the relay took it.
    samples: VecDeque<(Instant, i64)>,
}

impl DeviceClock {
    /// Takes a sample from a frame's `timestamp`, read as it arrives. A frame
    /// without one (an older device's notification) changes nothing.
    pub(crate) fn sample(&mut self, frame: &Value) {
        self.sample_at(frame, now_ms(), Instant::now());
    }

    fn sample_at(&mut self, frame: &Value, relay_ms: i64, at: Instant) {
        let Some(device_ms) = frame["timestamp"]
            .as_str()
            .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
            .map(|time| time.timestamp_millis())
        else {
            return;
        };
        self.samples
            .push_back((at, relay_ms.saturating_sub(device_ms)));
        while self.samples.len() > SAMPLES
            || self.samples.len() > 1
                && self.samples.front().is_some_and(|(taken, _)| {
                    at.saturating_duration_since(*taken) > SAMPLE_LIFETIME
                })
        {
            self.samples.pop_front();
        }
    }

    /// `relay − device` in milliseconds; none before the first sample.
    pub(crate) fn offset_ms(&self) -> Option<i64> {
        self.samples.iter().map(|(_, offset)| *offset).min()
    }

    /// A time the device reported (milliseconds on its clock), on the
    /// relay's clock and never later than now.
    pub(crate) fn correct(&self, device_ms: i64) -> i64 {
        self.correct_at(device_ms, now_ms())
    }

    fn correct_at(&self, device_ms: i64, relay_ms: i64) -> i64 {
        device_ms
            .saturating_add(self.offset_ms().unwrap_or(0))
            .min(relay_ms)
    }

    /// How far the device's clock is ahead of the relay's (negative: behind),
    /// when that is more than [`REPORTED_SKEW_MS`]. Whole seconds: the
    /// estimate is no finer than a frame's delay.
    pub(crate) fn skew_ms(&self) -> Option<i64> {
        self.offset_ms()
            .map(|offset| -offset / 1000 * 1000)
            .filter(|skew| skew.abs() > REPORTED_SKEW_MS)
    }
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;

    fn stamp(ms: i64) -> Value {
        json!({"type":"relay.heartbeat","timestamp":chrono::DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339()})
    }

    #[test]
    fn the_smallest_recent_sample_wins_over_slow_frames() {
        let relay = 1_800_000_000_000;
        let start = Instant::now();
        let mut clock = DeviceClock::default();
        assert_eq!(clock.offset_ms(), None);
        // A device 5 minutes ahead; frames delayed 40 ms to 30 s on the way.
        let ahead = 5 * MINUTE;
        for (i, delay) in [30_000, 40, 2_500, 900].into_iter().enumerate() {
            let received = relay + i as i64 * 1000;
            clock.sample_at(
                &stamp(received - delay + ahead),
                received,
                start + Duration::from_secs(i as u64),
            );
        }
        assert_eq!(clock.offset_ms(), Some(-ahead + 40));
        assert_eq!(clock.skew_ms(), Some(ahead - 1000));
        // Its event 2 minutes ago lands 2 minutes ago on the relay's clock
        // (plus the shortest delay); one "in the future" becomes now.
        assert_eq!(
            clock.correct_at(relay - 2 * MINUTE + ahead, relay),
            relay - 2 * MINUTE + 40
        );
        assert_eq!(clock.correct_at(relay + 10 * MINUTE + ahead, relay), relay);
        // Frames without a time, or with an unreadable one, are no samples.
        clock.sample_at(&json!({"type":"relay.notification"}), relay, start);
        clock.sample_at(&json!({"timestamp":"yesterday"}), relay, start);
        assert_eq!(clock.offset_ms(), Some(-ahead + 40));
    }

    #[test]
    fn a_clock_set_back_is_followed_once_old_samples_expire() {
        let relay = 1_800_000_000_000;
        let start = Instant::now();
        let mut clock = DeviceClock::default();
        clock.sample_at(&stamp(relay), relay, start);
        // The device's clock goes 5 minutes back: the old sample still wins...
        let later = start + Duration::from_secs(60);
        clock.sample_at(&stamp(relay - 5 * MINUTE), relay, later);
        assert_eq!(clock.offset_ms(), Some(0));
        // ...until it is older than the lifetime.
        let much_later = start + SAMPLE_LIFETIME + Duration::from_secs(1);
        clock.sample_at(&stamp(relay - 5 * MINUTE), relay, much_later);
        assert_eq!(clock.offset_ms(), Some(5 * MINUTE));
        assert_eq!(clock.skew_ms(), Some(-5 * MINUTE));
        // A clock set forward counts at once; the count of samples is bounded.
        for i in 0..20 {
            clock.sample_at(&stamp(relay), relay, much_later + Duration::from_millis(i));
        }
        assert_eq!(clock.offset_ms(), Some(0));
        assert_eq!(clock.samples.len(), SAMPLES);
        assert_eq!(clock.skew_ms(), None, "within a minute is no skew");
    }

    #[test]
    fn without_samples_times_are_only_kept_out_of_the_future() {
        let clock = DeviceClock::default();
        let relay = 1_800_000_000_000;
        assert_eq!(clock.correct_at(relay - MINUTE, relay), relay - MINUTE);
        assert_eq!(clock.correct_at(relay + 5 * MINUTE, relay), relay);
        assert_eq!(clock.correct_at(i64::MAX, relay), relay);
        assert_eq!(clock.skew_ms(), None);
    }
}
