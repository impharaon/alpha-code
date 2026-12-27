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
    /// A page where one pays was opened since the last settled post-close look.
    may_have_paid: bool,
    /// Whether the wallet window is currently open.
    wallet_open: bool,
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
            wallet_open: false,
            status_in_flight: 0,
        }
    }
}

impl<L, C> AccountReads<L, C> {
    pub fn wallet_opened(&mut self) {
        self.wallet_open = true;
        self.may_have_paid = true;
    }

    pub fn wallet_closed(&mut self) {
        self.wallet_open = false;
        self.may_have_paid = true;
    }

    pub fn note_looked(&mut self) {
        if !self.wallet_open {
            self.may_have_paid = false;
        }
    }

    /// Whether focusing an application window at `now` should refresh status and overview.
    pub fn take_focus_refresh(&mut self, now: MonotonicInstant) -> bool {
        let is_fresh = |asked: MonotonicInstant| now.saturating_elapsed_since(asked) <= FRESH_FOR_NS;
        if self.wallet_open {
            return true;
        }
        std::mem::take(&mut self.may_have_paid) || !self.asked_at.is_some_and(is_fresh)
    }

    pub fn begin_status(&mut self) {
        self.status_in_flight = self.status_in_flight.saturating_add(1);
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
    fn an_open_wallet_or_failed_status_reasks_balance_within_the_freshness_window() {
        let mut reads = AccountReads::<Vec<u8>, ()>::default();

        // Initial look at t = 1s succeeds.
        reads.note_looked();
        reads.begin_status();
        assert!(reads.begin_overview(ns(1)));
        reads.end_status(true);
        assert_eq!(reads.settle_overview(Ok(overview_said(100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(5)), "fresh within 30s without wallet activity");

        // User opens Top-Up wallet window at t = 6s, focuses main window at t = 7s while QR is shown,
        // then completes QR payment inside the still-open wallet without closing/navigating, and focuses main window at t = 12s (< 30s).
        reads.wallet_opened();
        assert!(reads.take_focus_refresh(ns(7)));
        reads.note_looked();
        reads.begin_status();
        assert!(reads.begin_overview(ns(7)));
        reads.end_status(true);
        assert_eq!(reads.settle_overview(Ok(overview_said(100)), false), OverviewFollowUp::None);

        assert!(
            reads.take_focus_refresh(ns(12)),
            "while the wallet window remains open, focusing the app again within 30s must re-read balance & status"
        );
        reads.note_looked();
        assert!(reads.begin_overview(ns(12)));
        assert_eq!(reads.settle_overview(Ok(overview_said(5_100)), false), OverviewFollowUp::None);

        // Wallet closes at t = 15s and post-close look runs: subsequent focus within 30s does not re-ask.
        reads.wallet_closed();
        reads.note_looked();
        assert!(reads.begin_overview(ns(15)));
        assert_eq!(reads.settle_overview(Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(25)), "quiet once wallet closed and post-close look succeeded");
        assert!(reads.take_focus_refresh(ns(46)), "stale after 30s");

        // Overlapping status reads stay in-flight until the last one settles, and a failed status invalidates freshness.
        reads.begin_status();
        reads.begin_status();
        reads.end_status(true);
        assert!(reads.is_reading_status(), "second status read is still in flight");
        reads.end_status(false);
        assert!(!reads.is_reading_status());
        assert!(reads.take_focus_refresh(ns(20)), "failed status read must retry on next window focus");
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
