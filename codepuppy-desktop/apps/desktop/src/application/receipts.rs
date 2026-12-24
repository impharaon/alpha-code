//! What a background job hands back, and how little of the host it reaches.
//!
//! A receipt gets three things: the state of its own use case ([`Own`]), its [`Standing`] and a list to
//! raise [`Effects`] on. Everything else is out of its reach by type. The host captures the [`Origin`] of a
//! job as it is submitted and works out the standing once, when the job ended; no receipt compares epochs,
//! windows or folders itself. A receipt that something else took the place of may still end what its job
//! began, give back what it held or have the engine asked again ([`Effects::settle`]). What it raises
//! besides is dropped, and the window hears of no failure of it.
//!
//! A job that was accepted always ends: with its receipt, or as lost when its worker ended first. What
//! being lost means is the use case's to say ([`Job::if_lost`]).

use super::use_cases::{HostEffect, HostReceipt, Own, UseCase};
use super::*;

/// What a job can be of, from the widest to the narrowest. A job is of the data root in any case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Scope {
    /// The data root was emptied since.
    Root,
    /// Another account is signed in, or none.
    Account,
    /// Another engine answers.
    Engine,
    /// The window that asked closed.
    Window,
    /// The window that asked is in another folder.
    Workspace,
    /// The window that asked shows another chat.
    Session,
    /// The window asked for the same again.
    Request,
}

/// The account and the engine a job was asked under: what most answers are only good for.
pub(super) const IDENTITY: &[Scope] = &[Scope::Account, Scope::Engine];

/// Whether what a job was submitted for is still there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    Current,
    /// Something else took the place of the widest scope named here.
    Superseded(Scope),
}

impl Standing {
    pub(super) const fn is_current(self) -> bool {
        matches!(self, Self::Current)
    }
}

/// Settles what a job of the use case `S` found. A failure it returns shows in the window that asked.
pub(super) type Settle<S> = Box<dyn FnOnce(&mut Own<'_, S>, Standing, &mut Effects) -> Option<HostError> + Send>;

/// The end of a job that has nothing to say.
pub(super) fn nothing<S: UseCase>() -> Settle<S> {
    Box::new(|_, _, _| None)
}

/// Work for a lane, and how the use case `S` settles it however it ends.
pub(super) struct Job<S: UseCase> {
    lane: LaneName,
    window: Option<WindowId>,
    within: &'static [Scope],
    request: Option<&'static str>,
    work: Box<dyn FnOnce() -> Settle<S> + Send>,
    lost: Option<Settle<S>>,
    is_told: bool,
    has_kept_place: bool,
}

impl<S: UseCase> Job<S> {
    /// `work` for `lane`, off the frame, under the account and the engine of the moment.
    pub(super) fn on(lane: LaneName, work: impl FnOnce() -> Settle<S> + Send + 'static) -> Self {
        Self {
            lane,
            window: None,
            within: IDENTITY,
            request: None,
            work: Box::new(work),
            lost: None,
            is_told: true,
            has_kept_place: false,
        }
    }

    /// Asked for in `window`, which hears why it failed.
    pub(super) fn asked_in(mut self, window: impl Into<Option<WindowId>>) -> Self {
        self.window = window.into();
        self
    }

    /// Good for as long as every scope of `scopes` stays as it is, and whatever happens to the others.
    pub(super) const fn within(mut self, scopes: &'static [Scope]) -> Self {
        self.within = scopes;
        self
    }

    /// The answer to the last `what` its window asks for; a later one takes its place.
    pub(super) const fn as_latest(mut self, what: &'static str) -> Self {
        self.request = Some(what);
        self
    }

    /// `lost` puts back what the use case marked as on its way, or has it looked up, when the worker ended
    /// first or no lane took the job as the next step of another. Nothing is done again by itself.
    pub(super) fn if_lost(
        mut self,
        lost: impl FnOnce(&mut Own<'_, S>, Standing, &mut Effects) + Send + 'static,
    ) -> Self {
        self.lost = Some(Box::new(move |own, standing, effects| {
            lost(own, standing, effects);
            None
        }));
        self
    }

    /// The use case says itself what became of the job when it was lost, so the window is not told besides.
    pub(super) const fn lost_untold(mut self) -> Self {
        self.is_told = false;
        self
    }

    /// Gets through while its lane is full of other work.
    pub(super) const fn in_a_kept_place(mut self) -> Self {
        self.has_kept_place = true;
        self
    }
}

/// A [`Job`] of any use case.
pub(super) struct HostWork {
    lane: LaneName,
    window: Option<WindowId>,
    within: &'static [Scope],
    request: Option<&'static str>,
    work: Box<dyn FnOnce() -> HostReceipt + Send>,
    lost: Option<HostReceipt>,
    is_told: bool,
    has_kept_place: bool,
}

impl<S: UseCase> From<Job<S>> for HostWork {
    fn from(job: Job<S>) -> Self {
        let Job { lane, window, within, request, work, lost, is_told, has_kept_place } = job;
        Self {
            lane,
            window,
            within,
            request,
            work: Box::new(move || S::receipt(work())),
            lost: lost.map(S::receipt),
            is_told,
            has_kept_place,
        }
    }
}

/// What was current as a job was submitted.
#[derive(Clone, Debug)]
pub(super) struct Origin {
    window: Option<WindowId>,
    within: &'static [Scope],
    root: u64,
    account: AccountEpoch,
    engine: EngineGeneration,
    /// The folder and the chat of the window.
    chat: Option<(WorkspaceId, Option<SessionId>)>,
    request: Option<(&'static str, u64)>,
}

/// What the host keeps of a job until it ends.
pub(super) struct Ticket {
    origin: Origin,
    lost: Option<HostReceipt>,
    is_told: bool,
}

/// What a receipt has the host do after it, in order.
pub(super) struct Effects {
    raised: Vec<Raised>,
    standing: Standing,
}

enum Raised {
    Effect(HostEffect),
    Next(HostWork),
}

impl Effects {
    pub(super) const fn new(standing: Standing) -> Self {
        Self { raised: Vec::new(), standing }
    }

    /// Does something new. A receipt that something else took the place of has none of it done.
    pub(super) fn raise(&mut self, effect: impl Into<HostEffect>) {
        if self.standing.is_current() {
            self.settle(effect);
        }
    }

    /// Ends what the job began, gives back what it held or has it looked up: done whatever happened
    /// since. It changes no chat, window or account that came later.
    pub(super) fn settle(&mut self, effect: impl Into<HostEffect>) {
        self.raised.push(Raised::Effect(effect.into()));
    }

    /// Goes on with `job`. When nothing is to go on, or no lane takes it, the job is lost.
    pub(super) fn go_on<S: UseCase>(&mut self, job: Job<S>) {
        self.raised.push(Raised::Next(job.into()));
    }
}

impl HostCore {
    /// Hands `job` to its lane, after whatever the start still has to restore on that lane. Refused at
    /// once, with nothing run, by a lane that is full or stopped: the work never runs on this thread.
    pub(super) fn submit<S: UseCase>(&mut self, job: Job<S>) -> Result<(), TaskSubmitError> {
        self.restore_before(job.lane)?;
        self.queue(job)
    }

    /// Hands `job` to its lane as it is.
    pub(super) fn queue<S: UseCase>(&mut self, job: Job<S>) -> Result<(), TaskSubmitError> {
        self.queue_work(job.into()).map_err(|(reason, _)| reason)
    }

    /// Refused work comes back with its reason and what settles it as lost.
    fn queue_work(&mut self, job: HostWork) -> Result<(), (TaskSubmitError, Ticket)> {
        let HostWork { lane, window, within, request, work, lost, is_told, has_kept_place } = job;
        let ticket = Ticket { origin: self.origin(window, within, request), lost, is_told };
        let tag = ReceiptTag { window, fence: self.fence() };
        self.kernel.submitted += 1;
        let to = self.lane(lane);
        let (meta, work) = ((tag, HostJob::Settled(lane, Box::new(ticket))), move || HostOutcome::Settled(work()));
        let queued = if has_kept_place { to.submit_kept(meta, work) } else { to.submit(meta, work) };
        queued.map_err(|refused| match refused.meta.1 {
            HostJob::Settled(_, ticket) => (refused.reason, *ticket),
            _ => unreachable!(),
        })
    }

    fn origin(&mut self, window: Option<WindowId>, within: &'static [Scope], what: Option<&'static str>) -> Origin {
        let chat = window.and_then(|window| self.windows.get(&window)).and_then(|state| state.chat.as_ref());
        Origin {
            window,
            within,
            root: self.kernel.root(),
            account: self.account.published_epoch,
            engine: self.server.engine_generation,
            chat: chat.map(|chat| (chat.workspace.clone(), chat.session.clone())),
            request: what.map(|what| (what, self.kernel.asked(window, what))),
        }
    }

    /// What became of the scopes `origin` was within.
    fn standing(&self, origin: &Origin) -> Standing {
        let chat = || self.windows.get(&origin.window?)?.chat.as_ref();
        let is_gone = |scope: &Scope| match scope {
            Scope::Root => origin.root != self.kernel.root(),
            Scope::Account => origin.account != self.account.published_epoch,
            Scope::Engine => origin.engine != self.server.engine_generation,
            Scope::Window => origin.window.is_some_and(|window| !self.windows.contains_key(&window)),
            Scope::Workspace => chat().map(|chat| &chat.workspace) != origin.chat.as_ref().map(|(folder, _)| folder),
            Scope::Session => chat().map(|chat| &chat.session) != origin.chat.as_ref().map(|(_, session)| session),
            Scope::Request => {
                origin.request.is_some_and(|(what, number)| self.kernel.last_asked(origin.window, what) != number)
            }
        };
        let request = origin.request.map(|_| Scope::Request);
        let of = [Scope::Root].into_iter().chain(origin.within.iter().copied()).chain(request);
        of.filter(is_gone).min().map_or(Standing::Current, Standing::Superseded)
    }

    pub(super) fn settle_receipt(&mut self, ticket: &Ticket, receipt: HostReceipt) {
        self.settle(&ticket.origin, Some(receipt), None);
    }

    /// Nobody heard how the job of `ticket` ended, or it never began. What it changed is read back from
    /// where it writes; nothing is run again.
    pub(super) fn lost(&mut self, ticket: Ticket, why: HostError) {
        let Ticket { origin, lost, is_told } = ticket;
        self.settle(&origin, lost, is_told.then_some(why));
    }

    fn settle(&mut self, origin: &Origin, receipt: Option<HostReceipt>, why: Option<HostError>) {
        let standing = self.standing(origin);
        // An identity that has gone reports nothing, whatever the job was within.
        let is_same = (origin.account, origin.engine) == (self.account.published_epoch, self.server.engine_generation);
        let mut effects = Effects::new(standing);
        let failure = receipt.and_then(|receipt| self.settle_own(receipt, standing, &mut effects)).or(why);
        let failure = self.carry_out(effects).err().or(failure);
        // A failure is shown until a later press of the window is accepted: older work finishing
        // well says nothing about it.
        if let (true, Standing::Current, Some(error), Some(window)) = (is_same, standing, failure, origin.window) {
            self.windows.tell(window, error);
        }
    }

    /// Does what was raised, in order. Returns the first failure.
    pub(super) fn carry_out(&mut self, effects: Effects) -> Result<(), HostError> {
        let Effects { raised, standing } = effects;
        let mut done = Ok(());
        for raised in raised {
            let one = match raised {
                Raised::Effect(effect) => self.carry(effect),
                Raised::Next(work) => self.go_on(work, standing),
            };
            done = done.and(one);
        }
        done
    }

    fn go_on(&mut self, work: HostWork, standing: Standing) -> Result<(), HostError> {
        if standing.is_current()
            && let Err(reason) = self.restore_before(work.lane)
        {
            return self.not_begun(work, reason);
        }
        if standing.is_current() {
            return self.queue_work(work).map_err(|(reason, ticket)| {
                self.settle(&ticket.origin, ticket.lost, None);
                reason.into()
            });
        }
        let origin = self.origin(work.window, work.within, None);
        self.settle(&origin, work.lost, None);
        Ok(())
    }

    fn not_begun(&mut self, work: HostWork, reason: TaskSubmitError) -> Result<(), HostError> {
        let origin = self.origin(work.window, work.within, None);
        self.settle(&origin, work.lost, None);
        Err(reason.into())
    }

    /// The state of the use case `S`, for a press on it.
    pub(super) fn own<S: UseCase>(&mut self) -> Own<'_, S> {
        S::own(self)
    }

    /// Has the use case `S` do something with its own state, then does what that raised.
    pub(super) fn with_own<S: UseCase, T>(
        &mut self,
        act: impl FnOnce(&mut Own<'_, S>, &mut Effects) -> T,
    ) -> (T, Result<(), HostError>) {
        let mut effects = Effects::new(Standing::Current);
        let done = act(&mut S::own(self), &mut effects);
        (done, self.carry_out(effects))
    }
}
