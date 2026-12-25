//! When an engine is started that nobody asks for by a press, because something on screen still needs the one that
//! is gone (design §4.9). The pauses are the released client's (`sidecar-self-heal.ts`).

use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;

/// How long after each loss in a row the next start is.
const PAUSES: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];
/// An engine that ran for so long came back for good: what happens to it later begins another row.
const STEADY: Duration = Duration::from_secs(60);

/// The losses in a row: engines that ended by themselves, and starts nobody pressed for that failed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restarts {
    losses: usize,
    /// When the last of them was.
    last: Option<MonotonicInstant>,
    /// Since when the engine runs, until it is lost.
    since: Option<MonotonicInstant>,
}

impl Restarts {
    /// An engine runs, whoever asked for it.
    pub const fn runs(&mut self, now: MonotonicInstant) {
        if self.have_failed() {
            // None was started any more by itself, so somebody asked for this one.
            self.losses = 0;
        }
        self.since = Some(now);
    }

    /// The engine ended by itself, or did not start.
    pub fn lost(&mut self, now: MonotonicInstant) {
        if self.since.take().is_some_and(|since| has_passed(since, STEADY, now)) {
            self.losses = 0;
        }
        self.losses = self.losses.saturating_add(1);
        self.last = Some(now);
    }

    /// Whether an engine that is needed at `now` may be started: at once when nothing was wrong with the last one.
    pub fn is_due(&self, now: MonotonicInstant) -> bool {
        let Some(last) = self.last.filter(|_| self.losses > 0) else { return true };
        PAUSES.get(self.losses - 1).is_some_and(|pause| has_passed(last, *pause, now))
    }

    /// Whether so many were lost in a row that none is started any more until somebody presses for one.
    pub const fn have_failed(&self) -> bool {
        self.losses > PAUSES.len()
    }
}

fn has_passed(from: MonotonicInstant, pause: Duration, now: MonotonicInstant) -> bool {
    u128::from(now.saturating_elapsed_since(from)) >= pause.as_nanos()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const fn at(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    #[test]
    fn an_engine_that_keeps_ending_is_started_five_times_and_each_time_later() {
        let mut restarts = Restarts::default();
        assert!(restarts.is_due(at(9)), "nothing is wrong with one that was only let go of");
        restarts.runs(at(10));
        let mut now = 20;
        for pause in [1, 2, 4, 8, 16] {
            restarts.lost(at(now));
            assert!(!restarts.have_failed());
            assert!(!restarts.is_due(at(now + pause - 1)), "{pause} s after the end, not before");
            assert!(restarts.is_due(at(now + pause)));
            // It runs for a moment, or does not come up at all.
            if pause < 4 {
                restarts.runs(at(now + pause));
            }
            now += pause + 1;
        }
        restarts.lost(at(now));
        assert!(restarts.have_failed());
        assert!(!restarts.is_due(at(now + 9_999)), "none is started by itself any more");

        restarts.runs(at(now + 10_000));
        assert!(!restarts.have_failed(), "somebody pressed for one");
        restarts.lost(at(now + 10_005));
        assert!(restarts.is_due(at(now + 10_006)), "another row begins with the shortest pause");
    }

    #[test]
    fn an_engine_that_ran_for_a_minute_came_back() {
        let mut restarts = Restarts::default();
        restarts.runs(at(0));
        restarts.lost(at(5));
        restarts.runs(at(6));
        restarts.lost(at(65));
        assert!(!restarts.is_due(at(66)), "after 59 s it is the second in a row");
        assert!(restarts.is_due(at(67)));
        restarts.runs(at(67));
        restarts.lost(at(127));
        assert!(restarts.is_due(at(128)), "after 60 s it is the first again");
    }
}
