//! When a list of models is asked for, and what is known of the last answer (`catalog-refresher.ts`): once at
//! the start, again after a while, and whenever the user asks. A list that does not come at the start because
//! of the network or a server is tried a few times more before anybody is told.

use std::time::Duration;

use codepuppy_contracts::ports::MonotonicInstant;

/// How long a list is good for.
const EVERY: Duration = Duration::from_secs(30 * 60);
/// How long after one another a list that did not come at the start is tried again.
const RETRIES: [Duration; 3] = [Duration::from_secs(3), Duration::from_secs(10), Duration::from_secs(30)];

/// Why a list did not come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListFailure {
    Network,
    Server,
    /// It came, and this build does not read it.
    NeedsUpdate,
}

/// The rhythm of one list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListRefresh {
    /// The next time it is asked for: so long after that moment. Without one it is not.
    due: Option<(MonotonicInstant, Duration)>,
    /// How often it may still be tried before the failure counts.
    retries: usize,
    is_asked: bool,
    failure: Option<ListFailure>,
    /// The failure is not the last word: it is tried again in a moment.
    is_retrying: bool,
}

impl ListRefresh {
    /// It is wanted from now on: by a start, or by another account than before. One that is on its way
    /// already is the answer to that.
    pub const fn begin(&mut self, now: MonotonicInstant) {
        if !self.is_asked {
            self.due = Some((now, Duration::ZERO));
            self.retries = RETRIES.len();
        }
    }

    /// Nobody wants it any more, whatever is still on its way.
    pub fn end(&mut self) {
        *self = Self::default();
    }

    /// The user wants it now.
    pub const fn ask(&mut self, now: MonotonicInstant) {
        if !self.is_asked {
            self.due = Some((now, Duration::ZERO));
            self.retries = 0;
            self.is_retrying = false;
        }
    }

    /// Whether it is to be asked for at `now`; from then on it is on its way.
    pub fn is_due(&mut self, now: MonotonicInstant) -> bool {
        let is_due = |(from, after): (MonotonicInstant, Duration)| {
            u128::from(now.saturating_elapsed_since(from)) >= after.as_nanos()
        };
        if self.is_asked || !self.due.is_some_and(is_due) {
            return false;
        }
        self.is_asked = true;
        true
    }

    /// It came.
    pub const fn came(&mut self, now: MonotonicInstant) {
        *self = Self { due: Some((now, EVERY)), retries: 0, is_asked: false, failure: None, is_retrying: false };
    }

    /// It did not come because of `why`; `is_passing` when that may be over in a moment.
    pub fn failed(&mut self, now: MonotonicInstant, why: ListFailure, is_passing: bool) {
        self.is_asked = false;
        self.failure = Some(why);
        let retry = RETRIES.len().checked_sub(self.retries).and_then(|at| RETRIES.get(at)).filter(|_| is_passing);
        self.retries = if retry.is_some() { self.retries - 1 } else { 0 };
        self.due = Some((now, retry.copied().unwrap_or(EVERY)));
        self.is_retrying = retry.is_some();
    }

    /// Why the user has no newer list, once nothing tries by itself any more; and whether it is asked for again.
    pub fn trouble(&self) -> Option<(ListFailure, bool)> {
        self.failure.filter(|_| !self.is_retrying).map(|why| (why, self.is_asked))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const fn at(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    #[test]
    fn a_list_that_does_not_come_at_the_start_is_tried_three_times_more_before_it_is_told() {
        let mut list = ListRefresh::default();
        assert!(!list.is_due(at(9)), "nobody wants it yet");
        list.begin(at(10));
        assert!(list.is_due(at(10)));
        assert!(!list.is_due(at(500)), "it is on its way");
        for (failed, next) in [(11, 14), (15, 25), (26, 56)] {
            list.failed(at(failed), ListFailure::Network, true);
            assert_eq!(list.trouble(), None, "it is tried again by itself");
            assert!(!list.is_due(at(next - 1)));
            assert!(list.is_due(at(next)), "after {next}");
        }
        list.failed(at(60), ListFailure::Server, true);
        assert_eq!(list.trouble(), Some((ListFailure::Server, false)));
        assert!(!list.is_due(at(60 + 1799)));
        assert!(list.is_due(at(60 + 1800)));
        assert_eq!(list.trouble(), Some((ListFailure::Server, true)));
        list.came(at(1861));
        assert_eq!(list.trouble(), None);
        assert!(!list.is_due(at(1861 + 1799)));
        assert!(list.is_due(at(1861 + 1800)));
    }

    #[test]
    fn what_another_try_does_not_mend_is_told_at_once_and_the_user_can_ask_at_any_time() {
        let mut list = ListRefresh::default();
        list.begin(at(0));
        assert!(list.is_due(at(0)));
        list.failed(at(1), ListFailure::NeedsUpdate, false);
        assert_eq!(list.trouble(), Some((ListFailure::NeedsUpdate, false)));

        list.ask(at(2));
        assert!(list.is_due(at(2)));
        list.ask(at(3));
        assert!(!list.is_due(at(3)), "one that is on its way is the answer");
        assert_eq!(list.trouble(), Some((ListFailure::NeedsUpdate, true)), "told until there is an answer");
        list.failed(at(4), ListFailure::Network, true);
        assert_eq!(list.trouble(), Some((ListFailure::Network, false)), "who asked hears of the first failure");

        list.end();
        assert_eq!((list.trouble(), list.is_due(at(9_999))), (None, false), "nobody is signed in any more");
    }
}
