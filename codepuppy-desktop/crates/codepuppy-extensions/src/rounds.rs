//! When what runs is looked at again without anybody pressing for it: how the connectors are, once something said that
//! they changed, the code of the packages, and the connectors nobody uses. The clock is the host's.

use codepuppy_contracts::ports::MonotonicInstant;

/// The least time between two looks for connectors nobody uses.
const SWEEP_NANOS: u64 = 1_000_000_000;

/// The least time between two looks at the engines: as often as one gives a sign of life
/// (`HOST_CODE_TIMING` of `packages/schema/src/codepuppy-runtime-plugins.ts`).
const LOOK_NANOS: u64 = 5_000_000_000;

/// When each was looked at last, or is to be next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rounds {
    swept: Option<MonotonicInstant>,
    looked: Option<MonotonicInstant>,
    /// From when on the engine that runs is to be asked how the connectors are; `None` while nothing says that they are
    /// not as they were.
    asks: Option<MonotonicInstant>,
}

fn is_over(last: Option<MonotonicInstant>, nanos: u64, now: MonotonicInstant) -> bool {
    last.is_none_or(|last| now.saturating_elapsed_since(last) >= nanos)
}

impl Rounds {
    /// Whether the connectors nobody uses are to be looked for now. That is once in a while, as their limit is minutes.
    pub fn sweeps(&mut self, now: MonotonicInstant) -> bool {
        let is_due = is_over(self.swept, SWEEP_NANOS, now);
        if is_due {
            self.swept = Some(now);
        }
        is_due
    }

    /// Whether the code of the packages is to be looked at now. It stays so until somebody [did](Self::looked).
    pub fn looks(&self, now: MonotonicInstant) -> bool {
        is_over(self.looked, LOOK_NANOS, now)
    }

    pub const fn looked(&mut self, now: MonotonicInstant) {
        self.looked = Some(now);
    }

    /// The connectors may not be as they were: the engine is asked with the next turn.
    pub const fn changed(&mut self, now: MonotonicInstant) {
        self.asks = Some(now);
    }

    /// Whether the engine is to be asked now how the connectors are. It stays so until somebody [did](Self::asked).
    pub fn asks(&self, now: MonotonicInstant) -> bool {
        self.asks.is_some_and(|from| from <= now)
    }

    /// The engine was asked, or there is none.
    pub const fn asked(&mut self) {
        self.asks = None;
    }

    /// The engine that was asked `at` that time said that one is still starting, or left something open. It is asked again
    /// in a while, unless something changed since.
    pub fn is_open(&mut self, at: MonotonicInstant) {
        self.asks.get_or_insert(MonotonicInstant::from_nanos(at.nanos().saturating_add(LOOK_NANOS)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(millis: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(millis * 1_000_000)
    }

    #[test]
    fn idle_connectors_are_looked_for_at_once_and_then_once_a_second() {
        let mut rounds = Rounds::default();
        let looks: Vec<_> = [0, 999, 1_000, 1_001, 2_500].map(|millis| rounds.sweeps(at(millis))).into();
        assert_eq!(looks, [true, false, true, false, true]);
    }

    #[test]
    fn the_code_of_the_packages_is_looked_at_again_five_seconds_after_somebody_did() {
        let mut rounds = Rounds::default();
        assert!(rounds.looks(at(0)) && rounds.looks(at(1)), "nobody did so far");
        rounds.looked(at(1));
        assert_eq!([rounds.looks(at(5_000)), rounds.looks(at(5_001))], [false, true]);
    }

    #[test]
    fn the_engine_is_asked_once_something_changed_and_again_while_one_is_starting() {
        let mut rounds = Rounds::default();
        assert!(!rounds.asks(at(0)), "nothing says that anything changed");
        rounds.changed(at(10));
        assert!(rounds.asks(at(10)) && rounds.asks(at(11)), "nobody asked so far");
        rounds.asked();
        assert!(!rounds.asks(at(60_000)));
        rounds.is_open(at(20));
        assert_eq!([rounds.asks(at(5_019)), rounds.asks(at(5_020))], [false, true]);
        // What changed since is not put off by that.
        rounds.changed(at(30));
        rounds.is_open(at(30));
        assert!(rounds.asks(at(30)));
    }
}
