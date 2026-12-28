//! What the signed-in account has and what it paid for, as the account service says it for display: the
//! balance with the plan and the usage, and the newest lines of the ledger.
//!
//! It is asked when somebody looks: when the page or the menu of the account opens, when a window comes back
//! after a while, when a page of the website where one pays was open, and after a turn, which costs something.
//! What it said last stays when it does not answer. All of it belongs to one account epoch and goes with it.

use codepuppy_account::AccountOverview;
use codepuppy_account::reads::OverviewFollowUp;
pub(crate) use codepuppy_account::reads::ReadFailure;
use codepuppy_cloud::tools::{CloudRequestPlanner, DirectCloudHttpRequest};
use codepuppy_cloud::video_archive::spend::first_of_days;
use codepuppy_cloud::{
    CloudAnswer, CloudContext, CloudFailure, DomainError as CloudError, LedgerCursor, LedgerTransaction,
    decode_ledger_page,
};
use codepuppy_contracts::primitives::{AmbiguousCause, CurrencyCode, UtcTimestamp};
use feature_account::{AccountRead, Loaded, OverviewView};

use super::*;
use crate::application::cloud::{CloudDesk, cloud_job};
use crate::bindings::wall_time::WallClock;

/// How many lines of the ledger are asked for at once.
const LEDGER_LINES: usize = 200;
/// The currency the ledger counts in, in hundredths.
const LEDGER_CURRENCY: &str = "CNY";

pub(crate) type Said<T> = codepuppy_account::reads::Said<T, WallClock>;
pub(crate) type Reading<T> = codepuppy_account::reads::Reading<T, WallClock>;
pub(crate) type AccountReads = codepuppy_account::reads::AccountReads<Vec<LedgerTransaction>, WallClock>;

fn read_failure(failure: MutationFailure<CloudFailure>) -> ReadFailure {
    let name = match failure {
        MutationFailure::Ambiguous { cause: AmbiguousCause::ServerError, .. } => "http-5xx",
        MutationFailure::Ambiguous { .. } => return ReadFailure::NoAnswer,
        MutationFailure::Definite { error } => match error {
            CloudFailure::Unauthorized => return ReadFailure::SignInOver,
            CloudFailure::InvalidRequest { code: Some(code) } => return ReadFailure::Refused(code),
            CloudFailure::InvalidRequest { code: None } => "http-4xx",
            CloudFailure::PaymentRequired { .. } => "http-402",
            CloudFailure::Forbidden => "http-403",
            CloudFailure::NotFound => "http-404",
            CloudFailure::Conflict => "http-409",
            CloudFailure::RateLimited => "http-429",
            CloudFailure::ContractIncompatible => "contract-incompatible",
        },
    };
    ReadFailure::Refused(name.to_owned())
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

    /// Asks the account service for `what` under `epoch`, off the frame.
    fn to(what: AccountRead, epoch: AccountEpoch, desk: &CloudDesk) -> Self {
        match what {
            AccountRead::Overview => Self::Overview(ask(
                desk,
                |planner, ctx| overview_of_account(epoch, planner, ctx),
                account_binding::moments_of_overview,
            )),
            AccountRead::Ledger => Self::Ledger(ask(
                desk,
                |planner, ctx| days_of_ledger(epoch, planner, ctx),
                |ledger, _| ledger.iter().map(|entry| entry.created_at).collect(),
            )),
        }
    }
}

/// What the service answered to one question, or why it did not. The error outside is that of an account that is
/// gone: nothing was sent for it.
type Answered<T> = Result<Result<T, ReadFailure>, CloudError>;

fn overview_of_account(
    epoch: AccountEpoch,
    planner: &CloudRequestPlanner<'_>,
    ctx: &CloudContext<'_>,
) -> Answered<AccountOverview> {
    if ctx.account.current_epoch() != epoch {
        return Err(CloudError::StaleEpoch);
    }
    let request = planner.plan_account_overview(epoch, ctx.ids.mint_request_id()?)?;
    let answer = sent(&request, ctx, |body| AccountOverview::decode(body).ok());
    if ctx.account.current_epoch() != epoch {
        return Err(CloudError::StaleEpoch);
    }
    Ok(answer)
}

/// The lines of the ledger, page by page, until they reach past the first of the days whose costs are shown. Without
/// one of the pages there is no answer: a part of the lines would tell less than was paid.
fn days_of_ledger(
    epoch: AccountEpoch,
    planner: &CloudRequestPlanner<'_>,
    ctx: &CloudContext<'_>,
) -> Answered<Vec<LedgerTransaction>> {
    let currency = CurrencyCode::parse(LEDGER_CURRENCY).map_err(|_| CloudError::ContractIncompatible)?;
    let since = first_of_days(account_binding::SPEND_DAYS, ctx.clock.now_utc());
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
            Err(failure) => return Ok(Err(read_failure(failure))),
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
        Err(failure) => Err(read_failure(failure)),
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

impl AccountScope {
    /// What the account has, for a page that says what is paid from it.
    pub(in crate::application) fn overview(&self, locale: Locale) -> Loaded<OverviewView> {
        account_binding::loaded_overview(&self.reads, self.live_epoch(), locale)
    }
}

impl HostCore {
    /// Asks the account service for `what`, if somebody is signed in. What it answers shows wherever the account
    /// is shown; what it answered before stays there until then.
    pub(in crate::application) fn read_account(&mut self, what: AccountRead) {
        if !self.account.is_signed_in() {
            return;
        }
        let epoch = self.account.epoch();
        let now = self.kernel.clock.monotonic();
        let is_first = match what {
            AccountRead::Overview => self.account.reads.begin_overview(epoch, now),
            AccountRead::Ledger => self.account.reads.begin_ledger(epoch),
        };
        if !is_first {
            return;
        }
        self.kernel.redraw();
        let asked = self.free_cloud_desk().map_err(drop).and_then(|desk| {
            let ask = move |desk: &CloudDesk| AccountAnswer::to(what, epoch, desk);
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
        if epoch != self.account.epoch()
            || self.account.service().is_some_and(|service| service.current_epoch() != epoch)
        {
            return;
        }
        self.kernel.redraw();
        match answer {
            AccountAnswer::Overview(answer) => {
                match self.account.reads.settle_overview(epoch, answer, self.shows_account()) {
                    OverviewFollowUp::ReadOverviewAgain => self.read_account(AccountRead::Overview),
                    OverviewFollowUp::ReadLedger => self.read_account(AccountRead::Ledger),
                    OverviewFollowUp::None => {}
                }
            }
            AccountAnswer::Ledger(answer) => {
                if self.account.reads.settle_ledger(epoch, answer) {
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
        if self.account.is_signed_in() {
            // The page says itself what it could not get.
            let status_asked = self.ask_account_status().is_ok();
            self.read_account(AccountRead::Overview);
            if !status_asked {
                self.account.reads.note_status_unasked();
            }
        }
    }

    /// The page of the account is there: it opened in a window, or somebody signed in while it was open.
    pub(in crate::application) fn account_page_opened(&mut self) {
        self.look_at_account();
        self.read_account(AccountRead::Ledger);
    }

    /// The user comes back to a window of the application, or looks at what is paid from the account.
    pub(in crate::application) fn account_seen_again(&mut self) {
        if self.account.reads.take_focus_refresh(self.kernel.clock.monotonic()) {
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
