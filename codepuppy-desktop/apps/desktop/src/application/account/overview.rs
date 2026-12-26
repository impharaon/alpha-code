//! What the signed-in account has and what it paid for, as the account service says it for display: the
//! balance with the plan and the usage, and the newest lines of the ledger.
//!
//! It is asked when somebody looks: when the page or the menu of the account opens, when a window comes back
//! after a while, when a page of the website where one pays was open, and after a turn, which costs something.
//! What it said last stays when it does not answer. All of it belongs to one account epoch and goes with it.

use codepuppy_account::{AccountOverview, AuthState};
use codepuppy_cloud::tools::{CloudRequestPlanner, DirectCloudHttpRequest};
use codepuppy_cloud::video_archive::spend::first_of_days;
use codepuppy_cloud::{
    CloudAnswer, CloudContext, CloudFailure, DomainError as CloudError, LedgerCursor, LedgerTransaction,
    decode_ledger_page,
};
use codepuppy_contracts::primitives::{AmbiguousCause, CurrencyCode, UtcTimestamp};
use feature_account::AccountRead;

use super::*;
use crate::application::cloud::{CloudDesk, cloud_job};
use crate::bindings::wall_time::WallClock;

/// How many lines of the ledger are asked for at once.
const LEDGER_LINES: usize = 200;
/// The currency the ledger counts in, in hundredths.
const LEDGER_CURRENCY: &str = "CNY";
/// A window that comes back shows what was asked for within this time.
const FRESH_FOR_NS: u64 = 30_000_000_000;

/// Why there is no answer of the account service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadFailure {
    /// The sign-in is over.
    SignInOver,
    /// It could not be reached, or took too long.
    NoAnswer,
    /// It answered with an error, by the name of it.
    Refused(String),
}

impl ReadFailure {
    fn of(failure: MutationFailure<CloudFailure>) -> Self {
        let name = match failure {
            MutationFailure::Ambiguous { cause: AmbiguousCause::ServerError, .. } => "http-5xx",
            MutationFailure::Ambiguous { .. } => return Self::NoAnswer,
            MutationFailure::Definite { error } => match error {
                CloudFailure::Unauthorized => return Self::SignInOver,
                CloudFailure::InvalidRequest { code: Some(code) } => return Self::Refused(code),
                CloudFailure::InvalidRequest { code: None } => "http-4xx",
                CloudFailure::PaymentRequired { .. } => "http-402",
                CloudFailure::Forbidden => "http-403",
                CloudFailure::NotFound => "http-404",
                CloudFailure::Conflict => "http-409",
                CloudFailure::RateLimited => "http-429",
                CloudFailure::ContractIncompatible => "contract-incompatible",
            },
        };
        Self::Refused(name.to_owned())
    }

    fn incompatible() -> Self {
        Self::Refused(String::from("contract-incompatible"))
    }
}

/// What the account service said, when it did, and what the clock of the user shows at the moments it told.
#[derive(Clone, Debug)]
pub(crate) struct Said<T> {
    pub(crate) what: T,
    pub(crate) at: UtcTimestamp,
    pub(crate) clock: WallClock,
}

/// One thing the account service is asked for.
pub(crate) struct Reading<T> {
    pub(crate) said: Option<Said<T>>,
    /// Why it did not say it when it was asked last.
    pub(crate) failed: Option<ReadFailure>,
    is_due: bool,
    /// What is on its way may be older than what is wanted now.
    is_wanted_again: bool,
}

impl<T> Default for Reading<T> {
    fn default() -> Self {
        Self { said: None, failed: None, is_due: false, is_wanted_again: false }
    }
}

impl<T> Reading<T> {
    /// Whether it is to be asked for now. An answer that is on its way is waited for first.
    fn begin(&mut self) -> bool {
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
    fn end(&mut self, answer: Result<Said<T>, ReadFailure>) -> bool {
        self.is_due = false;
        match answer {
            Ok(said) => (self.said, self.failed) = (Some(said), None),
            Err(failure) => self.failed = Some(failure),
        }
        std::mem::take(&mut self.is_wanted_again)
    }
}

/// What the account service said to the account of one epoch.
#[derive(Default)]
pub(crate) struct AccountReads {
    pub(crate) overview: Reading<AccountOverview>,
    pub(crate) ledger: Reading<Vec<LedgerTransaction>>,
    /// When the overview was asked for that is there.
    asked_at: Option<MonotonicInstant>,
    /// A page where one pays was opened since.
    pub(super) may_have_paid: bool,
}

/// The answer to an [`AccountRead`].
pub(in crate::application) enum AccountAnswer {
    Overview(Result<Said<AccountOverview>, ReadFailure>),
    Ledger(Result<Said<Vec<LedgerTransaction>>, ReadFailure>),
}

impl AccountAnswer {
    const fn none(what: AccountRead) -> Self {
        match what {
            AccountRead::Overview => Self::Overview(Err(ReadFailure::NoAnswer)),
            AccountRead::Ledger => Self::Ledger(Err(ReadFailure::NoAnswer)),
        }
    }

    /// Asks the account service for `what`, off the frame.
    fn to(what: AccountRead, desk: &CloudDesk) -> Self {
        match what {
            AccountRead::Overview => {
                Self::Overview(ask(desk, overview_of_account, account_binding::moments_of_overview))
            }
            AccountRead::Ledger => {
                Self::Ledger(ask(desk, days_of_ledger, |ledger, _| account_binding::moments_of_bills(ledger)))
            }
        }
    }
}

/// What the service answered to one question, or why it did not. The error outside is that of an account that is
/// gone: nothing was sent for it.
type Answered<T> = Result<Result<T, ReadFailure>, CloudError>;

fn overview_of_account(planner: &CloudRequestPlanner<'_>, ctx: &CloudContext<'_>) -> Answered<AccountOverview> {
    let request = planner.plan_account_overview(ctx.account.current_epoch(), ctx.ids.mint_request_id()?)?;
    Ok(sent(&request, ctx, |body| AccountOverview::decode(body).ok()))
}

/// The lines of the ledger, page by page, until they reach past the first of the days whose costs are shown. Without
/// one of the pages there is no answer: a part of the lines would tell less than was paid.
fn days_of_ledger(planner: &CloudRequestPlanner<'_>, ctx: &CloudContext<'_>) -> Answered<Vec<LedgerTransaction>> {
    let currency = CurrencyCode::parse(LEDGER_CURRENCY).map_err(|_| CloudError::ContractIncompatible)?;
    let since = first_of_days(account_binding::SPEND_DAYS, ctx.clock.now_utc());
    let epoch = ctx.account.current_epoch();
    let mut lines = Vec::new();
    let mut next = Some(LedgerCursor::first(epoch));
    while let Some(cursor) = next {
        if ctx.account.current_epoch() != epoch {
            return Err(CloudError::StaleEpoch);
        }
        let request = cursor.plan(planner, ctx.ids.mint_request_id()?, LEDGER_LINES)?;
        let body = match ctx.transport.send(&request) {
            Ok(CloudAnswer::Body(body)) => body,
            Ok(CloudAnswer::Accepted { .. }) => return Ok(Err(ReadFailure::incompatible())),
            Err(failure) => return Ok(Err(ReadFailure::of(failure))),
        };
        match decode_ledger_page(&body, &cursor, LEDGER_LINES, currency, ctx.account) {
            Ok(page) => {
                next = page.next_from(since);
                lines.extend(page.transactions);
            }
            Err(CloudError::StaleEpoch) => return Err(CloudError::StaleEpoch),
            Err(_) => return Ok(Err(ReadFailure::incompatible())),
        }
    }
    Ok(Ok(lines))
}

/// Sends `request` and takes from the answer what `read` finds in it.
fn sent<T>(
    request: &DirectCloudHttpRequest,
    ctx: &CloudContext<'_>,
    read: impl FnOnce(&[u8]) -> Option<T>,
) -> Result<T, ReadFailure> {
    match ctx.transport.send(request) {
        Ok(CloudAnswer::Body(body)) => read(&body).ok_or_else(ReadFailure::incompatible),
        Ok(CloudAnswer::Accepted { .. }) => Err(ReadFailure::incompatible()),
        Err(failure) => Err(ReadFailure::of(failure)),
    }
}

/// Has `read` ask the service, and keeps with the answer the moments of it that are `told`.
fn ask<T>(
    desk: &CloudDesk,
    read: impl FnOnce(&CloudRequestPlanner<'_>, &CloudContext<'_>) -> Answered<T>,
    told: impl FnOnce(&T, UtcTimestamp) -> Vec<UtcTimestamp>,
) -> Result<Said<T>, ReadFailure> {
    let answer = desk.run(|_, planner, ctx| read(planner, ctx));
    // Nothing was sent for an account that is gone.
    let what = answer.unwrap_or(Err(ReadFailure::NoAnswer))?;
    // It may tell of something that happened after the question, on another day too.
    let at = desk.clock.now_utc();
    let clock = WallClock::read(desk.clock.as_ref(), told(&what, at));
    Ok(Said { what, at, clock })
}

impl HostCore {
    /// Asks the account service for `what`, if somebody is signed in. What it answers shows wherever the account
    /// is shown; what it answered before stays there until then.
    pub(in crate::application) fn read_account(&mut self, what: AccountRead) {
        let is_signed_in = |account: &AccountHost| account.service.snapshot().auth_state == AuthState::SignedIn;
        if !self.account.host.as_ref().is_some_and(is_signed_in) {
            return;
        }
        let reads = &mut self.account.reads;
        let is_first = match what {
            AccountRead::Overview => reads.overview.begin(),
            AccountRead::Ledger => reads.ledger.begin(),
        };
        if !is_first {
            return;
        }
        if what == AccountRead::Overview {
            reads.asked_at = Some(self.kernel.clock.monotonic());
        }
        self.kernel.redraw();
        let epoch = self.account.epoch();
        let asked = self.free_cloud_desk().map_err(drop).and_then(|desk| {
            let ask = move |desk: &CloudDesk| AccountAnswer::to(what, desk);
            let job = cloud_job(None, desk, ask, move |_: &mut Own<'_, AccountScope>, effects, answer| {
                effects.settle(AccountEffect::Said { epoch, answer });
                None
            });
            let lost = move |_: &mut Own<'_, AccountScope>, _: Standing, effects: &mut Effects| {
                effects.settle(AccountEffect::Said { epoch, answer: AccountAnswer::none(what) });
            };
            self.submit(job.if_lost(lost).lost_untold()).map_err(drop)
        });
        if asked.is_err() {
            self.account_said(epoch, AccountAnswer::none(what));
        }
    }

    /// Takes over what the account service said to the account of `epoch`; another one hears nothing of it.
    pub(super) fn account_said(&mut self, epoch: AccountEpoch, answer: AccountAnswer) {
        if epoch != self.account.epoch() {
            return;
        }
        self.kernel.redraw();
        let reads = &mut self.account.reads;
        match answer {
            AccountAnswer::Overview(answer) => {
                let is_said = answer.is_ok();
                if !is_said {
                    // Whoever comes back to a window has it asked for once more.
                    reads.asked_at = None;
                }
                if reads.overview.end(answer) {
                    self.read_account(AccountRead::Overview);
                } else if is_said && !self.account.reads.ledger.is_due && self.shows_account() {
                    // What the account has changed by something that is on its bills.
                    self.read_account(AccountRead::Ledger);
                }
            }
            AccountAnswer::Ledger(answer) => {
                if reads.ledger.end(answer) {
                    self.read_account(AccountRead::Ledger);
                }
            }
        }
    }

    pub(super) fn shows_account(&self) -> bool {
        !self.windows.on_page(Surface::Account).is_empty()
    }

    /// Somebody looks at the account: what it has is asked for, and what it may use with that.
    pub(in crate::application) fn look_at_account(&mut self) {
        if self.require_sign_in().is_ok() {
            // The page says itself what it could not get.
            self.ask_account_status().ok();
            self.read_account(AccountRead::Overview);
        }
    }

    /// The page of the account is there: it opened in a window, or somebody signed in while it was open.
    pub(in crate::application) fn account_page_opened(&mut self) {
        self.look_at_account();
        self.read_account(AccountRead::Ledger);
    }

    /// The user comes back to a window of the application. What is not older than [`FRESH_FOR_NS`] is good enough,
    /// unless a page was open where the account may have paid.
    fn account_seen_again(&mut self) {
        let now = self.kernel.clock.monotonic();
        let is_fresh = |asked: MonotonicInstant| now.saturating_elapsed_since(asked) <= FRESH_FOR_NS;
        let reads = &mut self.account.reads;
        if std::mem::take(&mut reads.may_have_paid) || !reads.asked_at.is_some_and(is_fresh) {
            self.look_at_account();
        }
    }
}

impl DesktopHost {
    /// The user comes back to `window`.
    pub(crate) fn window_focused(&self, window: WindowId) {
        let mut core = self.core.borrow_mut();
        core.account_seen_again();
        core.look_at_own_files(window);
    }
}
