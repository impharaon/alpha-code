//! What a background job hands back, and how little of the host it reaches.
//!
//! A receipt gets three things: the state of its own use case ([`Own`]), its [`Standing`] and a list to
//! raise [`Effects`] on. Everything else is out of its reach by type. The host captures the [`Origin`] of a
//! job as it is submitted and works out the standing once, when the job ended; no receipt compares epochs,
//! windows or folders itself.
//!
//! What a receipt may have done after it says which of three it is. The next step of what the user began is
//! [`Effects::raise`] or [`Effects::go_on`]: once something else took the place of what it was for, there is
//! none. What ends the job is [`Effects::settle`]: done in any case, and no lane takes work for it once the
//! account or the data root it was for is gone. What has things looked at again, for whoever is there now,
//! is [`Effects::look_again`]. The window hears of no failure of a receipt that is not current any more.
//!
//! A job that was accepted always ends: with its receipt, or as lost when its worker ended first or did not
//! return before the application quit. What being lost means is the use case's to say ([`Job::if_lost`]),
//! and so is what it means that nothing of it was begun ([`Job::if_not_begun`]).
//!
//! Handing a job over is the host's: the kernel has the lanes, the start what goes ahead of it, and what it is good
//! for is of the account, the engine and the window it was asked under.

#[cfg(test)]
use super::begin::NotNow;
use super::use_cases::{HostEffect, HostReceipt, Own, UseCase};
use super::*;
use crate::composition::engine::AskedFor;
use crate::runtime::LaneWork;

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

    /// The account it was asked for has gone. What was found is no news to whoever is there now.
    pub(super) const fn is_of_another_account(self) -> bool {
        matches!(self, Self::Superseded(Scope::Root | Scope::Account))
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
    not_begun: Option<Settle<S>>,
    is_told: bool,
    has_kept_place: bool,
    is_by_itself: bool,
    draws_all: bool,
    ignores_engine: bool,
}

impl<S: UseCase> Job<S> {
    /// `work` for `lane`, off the frame, for the account and under the engine of the moment.
    pub(super) fn on(lane: LaneName, work: impl FnOnce() -> Settle<S> + Send + 'static) -> Self {
        Self {
            lane,
            window: None,
            within: IDENTITY,
            request: None,
            work: Box::new(work),
            lost: None,
            not_begun: None,
            is_told: true,
            has_kept_place: false,
            is_by_itself: false,
            draws_all: true,
            ignores_engine: false,
        }
    }

    /// `work` that looks at a folder, for [`HostCore::look_up`]: whichever of the request lanes is free by then
    /// takes it.
    pub(super) fn look(work: impl FnOnce() -> Settle<S> + Send + 'static) -> Self {
        Self::on(LaneName::REQUESTS[0], work)
    }

    /// Asked for in `window`, which hears why it failed.
    pub(super) fn asked_in(mut self, window: impl Into<Option<WindowId>>) -> Self {
        self.window = window.into();
        self
    }

    /// Good for as long as every scope of `scopes` stays as it is, and whatever happens to the others. With
    /// [`Scope::Account`] among them it is done for that account or not at all: it is lost instead of begun once that has
    /// gone, and gets no engine of another. What is done whoever is signed in does not name it.
    pub(super) const fn within(mut self, scopes: &'static [Scope]) -> Self {
        self.within = scopes;
        self
    }

    /// The answer to the last `what` its window asks for; a later one takes its place.
    pub(super) const fn the_latest(mut self, what: &'static str) -> Self {
        self.request = Some(what);
        self
    }

    /// `lost` puts back what the use case marked as on its way, or has it looked up, when the worker ended
    /// first or no lane took the job as the next step of another. Nothing is done again by itself. At the
    /// end of the application the worker may still be at it, so nothing here waits for what a worker locks:
    /// [`Effects::look_again`] is for that.
    pub(super) fn if_lost(
        mut self,
        lost: impl FnOnce(&mut Own<'_, S>, Standing, &mut Effects) + Send + 'static,
    ) -> Self {
        self.lost = Some(told(lost));
        self
    }

    /// `not_begun` in the place of [`Self::if_lost`] when it is certain that nothing of the job was done:
    /// the application quit before its lane came to it.
    pub(super) fn if_not_begun(
        mut self,
        not_begun: impl FnOnce(&mut Own<'_, S>, Standing, &mut Effects) + Send + 'static,
    ) -> Self {
        self.not_begun = Some(told(not_begun));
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

    /// Nobody pressed for it: it keeps what changed. While a clear empties the data root no lane takes it, for what it
    /// has may be of what is removed; the use case offers it again, as it does when the lane is full.
    pub(super) const fn by_itself(mut self) -> Self {
        self.is_by_itself = true;
        self
    }

    /// However the job ends, its receipt says itself which windows are drawn for it. Else they all are.
    pub(super) const fn draws_what_it_says(mut self) -> Self {
        self.draws_all = false;
        self
    }

    /// For what is the computer's own: settled for its window, which hears of it also when another engine runs by then.
    pub(super) const fn across_engine(mut self) -> Self {
        self.within = &[Scope::Window];
        self.ignores_engine = true;
        self
    }
}

/// The end of a job of which its window hears nothing by itself.
pub(super) fn told<S: UseCase>(
    end: impl FnOnce(&mut Own<'_, S>, Standing, &mut Effects) + Send + 'static,
) -> Settle<S> {
    Box::new(move |own, standing, effects| {
        end(own, standing, effects);
        None
    })
}

/// A [`Job`] of any use case.
pub(super) struct HostWork {
    lane: LaneName,
    window: Option<WindowId>,
    within: &'static [Scope],
    request: Option<&'static str>,
    work: Box<dyn FnOnce() -> HostReceipt + Send>,
    lost: Option<HostReceipt>,
    not_begun: Option<HostReceipt>,
    is_told: bool,
    has_kept_place: bool,
    draws_all: bool,
    ignores_engine: bool,
}

impl<S: UseCase> From<Job<S>> for HostWork {
    fn from(job: Job<S>) -> Self {
        let Job { lane, window, within, request, work, lost, not_begun, is_told, has_kept_place, .. } = job;
        Self {
            lane,
            window,
            within,
            request,
            draws_all: job.draws_all,
            ignores_engine: job.ignores_engine,
            work: Box::new(move || S::receipt(work())),
            lost: lost.map(S::receipt),
            not_begun: not_begun.map(S::receipt),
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
    ignores_engine: bool,
    /// The folder and the chat of the window.
    chat: Option<(WorkspaceId, Option<SessionId>)>,
    request: Option<(&'static str, u64)>,
}

/// What the host keeps of a job until it ends.
pub(super) struct Ticket {
    origin: Origin,
    lost: Option<HostReceipt>,
    not_begun: Option<HostReceipt>,
    is_told: bool,
    draws_all: bool,
}

/// What a receipt has the host do after it, in order.
pub(super) struct Effects {
    raised: Vec<Raised>,
    standing: Standing,
}

enum Raised {
    Effect {
        effect: Box<HostEffect>,
        /// What it hands to a lane is for whoever is there now, not for what the job was asked for.
        is_look: bool,
    },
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

    /// Goes on with `job`, the next step of what this one began. When something else took the place of what
    /// it is for, by now or before its lane gets to it, or when no lane takes it, the job is lost.
    pub(super) fn go_on<S: UseCase>(&mut self, job: Job<S>) {
        self.raised.push(Raised::Next(job.into()));
    }

    /// Ends what the job began or gives back what it held: done whatever happened since. It changes no
    /// chat, window or account that came later, and no lane takes work for one that has gone.
    pub(super) fn settle(&mut self, effect: impl Into<HostEffect>) {
        self.raised.push(Raised::Effect { effect: Box::new(effect.into()), is_look: false });
    }

    /// Has what the job may have changed, or what waited for its end, looked at again for whoever is there
    /// now: done whatever happened since, with the work that takes.
    pub(super) fn look_again(&mut self, effect: impl Into<HostEffect>) {
        self.raised.push(Raised::Effect { effect: Box::new(effect.into()), is_look: true });
    }
}

impl HostCore {
    /// Hands `job` to its lane, after whatever the start still has to restore on that lane. Refused at
    /// once, with nothing run, by a lane that is full or stopped: the work never runs on this thread.
    pub(super) fn submit<S: UseCase>(&mut self, job: Job<S>) -> Result<(), TaskSubmitError> {
        if self.kernel.is_over {
            return Err(TaskSubmitError::Superseded);
        }
        self.may_be_handed_over(&job)?;
        self.restore_before(job.lane)?;
        self.queue(job)
    }

    /// Hands `job` to its lane as it is.
    pub(super) fn queue<S: UseCase>(&mut self, job: Job<S>) -> Result<(), TaskSubmitError> {
        self.may_be_handed_over(&job)?;
        self.queue_work(job.into()).map_err(|(reason, _)| reason)
    }

    /// At the end of the application, and during a clear that does not remove what it writes,
    /// [what begins by itself](Job::by_itself) is still handed over.
    fn may_be_handed_over<S: UseCase>(&self, job: &Job<S>) -> Result<(), TaskSubmitError> {
        let waits = job.is_by_itself && self.may_begin().is_err_and(|why| why.stops_by_itself(job.lane));
        if waits { Err(TaskSubmitError::Clearing) } else { Ok(()) }
    }

    /// Goes on with `job` as the next step of the receipt whose effect is being done
    /// ([`Effects::go_on`]).
    pub(super) fn go_on<S: UseCase>(&mut self, job: Job<S>) -> Result<(), HostError> {
        let standing = if self.kernel.is_over { Standing::Superseded(Scope::Account) } else { Standing::Current };
        self.next(job.into(), standing)
    }

    /// Refused work comes back with its reason and what settles it as lost.
    fn queue_work(&mut self, job: HostWork) -> Result<(), (TaskSubmitError, Option<HostReceipt>)> {
        let (lane, has_kept_place) = (job.lane, job.has_kept_place);
        let (ticket, work) = self.ticketed(job);
        let to = self.kernel.lane(lane);
        let queued = if has_kept_place { to.submit_kept(ticket, work) } else { to.submit(ticket, work) };
        queued.map_err(|refused| (refused.reason, refused.meta.lost))
    }

    /// `job` as a lane takes it, asked for now. That the account it is of has gone the account domain knows before this
    /// thread does.
    pub(super) fn ticketed(&mut self, job: HostWork) -> (Ticket, LaneWork<Option<HostReceipt>>) {
        let origin = self.origin(&job);
        let HostWork { within, work, lost, not_begun, is_told, draws_all, .. } = job;
        let of_account = within.contains(&Scope::Account);
        let asked_for = of_account.then(|| AskedFor::new(origin.account, self.account.service().cloned()));
        let work = move || match asked_for {
            Some(account) => account.does(work),
            None => Some(work()),
        };
        self.kernel.count_work();
        (Ticket { origin, lost, not_begun, is_told, draws_all }, Box::new(work))
    }

    /// Whether what `ticket` was asked for is still there.
    pub(super) fn is_wanted(&self, ticket: &Ticket) -> bool {
        self.standing(&ticket.origin).is_current()
    }

    fn origin(&mut self, job: &HostWork) -> Origin {
        let chat = job.window.and_then(|window| self.windows.get(&window)).and_then(|state| state.chat.as_ref());
        Origin {
            window: job.window,
            within: job.within,
            root: self.kernel.root(),
            account: self.account.epoch(),
            engine: self.server.generation(),
            ignores_engine: job.ignores_engine,
            chat: chat.map(|chat| (chat.workspace.clone(), chat.session.clone())),
            request: job.request.map(|what| (what, self.kernel.asked(job.window, what))),
        }
    }

    /// What became of the scopes `origin` was within.
    fn standing(&self, origin: &Origin) -> Standing {
        let chat = || self.windows.get(&origin.window?)?.chat.as_ref();
        let is_gone = |scope: &Scope| match scope {
            Scope::Root => origin.root != self.kernel.root(),
            Scope::Account => !self.account.is_still(origin.account),
            Scope::Engine => origin.engine != self.server.generation(),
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

    /// Settles the jobs of a lane that ended, in the order they were submitted. Returns whether any did.
    pub(super) fn absorb_jobs(&mut self, ended: Vec<LaneOutcome<Option<HostReceipt>, Ticket>>) -> bool {
        if ended.is_empty() {
            return false;
        }
        let mut draws_all = false;
        for outcome in ended {
            draws_all |= outcome.meta().draws_all;
            match outcome {
                LaneOutcome::Completed { meta, result: Some(receipt) } => self.end(&meta.origin, Some(receipt), None),
                LaneOutcome::Completed { meta, result: None } | LaneOutcome::NotBegun { meta } => {
                    self.end(&meta.origin, meta.not_begun.or(meta.lost), None);
                }
                // Nobody heard how it ended. What it changed is read back from where it writes; nothing is
                // run again.
                LaneOutcome::Aborted { meta: Ticket { origin, lost, is_told, .. } } => {
                    self.end(&origin, lost, is_told.then_some(HostError::Interrupted));
                }
            }
        }
        if draws_all {
            self.kernel.redraw();
        }
        self.begin_waiting_changes();
        self.begin_look_ups();
        true
    }

    /// Settles the job of `origin` by `receipt`. `why` is what its window is told of it besides.
    fn end(&mut self, origin: &Origin, receipt: Option<HostReceipt>, why: Option<HostError>) {
        let standing = self.standing(origin);
        // An identity that has gone reports nothing, whatever the job was within.
        let is_same = origin.account == self.account.epoch()
            && (origin.ignores_engine || origin.engine == self.server.generation());
        let failure = self.settle(receipt, standing).or(why);
        // A failure is shown until a later press of the window is accepted: older work finishing
        // well says nothing about it.
        if let (true, Standing::Current, Some(error), Some(window)) = (is_same, standing, failure, origin.window) {
            self.windows.tell(window, error);
        }
    }

    /// Has the use case settle `receipt`, then does what that raised. Returns the first failure.
    fn settle(&mut self, receipt: Option<HostReceipt>, standing: Standing) -> Option<HostError> {
        let mut effects = Effects::new(standing);
        let failure = receipt.and_then(|receipt| self.settle_own(receipt, standing, &mut effects));
        self.carry_out(effects).err().or(failure)
    }

    /// Does what was raised, in order. Returns the first failure.
    pub(super) fn carry_out(&mut self, effects: Effects) -> Result<(), HostError> {
        let Effects { raised, standing } = effects;
        let is_gone = standing.is_of_another_account();
        let mut done = Ok(());
        for raised in raised {
            let one = match raised {
                // Nobody is there any more, and a worker that was left behind may hold what is looked at.
                Raised::Effect { is_look: true, .. } if self.kernel.has_ended => continue,
                Raised::Effect { effect, is_look } => {
                    let outer = std::mem::replace(&mut self.kernel.is_over, is_gone && !is_look);
                    let done = self.carry(*effect);
                    self.kernel.is_over = outer;
                    done
                }
                Raised::Next(work) => self.next(work, standing),
            };
            done = done.and(one);
        }
        done
    }

    /// Hands `work` to its lane as the next step of a receipt of `standing`, or settles it as lost.
    fn next(&mut self, work: HostWork, standing: Standing) -> Result<(), HostError> {
        if !standing.is_current() {
            self.settle(work.lost, standing);
            return Ok(());
        }
        if let Err(refused) = self.restore_before(work.lane) {
            self.settle(work.lost, standing);
            return Err(refused.into());
        }
        self.queue_work(work).map_err(|(refused, lost)| {
            self.settle(lost, standing);
            refused.into()
        })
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

/// What the tests of the use cases do with the lanes.
#[cfg(test)]
impl HostCore {
    /// Keeps `lane` busy until the other end is dropped or told.
    pub(super) fn hold_lane(&mut self, lane: LaneName) -> std::sync::mpsc::Sender<()> {
        let (release, held) = std::sync::mpsc::channel();
        let hold = Job::on(lane, move || {
            held.recv().ok();
            nothing::<ConversationScope>()
        });
        self.queue(hold.within(&[])).unwrap_or_else(|refused| unreachable!("{refused}"));
        release
    }

    /// [Holds](Self::hold_lane) `lane` with no place left behind that, also none of those kept for a stop: it refuses
    /// whatever comes.
    pub(super) fn fill_lane(&mut self, lane: LaneName) -> std::sync::mpsc::Sender<()> {
        let release = self.hold_lane(lane);
        let waits = || Job::on(lane, nothing::<ConversationScope>).within(&[]).in_a_kept_place();
        while self.queue(waits()).is_ok() {}
        release
    }

    /// Waits until nothing is left in `lane`, which nobody [holds](Self::hold_lane) any more.
    pub(super) fn empty_lane(&mut self, lane: LaneName) {
        let ended = self.kernel.lane(lane).finish();
        self.absorb_jobs(ended);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_ui::Message;

    use super::*;

    const REFUSED: HostError = HostError::OperationRefused(Message::WorkspaceAuthorizationRequired);
    const EVERY: &[Scope] = &[Scope::Account, Scope::Engine, Scope::Window, Scope::Workspace, Scope::Session];

    /// A host over a data root that these tests never write.
    fn host(name: &str) -> DesktopHost {
        let root = std::env::temp_dir().join(format!("cp-receipts-{name}"));
        let layout = DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root).unwrap() };
        let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
        crate::desktop_host(&composition, None).unwrap()
    }

    /// What the receipts of a test said, in order.
    #[derive(Clone, Default)]
    struct Notes(Arc<Mutex<Vec<String>>>);

    impl Notes {
        fn note(&self, what: impl Into<String>) {
            self.0.lock().unwrap().push(what.into());
        }

        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }

        /// A job that notes `what` as its lane begins it, and its standing once it ended.
        fn job(&self, lane: LaneName, what: &'static str) -> Job<SettingsScope> {
            let (begun, ended, lost) = (self.clone(), self.clone(), self.clone());
            let work = move || -> Settle<SettingsScope> {
                begun.note(what);
                Box::new(move |_, standing, _| {
                    ended.note(format!("{what} {standing:?}"));
                    None
                })
            };
            Job::on(lane, work).if_lost(move |_, standing, _| lost.note(format!("{what} lost {standing:?}")))
        }
    }

    #[test]
    fn work_runs_off_the_host_thread_and_settles_on_it_on_every_lane() {
        for lane in LaneName::all() {
            let host = host("applied");
            let open = || host.open_window(Surface::Workspace).window();
            let (window, other, notes) = (open(), open(), Notes::default());
            host.flush_background();
            let (owner, noted) = (std::thread::current().id(), notes.clone());
            let work = move || -> Settle<SettingsScope> {
                let worker = std::thread::current().id();
                Box::new(move |own, standing, _| {
                    assert!(standing.is_current() && worker != owner && std::thread::current().id() == owner);
                    assert!(own.is_open(window));
                    noted.note("found");
                    Some(REFUSED)
                })
            };
            host.core.borrow_mut().submit(Job::on(lane, work).asked_in(window)).unwrap();
            assert_eq!((host.pending_background_jobs(), notes.take()), (1, Vec::new()), "{lane:?}");

            host.core.borrow_mut().finish_all();
            assert_eq!((host.pending_background_jobs(), notes.take()), (0, vec![String::from("found")]), "{lane:?}");
            assert_eq!((host.job_error(window), host.job_error(other)), (Some(REFUSED), None), "{lane:?}");
        }
    }

    /// While a clear empties the data root nothing begins on a lane that may write there. What only reads goes on, so
    /// that a folder can be opened in the other window.
    #[test]
    fn nothing_that_may_write_begins_while_a_clear_empties_the_data_root() {
        let host = host("emptied");
        host.flush_background();
        let (writes, notes) = (Arc::clone(&host.core.borrow().kernel.writes), Notes::default());
        let emptied = writes.shut(std::time::Instant::now()).unwrap();
        for lane in LaneName::all() {
            let (begun, name) = (notes.clone(), format!("{lane:?}"));
            let work = move || {
                begun.note(name);
                nothing::<SettingsScope>()
            };
            host.core.borrow_mut().queue(Job::on(lane, work)).unwrap();
        }
        let reads = [LaneName::Files, LaneName::Folder];
        let mut apart: Vec<_> = [LaneName::Terminal, LaneName::Engine, LaneName::Models, LaneName::Update]
            .into_iter()
            .chain(reads)
            .chain(LaneName::REQUESTS)
            .chain(LaneName::sources())
            .map(|lane| format!("{lane:?}"))
            .collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while notes.0.lock().unwrap().len() < apart.len() {
            assert!(std::time::Instant::now() < deadline, "{:?}", notes.take());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut begun = notes.take();
        begun.sort();
        apart.sort();
        assert_eq!(begun, apart);
        drop(emptied);
        host.core.borrow_mut().finish_all();
        assert_eq!(notes.take().len(), LaneName::all().count() - apart.len());
    }

    /// At the end of the application nothing begins any more, and what changed until then is still written down.
    /// During a clear, only what writes into what that clear removes waits.
    #[test]
    fn what_changed_is_written_when_nothing_begins_any_more() {
        let (ending, notes) = (host("ending"), Notes::default());
        assert_eq!(ending.core.borrow().may_begin(), Ok(()));
        ending.core.borrow_mut().kernel.is_ending = true;
        assert_eq!(ending.core.borrow().may_begin(), Err(NotNow::Ending));
        ending.core.borrow_mut().submit(notes.job(LaneName::Host, "a text").by_itself()).unwrap();
        ending.core.borrow_mut().finish_all();
        assert_eq!(notes.take(), ["a text", "a text Current"]);

        // Credentials clear stops credential renewals, never user text on Host or Folder lanes.
        let cred = host("clearing-credentials");
        cred.begins_to_clear(cred.open_window(Surface::Settings).window(), ClearLevel::Credentials);
        assert_eq!(cred.core.borrow().may_begin(), Err(NotNow::Clearing(ClearLevel::Credentials)));
        assert_eq!(
            cred.core.borrow_mut().submit(notes.job(LaneName::Renewal, "renew").by_itself()),
            Err(TaskSubmitError::Clearing)
        );
        cred.core.borrow_mut().submit(notes.job(LaneName::Host, "draft").by_itself()).unwrap();
        cred.core.borrow_mut().finish_all();
        assert_eq!(notes.take(), ["draft", "draft Current"]);
        cred.core.borrow_mut().submit(notes.job(LaneName::Folder, "recent").by_itself()).unwrap();
        cred.core.borrow_mut().finish_all();
        assert_eq!(notes.take(), ["recent", "recent Current"]);

        // Data clear stops every by-itself writer into the data root.
        let data = host("clearing-data");
        data.begins_to_clear(data.open_window(Surface::Settings).window(), ClearLevel::Data);
        assert_eq!(data.core.borrow().may_begin(), Err(NotNow::Clearing(ClearLevel::Data)));
        for lane in [LaneName::Host, LaneName::Folder, LaneName::Renewal] {
            assert_eq!(
                data.core.borrow_mut().submit(notes.job(lane, "blocked").by_itself()),
                Err(TaskSubmitError::Clearing),
                "{lane:?}"
            );
        }
    }

    /// A late receipt is told which of the things it was for has gone, and what it raises for them is dropped.
    #[test]
    fn a_late_receipt_ends_its_own_job_and_begins_nothing_whatever_has_gone_since() {
        type Change = fn(&DesktopHost, WindowId);
        let changes: [(Scope, Change); 7] = [
            (Scope::Root, |host, _| host.core.borrow_mut().kernel.root_emptied()),
            (Scope::Account, |host, _| host.core.borrow_mut().account.set_epoch(AccountEpoch::new(9))),
            (Scope::Engine, |host, _| host.core.borrow_mut().server.set_generation(EngineGeneration::new(9))),
            (Scope::Window, |host, window| host.close_window(window)),
            (Scope::Workspace, |host, window| {
                let mut core = host.core.borrow_mut();
                let chat = core.windows.get_mut(&window).unwrap().chat.as_mut().unwrap();
                chat.workspace = WorkspaceId::new("wsp_2").unwrap();
            }),
            (Scope::Session, |host, window| {
                host.open_chat_session(window, Some(SessionId::new("ses_2").unwrap())).unwrap();
            }),
            (Scope::Request, |host, window| {
                let again = Job::<SettingsScope>::on(LaneName::Files, nothing).asked_in(window).the_latest("test");
                host.core.borrow_mut().submit(again).unwrap();
            }),
        ];
        let folder = CanonicalDirectory::new(std::env::temp_dir().to_string_lossy().trim_end_matches('/')).unwrap();
        for (gone, change) in changes {
            let host = host("late");
            let open = || host.open_window_in(folder.clone()).window();
            let (window, other) = (open(), open());
            let (notes, told, next) = (Notes::default(), Notes::default(), Notes::default());
            let (noted, chained) = (notes.clone(), next.clone());
            let work = move || -> Settle<SettingsScope> {
                Box::new(move |_, standing, effects| {
                    noted.note(format!("{standing:?}"));
                    effects.raise(HostEffect::Tell { window: other, error: REFUSED });
                    effects.go_on(chained.job(LaneName::Cloud, "next").within(&[]));
                    Some(REFUSED)
                })
            };
            let release = host.core.borrow_mut().hold_lane(LaneName::Files);
            let job = Job::on(LaneName::Files, work).asked_in(window).within(EVERY).the_latest("test");
            host.core.borrow_mut().submit(job).unwrap();
            // A job that is not of what went is as current as before.
            let kept = told.job(LaneName::Files, "kept").asked_in(window).within(&[]);
            host.core.borrow_mut().submit(kept).unwrap();
            change(&host, window);
            drop(release);
            host.flush_background();

            let superseded = format!("{:?}", Standing::Superseded(gone));
            assert_eq!(notes.take(), std::slice::from_ref(&superseded), "{gone:?}");
            let kept = if gone == Scope::Root { superseded.as_str() } else { "Current" };
            assert_eq!(told.take(), [String::from("kept"), format!("kept {kept}")], "{gone:?}");
            assert_eq!(next.take(), [format!("next lost {superseded}")], "{gone:?}: a step was begun");
            let said: Vec<_> = host.open_windows().iter().map(|open| host.job_error(open.window())).collect();
            assert!(said.iter().all(Option::is_none), "{gone:?}: {said:?}");
        }
    }

    #[test]
    fn what_ends_a_job_of_a_gone_account_gets_no_lane_and_what_looks_again_does() {
        for (is_gone, is_look, taken) in [(false, false, 1), (true, false, 0), (true, true, 1)] {
            let host = host("over");
            let work = move || -> Settle<SettingsScope> {
                Box::new(move |_, _, effects| {
                    // Reads a document on the host lane.
                    let read = SettingsEffect::ReadCapability;
                    if is_look {
                        effects.look_again(read)
                    } else {
                        effects.settle(read)
                    }
                    None
                })
            };
            let mut core = host.core.borrow_mut();
            core.submit(Job::on(LaneName::Files, work)).unwrap();
            if is_gone {
                core.account.set_epoch(AccountEpoch::new(9));
            }
            let ended = core.kernel.lane(LaneName::Files).finish();
            core.absorb_jobs(ended);
            assert_eq!(core.kernel.lane(LaneName::Host).pending(), taken, "gone: {is_gone}, look: {is_look}");
        }
    }

    /// The account domain knows of a sign-out before this thread does: the next step waits behind it.
    #[test]
    fn a_next_step_does_not_begin_once_its_account_has_gone_even_when_nobody_heard_of_it_yet() {
        let host = host("behind");
        let account = host.account_service().unwrap();
        let notes = Notes::default();
        let next = notes.job(LaneName::Cloud, "next");
        let first = Job::<SettingsScope>::on(LaneName::Files, move || {
            Box::new(move |_, _, effects| {
                effects.go_on(next);
                None
            })
        });
        let mut core = host.core.borrow_mut();
        let release = core.hold_lane(LaneName::Cloud);
        core.submit(first).unwrap();
        let ended = core.kernel.lane(LaneName::Files).finish();
        core.absorb_jobs(ended);
        account.forget_all_credentials();
        drop(release);
        let ended = core.kernel.lane(LaneName::Cloud).finish();
        core.absorb_jobs(ended);
        assert_eq!(notes.take(), ["next lost Current"], "it began for an account that has gone");
    }

    /// Whoever asked for it: what is of an account waits behind the end of that and is not begun. What is no matter of an
    /// account is.
    #[test]
    fn what_is_of_an_account_does_not_begin_once_that_has_gone_and_everything_else_does() {
        let host = host("of-an-account");
        let (account, notes) = (host.account_service().unwrap(), Notes::default());
        let mut core = host.core.borrow_mut();
        let release = core.hold_lane(LaneName::Cloud);
        core.submit(notes.job(LaneName::Cloud, "asked")).unwrap();
        core.submit(notes.job(LaneName::Cloud, "in any case").within(&[Scope::Engine])).unwrap();
        account.forget_all_credentials();
        drop(release);
        let ended = core.kernel.lane(LaneName::Cloud).finish();
        core.absorb_jobs(ended);
        assert_eq!(notes.take(), ["in any case", "asked lost Current", "in any case Current"]);
    }

    /// The first presses come before the start has read who is signed in. They are of that account, and of no later one.
    #[test]
    fn what_was_asked_for_before_the_stored_sign_in_was_read_is_done_for_that_account_alone() {
        use codepuppy_account::{CredentialTable, RestoredAccount, StoredAuth};

        for is_over in [false, true] {
            let (host, notes) = (host("before-the-sign-in"), Notes::default());
            let account = host.account_service().unwrap();
            let mut core = host.core.borrow_mut();
            let release = core.hold_lane(LaneName::Cloud);
            core.submit(notes.job(LaneName::Cloud, "asked")).unwrap();
            let now = codepuppy_contracts::primitives::UtcTimestamp::from_epoch_millis(1_765_000_000_000);
            let signed_in = super::super::cloud::tests::grant(now);
            let table = CredentialTable::from_issued(signed_in.credentials, now).unwrap();
            let auth = StoredAuth { epoch: AccountEpoch::new(5), identity: signed_in.identity, edition: None, table };
            account.restore_signed_in(RestoredAccount { auth: Some(auth), ..RestoredAccount::default() });
            assert_eq!(account.current_epoch(), AccountEpoch::new(5));
            if is_over {
                account.forget_all_credentials();
            }
            drop(release);
            let ended = core.kernel.lane(LaneName::Cloud).finish();
            core.absorb_jobs(ended);
            let ought: &[&str] = if is_over { &["asked lost Current"] } else { &["asked", "asked Current"] };
            assert_eq!(notes.take(), ought, "over: {is_over}");
        }
    }

    #[test]
    fn work_whose_worker_ended_first_is_settled_as_lost_and_its_window_says_so() {
        let host = host("aborted");
        let window = host.open_window(Surface::Workspace).window();
        let notes = Notes::default();
        for (is_told, said) in [(true, Some(HostError::Interrupted)), (false, None)] {
            let lost = notes.clone();
            let work = || -> Settle<SettingsScope> { panic!("the worker of this test ends here") };
            let job = Job::on(LaneName::Folder, work).asked_in(window);
            let job = job.if_lost(move |_, standing, _| lost.note(format!("{standing:?}")));
            let job = if is_told { job } else { job.lost_untold() };
            let host = if is_told { host.clone() } else { self::host("aborted-untold") };
            let window = if is_told { window } else { host.open_window(Surface::Workspace).window() };
            host.core.borrow_mut().submit(job.asked_in(window)).unwrap();
            host.flush_background();
            assert_eq!((notes.take(), host.job_error(window)), (vec![String::from("Current")], said));
        }
    }

    #[test]
    fn a_flush_also_waits_for_what_settled_work_hands_to_another_lane() {
        let host = host("chained");
        let notes = Notes::default();
        let last = notes.job(LaneName::Folder, "last");
        let first = Job::<SettingsScope>::on(LaneName::Cloud, move || {
            Box::new(move |_, _, effects| {
                effects.go_on(last);
                None
            })
        });
        host.core.borrow_mut().submit(first).unwrap();
        host.flush_background();
        assert_eq!((host.pending_background_jobs(), notes.take()), (0, vec!["last".into(), "last Current".into()]));
    }
}
