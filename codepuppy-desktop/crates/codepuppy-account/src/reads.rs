//! Account service reading state machine for one account epoch: balance/plan overview,
//! recent ledger lines, credit-status flight tracking, and focus/wallet refresh rules.
//!
//! Pure domain state: no I/O, no UI framework types, deterministic under `MonotonicInstant`.

use codepuppy_contracts::ports::MonotonicInstant;
use codepuppy_contracts::primitives::UtcTimestamp;

use crate::overview::AccountOverview;

/// A window that comes back shows what was asked for within this time (30 seconds).
pub const FRESH_FOR_NS: u64 = 30_000_000_000;

/// Why there is no answer from the account service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    /// The sign-in is over.
    SignInOver,
    /// It could not be reached, or took too long.
    NoAnswer,
    /// It answered with an error, by the name of it.
    Refused(String),
}

impl ReadFailure {
    pub fn incompatible() -> Self {
        Self::Refused(String::from("contract-incompatible"))
    }
}

/// What follow-up read an overview settlement triggers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverviewFollowUp {
    None,
    ReadOverviewAgain,
    ReadLedger,
}

/// What the account service said, when it did, and the wall-clock projection `C` captured with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said<T, C> {
    pub what: T,
    pub at: UtcTimestamp,
    pub clock: C,
}

/// Coalesced single-flight reading slot for one account resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading<T, C> {
    pub said: Option<Said<T, C>>,
    /// Why it did not say it when it was asked last.
    pub failed: Option<ReadFailure>,
    is_due: bool,
    /// What is on its way may be older than what is wanted now.
    is_wanted_again: bool,
}

impl<T, C> Default for Reading<T, C> {
    fn default() -> Self {
        Self { said: None, failed: None, is_due: false, is_wanted_again: false }
    }
}

impl<T, C> Reading<T, C> {
    pub const fn is_in_flight(&self) -> bool {
        self.is_due
    }

    /// Whether it is to be asked for now. An answer that is on its way is waited for first.
    pub fn begin(&mut self) -> bool {
        if self.is_due {
            self.is_wanted_again = true;
            return false;
        }
        self.is_due = true;
        // Without anything to show the page says that it is on its way.
        self.failed = None;
        true
    }

    /// Takes over an answer. A failure leaves what was said before. Returns whether to ask once more.
    pub fn end(&mut self, answer: Result<Said<T, C>, ReadFailure>) -> bool {
        self.is_due = false;
        match answer {
            Ok(said) => (self.said, self.failed) = (Some(said), None),
            Err(failure) => self.failed = Some(failure),
        }
        std::mem::take(&mut self.is_wanted_again)
    }
}

/// What the account service said to the account of one epoch.
#[derive(Clone, Debug)]
pub struct AccountReads<L, C> {
    pub overview: Reading<AccountOverview, C>,
    pub ledger: Reading<L, C>,
    /// When the overview was asked for that is there.
    asked_at: Option<MonotonicInstant>,
    /// A wallet page was opened, loaded or closed since the last dispatched look.
    may_have_paid: bool,
    /// Number of credit-status reads currently in flight for this epoch.
    status_in_flight: usize,
}

impl<L, C> Default for AccountReads<L, C> {
    fn default() -> Self {
        Self {
            overview: Reading::default(),
            ledger: Reading::default(),
            asked_at: None,
            may_have_paid: false,
            status_in_flight: 0,
        }
    }
}

impl<L, C> AccountReads<L, C> {
    /// Notes that a payment surface opened, navigated, or closed: the next look must re-read.
    pub fn note_wallet_activity(&mut self) {
        self.may_have_paid = true;
    }

    /// Whether focusing an application window at `now` should refresh status and overview.
    pub fn take_focus_refresh(&mut self, now: MonotonicInstant) -> bool {
        let is_fresh = |asked: MonotonicInstant| now.saturating_elapsed_since(asked) <= FRESH_FOR_NS;
        std::mem::take(&mut self.may_have_paid) || !self.asked_at.is_some_and(is_fresh)
    }

    pub fn begin_status(&mut self) {
        self.may_have_paid = false;
        self.status_in_flight = self.status_in_flight.saturating_add(1);
    }

    /// Status could not be dispatched (e.g. cloud lane busy/offline): invalidate freshness so focus retries.
    pub fn note_status_unasked(&mut self) {
        self.asked_at = None;
    }

    pub fn end_status(&mut self, succeeded: bool) {
        self.status_in_flight = self.status_in_flight.saturating_sub(1);
        if !succeeded {
            self.asked_at = None;
        }
    }

    pub const fn is_reading_status(&self) -> bool {
        self.status_in_flight > 0
    }

    pub fn begin_overview(&mut self, now: MonotonicInstant) -> bool {
        let first = self.overview.begin();
        if first {
            self.asked_at = Some(now);
        }
        first
    }

    pub fn begin_ledger(&mut self) -> bool {
        self.ledger.begin()
    }

    pub fn settle_overview(
        &mut self,
        answer: Result<Said<AccountOverview, C>, ReadFailure>,
        page_visible: bool,
    ) -> OverviewFollowUp {
        let is_said = answer.is_ok();
        if !is_said {
            self.asked_at = None;
        }
        if self.overview.end(answer) {
            OverviewFollowUp::ReadOverviewAgain
        } else if is_said && !self.ledger.is_due && page_visible {
            OverviewFollowUp::ReadLedger
        } else {
            OverviewFollowUp::None
        }
    }

    pub fn settle_ledger(&mut self, answer: Result<Said<L, C>, ReadFailure>) -> bool {
        self.ledger.end(answer)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};

    use super::*;

    fn ns(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    fn overview_said(cents: i64) -> Said<AccountOverview, ()> {
        let balance = MoneyMinor::new(cents, CurrencyCode::parse("CNY").unwrap());
        Said {
            what: AccountOverview { balance, plan: None, today_tokens: 0, daily_tokens: Vec::new() },
            at: UtcTimestamp::from_epoch_millis(1_800_000_000_000),
            clock: (),
        }
    }

    #[test]
    fn a_top_up_whose_end_failed_or_could_not_be_asked_retries_within_the_freshness_window() {
        let mut reads = AccountReads::<Vec<u8>, ()>::default();

        // Initial look at t = 1s succeeds.
        reads.begin_status();
        assert!(reads.begin_overview(ns(1)));
        reads.end_status(true);
        assert_eq!(reads.settle_overview(Ok(overview_said(100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(5)), "fresh within 30s without wallet activity");

        // Opening Top-Up arms one immediate focus refresh; once it succeeds without further wallet activity,
        // a second focus within 30s stays quiet.
        reads.note_wallet_activity();
        assert!(reads.take_focus_refresh(ns(7)));
        reads.begin_status();
        assert!(reads.begin_overview(ns(7)));
        reads.end_status(true);
        assert_eq!(reads.settle_overview(Ok(overview_said(100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(8)), "quiet after the post-open look settled");

        // Wallet closes after payment at t = 10s, but status dispatch is rejected (cloud lane busy/offline):
        // next focus within 30s must retry instead of trusting asked_at from overview alone.
        reads.note_wallet_activity();
        assert!(reads.begin_overview(ns(10)));
        reads.note_status_unasked();
        assert_eq!(reads.settle_overview(Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        assert!(
            reads.take_focus_refresh(ns(12)),
            "unasked status at wallet end must force a retry on next window focus within 30s"
        );
        reads.begin_status();
        assert!(reads.begin_overview(ns(12)));
        reads.end_status(true);
        assert_eq!(reads.settle_overview(Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(25)));
        assert!(reads.take_focus_refresh(ns(43)), "stale after 30s");

        // Overlapping status reads stay in-flight until the last one settles, and a failed status invalidates freshness.
        reads.begin_status();
        reads.begin_status();
        assert!(reads.begin_overview(ns(44)));
        assert_eq!(reads.settle_overview(Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        reads.end_status(true);
        assert!(reads.is_reading_status(), "second status read is still in flight");
        reads.end_status(false);
        assert!(!reads.is_reading_status());
        assert!(reads.take_focus_refresh(ns(45)), "failed status read must retry on next window focus");
    }

    #[test]
    fn overlapping_reads_coalesce_keep_last_good_value_on_failure_and_refresh_visible_ledger() {
        let mut reads = AccountReads::<Vec<u8>, ()>::default();
        assert!(reads.begin_overview(ns(1)));
        assert!(!reads.begin_overview(ns(2)), "second ask while in flight coalesces");
        assert_eq!(reads.settle_overview(Ok(overview_said(200)), true), OverviewFollowUp::ReadOverviewAgain);
        assert!(reads.begin_overview(ns(3)));
        assert_eq!(
            reads.settle_overview(Ok(overview_said(300)), true),
            OverviewFollowUp::ReadLedger,
            "visible account page refreshes bills after overview settles"
        );

        // Failed refresh preserves last good balance while recording failure and clearing freshness.
        assert!(reads.begin_overview(ns(4)));
        assert_eq!(reads.settle_overview(Err(ReadFailure::NoAnswer), true), OverviewFollowUp::None);
        assert_eq!(reads.overview.said.as_ref().unwrap().what.balance.amount_minor, 300);
        assert_eq!(reads.overview.failed, Some(ReadFailure::NoAnswer));
        assert!(reads.take_focus_refresh(ns(5)));
    }
}
