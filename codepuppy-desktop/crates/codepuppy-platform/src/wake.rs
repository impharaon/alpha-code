//! Detects that the machine slept or that its wall clock jumped, so automation re-evaluates its
//! schedules at once (ADR-059 「计划到期或恢复」) instead of waiting for a timer that was armed
//! against the old time.
//!
//! The monotonic clock stops while the machine sleeps (macOS, Linux) and never follows wall-clock
//! adjustments, so the gap between how far the wall clock moved and how far the monotonic clock
//! moved between two observations is the sleep or adjustment. Where the monotonic clock keeps
//! counting through sleep, only wall-clock adjustments are seen; the regular timer still covers
//! every schedule.

use std::time::Duration;

use codepuppy_automation::Command;
use codepuppy_contracts::ports::{ClockPort, MonotonicInstant};
use codepuppy_contracts::primitives::UtcTimestamp;

/// The default discontinuity worth a re-evaluation: longer than scheduling jitter, shorter than
/// any schedule's granularity.
pub const DEFAULT_WAKE_THRESHOLD: Duration = Duration::from_secs(30);

const NANOS_PER_MILLI: u64 = 1_000_000;

/// Compares successive clock readings; owned by whoever polls it (one per process).
#[derive(Clone, Debug)]
pub struct WakeDetector {
    threshold_millis: u64,
    last: Option<(UtcTimestamp, MonotonicInstant)>,
}

impl WakeDetector {
    pub fn new(threshold: Duration) -> Self {
        Self { threshold_millis: u64::try_from(threshold.as_millis()).unwrap_or(u64::MAX), last: None }
    }

    /// Reads the clock once. `Some(Command::Tick)` when the wall clock moved at least the threshold
    /// more (sleep, forward adjustment) or less (backward adjustment) than the monotonic clock since
    /// the previous observation; the first observation only records the baseline.
    pub fn observe(&mut self, clock: &dyn ClockPort) -> Option<Command> {
        let now = (clock.now_utc(), clock.monotonic());
        let previous = self.last.replace(now)?;
        let wall_millis = i128::from(now.0.epoch_millis()) - i128::from(previous.0.epoch_millis());
        let monotonic_millis = i128::from(now.1.saturating_elapsed_since(previous.1) / NANOS_PER_MILLI);
        let discontinuity = (wall_millis - monotonic_millis).unsigned_abs();
        (discontinuity >= u128::from(self.threshold_millis)).then_some(Command::Tick)
    }
}

impl Default for WakeDetector {
    fn default() -> Self {
        Self::new(DEFAULT_WAKE_THRESHOLD)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// A clock the test moves by hand: `(wall millis, monotonic nanos)`.
    struct ManualClock(Mutex<(i64, u64)>);

    impl ManualClock {
        fn at(wall_millis: i64, monotonic_millis: u64) -> Self {
            Self(Mutex::new((wall_millis, monotonic_millis * NANOS_PER_MILLI)))
        }

        fn advance(&self, wall_millis: i64, monotonic_millis: u64) {
            let mut state = self.0.lock().unwrap();
            state.0 += wall_millis;
            state.1 += monotonic_millis * NANOS_PER_MILLI;
        }
    }

    impl ClockPort for ManualClock {
        fn now_utc(&self) -> UtcTimestamp {
            UtcTimestamp::from_epoch_millis(self.0.lock().unwrap().0)
        }

        fn monotonic(&self) -> MonotonicInstant {
            MonotonicInstant::from_nanos(self.0.lock().unwrap().1)
        }
    }

    fn ticked(command: Option<Command>) -> bool {
        matches!(command, Some(Command::Tick))
    }

    #[test]
    fn steady_time_and_jitter_below_the_threshold_stay_quiet() {
        let clock = ManualClock::at(1_800_000_000_000, 0);
        let mut detector = WakeDetector::new(Duration::from_secs(30));
        assert!(detector.observe(&clock).is_none(), "the first reading is only a baseline");
        clock.advance(60_000, 60_000);
        assert!(detector.observe(&clock).is_none());
        clock.advance(10_000 + 29_999, 10_000);
        assert!(detector.observe(&clock).is_none(), "29.999 s of drift is jitter");
    }

    #[test]
    fn sleep_and_wall_clock_jumps_in_either_direction_ask_for_a_tick() {
        let clock = ManualClock::at(1_800_000_000_000, 5_000);
        let mut detector = WakeDetector::new(Duration::from_secs(30));
        detector.observe(&clock);
        clock.advance(2 * 60 * 60 * 1000, 1_000);
        assert!(ticked(detector.observe(&clock)), "two hours of wall time over one monotonic second is a sleep");
        clock.advance(1_000, 1_000);
        assert!(detector.observe(&clock).is_none(), "the baseline moved to the wake");
        clock.advance(-60_000, 1_000);
        assert!(ticked(detector.observe(&clock)), "a backward wall-clock adjustment re-evaluates too");
        clock.advance(30_000, 0);
        assert!(ticked(detector.observe(&clock)), "exactly the threshold counts");
    }

    #[test]
    fn the_default_threshold_is_thirty_seconds() {
        let clock = ManualClock::at(0, 0);
        let mut detector = WakeDetector::default();
        detector.observe(&clock);
        clock.advance(29_000, 0);
        assert!(detector.observe(&clock).is_none());
        clock.advance(31_000, 0);
        assert!(ticked(detector.observe(&clock)));
    }
}
