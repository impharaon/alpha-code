//! Wallet window session flow and ended-epoch partition wipe backoff.
//!
//! Pure domain state machines:
//! - [`WalletFlow`] tracks the single account web-surface session (`owner`, `epoch`, `page`,
//!   `asked` request correlation, `has_page`, `needs_sign_in`, `trouble`) so responses for older
//!   clicks or another account never leak across account transitions.
//! - [`EpochWipePlan`] drives the retry backoff `[10, 30, 120, 600, 3_600, 3_600]` seconds when
//!   disk cleanup of ended account epochs or residual sign-in records fails.

use codepuppy_contracts::entities::{AccountEpoch, AccountId};
use codepuppy_contracts::ports::MonotonicInstant;

use crate::AuthState;

/// Retry pauses (in seconds) after an ended-epoch disk wipe fails.
pub const WIPE_AGAIN_AFTER_SECS: [u64; 6] = [10, 30, 120, 600, 3_600, 3_600];

/// Monotonic identifier of one wallet page request across the lifetime of a host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WalletAttemptId(u64);

/// Why a requested wallet page is not currently shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalletIssue<R> {
    SignInOver,
    Failed(R),
}

/// What happens to an open wallet session when the account state changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalletFollow<P> {
    /// Another account took over, or the account signed out: close the wallet window.
    Close,
    /// The same account's refresh token was rejected: keep the window open asking to re-sign in.
    StayForReauth,
    /// The same account re-authenticated while the window was waiting: reopen its requested page.
    Reopen(P),
}

/// Epoch-matched view of an open wallet window; a mismatching epoch projects an empty loading state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletView<P, R> {
    pub page: P,
    pub epoch: AccountEpoch,
    pub trouble: Option<WalletIssue<R>>,
    pub has_page: bool,
    pub needs_sign_in: bool,
}

/// Domain state of the open wallet session, parameterized over page `P` and failure reason `R`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletFlow<P, R> {
    owner: AccountId,
    attempt: WalletAttemptId,
    pub page: P,
    pub epoch: AccountEpoch,
    pub has_page: bool,
    pub needs_sign_in: bool,
    pub trouble: Option<WalletIssue<R>>,
}

impl<P: Copy + Eq, R: Copy + Eq> WalletFlow<P, R> {
    pub fn new(owner: AccountId, epoch: AccountEpoch, page: P) -> Self {
        Self::with_attempt(owner, epoch, page, WalletAttemptId(0))
    }

    fn with_attempt(owner: AccountId, epoch: AccountEpoch, page: P, attempt: WalletAttemptId) -> Self {
        Self { owner, attempt, page, epoch, has_page: false, needs_sign_in: false, trouble: None }
    }

    pub fn owner(&self) -> &AccountId {
        &self.owner
    }

    pub const fn attempt(&self) -> WalletAttemptId {
        self.attempt
    }

    pub const fn has_slot_place(&self) -> bool {
        self.trouble.is_none() || self.has_page
    }

    pub fn has_slot_place_for(&self, shown_epoch: AccountEpoch) -> bool {
        self.epoch == shown_epoch && self.has_slot_place()
    }

    pub fn view_for(&self, shown_epoch: AccountEpoch) -> WalletView<P, R> {
        if self.epoch == shown_epoch {
            WalletView {
                page: self.page,
                epoch: self.epoch,
                trouble: self.trouble,
                has_page: self.has_page,
                needs_sign_in: self.needs_sign_in,
            }
        } else {
            WalletView { page: self.page, epoch: shown_epoch, trouble: None, has_page: false, needs_sign_in: false }
        }
    }

    fn advance(&mut self, owner: AccountId, epoch: AccountEpoch, page: P, attempt: WalletAttemptId) {
        if self.owner != owner {
            *self = Self::with_attempt(owner, epoch, page, attempt);
            return;
        }
        self.attempt = attempt;
        self.page = page;
        self.epoch = epoch;
        self.trouble = None;
        self.needs_sign_in = false;
    }

    /// Records a failure directly reported against the open wallet window. Returns whether the view changed.
    pub fn tell(&mut self, issue: WalletIssue<R>) -> bool {
        let next_needs = self.needs_sign_in || issue == WalletIssue::SignInOver;
        let next_trouble = Some(issue);
        let changed = self.needs_sign_in != next_needs || self.trouble != next_trouble;
        self.needs_sign_in = next_needs;
        self.trouble = next_trouble;
        changed
    }

    /// Records a failure for `attempt`; stale attempts are ignored. Returns whether the view changed.
    pub fn refuse(&mut self, attempt: WalletAttemptId, issue: WalletIssue<R>) -> bool {
        if self.attempt != attempt {
            return false;
        }
        self.tell(issue)
    }

    /// Applies web-view load and failure signals from a frame poll. Returns whether the view changed.
    pub fn note_draw(&mut self, is_loaded: bool, failed_reason: Option<R>) -> bool {
        let mut changed = false;
        if is_loaded {
            changed |= self.trouble.is_some() || !self.has_page;
            self.trouble = None;
            self.has_page = true;
        }
        if let Some(reason) = failed_reason {
            changed |= self.tell(WalletIssue::Failed(reason));
        }
        changed
    }

    /// Decides what the open wallet session does when the account transitions to `(epoch, account, auth)`.
    pub fn follow_account(
        &mut self,
        epoch: AccountEpoch,
        account: Option<&AccountId>,
        auth: AuthState,
    ) -> WalletFollow<P> {
        if account != Some(&self.owner) {
            return WalletFollow::Close;
        }
        match auth {
            AuthState::ReauthRequired => {
                self.epoch = epoch;
                self.has_page = false;
                self.tell(WalletIssue::SignInOver);
                WalletFollow::StayForReauth
            }
            AuthState::SignedIn if self.needs_sign_in => WalletFollow::Reopen(self.page),
            _ => WalletFollow::Close,
        }
    }
}

/// Open wallet entry pairing window `W`, domain `WalletFlow`, and window shell metadata `M`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletEntry<W, P, R, M> {
    pub window: W,
    pub flow: WalletFlow<P, R>,
    pub meta: M,
}

/// Host-lifetime wallet controller keeping a monotonic `WalletAttemptId` across close/reopen cycles
/// so late failures or lost-job receipts from a closed window `W1` never pollute a new window `W2`.
#[derive(Clone, Debug)]
pub struct WalletDesk<W, P, R, M> {
    next_attempt: u64,
    open: Option<WalletEntry<W, P, R, M>>,
}

impl<W, P, R, M> Default for WalletDesk<W, P, R, M> {
    fn default() -> Self {
        Self { next_attempt: 0, open: None }
    }
}

impl<W: Copy + Eq, P: Copy + Eq, R: Copy + Eq, M> WalletDesk<W, P, R, M> {
    pub fn window(&self) -> Option<W> {
        self.open.as_ref().map(|entry| entry.window)
    }

    pub fn is_window(&self, window: W) -> bool {
        self.window() == Some(window)
    }

    pub fn open_entry(&self) -> Option<&WalletEntry<W, P, R, M>> {
        self.open.as_ref()
    }

    pub fn in_window_mut(&mut self, window: W) -> Option<&mut WalletEntry<W, P, R, M>> {
        self.open.as_mut().filter(|entry| entry.window == window)
    }

    pub fn take_open(&mut self) -> Option<WalletEntry<W, P, R, M>> {
        self.open.take()
    }

    pub fn put_open(&mut self, entry: WalletEntry<W, P, R, M>) {
        self.open = Some(entry);
    }

    /// Begins a wallet page request, reusing the open window when present or minting a new one,
    /// and assigning a fresh monotonic [`WalletAttemptId`].
    pub fn begin_open(
        &mut self,
        owner: AccountId,
        epoch: AccountEpoch,
        page: P,
        meta: M,
        mint_window: impl FnOnce() -> W,
    ) -> (W, WalletAttemptId) {
        self.next_attempt = self.next_attempt.saturating_add(1);
        let attempt = WalletAttemptId(self.next_attempt);
        match self.open.as_mut() {
            Some(entry) => {
                entry.flow.advance(owner, epoch, page, attempt);
                entry.meta = meta;
                (entry.window, attempt)
            }
            None => {
                let window = mint_window();
                let flow = WalletFlow::with_attempt(owner, epoch, page, attempt);
                self.open = Some(WalletEntry { window, flow, meta });
                (window, attempt)
            }
        }
    }

    /// Records a failure only if both `window` and `attempt` still match the active request.
    pub fn refuse(
        &mut self,
        window: W,
        attempt: WalletAttemptId,
        issue: WalletIssue<R>,
        on_changed: impl FnOnce(&mut M),
    ) -> bool {
        let Some(entry) = self.in_window_mut(window) else { return false };
        let changed = entry.flow.refuse(attempt, issue);
        if changed {
            on_changed(&mut entry.meta);
        }
        changed
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WipeStage {
    Settled,
    Due,
    Failed(MonotonicInstant),
}

/// Retry backoff plan for wiping ended account-epoch partitions and left-over sign-in records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EpochWipePlan {
    stage: WipeStage,
    refused_wipes: usize,
}

impl Default for EpochWipePlan {
    fn default() -> Self {
        Self { stage: WipeStage::Settled, refused_wipes: 0 }
    }
}

impl EpochWipePlan {
    pub const fn is_settled(&self) -> bool {
        matches!(self.stage, WipeStage::Settled)
    }

    /// Marks a fresh wipe due (after cold-start restore or an account epoch change).
    pub fn mark_due(&mut self) {
        self.stage = WipeStage::Due;
    }

    /// Promotes a failed wipe to immediate retry during host shutdown.
    pub fn promote_failed_for_shutdown(&mut self) {
        if matches!(self.stage, WipeStage::Failed(_)) {
            self.stage = WipeStage::Due;
        }
    }

    /// Checks whether a wipe should be dispatched now and transitions to `Settled` while it runs.
    pub fn take_if_due(&mut self, now: impl FnOnce() -> MonotonicInstant) -> bool {
        let is_due = match self.stage {
            WipeStage::Settled => false,
            WipeStage::Due => {
                self.refused_wipes = 0;
                true
            }
            WipeStage::Failed(at) => WIPE_AGAIN_AFTER_SECS
                .get(self.refused_wipes.saturating_sub(1))
                .is_some_and(|pause| now().saturating_elapsed_since(at) >= pause * 1_000_000_000),
        };
        if is_due {
            self.stage = WipeStage::Settled;
        }
        is_due
    }

    /// Re-queues a wipe whose background submission was rejected.
    pub fn requeue(&mut self) {
        self.stage = WipeStage::Due;
    }

    /// Records a failed or lost wipe attempt unless a newer `Due` wipe superseded it meanwhile.
    pub fn note_failed(&mut self, now: MonotonicInstant) {
        if self.stage == WipeStage::Settled {
            self.stage = WipeStage::Failed(now);
            self.refused_wipes = self.refused_wipes.saturating_add(1);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn acct(id: &str) -> AccountId {
        AccountId::new(id).unwrap()
    }

    fn ns(seconds: u64) -> MonotonicInstant {
        MonotonicInstant::from_nanos(seconds * 1_000_000_000)
    }

    #[test]
    fn a_wallet_waiting_for_reauth_closes_when_another_account_signs_in_and_resumes_only_for_its_own_account() {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Page {
            TopUp,
            Plans,
        }

        let ada = acct("acct_ada");
        let bob = acct("acct_bob");

        // 1. Ada's wallet enters ReauthRequired, then Bob signs in: Ada's wallet MUST close instead of opening Bob's TopUp.
        let mut flow = WalletFlow::<Page, &'static str>::new(ada.clone(), AccountEpoch::new(1), Page::TopUp);
        assert!(flow.note_draw(true, None) && flow.has_page);
        assert_eq!(
            flow.follow_account(AccountEpoch::new(2), Some(&ada), AuthState::ReauthRequired),
            WalletFollow::StayForReauth
        );
        assert!(!flow.has_page && flow.needs_sign_in && flow.trouble == Some(WalletIssue::SignInOver));
        assert_eq!(
            flow.follow_account(AccountEpoch::new(3), Some(&bob), AuthState::SignedIn),
            WalletFollow::Close,
            "switching to another account must close the previous account's waiting wallet window"
        );

        // 2. Ada's wallet enters ReauthRequired, then Ada herself re-authenticates: her requested page resumes,
        // and closing W1 while an attempt is in flight never lets W1's failure pollute a newly opened W2.
        let mut desk = WalletDesk::<u32, Page, &'static str, bool>::default();
        let (w1, a1) = desk.begin_open(ada.clone(), AccountEpoch::new(1), Page::Plans, false, || 10);
        assert_eq!(w1, 10);
        let mut entry = desk.take_open().unwrap();
        assert_eq!(
            entry.flow.follow_account(AccountEpoch::new(2), Some(&ada), AuthState::ReauthRequired),
            WalletFollow::StayForReauth
        );
        assert_eq!(
            entry.flow.follow_account(AccountEpoch::new(3), Some(&ada), AuthState::SignedIn),
            WalletFollow::Reopen(Page::Plans)
        );
        desk.put_open(entry);
        let (_, a2) = desk.begin_open(ada.clone(), AccountEpoch::new(3), Page::Plans, false, || 99);
        assert!(!desk.refuse(w1, a1, WalletIssue::Failed("stale"), |m| *m = true));

        // Close W1 while a2 is in flight, open new window W2 (TopUp): W1's late error (even if window ID collided or differed) is rejected!
        let _ = desk.take_open();
        let (w2, a3) = desk.begin_open(ada, AccountEpoch::new(3), Page::TopUp, false, || 20);
        assert_ne!(a2, a3);
        assert!(!desk.refuse(w1, a2, WalletIssue::Failed("w1-error"), |m| *m = true));
        assert!(!desk.refuse(w2, a2, WalletIssue::Failed("stale-attempt"), |m| *m = true));
        assert_eq!(desk.open_entry().unwrap().flow.trouble, None);
        assert!(desk.refuse(w2, a3, WalletIssue::Failed("unreachable"), |m| *m = true));
        assert_eq!(desk.open_entry().unwrap().flow.trouble, Some(WalletIssue::Failed("unreachable")));
    }

    #[test]
    fn epoch_wipe_retries_along_backoff_schedule_and_resets_on_new_due_wipe() {
        let mut plan = EpochWipePlan::default();
        assert!(plan.is_settled() && !plan.take_if_due(|| ns(0)));

        plan.mark_due();
        assert!(plan.take_if_due(|| ns(0)));
        let mut clock = 0u64;
        for pause in WIPE_AGAIN_AFTER_SECS {
            plan.note_failed(ns(clock));
            assert!(!plan.is_settled());
            assert!(!plan.take_if_due(|| ns(clock + pause - 1)), "waits full {pause}s");
            clock += pause;
            assert!(plan.take_if_due(|| ns(clock)), "retries at {pause}s");
        }
        // Exhausted schedule stops automatic timer retries until shutdown or next account change.
        plan.note_failed(ns(clock));
        assert!(!plan.take_if_due(|| ns(clock + 100_000)));
        plan.promote_failed_for_shutdown();
        assert!(plan.take_if_due(|| ns(clock + 100_000)));

        // A new epoch change resets the backoff ladder to 10s.
        plan.mark_due();
        assert!(plan.take_if_due(|| ns(1_000)));
        plan.note_failed(ns(1_000));
        assert!(plan.take_if_due(|| ns(1_010)));
    }
}
