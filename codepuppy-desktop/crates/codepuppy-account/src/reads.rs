//! Account service reading state machine for one account epoch: balance/plan overview,
//! recent ledger lines, credit-status flight tracking, and focus/wallet refresh rules.
//!
//! Pure domain state: no I/O, no UI framework types, deterministic under `MonotonicInstant`.

use codepuppy_contracts::entities::AccountEpoch;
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
        Self::EMPTY
    }
}

impl<T, C> Reading<T, C> {
    pub const EMPTY: Self = Self { said: None, failed: None, is_due: false, is_wanted_again: false };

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopUpMark {
    Clear,
    /// Wallet opened or loaded a page; user has not yet returned to a main window and read the balance.
    Open,
    /// User returned to a main window (or closed the wallet), waiting for a post-return balance read to succeed.
    ReadingAfterReturn {
        started_after_return: bool,
    },
}

/// What the account service said to the account of one epoch.
#[derive(Clone, Debug)]
pub struct AccountReads<L, C> {
    epoch: AccountEpoch,
    pub overview: Reading<AccountOverview, C>,
    pub ledger: Reading<L, C>,
    /// When the overview was asked for that is there.
    asked_at: Option<MonotonicInstant>,
    /// Top-up refresh state across wallet open/load and returning to the main window.
    top_up: TopUpMark,
    /// Number of credit-status reads currently in flight for this epoch.
    status_in_flight: usize,
}

impl<L, C> Default for AccountReads<L, C> {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<L, C> AccountReads<L, C> {
    pub const EMPTY: Self = Self {
        epoch: AccountEpoch::new(0),
        overview: Reading::EMPTY,
        ledger: Reading::EMPTY,
        asked_at: None,
        top_up: TopUpMark::Clear,
        status_in_flight: 0,
    };

    pub const fn for_epoch(epoch: AccountEpoch) -> Self {
        Self { epoch, ..Self::EMPTY }
    }

    pub const fn epoch(&self) -> AccountEpoch {
        self.epoch
    }

    pub fn reset_to(&mut self, epoch: AccountEpoch) {
        if self.epoch != epoch {
            *self = Self::for_epoch(epoch);
        }
    }

    /// Returns these readings only when they belong to `shown_epoch`; any other epoch sees loading (`Self::EMPTY`).
    pub fn shown(&self, shown_epoch: Option<AccountEpoch>) -> &Self {
        if shown_epoch == Some(self.epoch) { self } else { &Self::EMPTY }
    }

    /// Notes that a payment surface opened or loaded a page: preserved across pre-return reads until the user
    /// comes back to the main window and a balance read succeeds.
    pub fn note_wallet_activity(&mut self) {
        self.top_up = TopUpMark::Open;
    }

    /// Notes that the wallet window closed and an immediate post-close balance read is starting.
    pub fn note_wallet_closed(&mut self) {
        self.top_up = TopUpMark::ReadingAfterReturn { started_after_return: false };
    }

    /// Whether focusing an application window at `now` should refresh status and overview.
    pub fn take_focus_refresh(&mut self, now: MonotonicInstant) -> bool {
        let is_fresh = |asked: MonotonicInstant| now.saturating_elapsed_since(asked) <= FRESH_FOR_NS;
        if self.top_up != TopUpMark::Clear {
            self.top_up = TopUpMark::ReadingAfterReturn { started_after_return: false };
            return true;
        }
        !self.asked_at.is_some_and(is_fresh)
    }

    pub fn begin_status(&mut self, epoch: AccountEpoch) {
        self.reset_to(epoch);
        self.status_in_flight = self.status_in_flight.saturating_add(1);
    }

    /// Status could not be dispatched (e.g. cloud lane busy/offline): invalidate freshness and keep top-up armed.
    pub fn note_status_unasked(&mut self) {
        self.asked_at = None;
        if matches!(self.top_up, TopUpMark::ReadingAfterReturn { .. }) {
            self.top_up = TopUpMark::Open;
        }
    }

    pub fn end_status(&mut self, epoch: AccountEpoch, succeeded: bool) {
        if self.epoch != epoch {
            return;
        }
        self.status_in_flight = self.status_in_flight.saturating_sub(1);
        if !succeeded {
            self.asked_at = None;
            if matches!(self.top_up, TopUpMark::ReadingAfterReturn { .. }) {
                self.top_up = TopUpMark::Open;
            }
        }
    }

    pub const fn is_reading_status(&self) -> bool {
        self.status_in_flight > 0
    }

    pub fn begin_overview(&mut self, epoch: AccountEpoch, now: MonotonicInstant) -> bool {
        self.reset_to(epoch);
        let first = self.overview.begin();
        if first {
            self.asked_at = Some(now);
            if let TopUpMark::ReadingAfterReturn { started_after_return } = &mut self.top_up {
                *started_after_return = true;
            }
        }
        first
    }

    pub fn begin_ledger(&mut self, epoch: AccountEpoch) -> bool {
        self.reset_to(epoch);
        self.ledger.begin()
    }

    pub fn settle_overview(
        &mut self,
        epoch: AccountEpoch,
        answer: Result<Said<AccountOverview, C>, ReadFailure>,
        page_visible: bool,
    ) -> OverviewFollowUp {
        if self.epoch != epoch {
            return OverviewFollowUp::None;
        }
        let is_said = answer.is_ok();
        if !is_said {
            self.asked_at = None;
            if matches!(self.top_up, TopUpMark::ReadingAfterReturn { .. }) {
                self.top_up = TopUpMark::Open;
            }
        }
        if self.overview.end(answer) {
            OverviewFollowUp::ReadOverviewAgain
        } else {
            if is_said && self.top_up == (TopUpMark::ReadingAfterReturn { started_after_return: true }) {
                self.top_up = TopUpMark::Clear;
            }
            if is_said && !self.ledger.is_due && page_visible {
                OverviewFollowUp::ReadLedger
            } else {
                OverviewFollowUp::None
            }
        }
    }

    pub fn settle_ledger(&mut self, epoch: AccountEpoch, answer: Result<Said<L, C>, ReadFailure>) -> bool {
        if self.epoch != epoch {
            return false;
        }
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
        let e1 = AccountEpoch::new(1);
        let mut reads = AccountReads::<Vec<u8>, ()>::for_epoch(e1);

        // Initial look at t = 1s succeeds.
        reads.begin_status(e1);
        assert!(reads.begin_overview(e1, ns(1)));
        reads.end_status(e1, true);
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(5)), "fresh within 30s without wallet activity");

        // Opening Top-Up arms a top-up mark; the wallet's initial page load reads old balance BEFORE the user
        // returns to the main window — that pre-return read must NOT consume the top-up mark!
        reads.note_wallet_activity();
        reads.begin_status(e1);
        assert!(reads.begin_overview(e1, ns(2)));
        reads.end_status(e1, true);
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(100)), false), OverviewFollowUp::None);
        assert_eq!(
            reads.take_focus_refresh(ns(7)),
            true,
            "wallet initial-load read before returning to the main window must not consume the top-up mark"
        );
        reads.begin_status(e1);
        assert!(reads.begin_overview(e1, ns(7)));
        reads.end_status(e1, true);
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        assert_eq!(
            reads.take_focus_refresh(ns(8)),
            false,
            "quiet once balance was read after returning to main window"
        );

        // Without any wallet activity (top-up mark clear), a stale refresh where overview succeeds but status
        // could not be dispatched must clear asked_at so the next focus retries status too.
        assert!(reads.take_focus_refresh(ns(40)));
        assert!(reads.begin_overview(e1, ns(40)));
        reads.note_status_unasked();
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        assert_eq!(
            reads.take_focus_refresh(ns(41)),
            true,
            "unasked status without top-up mark must invalidate asked_at so next focus retries"
        );
        reads.begin_status(e1);
        assert!(reads.begin_overview(e1, ns(41)));
        reads.end_status(e1, true);
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        assert!(!reads.take_focus_refresh(ns(50)));
        assert!(reads.take_focus_refresh(ns(72)), "stale after 30s");

        // Overlapping status reads stay in-flight until the last one settles, and a failed status invalidates freshness.
        reads.begin_status(e1);
        reads.begin_status(e1);
        assert!(reads.begin_overview(e1, ns(44)));
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(5_100)), false), OverviewFollowUp::None);
        reads.end_status(e1, true);
        assert!(reads.is_reading_status(), "second status read is still in flight");
        reads.end_status(e1, false);
        assert!(!reads.is_reading_status());
        assert!(reads.take_focus_refresh(ns(45)), "failed status read must retry on next window focus");
    }

    #[test]
    fn overlapping_reads_coalesce_keep_last_good_value_on_failure_and_refresh_visible_ledger() {
        let e1 = AccountEpoch::new(1);
        let e2 = AccountEpoch::new(2);
        let mut reads = AccountReads::<Vec<u8>, ()>::for_epoch(e1);
        assert!(reads.begin_overview(e1, ns(1)));
        assert!(!reads.begin_overview(e1, ns(2)), "second ask while in flight coalesces");
        assert_eq!(reads.settle_overview(e1, Ok(overview_said(200)), true), OverviewFollowUp::ReadOverviewAgain);
        assert!(reads.begin_overview(e1, ns(3)));
        assert_eq!(
            reads.settle_overview(e1, Ok(overview_said(300)), true),
            OverviewFollowUp::ReadLedger,
            "visible account page refreshes bills after overview settles"
        );

        // Failed refresh preserves last good balance while recording failure and clearing freshness.
        assert!(reads.begin_overview(e1, ns(4)));
        assert_eq!(reads.settle_overview(e1, Err(ReadFailure::NoAnswer), true), OverviewFollowUp::None);
        assert_eq!(reads.overview.said.as_ref().unwrap().what.balance.amount_minor, 300);
        assert_eq!(reads.overview.failed, Some(ReadFailure::NoAnswer));
        assert!(reads.take_focus_refresh(ns(5)));

        // Projections for another epoch return empty loading state, never e1's balance or failure.
        assert!(reads.shown(Some(e1)).overview.said.is_some());
        assert_eq!((&reads.shown(Some(e2)).overview.said, &reads.shown(Some(e2)).overview.failed), (&None, &None));
        assert_eq!((&reads.shown(None).overview.said, &reads.shown(None).overview.failed), (&None, &None));
    }
}
